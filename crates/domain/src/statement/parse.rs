//! The only place that calls the SQL parser.
//!
//! A long `OR` or `UNION` chain becomes an equally deep tree. Cloning or freeing such a tree, or
//! walking it, on a normal stack ends the whole process. So the text is limited, everything
//! happens on a thread with a large stack, and a tree never leaves that thread.

use std::{ops::Range, thread};

use sqlparser::{
    ast::Statement,
    parser::Parser,
    tokenizer::{Location, Span, Token, TokenWithSpan, Tokenizer},
};

use super::{dialect::MySql, error::StatementError};

const STACK_SIZE: usize = 64 * 1024 * 1024;
/// Literals, commas and parentheses are not counted: long lists are harmless, long chains are not.
const MAX_TOKENS: usize = 3000;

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

        Parser::new(&MySql::new())
            .with_tokens_with_locations(self.tokens.clone())
            .parse_statements()
            .map_err(|error| StatementError::Unreadable(error.to_string()))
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

fn is_free(token: &Token) -> bool {
    is_literal(token)
        || matches!(
            token,
            Token::Whitespace(_) | Token::Comma | Token::LParen | Token::RParen
        )
}
