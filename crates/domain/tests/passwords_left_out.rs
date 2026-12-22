//! What the history and the saved tabs keep of a statement with a password.

use query_pass_domain::statement::{has_left_out_password, without_passwords};

#[test]
fn passwords_are_left_out() {
    for (text, kept) in [
        (
            "ALTER USER USER() IDENTIFIED BY 'brand-new-secret'",
            "ALTER USER USER() IDENTIFIED BY '***'",
        ),
        (
            "CREATE USER 'app'@'%' IDENTIFIED WITH caching_sha2_password BY \"the-secret\" REQUIRE SSL",
            "CREATE USER 'app'@'%' IDENTIFIED WITH caching_sha2_password BY '***' REQUIRE SSL",
        ),
        (
            "create user a identified by 'secret''s 1', b identified by 'secret\\' 2' comment 'x'",
            "create user a identified by '***', b identified by '***' comment '***'",
        ),
        (
            "ALTER USER a IDENTIFIED BY 'secret' REPLACE 'old-secret' RETAIN CURRENT PASSWORD",
            "ALTER USER a IDENTIFIED BY '***' REPLACE '***' RETAIN CURRENT PASSWORD",
        ),
        (
            "ALTER USER a IDENTIFIED WITH 'x' AS 0x5ec7e7",
            "ALTER USER a IDENTIFIED WITH '***' AS '***'",
        ),
        (
            "SET PASSWORD FOR 'a'@'%' = 'secret'",
            "SET PASSWORD FOR '***'@'***' = '***'",
        ),
        (
            "CHANGE REPLICATION SOURCE TO SOURCE_USER = 'r', SOURCE_PASSWORD = 'secret'",
            "CHANGE REPLICATION SOURCE TO SOURCE_USER = 'r', SOURCE_PASSWORD = '***'",
        ),
        (
            "CREATE SERVER s FOREIGN DATA WRAPPER mysql OPTIONS (USER 'u', PASSWORD 'secret')",
            "CREATE SERVER s FOREIGN DATA WRAPPER mysql OPTIONS (USER 'u', PASSWORD '***')",
        ),
        (
            "UPDATE users SET `password` = 'secret', name = 'Ivy' WHERE id = 1",
            "UPDATE users SET `password` = '***', name = 'Ivy' WHERE id = 1",
        ),
        (
            "SELECT 1;\nALTER USER a IDENTIFIED BY 'secret';\nSELECT 'Ivy'",
            "SELECT 1;\nALTER USER a IDENTIFIED BY '***';\nSELECT 'Ivy'",
        ),
        // Still being typed
        (
            "SELECT 'Ivy';\nALTER USER a IDENTIFIED BY 'secr",
            "SELECT 'Ivy';\nALTER USER a IDENTIFIED '***'",
        ),
    ] {
        let found = without_passwords(text);
        assert_eq!(found.as_deref(), Some(kept), "{text}");
        assert!(
            !kept.contains("secret") && has_left_out_password(kept),
            "{kept}"
        );
        // Leaving out twice changes nothing.
        assert_eq!(without_passwords(kept), None, "{kept}");
    }
}

#[test]
fn a_comment_with_a_password_is_left_out_whole() {
    let text = "SELECT 1 /*!80000 , 'x' IDENTIFIED BY 'secret' */ + 1";
    assert_eq!(
        without_passwords(text).as_deref(),
        Some("SELECT 1 /* *** */ + 1")
    );
}

#[test]
fn everything_else_stays_as_it_is() {
    for text in [
        "SELECT 'Ivy', \"x\" FROM users WHERE name = '***'",
        "SELECT id FROM users WHERE password_changed_at > '2026-01-01' AND name = 'Ivy'",
        "SELECT password, name FROM users WHERE name = 'Ivy'",
        "SELECT 'unfinished, password_changed_at",
        "SELECT 1 -- the password of a user\n FROM users WHERE password IS NULL",
        "",
    ] {
        assert_eq!(without_passwords(text), None, "{text}");
        assert!(!has_left_out_password(text), "{text}");
    }
}
