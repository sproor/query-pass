//! The only place that calls the SQL parser.
//!
//! A long `OR` or `UNION` chain becomes an equally deep tree. Cloning or freeing such a tree, or
//! walking it, on a normal stack ends the whole process. So the text is limited, everything
//! happens on a thread with a large stack, and a tree never leaves that thread.

use std::{collections::HashMap, ops::Range, thread};

use sqlparser::{
    ast::Statement,
    parser::Parser,
    tokenizer::{Location, Span, Token, TokenWithSpan, Tokenizer},
};

use super::{dialect::MySql, error::StatementError};

/// The longest chain needs about 70 MiB in a debug build. Memory is taken only as it is used, and
/// running out of it would end the app.
const STACK_SIZE: usize = 256 * 1024 * 1024;
/// Literals, commas and parentheses are not counted: long lists are harmless, long chains are not.
const MAX_TOKENS: usize = 3000;

/// The parser keeps this one as `DISTINCT`, which means the same.
const REPLACED_WORD: &str = "DISTINCTROW";

/// Runs `work` where a deep tree is safe. The result must not hold any part of a tree.
pub(crate) fn on_large_stack<T: Send>(
    work: impl FnOnce() -> Result<T, StatementError> + Send,
) -> Result<T, StatementError> {
    thread::scope(|scope| {
        thread::Builder::new()
            .name("sql-parser".to_owned())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, work)
            .map_err(|_| StatementError::Internal)?
            .join()
            .map_err(|_| StatementError::Internal)?
    })
}

/// An SQL text split into tokens.
pub(crate) struct Source<'a> {
    text: &'a str,
    tokens: Vec<TokenWithSpan>,
    /// The byte offset of each character, one list per line.
    lines: Vec<Vec<usize>>,
}

impl<'a> Source<'a> {
    pub(crate) fn read(text: &'a str) -> Result<Self, StatementError> {
        let tokens = Tokenizer::new(&MySql::new(), text)
            .tokenize_with_location()
            .map_err(|error| StatementError::Unreadable(error.to_string()))?;

        let mut lines = vec![Vec::new()];
        for (offset, character) in text.char_indices() {
            if let Some(line) = lines.last_mut() {
                line.push(offset);
            }
            if character == '\n' {
                lines.push(Vec::new());
            }
        }

        Ok(Self {
            text,
            tokens,
            lines,
        })
    }

    /// Leaves out the modifiers of `UPDATE` and `DELETE`, which the parser takes for tables. Both
    /// can stand behind `EXPLAIN` and `WITH` too.
    pub(super) fn without_modifiers(mut self) -> Self {
        let is_word = |token: &TokenWithSpan, words: &[&str]| match &token.token {
            Token::Word(word) if word.quote_style.is_none() => words
                .iter()
                .any(|known| word.value.eq_ignore_ascii_case(known)),
            _ => false,
        };
        let is_space = |token: &TokenWithSpan| matches!(token.token, Token::Whitespace(_));
        let mut parentheses = 0_usize;
        let mut before: Option<usize> = None;
        let mut start = None;
        for (index, token) in self.tokens.iter().enumerate() {
            match token.token {
                Token::LParen => parentheses += 1,
                Token::RParen => parentheses = parentheses.saturating_sub(1),
                _ => {}
            }
            if is_space(token) {
                continue;
            }
            // At the beginning, behind `EXPLAIN` and `FORMAT = x`, and behind the last definition
            // of a `WITH`.
            let is_start = before.is_none_or(|before| {
                let last = &self.tokens[before];
                let equals = self.tokens[..before].iter().rev().find(|t| !is_space(t));
                last.token == Token::RParen
                    || is_word(last, &["EXPLAIN", "DESCRIBE", "DESC", "ANALYZE"])
                    || equals.is_some_and(|equals| equals.token == Token::Eq)
            });
            if parentheses == 0 && is_start && is_word(token, &["UPDATE", "DELETE"]) {
                start = Some(index);
                break;
            }
            before = Some(index);
        }
        let Some(start) = start else {
            return self;
        };
        let modifiers: &[_] = if is_word(&self.tokens[start], &["DELETE"]) {
            &["LOW_PRIORITY", "QUICK", "IGNORE"]
        } else {
            &["LOW_PRIORITY", "IGNORE"]
        };
        let mut end = start + 1;
        while let Some(token) = self.tokens.get(end) {
            if is_word(token, modifiers) {
                self.tokens.remove(end);
            } else if is_space(token) {
                end += 1;
            } else {
                break;
            }
        }
        self
    }

    /// Call it inside [`on_large_stack`] only.
    pub(crate) fn statements(&self) -> Result<Vec<Statement>, StatementError> {
        let counted = self
            .tokens
            .iter()
            .filter(|token| !is_free(&token.token))
            .count();
        if counted > MAX_TOKENS {
            return Err(StatementError::TooLong);
        }

        let dialect = MySql::new();
        let tokens = self.tokens.iter().cloned().map(without_text).collect();
        let mut parser = Parser::new(&dialect).with_tokens_with_locations(tokens);
        let statements = parser
            .parse_statements()
            .map_err(|error| StatementError::Unreadable(error.to_string()))?;
        // At the word END the parser stops without an error. For MySQL it can be an alias, and
        // the rest of the text still runs.
        let is_complete = parser.peek_token_ref().token == Token::EOF;
        if !is_complete || !self.is_covered_by(&statements)? {
            return Err(StatementError::Unreadable(
                "a part of it was not understood".to_owned(),
            ));
        }
        Ok(statements)
    }

    /// Whether every word of the text is still there when the tree is written out again. The
    /// parser must not skip anything in silence, whatever the place.
    fn is_covered_by(&self, statements: &[Statement]) -> Result<bool, StatementError> {
        let mut written = HashMap::new();
        for statement in statements {
            for word in words(&Source::read(&statement.to_string())?.tokens) {
                *written.entry(word).or_insert(0_usize) += 1;
            }
        }
        Ok(words(&self.tokens).all(|word| {
            if word == REPLACED_WORD {
                return true;
            }
            match written.get_mut(&word) {
                Some(count) if *count > 0 => {
                    *count -= 1;
                    true
                }
                _ => false,
            }
        }))
    }

    pub(super) fn tokens(&self) -> &[TokenWithSpan] {
        &self.tokens
    }

    pub(super) fn range(&self, span: Span) -> Range<usize> {
        self.offset(span.start)..self.offset(span.end)
    }

    pub(super) fn text_of(&self, token: &TokenWithSpan) -> &'a str {
        self.text.get(self.range(token.span)).unwrap_or_default()
    }

    /// Lines and columns are counted from 1. Anything past the end is the end.
    fn offset(&self, location: Location) -> usize {
        let index = |number: u64| usize::try_from(number.saturating_sub(1)).unwrap_or(usize::MAX);
        let line = self.lines.get(index(location.line));
        line.and_then(|line| line.get(index(location.column)))
            .copied()
            .or_else(|| {
                let next = self.lines.get(index(location.line).saturating_add(1))?;
                next.first().copied()
            })
            .unwrap_or(self.text.len())
    }
}

/// Unquoted words without regard to case.
fn words(tokens: &[TokenWithSpan]) -> impl Iterator<Item = String> {
    tokens.iter().filter_map(|token| match &token.token {
        Token::Word(word) if word.quote_style.is_none() => Some(word.value.to_uppercase()),
        Token::Word(word) => Some(word.value.clone()),
        _ => None,
    })
}

pub(super) fn is_literal(token: &Token) -> bool {
    matches!(
        token,
        Token::Number(..)
            | Token::SingleQuotedString(_)
            | Token::DoubleQuotedString(_)
            | Token::NationalStringLiteral(_)
            | Token::HexStringLiteral(_)
            | Token::SingleQuotedByteStringLiteral(_)
    )
}

/// Empties a string. No rule looks into strings, and the parser writes a backslash in one back in
/// such a way that the string does not end where it should.
fn without_text(mut token: TokenWithSpan) -> TokenWithSpan {
    if let Token::SingleQuotedString(text)
    | Token::DoubleQuotedString(text)
    | Token::NationalStringLiteral(text) = &mut token.token
    {
        text.clear();
    }
    token
}

fn is_free(token: &Token) -> bool {
    is_literal(token)
        || matches!(
            token,
            Token::Whitespace(_) | Token::Comma | Token::LParen | Token::RParen
        )
}
