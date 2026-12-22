//! Which statement the editor runs.

use query_pass_domain::statement::{
    StatementError, may_be_sent_as_text, single_statement, statement_at,
};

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

#[test]
fn signs_that_the_server_reads_differently_hide_no_second_statement() {
    for text in [
        "SELECT @;DELETE FROM a",
        "SELECT @;TRUNCATE a",
        "UPDATE b SET x = @;DELETE FROM a",
        "SELECT 1 FROM (SELECT 1 AS `\u{a0}`) t WHERE 1 --\u{a0}; DELETE FROM a",
        "SELECT 1 --\u{1} '\n; DELETE FROM a; --\u{1} '",
        "SHOW TABLES LIKE 'a' --\u{1} '\n; DELETE FROM a; --\u{1} '",
        "SELECT 1 /*!, '*/ + ' */ ; DELETE FROM a; -- '",
        "SELECT 1 /*!, \"*/ + \" */ ; DELETE FROM a; -- \"",
        "CREATE VIEW event AS TABLE begin WITH CHECK OPTION; DELETE FROM a;",
        "CREATE PROCEDURE p1() ANALYZE TABLE begin UPDATE HISTOGRAM ON x; DELETE FROM a",
        "CREATE PROCEDURE p1() BEGIN SELECT begin.case FROM begin; END; DELETE FROM a",
    ] {
        let refused = single_statement(text);
        assert_eq!(refused, Err(StatementError::SeveralStatements), "{text}");
    }
    for text in ["SELECT 5--1;", "SELECT 1 -- note", "SELECT 1 --"] {
        assert!(single_statement(text).is_ok(), "{text}");
    }
}

#[test]
fn an_ordinary_routine_is_one_statement() {
    for body in [
        "BEGIN START TRANSACTION; DELETE FROM us|ers; COMMIT; END",
        "BEGIN DECLARE EXIT HANDLER FOR SQLEXCEPTION BEGIN ROLLBACK; END; UPDATE a SET x |= 9; END",
        "BEGIN DECLARE CONTINUE HANDLER FOR NOT FOUND SET done = 1; OPEN c; CLOSE| c; END",
        "BEGIN TRUNCATE TABLE a; INSERT| INTO a (x) VALUES (1); END",
        "BEGIN PREPARE s FROM 'SELECT 1'; EXECUTE| s; DEALLOCATE PREPARE s; END",
        "main: BEGIN l1: LOOP SET x = 1; IF x > 1 THEN LEAVE l1; END IF; END LOOP l1; SELECT |1; END main",
        "BEGIN WHILE x < 9 DO SET x = x + 1; END WHILE; REPEAT SET x = 1; UNTIL x END REPEAT; SELECT| 1; END",
        "BEGIN IF a THEN SELECT 1; ELSE IF b THEN SELECT 2; END IF; SELECT |3; END IF; SELECT 4; END",
        "BEGIN SELECT IF(1, 2, 3), REPEAT('a', 3), CASE WHEN 1 THEN 2 END; SELECT| 2; END",
        "IF NEW.x IS NULL THEN SET NEW.x = 1; SET| NEW.y = 2; END IF",
        "CASE x WHEN 1 THEN SELECT 1; ELSE SELECT| 2; END CASE",
    ] {
        let text = format!("CREATE PROCEDURE p(IN x INT) DETERMINISTIC {body}");
        let whole = text.replace('|', "");
        assert_eq!(under_cursor(&text), Some(whole.clone()), "{text}");
        assert_eq!(single_statement(&whole), Ok(whole.as_str()), "{text}");
        let more = format!("{whole}; SELECT |5;");
        assert_eq!(under_cursor(&more).as_deref(), Some("SELECT 5;"), "{more}");
    }
    let trigger = "CREATE TRIGGER tr BEFORE INSERT ON a FOR EACH ROW IF NEW.x IS NULL THEN SET NEW.x = 1; END IF";
    assert_eq!(single_statement(trigger), Ok(trigger));
    let returns = "CREATE FUNCTION f() RETURNS SET('a', 'b') RETURN IF(1, 'a', 'b'); SELECT |2;";
    assert_eq!(under_cursor(returns).as_deref(), Some("SELECT 2;"));
}

/// A part of a body alone could empty a table that the routine only means to touch.
#[test]
fn a_body_that_is_not_understood_stays_whole() {
    let text =
        "CREATE PROCEDURE p() BEGIN SELECT 1 FROM t begin; DELETE FROM us|ers; END; SELECT 2;";
    let found = under_cursor(text).unwrap();
    assert!(found.starts_with("CREATE PROCEDURE"), "{found}");
}

#[test]
fn only_a_routine_may_hold_semicolons_when_it_is_sent_as_text() {
    for text in [
        "ALTER VIEW v AS SELECT 1",
        "DROP PROCEDURE p;",
        "CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END",
        "CREATE DEFINER = `a`@`b` TRIGGER t BEFORE INSERT ON a FOR EACH ROW BEGIN SET NEW.x = 1; END",
        "CREATE DEFINER=event@localhost FUNCTION f() RETURNS INT BEGIN RETURN 1; END",
        "CREATE EVENT IF NOT EXISTS e ON SCHEDULE EVERY 1 DAY DO BEGIN SELECT 1; END",
    ] {
        assert_eq!(may_be_sent_as_text(text), Ok(()), "{text}");
    }
    for text in [
        "ALTER VIEW v AS SELECT 1; DELETE FROM a",
        "ALTER VIEW v AS SELECT ';' AS x",
        "CREATE VIEW event AS TABLE begin WITH CHECK OPTION; DELETE FROM a",
        "CREATE DEFINER=event@localhost VIEW v AS SELECT 1; DELETE FROM a",
        "SELECT @;DELETE FROM a",
    ] {
        let refused = may_be_sent_as_text(text);
        assert_eq!(refused, Err(StatementError::SeveralStatements), "{text}");
    }
}
