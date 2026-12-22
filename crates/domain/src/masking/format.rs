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
