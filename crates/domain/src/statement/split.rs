//! Finds the statement to run in the text of an editor tab.

use std::ops::Range;

use sqlparser::tokenizer::{Token, TokenWithSpan, Whitespace, Word};

use super::{error::StatementError, parse::Source};

/// The text cannot be split into tokens, for example because a quote is open.
#[derive(Debug)]
pub(super) struct NotSplit;

/// One statement of a text.
#[derive(Debug)]
pub(super) struct Piece {
    /// The statement with its semicolon and the comments in front of it.
    statement: Range<usize>,
    /// Where a cursor means this statement. Also holds a comment behind it on the same line.
    area_end: usize,
}

/// The selected text, or the statement under the cursor. `None` if there is nothing to run.
///
/// Positions are counted in UTF-16 code units, as the editor counts them. Between two statements
/// the one before the cursor is meant.
pub fn statement_at(text: &str, cursor: usize, selection: Option<Range<usize>>) -> Option<&str> {
    if let Some(selection) = selection {
        let range = byte_offset(text, selection.start)..byte_offset(text, selection.end);
        let selected = text.get(range).unwrap_or_default().trim();
        if !selected.is_empty() {
            return Some(selected);
        }
    }

    let Ok(pieces) = pieces(text) else {
        return Some(text.trim());
    };
    let cursor = byte_offset(text, cursor);
    let before = pieces
        .iter()
        .take_while(|piece| piece.statement.start <= cursor);
    let under_cursor = pieces
        .iter()
        .find(|piece| piece.statement.start <= cursor && cursor <= piece.area_end);
    let found = under_cursor.or(before.last()).or(pieces.first())?;
    text.get(found.statement.clone())
}

/// The only statement of the text, without its semicolon and without what stands behind it.
///
/// Must be asked again right before a text is sent outside the prepared protocol: the server runs
/// every statement in it.
pub fn single_statement(text: &str) -> Result<&str, StatementError> {
    match pieces(text).as_deref() {
        Ok([]) => Err(StatementError::Empty),
        Ok([piece]) => {
            let statement = text.get(piece.statement.clone()).unwrap_or_default();
            Ok(statement.strip_suffix(';').unwrap_or(statement).trim())
        }
        Ok(_) => Err(StatementError::SeveralStatements),
        Err(NotSplit) if text.contains(';') => Err(StatementError::SeveralStatements),
        Err(NotSplit) => Ok(text.trim()),
    }
}

/// Every statement of the text. Code in an executable comment counts as well.
pub(super) fn pieces(text: &str) -> Result<Vec<Piece>, NotSplit> {
    let source = Source::read(text).map_err(|_| NotSplit)?;
    let mut pieces: Vec<Piece> = Vec::new();
    let mut current: Option<Range<usize>> = None;
    let mut has_code = false;
    let mut routine = Routine::default();

    for (index, token) in source.tokens().iter().enumerate() {
        let range = source.range(token.span);
        match &token.token {
            Token::EOF
            | Token::Whitespace(Whitespace::Space | Whitespace::Newline | Whitespace::Tab) => {}
            Token::SemiColon if !routine.is_open() => {
                if let Some(statement) = current.take().filter(|_| has_code) {
                    pieces.push(Piece {
                        statement: statement.start..range.end,
                        area_end: range.end,
                    });
                }
                has_code = false;
                routine = Routine::default();
            }
            Token::Whitespace(_) if current.is_none() && is_plain_comment(&token.token) => {
                let last = pieces.last_mut();
                let behind = last.filter(|last| !text[last.area_end..range.start].contains('\n'));
                match behind {
                    Some(last) => last.area_end = range.start + text[range].trim_end().len(),
                    None => current = Some(range),
                }
            }
            other => {
                if !is_plain_comment(other) {
                    has_code = true;
                    routine.read(source.tokens(), index);
                }
                let start = current.map_or(range.start, |current| current.start);
                current = Some(start..range.end);
            }
        }
    }
    if let Some(statement) = current.filter(|_| has_code) {
        pieces.push(Piece {
            area_end: statement.end,
            statement,
        });
    }

    // A second statement can hide in an executable comment.
    let hidden = source.tokens().iter().any(|token| match &token.token {
        Token::Whitespace(Whitespace::MultiLineComment(text)) => {
            text.starts_with('!') && text.contains(';')
        }
        _ => false,
    });
    if hidden && pieces.len() == 1 {
        let whole = 0..text.len();
        pieces.push(Piece {
            area_end: whole.end,
            statement: whole,
        });
    }
    Ok(pieces)
}

/// Follows `BEGIN ... END` in the body of a procedure, function, trigger or event, where a
/// semicolon does not end the statement.
///
/// A mistake must end the statement too early and never too late: a piece that holds two
/// statements would run both after one confirmation. So a `BEGIN` counts only where nothing else
/// can stand. Without quotes it is also a valid name of a table or column.
#[derive(Debug, Default)]
struct Routine {
    /// The words in front of the body.
    is_routine: bool,
    has_started: bool,
    body_has_started: bool,
    parentheses: usize,
    depth: usize,
}

impl Routine {
    fn is_open(&self) -> bool {
        self.depth > 0
    }

    fn read(&mut self, tokens: &[TokenWithSpan], index: usize) {
        let word = match &tokens[index].token {
            Token::LParen => {
                self.parentheses += 1;
                return;
            }
            Token::RParen => {
                self.parentheses = self.parentheses.saturating_sub(1);
                return;
            }
            Token::Word(word) => word,
            _ => {
                self.has_started = true;
                return;
            }
        };
        let is_first = !std::mem::replace(&mut self.has_started, true);
        if is_first {
            self.is_routine = is(word, &["CREATE"]);
            // Until one of these comes, it is only a candidate.
            self.body_has_started = true;
            return;
        }
        if !self.is_routine {
            return;
        }
        if self.body_has_started && !self.is_open() {
            if is(word, &["PROCEDURE", "FUNCTION", "TRIGGER", "EVENT"]) {
                self.body_has_started = false;
            } else if is(word, STARTERS) {
                self.is_routine = false;
            }
            return;
        }

        let before = near(tokens[..index].iter().rev());
        let after = near(tokens[index + 1..].iter());
        let next_is = |words: &[&str]| matches!(after, Some(Token::Word(next)) if is(next, words));
        let last_is = |words: &[&str]| matches!(before, Some(Token::Word(last)) if is(last, words));
        if is(word, &["BEGIN"]) && next_is(STARTERS) {
            let is_place = !self.is_open()
                || last_is(&["BEGIN", "THEN", "ELSE", "DO", "LOOP", "REPEAT"])
                || matches!(before, Some(Token::SemiColon | Token::Colon));
            if is_place && self.parentheses == 0 {
                self.depth += 1;
            }
        } else if !self.is_open() {
            // `BEFORE INSERT ON`, `CHARACTER SET` and `IF NOT EXISTS` still belong to the head.
            let in_head = self.parentheses > 0
                || last_is(&["BEFORE", "AFTER", "CHARACTER"])
                || (is(word, &["IF"]) && next_is(&["NOT"]));
            if is(word, STARTERS) && !in_head {
                self.is_routine = false;
            }
        } else if is(word, &["CASE"]) && !last_is(&["END"]) {
            self.depth += 1;
        } else if is(word, &["END"]) && !next_is(&["IF", "LOOP", "WHILE", "REPEAT"]) {
            self.depth -= 1;
            if !self.is_open() {
                self.is_routine = false;
            }
        }
    }
}

/// Reserved words that start a statement in a body.
const STARTERS: &[&str] = &[
    "ALTER", "CALL", "CASE", "CREATE", "DECLARE", "DELETE", "DROP", "IF", "INSERT", "LOOP",
    "REPEAT", "REPLACE", "RETURN", "SELECT", "SET", "SIGNAL", "UPDATE", "WHILE", "WITH",
];

fn is(word: &Word, words: &[&str]) -> bool {
    word.quote_style.is_none()
        && words
            .iter()
            .any(|known| word.value.eq_ignore_ascii_case(known))
}

fn near<'a>(mut tokens: impl Iterator<Item = &'a TokenWithSpan>) -> Option<&'a Token> {
    tokens
        .find(|token| !matches!(token.token, Token::Whitespace(_)))
        .map(|token| &token.token)
}

fn is_plain_comment(token: &Token) -> bool {
    match token {
        Token::Whitespace(Whitespace::MultiLineComment(text)) => !text.starts_with('!'),
        Token::Whitespace(_) => true,
        _ => false,
    }
}

fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut passed = 0;
    for (offset, character) in text.char_indices() {
        if passed >= utf16 {
            return offset;
        }
        passed += character.len_utf16();
    }
    text.len()
}
