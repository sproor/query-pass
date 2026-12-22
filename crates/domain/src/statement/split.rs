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

/// Whether a text that cannot be prepared may be sent as it is. The server then runs everything in
/// it, so nothing but the body of a routine may hold a semicolon.
///
/// The server has already read the text as one statement. This is a second lock, which does not
/// depend on that.
pub fn may_be_sent_as_text(sql: &str) -> Result<(), StatementError> {
    let is_free = |sql: &str| !sql.trim_end().trim_end_matches(';').contains(';');
    if is_free(sql) || Source::read(sql).is_ok_and(|source| is_routine(&source)) {
        Ok(())
    } else {
        Err(StatementError::SeveralStatements)
    }
}

/// Every statement of the text. Code in an executable comment counts as well.
pub(super) fn pieces(text: &str) -> Result<Vec<Piece>, NotSplit> {
    let source = Source::read(text).map_err(|_| NotSplit)?;
    if is_uncertain(&source, text) {
        return Err(NotSplit);
    }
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

    Ok(pieces)
}

/// Whether the server may see other tokens than the parser does.
fn is_uncertain(source: &Source<'_>, text: &str) -> bool {
    let tokens = source.tokens();
    // For the server a string in an executable comment can hold the sign that ends it.
    let has_hidden_code = tokens.iter().any(|token| match &token.token {
        Token::Whitespace(Whitespace::MultiLineComment(text)) => text.starts_with('!'),
        _ => false,
    });
    if has_hidden_code && text.trim_end().trim_end_matches(';').contains(';') {
        return true;
    }

    // The server starts a comment at `--` only with ASCII whitespace or a control character
    // behind it, and the parser only with whitespace of any alphabet.
    let is_odd =
        |c: char| !matches!(c, '\t' | '\n' | '\r' | ' ') && (c.is_control() || c.is_whitespace());
    tokens.iter().enumerate().any(|(index, token)| {
        match &token.token {
            // The character behind a lone `@` ends up in the name.
            Token::Word(word) if word.quote_style.is_none() => word
                .value
                .contains(|c: char| c.is_whitespace() || c.is_control() || ";'\"`(),".contains(c)),
            Token::Whitespace(Whitespace::SingleLineComment { comment, prefix }) => {
                prefix == "--" && comment.starts_with(is_odd)
            }
            Token::Minus => {
                let next = tokens.get(index + 1);
                let behind = tokens.get(index + 2);
                next.is_some_and(|next| next.token == Token::Minus)
                    && behind.is_some_and(|behind| source.text_of(behind).starts_with(is_odd))
            }
            _ => false,
        }
    })
}

/// Whether the statement creates a procedure, function, trigger or event.
pub(super) fn is_routine(source: &Source<'_>) -> bool {
    let mut routine = Routine::default();
    for (index, token) in source.tokens().iter().enumerate() {
        if !is_plain_comment(&token.token) {
            routine.read(source.tokens(), index);
        }
        match routine.place {
            Place::Start | Place::Head => {}
            Place::Routine | Place::Body(_) => return true,
            Place::Outside => return false,
        }
    }
    false
}

/// Follows the blocks in the body of a procedure, function, trigger or event, where a semicolon
/// does not end the statement.
///
/// A mistake must end the statement too late and never too early. A part of a body alone could
/// empty a table that the routine only means to touch. A text that holds one statement too many is
/// refused by the server: every statement is prepared before it runs.
#[derive(Debug, Default)]
struct Routine {
    place: Place,
    parentheses: usize,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Place {
    #[default]
    Start,
    /// Behind `CREATE`, before the word that says what is created.
    Head,
    /// In front of the body.
    Routine,
    /// Inside so many blocks.
    Body(usize),
    /// Here every semicolon ends the statement.
    Outside,
}

impl Routine {
    fn is_open(&self) -> bool {
        matches!(self.place, Place::Body(_))
    }

    fn read(&mut self, tokens: &[TokenWithSpan], index: usize) {
        match &tokens[index].token {
            Token::LParen => self.parentheses += 1,
            Token::RParen => self.parentheses = self.parentheses.saturating_sub(1),
            _ => {}
        }
        let word = match &tokens[index].token {
            Token::Word(word) if word.quote_style.is_none() => word,
            _ if self.place == Place::Start => {
                self.place = Place::Outside;
                return;
            }
            _ => return,
        };
        let before = near(tokens[..index].iter().rev());
        let after = near(tokens[index + 1..].iter());
        // A part of a name such as `t.end`.
        if before == Some(&Token::Period) || after == Some(&Token::Period) {
            return;
        }

        self.place = match self.place {
            Place::Start if is(word, &["CREATE"]) => Place::Head,
            Place::Start => Place::Outside,
            // `DEFINER = event`
            Place::Head if before == Some(&Token::Eq) => Place::Head,
            Place::Head if is(word, ROUTINES) => Place::Routine,
            Place::Head if is(word, OBJECTS) => Place::Outside,
            Place::Routine if self.parentheses == 0 => at_the_start(word, before, after),
            Place::Body(depth) => match step(word, before) {
                Step::In => Place::Body(depth + 1),
                Step::Out if depth == 1 => Place::Outside,
                Step::Out => Place::Body(depth - 1),
                Step::Stay => Place::Body(depth),
            },
            place => place,
        };
    }
}

const ROUTINES: &[&str] = &["PROCEDURE", "FUNCTION", "TRIGGER", "EVENT"];
const OBJECTS: &[&str] = &[
    "DATABASE",
    "INDEX",
    "ROLE",
    "SCHEMA",
    "SERVER",
    "TABLE",
    "TABLESPACE",
    "USER",
    "VIEW",
];
/// Words that start a block with an `END` of its own.
const BLOCKS: &[&str] = &["BEGIN", "CASE", "IF", "LOOP", "REPEAT", "WHILE"];
/// Reserved words that start a body of one statement.
const SIMPLE_BODIES: &[&str] = &[
    "ALTER", "CALL", "CREATE", "DELETE", "DROP", "INSERT", "REPLACE", "RETURN", "SELECT", "SET",
    "SIGNAL", "UPDATE", "WITH",
];
/// Behind these a word is a name and no start or end of a block.
const NAMES_FOLLOW: &[&str] = &[
    "AND", "AS", "BY", "DELETE", "DISTINCT", "FOLLOWS", "FROM", "HAVING", "IN", "INTO", "JOIN",
    "LIKE", "NOT", "ON", "OR", "PRECEDES", "SELECT", "SET", "TABLE", "UPDATE", "WHERE",
];

/// A word between the name of a routine and the end of its first block.
fn at_the_start(word: &Word, before: Option<&Token>, after: Option<&Token>) -> Place {
    let last_is = |words: &[&str]| matches!(before, Some(Token::Word(last)) if is(last, words));
    let next_is = |words: &[&str]| matches!(after, Some(Token::Word(next)) if is(next, words));
    // The name itself, `IF NOT EXISTS`, `BEFORE INSERT`, `CHARACTER SET` and `RETURNS SET(...)`.
    let in_head = last_is(ROUTINES)
        || last_is(&["EXISTS", "BEFORE", "AFTER", "CHARACTER", "RETURNS"])
        || (is(word, &["IF"]) && next_is(&["NOT", "EXISTS"]))
        || is_name_behind(before);
    if in_head {
        Place::Routine
    } else if is(word, BLOCKS) {
        Place::Body(1)
    } else if is(word, SIMPLE_BODIES) {
        Place::Outside
    } else {
        Place::Routine
    }
}

enum Step {
    In,
    Out,
    Stay,
}

fn step(word: &Word, before: Option<&Token>) -> Step {
    let last_is = |words: &[&str]| matches!(before, Some(Token::Word(last)) if is(last, words));
    if is(word, &["CASE"]) {
        // `END CASE` was counted at its first word.
        return if last_is(&["END"]) {
            Step::Stay
        } else {
            Step::In
        };
    }
    if is(word, &["END"]) {
        let is_name = is_name_behind(before) || last_is(&["ELSE", "THEN", "WHEN"]);
        return if is_name { Step::Stay } else { Step::Out };
    }
    if is(word, &["BEGIN"]) {
        return if is_name_behind(before) {
            Step::Stay
        } else {
            Step::In
        };
    }
    // The others are functions as well: `IF(a, b, c)`, `REPEAT('a', 3)`.
    let starts_statement = last_is(&["BEGIN", "DO", "ELSE", "LOOP", "REPEAT", "THEN"])
        || matches!(before, Some(Token::SemiColon | Token::Colon));
    if is(word, BLOCKS) && starts_statement {
        Step::In
    } else {
        Step::Stay
    }
}

fn is_name_behind(before: Option<&Token>) -> bool {
    match before {
        Some(Token::Word(last)) => is(last, NAMES_FOLLOW),
        Some(
            Token::Comma
            | Token::LParen
            | Token::Eq
            | Token::Neq
            | Token::Lt
            | Token::Gt
            | Token::LtEq
            | Token::GtEq
            | Token::Plus
            | Token::Minus
            | Token::Mul
            | Token::Div,
        ) => true,
        _ => false,
    }
}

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
