//! Which columns are masked and how.

use query_pass_domain::{
    masking::{ColumnRef, Exception, Kind, Pattern, RuleError, Rules},
    statement::ReadStatement,
};

fn column(table: &str, column: &str) -> ColumnRef {
    ColumnRef {
        database: "app_db".to_owned(),
        table: table.to_owned(),
        column: column.to_owned(),
    }
}

fn matches(pattern: &str, name: &str) -> bool {
    pattern
        .parse::<Pattern>()
        .is_ok_and(|pattern| pattern.matches(name))
}

#[test]
fn the_defaults_cover_usual_names() {
    let rules = Rules::default();
    for (name, kind) in [
        ("email", Kind::Email),
        ("Billing_Email", Kind::Email),
        ("last_name", Kind::Name),
        ("home_phone", Kind::Phone),
        ("mobile", Kind::Phone),
        ("shipping_address", Kind::Address),
        ("ip_address", Kind::Address),
        ("birth_date", Kind::Address),
        ("PASSWORD_HASH", Kind::Secret),
        ("api_token", Kind::Secret),
        ("iban", Kind::Secret),
    ] {
        assert_eq!(rules.kind_of(&column("users", name)), Some(kind), "{name}");
    }
    for name in ["id", "created_at", "total", "username_count", "emails"] {
        assert_eq!(rules.kind_of(&column("users", name)), None, "{name}");
    }
}

#[test]
fn a_star_stands_for_any_text() {
    assert!(matches("*_email", "work_email"));
    assert!(matches("*_email", "_email"));
    assert!(!matches("*_email", "email"));
    assert!(!matches("*_email", "work_email_id"));
    assert!(matches("contact*", "contact"));
    assert!(matches("*mail*", "e_mail_2"));
    assert!(matches("a*b*c", "a_b_b_c"));
    assert!(!matches("a*b*c", "a_c"));
    assert!(!matches("ab*ba", "aba"));
    assert!(matches("*", "anything"));
}

#[test]
fn invalid_patterns_and_exceptions_are_refused() {
    for text in ["", "a b", "a.b", "a;b"] {
        assert_eq!(text.parse::<Pattern>(), Err(RuleError::Pattern), "{text}");
    }
    for text in ["", "name", "a..b", "a.b.c.d", ".name"] {
        assert_eq!(
            text.parse::<Exception>(),
            Err(RuleError::Exception),
            "{text}"
        );
    }
}

#[test]
fn the_strictest_rule_wins() {
    // `*_address` and `ip_address`, or a rule of the user on top of the defaults.
    let mut rules = Rules::default();
    let own = r#"{"pattern": "email", "kind": "secret"}"#;
    rules.rules.push(serde_json::from_str(own).unwrap());

    assert_eq!(rules.kind_of(&column("users", "email")), Some(Kind::Secret));
}

fn with_exception(exception: &str) -> Rules {
    Rules {
        exceptions: exception.parse().into_iter().collect(),
        ..Rules::default()
    }
}

#[test]
fn an_exception_shows_a_single_column() {
    let rules = with_exception("products.name");
    assert_eq!(rules.kind_of(&column("products", "name")), None);
    assert_eq!(
        rules.kind_of(&column("products", "email")),
        Some(Kind::Email)
    );
    assert_eq!(rules.kind_of(&column("users", "name")), Some(Kind::Name));

    let rules = with_exception("other_db.products.name");
    assert_eq!(rules.kind_of(&column("products", "name")), Some(Kind::Name));
}

#[test]
fn rules_survive_saving() {
    let rules = with_exception("app_db.products.name");
    assert_eq!(rules.exceptions.len(), 1);

    let saved = serde_json::to_string(&rules).unwrap();

    assert_eq!(serde_json::from_str::<Rules>(&saved).unwrap(), rules);
    assert!(serde_json::from_str::<Exception>("\"name\"").is_err());
}

#[test]
fn masking_does_not_change_what_may_run() {
    assert!(ReadStatement::parse("SELECT email, password FROM users").is_ok());
}
