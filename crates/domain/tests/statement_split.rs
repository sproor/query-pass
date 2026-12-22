//! Which statement the editor runs.

use query_pass_domain::statement::{StatementError, single_statement, statement_at};

/// The text with `|` at the cursor.
fn under_cursor(marked: &str) -> Option<String> {
    let cursor = marked
        .find('|')
        .map(|byte| marked[..byte].encode_utf16().count());
    let text = marked.replacen('|', "", 1);
    statement_at(&text, cursor.unwrap_or_default(), None).map(str::to_owned)
}

#[test]
fn finds_the_statement_around_the_cursor() {
    for marked in [
        "SELECT 1; |SELECT 2; SELECT 3",
        "SELECT 1; SEL|ECT 2; SELECT 3",
        "SELECT 1; SELECT 2|; SELECT 3",
        "SELECT 1; SELECT 2;| SELECT 3",
    ] {
        assert_eq!(
            under_cursor(marked).as_deref(),
            Some("SELECT 2;"),
            "{marked}"
        );
    }
}

#[test]
fn takes_the_nearest_statement_when_the_cursor_is_outside() {
    assert_eq!(
        under_cursor("SELECT 1;\n|\nSELECT 2").as_deref(),
        Some("SELECT 1;")
    );
    assert_eq!(
        under_cursor("|\n\nSELECT 1; SELECT 2").as_deref(),
        Some("SELECT 1;")
    );
    assert_eq!(
        under_cursor("SELECT 1;\nSELECT 2\n\n|").as_deref(),
        Some("SELECT 2")
    );
}

#[test]
fn semicolons_in_quotes_and_comments_do_not_split() {
    for sql in [
        "SELECT 'a;b', \"c;d\", 'it''s;', 'x\\';y'",
        "SELECT `a;b` FROM t",
        "SELECT 1 /* a; b */ + 2",
        "SELECT 1 -- a; b\n+ 2",
        "SELECT 1 # a; b\n+ 2",
    ] {
        assert_eq!(under_cursor(&format!("|{sql}")).as_deref(), Some(sql));
    }
}

#[test]
fn a_comment_belongs_to_the_statement_after_it() {
    let text = "SELECT 1;\n-- the |second\nSELECT 2;\n-- the end";
    assert_eq!(
        under_cursor(text).as_deref(),
        Some("-- the second\nSELECT 2;")
    );
}

#[test]
fn an_executable_comment_is_a_statement() {
    assert_eq!(
        under_cursor("|/*! DELETE FROM a */").as_deref(),
        Some("/*! DELETE FROM a */")
    );
}

#[test]
fn positions_are_counted_like_in_the_editor() {
    let marked = "SELECT '\u{1f600}é'; SELECT '|\u{1f600}'; SELECT 3";
    assert_eq!(under_cursor(marked).as_deref(), Some("SELECT '\u{1f600}';"));
}

#[test]
fn a_selection_wins_over_the_cursor() {
    let text = "SELECT 1; SELECT 2; SELECT 3";
    assert_eq!(statement_at(text, 0, Some(9..18)), Some("SELECT 2"));
    // Nothing but spaces is not a selection.
    assert_eq!(statement_at(text, 0, Some(9..10)), Some("SELECT 1;"));
    assert_eq!(statement_at(text, 500, Some(400..500)), Some("SELECT 3"));
}

#[test]
fn text_that_cannot_be_split_stays_whole() {
    assert_eq!(
        under_cursor(" SELECT 1; SELECT 'open| ").as_deref(),
        Some("SELECT 1; SELECT 'open")
    );
}

#[test]
fn nothing_to_run_is_not_a_statement() {
    assert_eq!(under_cursor("|"), None);
    assert_eq!(under_cursor(" ;; |\n-- only a comment"), None);
}

#[test]
fn the_body_of_a_procedure_is_never_taken_alone() {
    for text in [
        "CREATE PROCEDURE clean()\nBEGIN\n  SELECT 1;\n  DELETE FROM us|ers;\nEND;",
        "CREATE DEFINER = `a`@`b` TRIGGER t BEFORE INSERT ON a FOR EACH ROW BEGIN SET NEW.x = 1; UPDATE b SET x = |1; END",
        "CREATE FUNCTION f() RETURNS INT BEGIN IF 1 THEN RETURN 1; END IF; CASE 1 WHEN 1 THEN SELECT |2; END CASE; RETURN 2; END;",
    ] {
        assert_eq!(under_cursor(text), Some(text.replace('|', "")), "{text}");
    }
    assert_eq!(
        under_cursor("CREATE PROCEDURE p() BEGIN SELECT 1; END; SELECT |2;").as_deref(),
        Some("SELECT 2;")
    );
}

#[test]
fn a_comment_behind_a_statement_belongs_to_it() {
    assert_eq!(
        under_cursor("SELECT 1; -- check |this\nDELETE FROM users;").as_deref(),
        Some("SELECT 1;")
    );
    assert_eq!(
        under_cursor("UPDATE a SET x = 1; /* do|ne */ DELETE FROM users;").as_deref(),
        Some("UPDATE a SET x = 1;")
    );
    assert_eq!(
        under_cursor("SELECT 1; -- this\nDELETE FROM| users;").as_deref(),
        Some("DELETE FROM users;")
    );
}

#[test]
fn a_text_with_one_statement_gives_exactly_that_statement() {
    for (text, statement) in [
        ("DELETE FROM users", "DELETE FROM users"),
        (" DELETE FROM users ; ", "DELETE FROM users"),
        ("DELETE FROM users; -- all of them", "DELETE FROM users"),
        ("-- note\nSELECT ';'", "-- note\nSELECT ';'"),
        ("SELECT 'open", "SELECT 'open"),
    ] {
        assert_eq!(single_statement(text), Ok(statement), "{text}");
    }
}

#[test]
fn a_text_with_several_statements_gives_none() {
    for text in [
        "SELECT 1; DELETE FROM users",
        "SELECT 1;\nDELETE FROM users;",
        "SELECT 1 /*!; DELETE FROM users */",
        "SELECT 'open; DELETE FROM users",
    ] {
        let refused = single_statement(text);
        assert_eq!(refused, Err(StatementError::SeveralStatements), "{text}");
    }
    assert_eq!(single_statement(" -- nothing"), Err(StatementError::Empty));
}
