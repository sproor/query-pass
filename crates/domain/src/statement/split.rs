//! Finds the statement to run in the text of an editor tab.

use std::ops::Range;

use sqlparser::tokenizer::{Token, Whitespace};

use super::parse::Source;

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

    let cursor = byte_offset(text, cursor);
    let statements = statements(text);
    let before = statements.iter().take_while(|range| range.start <= cursor);
    let under_cursor = statements
        .iter()
        .find(|range| range.start <= cursor && cursor <= range.end);
    let found = under_cursor.or(before.last()).or(statements.first())?;
    text.get(found.clone())
}

/// Text that cannot be split, for example with an open quote, stays one statement.
fn statements(text: &str) -> Vec<Range<usize>> {
    let Ok(source) = Source::read(text) else {
        let start = text.len() - text.trim_start().len();
        return std::iter::once(start..text.trim_end().len()).collect();
    };

    let mut statements = Vec::new();
    let mut current: Option<Range<usize>> = None;
    let mut has_code = false;
    for token in source.tokens() {
        let range = source.range(token.span);
        match &token.token {
            Token::EOF
            | Token::Whitespace(Whitespace::Space | Whitespace::Newline | Whitespace::Tab) => {}
            Token::SemiColon => {
                if let Some(statement) = current.take().filter(|_| has_code) {
                    statements.push(statement.start..range.end);
                }
                has_code = false;
            }
            other => {
                has_code |= !is_plain_comment(other);
                let start = current.map_or(range.start, |current| current.start);
                current = Some(start..range.end);
            }
        }
    }
    statements.extend(current.filter(|_| has_code));
    statements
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
