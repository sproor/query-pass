//! Checks that need the text itself, because the syntax tree no longer shows the difference.

use sqlparser::tokenizer::{Token, TokenWithSpan, Whitespace, Word};

use super::{
    error::StatementError,
    parse::{Source, is_literal},
};

/// MySQL reads these names as built-in functions only when the parenthesis follows at once. With a
/// space in between it calls a stored function of that name.
const NEED_PARENTHESIS_AT_ONCE: [&str; 33] = [
    "ADDDATE",
    "BIT_AND",
    "BIT_OR",
    "BIT_XOR",
    "CAST",
    "COUNT",
    "CURDATE",
    "CURTIME",
    "DATE_ADD",
    "DATE_SUB",
    "EXTRACT",
    "GROUP_CONCAT",
    "JSON_ARRAYAGG",
    "JSON_OBJECTAGG",
    "MAX",
    "MID",
    "MIN",
    "NOW",
    "POSITION",
    "SESSION_USER",
    "STD",
    "STDDEV",
    "STDDEV_POP",
    "STDDEV_SAMP",
    "SUBDATE",
    "SUBSTR",
    "SUBSTRING",
    "SUM",
    "SYSDATE",
    "TRIM",
    "VARIANCE",
    "VAR_POP",
    "VAR_SAMP",
];

/// Everything in the text that an agent may not use, in the order of appearance.
pub(super) fn findings(source: &Source<'_>) -> Vec<StatementError> {
    let mut findings = Vec::new();
    let tokens = source.tokens();

    for (index, token) in tokens.iter().enumerate() {
        if let Token::Whitespace(whitespace) = &token.token {
            findings.extend(comment(whitespace));
        }
        if !is_literal(&token.token) && !is_comment(&token.token) {
            let odd = source.text_of(token).chars().find(|c| is_odd(*c));
            findings.extend(odd.map(StatementError::Character));
        }
        match &token.token {
            Token::Word(word) => {
                findings.extend(variable(word));
                if is_row_id(&word.value) {
                    findings.push(StatementError::RowId);
                }
                findings.extend(infix_mod(tokens, index));
                let next = tokens.get(index + 1).map(|token| &token.token);
                let after = tokens[index + 1..]
                    .iter()
                    .map(|token| &token.token)
                    .find(|token| !matches!(token, Token::Whitespace(_)));
                if after == Some(&Token::LParen) && next != after && needs_parenthesis_at_once(word)
                {
                    findings.push(StatementError::FunctionSpelling(word.value.clone()));
                }
            }
            literal if is_literal(literal) && !is_literal_for_mysql(source, index) => {
                findings.push(StatementError::Token(source.text_of(token).to_owned()));
            }
            other if is_allowed(other) => {}
            other => findings.push(StatementError::Token(other.to_string())),
        }
    }
    findings
}

/// MySQL allows names that start with a digit. `1x`, `1e5x`, `0x4g` and `t.1` are names for it,
/// whatever the parser makes of them.
fn is_literal_for_mysql(source: &Source<'_>, index: usize) -> bool {
    let tokens = source.tokens();
    let text = source.text_of(&tokens[index]);
    if !text.starts_with(|first: char| first.is_ascii_digit() || first == '.') {
        return true;
    }

    let after_period = index > 0 && tokens[index - 1].token == Token::Period;
    let before_name = tokens
        .get(index + 1)
        .is_some_and(|next| matches!(next.token, Token::Word(_) | Token::Number(..)));
    if after_period || before_name {
        return false;
    }

    if matches!(tokens[index].token, Token::HexStringLiteral(_)) {
        // `0x` without digits is a name too.
        return text.strip_prefix("0x").is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
        });
    }
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    digits(whole) && digits(fraction) && digits(exponent) && !exponent.is_empty()
}

fn is_allowed(token: &Token) -> bool {
    is_literal(token)
        || matches!(
            token,
            Token::EOF
                | Token::Whitespace(_)
                | Token::Comma
                | Token::Period
                | Token::SemiColon
                | Token::LParen
                | Token::RParen
                | Token::Eq
                | Token::Neq
                | Token::Lt
                | Token::Gt
                | Token::LtEq
                | Token::GtEq
                | Token::Spaceship
                | Token::Plus
                | Token::Minus
                | Token::Mul
                | Token::Div
                | Token::Mod
                | Token::StringConcat
                | Token::Overlap
                | Token::Ampersand
                | Token::Pipe
                | Token::Caret
                | Token::Tilde
                | Token::ShiftLeft
                | Token::ShiftRight
                | Token::Arrow
                | Token::LongArrow
        )
}

fn is_comment(token: &Token) -> bool {
    matches!(
        token,
        Token::Whitespace(Whitespace::SingleLineComment { .. } | Whitespace::MultiLineComment(_))
    )
}

fn comment(whitespace: &Whitespace) -> Option<StatementError> {
    match whitespace {
        Whitespace::Space | Whitespace::Newline | Whitespace::Tab => None,
        Whitespace::MultiLineComment(text) if text.starts_with('!') => {
            Some(StatementError::ExecutableComment)
        }
        Whitespace::MultiLineComment(text) if text.starts_with('+') => {
            Some(StatementError::OptimizerHint)
        }
        Whitespace::MultiLineComment(_) => Some(StatementError::Comment),
        // The parser takes `--` with any Unicode whitespace for a comment. MySQL does so only with
        // ASCII whitespace, and otherwise runs the rest of the line.
        Whitespace::SingleLineComment { comment, prefix } => match comment.chars().next() {
            Some(first) if prefix == "--" && !first.is_ascii_whitespace() => {
                Some(StatementError::Character(first))
            }
            _ if prefix != "--" && prefix != "#" => Some(StatementError::Token(prefix.clone())),
            _ => Some(StatementError::Comment),
        },
    }
}

/// Control characters and Unicode whitespace, which MySQL and the parser read differently.
fn is_odd(character: char) -> bool {
    match character {
        ' ' | '\t' | '\n' | '\r' => false,
        _ => character.is_control() || character.is_whitespace(),
    }
}

/// The parser takes the operator for an alias and stops behind it. The word is reserved, so without
/// a parenthesis it can only be the operator, except after a period.
fn infix_mod(tokens: &[TokenWithSpan], index: usize) -> Option<StatementError> {
    let Token::Word(word) = &tokens[index].token else {
        return None;
    };
    let is_mod = word.quote_style.is_none() && word.value.eq_ignore_ascii_case("MOD");
    let after_period = index > 0 && tokens[index - 1].token == Token::Period;
    let next = tokens[index + 1..]
        .iter()
        .find(|token| !matches!(token.token, Token::Whitespace(_)));
    let is_call = next.is_some_and(|token| token.token == Token::LParen);
    (is_mod && !after_period && !is_call).then_some(StatementError::InfixMod)
}

/// MySQL's own name for the integer key of a table. No list of columns has it.
pub(crate) fn is_row_id(name: &str) -> bool {
    name.eq_ignore_ascii_case("_rowid")
}

fn variable(word: &Word) -> Option<StatementError> {
    if word.value.starts_with("@@") {
        return Some(StatementError::SystemVariable(word.value.clone()));
    }
    word.value
        .contains('@')
        .then(|| StatementError::UserVariable(word.value.clone()))
}

fn needs_parenthesis_at_once(word: &Word) -> bool {
    word.quote_style.is_none()
        && NEED_PARENTHESIS_AT_ONCE
            .iter()
            .any(|name| word.value.eq_ignore_ascii_case(name))
}
