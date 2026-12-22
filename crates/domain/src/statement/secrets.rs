//! Passwords that a statement of the user holds. They are for the server only: neither the
//! history nor the saved tabs may keep them.

use sqlparser::tokenizer::Token;

use super::parse::Source;

/// Stands for every password that was left out.
const LEFT_OUT: &str = "'***'";
/// Statements about logins and servers. Every text behind the word `IDENTIFIED` or `PASSWORD` in
/// them can be a password.
const ABOUT_LOGINS: [&str; 6] = ["ALTER", "CHANGE", "CREATE", "GRANT", "SET", "START"];

/// The text without its passwords. `None` if it holds none.
pub fn without_passwords(text: &str) -> Option<String> {
    let end = end_of_mark(text)?;
    let Ok(source) = Source::read(text) else {
        // An open quote, for example. Where the password ends is not known, so nothing is kept
        // from here on.
        return Some(format!("{} {LEFT_OUT}", &text[..end]));
    };

    let mut kept = String::new();
    let mut last = 0;
    let (mut first_word, mut is_secret, mut is_next) = (None, false, false);
    for token in source.tokens() {
        let range = source.range(token.span);
        match &token.token {
            Token::SemiColon => (first_word, is_secret, is_next) = (None, false, false),
            Token::Whitespace(_) => {
                // A comment, which the server may even run.
                let comment = text.get(range.clone()).unwrap_or_default();
                if is_with_password(comment) {
                    kept += &text[last..range.start];
                    kept += "/* *** */";
                    last = range.end;
                }
            }
            Token::Word(word) if word.quote_style.is_none_or(|quote| quote == '`') => {
                let name = word.value.to_ascii_uppercase();
                let is_mark = is_password(&name);
                let first = first_word.get_or_insert_with(|| name.clone());
                is_secret |=
                    name == "IDENTIFIED" || (is_mark && ABOUT_LOGINS.contains(&first.as_str()));
                is_next = is_mark;
            }
            // `SET password = 'x'`, `PASSWORD('x')`
            Token::Eq | Token::Assignment | Token::LParen => {}
            other if (is_secret || is_next) && is_text(other) => {
                kept += &text[last..range.start];
                kept += LEFT_OUT;
                last = range.end;
                is_next = false;
            }
            _ => is_next = false,
        }
    }
    kept += &text[last..];
    (kept != text).then_some(kept)
}

/// Whether [`without_passwords`] has made this text. To run it would set a password that
/// everybody can guess.
pub fn has_left_out_password(text: &str) -> bool {
    text.contains(LEFT_OUT) && without_passwords(&text.replace(LEFT_OUT, "'x'")).is_some()
}

fn is_password(name: &str) -> bool {
    ["PASSWORD", "PASSWD"]
        .iter()
        .any(|mark| name == *mark || name.ends_with(&format!("_{mark}")))
}

/// Whether a quote stands behind such a word. A comment without one only speaks about passwords.
fn is_with_password(comment: &str) -> bool {
    end_of_mark(comment)
        .and_then(|end| comment.get(end..))
        .is_some_and(|rest| rest.contains(['\'', '"']))
}

/// Where the first word that announces a password ends.
fn end_of_mark(text: &str) -> Option<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut start = 0;
    for word in text.split_inclusive(|c| !is_word(c)) {
        let name = word.trim_end_matches(|c| !is_word(c));
        let upper = name.to_ascii_uppercase();
        if upper == "IDENTIFIED" || is_password(&upper) {
            return Some(start + name.len());
        }
        start += word.len();
    }
    None
}

fn is_text(token: &Token) -> bool {
    matches!(
        token,
        Token::SingleQuotedString(_)
            | Token::DoubleQuotedString(_)
            | Token::NationalStringLiteral(_)
            | Token::HexStringLiteral(_)
            | Token::EscapedStringLiteral(_)
    )
}
