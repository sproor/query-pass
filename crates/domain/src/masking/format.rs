//! What is left of a masked value.

use super::rules::Kind;

pub(super) const MASKED: &str = "[masked]";

/// The part of a value that an agent may see. A value that is too short or does not look like what
/// its column promises is hidden completely.
pub(super) fn partial(kind: Kind, value: &str) -> String {
    let shown = match kind {
        Kind::Email => email(value),
        Kind::Phone => phone(value),
        Kind::Name => name(value),
        Kind::Address | Kind::Secret => None,
    };
    shown.unwrap_or_else(|| MASKED.to_owned())
}

/// `ivy@example.com` gives `i***@***.com`.
fn email(value: &str) -> Option<String> {
    let (local, domain) = value.split_once('@')?;
    let (host, ending) = domain.rsplit_once('.')?;
    let first = local.chars().next().filter(char::is_ascii_alphanumeric)?;
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let usual = local.len() >= 3
        && local.chars().all(is_plain)
        && !host.is_empty()
        && host.chars().all(is_plain)
        && (2..=6).contains(&ending.len())
        && ending.chars().all(|c| c.is_ascii_alphabetic());
    usual.then(|| format!("{first}***@***.{ending}"))
}

/// What stands for the `@` of an address in ordinary texts, links and HTML.
const AT_SIGNS: [&str; 9] = [
    "@", "\u{ff20}", "\u{fe6b}", "%40", "%2540", "&#64;", "&#x40;", "&commat;", "\\u0040",
];

/// Replaces every address in a text. The last line of defence: it works on values, whatever the
/// analysis of the columns has concluded.
///
/// The whole unbroken piece around the sign goes, whatever is in it. Anything finer would have to
/// know every way to write an address.
pub fn hide_emails(text: &str) -> String {
    let is_quote = |c: char| "\"'`\u{ab}\u{bb}\u{2018}\u{2019}\u{201c}\u{201d}\u{201e}".contains(c);
    let is_border = |c: char| c.is_whitespace() || is_quote(c) || ",;<>(){}".contains(c);

    let mut hidden = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, sign)) = first_sign(rest) {
        let (before, after) = (&rest[..at], &rest[at + sign..]);
        let start = before
            .char_indices()
            .rev()
            .find(|(_, c)| is_border(*c))
            .map_or(0, |(index, c)| index + c.len_utf8());
        // Another sign in the same piece can hold a border itself: `&#64;`.
        let mut end = 0;
        loop {
            let piece = &after[end..];
            let border = piece.find(is_border).unwrap_or(piece.len());
            match first_sign(piece) {
                Some((next, sign)) if next <= border => end += next + sign,
                _ => {
                    end += border;
                    break;
                }
            }
        }

        hidden.push_str(&before[..start]);
        let piece = &rest[start..at + sign + end];
        let local = &before[start..];
        // `"odd name"@example.com`, but not `"@type"`.
        let has_quoted_local =
            local.is_empty() && before.ends_with(is_quote) && after[..end].contains(['.', '[']);
        let has_local = local.contains(|c: char| !c.is_ascii_punctuation());
        // `@name` and a lone `@` are no addresses.
        let is_address = has_local || has_quoted_local;
        hidden.push_str(&if is_address {
            hidden_address(piece)
        } else {
            piece.to_owned()
        });
        rest = &after[end..];
    }
    hidden.push_str(rest);
    hidden
}

/// The place and the length of the first sign.
fn first_sign(text: &str) -> Option<(usize, usize)> {
    text.char_indices().find_map(|(index, _)| {
        let starts = |sign: &str| {
            let part = text.as_bytes().get(index..index + sign.len());
            part.is_some_and(|part| part.eq_ignore_ascii_case(sign.as_bytes()))
        };
        let sign = AT_SIGNS.into_iter().find(|sign| starts(sign))?;
        Some((index, sign.len()))
    })
}

/// A usual address keeps its first letter, its ending and the punctuation of the sentence.
fn hidden_address(piece: &str) -> String {
    let address = piece.trim_end_matches(['.', ':', '!', '?']);
    let ending = &piece[address.len()..];
    let shown = email(address).unwrap_or_else(|| "***@***".to_owned());
    shown + ending
}

/// `+1 202 555 0142` gives `***42`.
fn phone(value: &str) -> Option<String> {
    let digits: Vec<_> = value.chars().filter(char::is_ascii_digit).collect();
    let is_plain = |c: char| c.is_ascii_digit() || "+-(). ".contains(c);
    // Wide rules also match columns such as `phone_checked_on`.
    let is_date = matches!(value.as_bytes(), [_, _, _, _, b'-', _, _, b'-', _, _]);
    match digits.as_slice() {
        [_, _, _, _, _, .., tens, ones] if value.chars().all(is_plain) && !is_date => {
            Some(format!("***{tens}{ones}"))
        }
        _ => None,
    }
}

/// `Ivy Example` gives `I***`.
fn name(value: &str) -> Option<String> {
    let first = value.chars().next().filter(|first| first.is_alphabetic())?;
    let is_plain = |c: char| c.is_alphabetic() || " .'\u{2019}-".contains(c);
    let usual = value.chars().count() >= 3 && value.chars().all(is_plain);
    usual.then(|| format!("{first}***"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(kind: Kind, cases: &[(&str, &str)]) {
        for (value, expected) in cases {
            assert_eq!(partial(kind, value), *expected, "{value}");
        }
    }

    #[test]
    fn an_email_keeps_its_first_letter_and_ending() {
        check(
            Kind::Email,
            &[
                ("ivy@example.com", "i***@***.com"),
                ("oscar.example+news@mail.example.org", "o***@***.org"),
                ("al@example.com", MASKED),
                ("ivy@localhost", MASKED),
                ("ivy@example.privatepart", MASKED),
                ("ivy", MASKED),
                ("2026-01-31 10:20:30", MASKED),
                ("17", MASKED),
                ("Ivy Example <ivy@example.com>", MASKED),
                ("ivy@example.com, oscar@example.org", MASKED),
                ("", MASKED),
            ],
        );
    }

    #[test]
    fn addresses_are_found_inside_any_text() {
        for (text, expected) in [
            ("ivy@example.com", "i***@***.com"),
            (
                "write to ivy@example.com, please",
                "write to i***@***.com, please",
            ),
            ("a <ivy.b+c@mail.example.org>.", "a <i***@***.org>."),
            (
                r#"{"to": "ivy@example.com", "n": 1}"#,
                r#"{"to": "i***@***.com", "n": 1}"#,
            ),
            (
                "ivy@example.com;oscar@example.org",
                "i***@***.com;o***@***.org",
            ),
            ("Ends with ivy@example.com.", "Ends with i***@***.com."),
            // Everything unusual goes as a whole.
            ("al@example.com", "***@***"),
            ("ivy@example.privatepart", "***@***"),
            ("ivy@example.com@example.org", "***@***"),
            ("root@localhost", "***@***"),
            ("cut off at ivy.example@", "cut off at ***@***"),
            ("\"odd name\"@example.com", "\"odd name\"***@***"),
            (
                "\u{438}\u{432}\u{430}\u{43d}@\u{43f}\u{43e}\u{447}\u{442}\u{430}.\u{440}\u{444}",
                "***@***",
            ),
            (
                "write to ivy.example@mail_server.example.com today",
                "write to i***@***.com today",
            ),
            ("mail ivy.example@[192.0.2.10] now", "mail ***@*** now"),
            ("mail ivy@[IPv6:2001:db8::1] now", "mail ***@*** now"),
            (
                "see https://example.com/stop?email=ivy.example%40example.com&x=1 now",
                "see ***@*** now",
            ),
            ("ivy%2540example.com", "***@***"),
            ("ivy@example\u{200b}.com", "***@***"),
            ("jose\u{301}@exa\u{301}mple.com", "***@***"),
            ("ivy\u{ff20}example.com", "***@***"),
            ("ivy\u{fe6b}example.com", "***@***"),
            ("ivy@example\u{3002}com", "***@***"),
            ("(ivy.example&#64;example.com)", "(***@***)"),
            (
                "ivy&#x40;example.com, ivy&COMMAT;example.com",
                "***@***, ***@***",
            ),
            (r"ivy\u0040example.com", "***@***"),
            ("ivy.example@@example.com", "***@***"),
            ("ivy@example&#64;example.com x", "***@*** x"),
        ] {
            assert_eq!(hide_emails(text), expected, "{text}");
        }
        for text in [
            "",
            "@",
            "5 @ 3.50",
            "ask @ivy",
            "@@version",
            "\"@type\": 1",
            "100% sure",
            "%4",
            "&#6",
        ] {
            assert_eq!(hide_emails(text), text, "{text}");
        }
    }

    #[test]
    fn a_phone_keeps_its_last_two_digits() {
        check(
            Kind::Phone,
            &[
                ("+1 202 555 0142", "***42"),
                ("(202) 555-0142", "***42"),
                ("2025550142", "***42"),
                ("5550142", "***42"),
                ("550142", MASKED),
                ("202 555 0142 Ivy", MASKED),
                ("2026-01-31", MASKED),
                ("2026-01-31 10:20:30", MASKED),
                ("", MASKED),
            ],
        );
    }

    #[test]
    fn a_name_keeps_its_first_letter() {
        check(
            Kind::Name,
            &[
                ("Ivy Example", "I***"),
                ("\u{41e}\u{43b}\u{44c}\u{433}\u{430}", "\u{41e}***"),
                ("O'Neil", "O***"),
                ("Al", MASKED),
                ("ivy@example.com", MASKED),
                ("Ivy 2025550142", MASKED),
                (" Ivy", MASKED),
                ("", MASKED),
            ],
        );
    }

    #[test]
    fn addresses_and_secrets_show_nothing() {
        check(Kind::Address, &[("1 Sample Street", MASKED), ("", MASKED)]);
        check(Kind::Secret, &[("sample-token", MASKED)]);
    }
}
