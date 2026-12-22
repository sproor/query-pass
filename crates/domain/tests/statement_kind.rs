//! What the app makes of statements typed by the user.

mod common;

use common::{catalog, database, table, view};
use query_pass_domain::statement::{Need, StatementError, StatementKind, Warning, classify};

fn needs(sql: &str) -> Vec<String> {
    let needs = match classify(sql) {
        StatementKind::Read { needs }
        | StatementKind::UnprovenRead { needs, .. }
        | StatementKind::Inspection { needs } => needs,
        StatementKind::Change(change) => change.needs.unwrap_or_else(|| panic!("unknown: {sql}")),
        other => panic!("{other:?}: {sql}"),
    };
    let show = |Need { right, table }: &Need| format!("{right:?} {table}");
    needs.iter().map(show).collect()
}

fn warnings(sql: &str) -> Vec<Warning> {
    match classify(sql) {
        StatementKind::Change(change) => change.warnings,
        other => panic!("not a change: {sql}\n{other:?}"),
    }
}

fn reason(sql: &str) -> StatementError {
    match classify(sql) {
        StatementKind::UnprovenRead { reason, .. } => reason,
        other => panic!("not an unproven read: {sql}\n{other:?}"),
    }
}

#[test]
fn proven_reads_run_at_once() {
    for sql in [
        "SELECT * FROM users",
        "SELECT 1 -- the user's own comment",
        "/* first */ SELECT 1 # last",
        "SELECT * FROM information_schema.tables",
        "SELECT * FROM mysql.user",
        "SELECT @@version",
        "SELECT SQL_NO_CACHE 1",
        "WITH a AS (SELECT 1) SELECT * FROM a",
    ] {
        assert!(matches!(classify(sql), StatementKind::Read { .. }), "{sql}");
    }
}

#[test]
fn unproven_reads_name_the_reason() {
    assert_eq!(
        reason("SELECT my_function(id) FROM users"),
        StatementError::UnknownFunction("my_function".to_owned())
    );
    assert_eq!(
        reason("SELECT SLEEP(1)"),
        StatementError::UnknownFunction("SLEEP".to_owned())
    );
    assert_eq!(
        reason("SELECT /*+ MAX_EXECUTION_TIME(1000) */ 1"),
        StatementError::OptimizerHint
    );
    assert_eq!(
        reason("SELECT @a"),
        StatementError::UserVariable("@a".to_owned())
    );
    assert_eq!(
        reason("EXPLAIN ANALYZE SELECT 1"),
        StatementError::ExplainOption
    );
    assert_eq!(
        reason("EXPLAIN SELECT my_function(1)"),
        StatementError::UnknownFunction("my_function".to_owned())
    );
    reason("SELECT 1 /* a */ FROM t WHERE my_function(1)");
    reason("SHOW TABLES WHERE my_function(1)");
}

#[test]
fn inspections_run_at_once() {
    for sql in [
        "SHOW TABLES",
        "SHOW TABLES FROM app_db LIKE 'a%'",
        "SHOW CREATE TABLE users",
        "SHOW DATABASES",
        "SHOW VARIABLES LIKE 'sql_mode'",
        "SHOW COLUMNS FROM users",
        "SHOW PROCESSLIST",
        "DESCRIBE users",
        "EXPLAIN SELECT * FROM users",
        "EXPLAIN FORMAT=TREE SELECT * FROM users",
        "EXPLAIN UPDATE users SET id = 1",
    ] {
        assert!(
            matches!(classify(sql), StatementKind::Inspection { .. }),
            "{sql}"
        );
    }
}

#[test]
fn everything_that_can_change_data_is_a_change() {
    for sql in [
        "INSERT INTO users (id) VALUES (1)",
        "UPDATE users SET id = 1 WHERE id = 2",
        "DELETE FROM users WHERE id = 1",
        "WITH a AS (SELECT 1 x) DELETE FROM users WHERE id IN (SELECT x FROM a)",
        "SELECT * FROM users FOR UPDATE",
        "SELECT * FROM (SELECT * FROM users FOR SHARE) x",
        "SELECT id INTO @x FROM users",
        "SELECT 1 /*!50000 , 2 */",
        "/*!50000 DELETE FROM users */",
        "SELECT 1 /*! INTO OUTFILE '/tmp/x' */",
        "EXPLAIN UPDATE users SET id = 1 /*!50000 , id = 2 */",
        "EXPLAIN /*!80000 ANALYZE */ SELECT 1",
        "SELECT 1 --\u{a0} INTO OUTFILE '/tmp/x'",
        "SELECT 1 --\u{1} '\n INTO OUTFILE '/tmp/x' --\u{1} '",
        "CALL my_procedure()",
        "CREATE TABLE a (id INT)",
        "CREATE DATABASE a",
        "ALTER TABLE users ADD a INT",
        "DROP TABLE users",
        "TRUNCATE users",
        "RENAME TABLE a TO b",
        "GRANT SELECT ON app_db.* TO app_user",
        "KILL 1",
        "FLUSH TABLES",
        "ANALYZE TABLE users",
    ] {
        let kind = classify(sql);
        let safe = matches!(
            kind,
            StatementKind::Change(_) | StatementKind::Unreadable { .. }
        );
        assert!(safe, "{sql}\n{kind:?}");
    }
}

#[test]
fn unreadable_statements_say_so() {
    for sql in [
        "SELECT id FROM users INTO OUTFILE '/tmp/x'",
        "SELECT id FROM users LOCK IN SHARE MODE",
        "SELECT 'open",
        "SELECT 1 END INTO OUTFILE '/tmp/x'",
        "SELECT id FROM users END FOR UPDATE",
        "HANDLER users OPEN",
    ] {
        assert!(
            matches!(classify(sql), StatementKind::Unreadable { .. }),
            "{sql}"
        );
    }
}

#[test]
fn statements_about_the_session_are_not_supported() {
    for sql in [
        "BEGIN",
        "START TRANSACTION",
        "COMMIT",
        "ROLLBACK",
        "USE app_db",
        "SET autocommit = 0",
        "SET @a = 1",
        "LOCK TABLES users READ",
        "UNLOCK TABLES",
        "SELECT 1; SELECT 2",
        "",
        "-- nothing",
    ] {
        assert!(
            matches!(classify(sql), StatementKind::Unsupported { .. }),
            "{sql}"
        );
    }
}

#[test]
fn warns_about_changes_of_every_row() {
    assert_eq!(warnings("UPDATE users SET id = 1"), [Warning::NoWhere]);
    assert_eq!(warnings("DELETE FROM users"), [Warning::NoWhere]);
    assert_eq!(warnings("DELETE FROM users LIMIT 5"), [Warning::NoWhere]);
    assert_eq!(
        warnings("UPDATE users SET id = 1 -- WHERE id = 2"),
        [Warning::NoWhere]
    );
    assert_eq!(
        warnings("UPDATE users SET id = 1 /*!99999 WHERE id = 2 */"),
        [Warning::NoWhere, Warning::HiddenCode]
    );
    assert_eq!(
        warnings("WITH a AS (SELECT 1) UPDATE users SET id = 1"),
        [Warning::NoWhere]
    );
    assert!(warnings("UPDATE users SET id = 1 WHERE id = 2").is_empty());
    assert!(warnings("DELETE FROM users WHERE id = 2").is_empty());
}

#[test]
fn warns_about_drop_and_truncate() {
    assert_eq!(warnings("DROP TABLE users"), [Warning::Drop]);
    assert_eq!(warnings("DROP DATABASE app_db"), [Warning::Drop]);
    assert_eq!(warnings("DROP VIEW user_contacts"), [Warning::Drop]);
    assert_eq!(warnings("TRUNCATE TABLE users"), [Warning::Truncate]);
    assert!(warnings("CREATE TABLE a (id INT)").is_empty());
}

#[test]
fn knows_the_rights_a_change_needs() {
    assert_eq!(
        needs("INSERT INTO app_db.users (id) VALUES (1)"),
        ["Insert app_db.users"]
    );
    assert_eq!(
        needs("INSERT INTO a SELECT * FROM b"),
        ["Insert a", "Select b"]
    );
    assert_eq!(needs("REPLACE INTO a VALUES (1)"), ["Insert a", "Delete a"]);
    assert_eq!(
        needs("INSERT INTO a (id) VALUES (1) ON DUPLICATE KEY UPDATE id = 2"),
        ["Insert a", "Update a"]
    );
    assert_eq!(needs("UPDATE a SET x = 1"), ["Update a"]);
    assert_eq!(
        needs("UPDATE a SET x = 1 WHERE y = 2"),
        ["Update a", "Select a"]
    );
    assert_eq!(
        needs("UPDATE a JOIN b ON a.x = b.x SET b.y = 1"),
        ["Update b", "Select a", "Select b"]
    );
    assert_eq!(
        needs("UPDATE a JOIN b ON a.x = b.x SET y = 1"),
        ["Update a", "Update b", "Select a", "Select b"]
    );
    assert_eq!(needs("DELETE FROM a WHERE x = 1"), ["Delete a", "Select a"]);
    assert_eq!(
        needs("DELETE t FROM app_db.a AS t JOIN b ON t.x = b.x"),
        ["Delete app_db.a", "Select app_db.a", "Select b"]
    );
    assert_eq!(needs("TRUNCATE a"), ["Drop a"]);
    assert_eq!(needs("DROP TABLE a, app_db.b"), ["Drop a", "Drop app_db.b"]);
    assert_eq!(needs("ALTER TABLE a ADD x INT"), ["Alter a"]);
    assert_eq!(needs("CREATE INDEX i ON a (x)"), ["Index a"]);
    assert_eq!(needs("CREATE TABLE a (x INT)"), ["Create a"]);
    assert_eq!(
        needs("CREATE TABLE a AS SELECT * FROM b"),
        ["Create a", "Select b"]
    );
    assert_eq!(
        needs("CREATE VIEW a AS SELECT * FROM b"),
        ["CreateView a", "Select b"]
    );
    assert_eq!(
        needs("RENAME TABLE a TO b"),
        ["Alter a", "Drop a", "Create b"]
    );
    assert_eq!(needs("DESCRIBE app_db.users"), ["Select app_db.users"]);
    let mut with = needs("WITH n AS (SELECT * FROM b) DELETE FROM a WHERE x IN (SELECT x FROM n)");
    with.sort();
    assert_eq!(with, ["Delete a", "Select a", "Select b"]);
}

#[test]
fn a_filter_in_show_can_call_a_function() {
    for what in [
        "TABLE STATUS",
        "INDEX FROM users",
        "KEYS FROM users",
        "TRIGGERS",
        "PROCEDURE STATUS",
        "FUNCTION STATUS",
        "OPEN TABLES",
        "LOCAL STATUS",
        "EVENTS",
        "TABLES",
        "STATUS",
    ] {
        let sql = format!("SHOW {what} WHERE touch()");
        let kind = classify(&sql);
        let asks = !matches!(
            kind,
            StatementKind::Read { .. } | StatementKind::Inspection { .. }
        );
        assert!(asks, "{sql}\n{kind:?}");
    }
    for sql in [
        "SHOW TABLE STATUS",
        "SHOW INDEX FROM users",
        "SHOW TRIGGERS LIKE 'a%'",
    ] {
        assert!(
            matches!(classify(sql), StatementKind::Inspection { .. }),
            "{sql}"
        );
    }
}

#[test]
fn several_statements_never_count_as_one() {
    for sql in [
        "SELECT 1; DELETE FROM a; SELECT 1 END",
        "DELETE FROM a; DELETE FROM b; SELECT 'open",
        "SELECT 1; TABLE b; DELETE FROM a",
        "DO 1; TRUNCATE a",
        "SELECT 1 /*!50000 ; DELETE FROM a */",
        "CREATE PROCEDURE p() SELECT begin FROM t; DELETE FROM a",
        "CREATE PROCEDURE p() BEGIN SELECT 1; END; DELETE FROM a",
    ] {
        let kind = classify(sql);
        assert!(
            matches!(kind, StatementKind::Unsupported { .. }),
            "{sql}\n{kind:?}"
        );
    }
    let procedure = "CREATE PROCEDURE p() BEGIN SELECT 1; IF 1 THEN SELECT 2; END IF; END;";
    assert!(!matches!(
        classify(procedure),
        StatementKind::Unsupported { .. }
    ));
}

#[test]
fn a_deleted_table_is_found_behind_its_alias() {
    assert_eq!(
        needs("DELETE FROM t USING users AS t WHERE t.id = 1"),
        ["Delete users", "Select users"]
    );
    // MySQL prefers the table of the current database, which is not known here.
    let StatementKind::Change(change) = classify("DELETE t FROM other_db.t, app_db.a AS t") else {
        panic!("not a change");
    };
    assert_eq!(change.needs, None);
}

#[test]
fn modifiers_are_not_tables() {
    for modifier in [
        "IGNORE",
        "QUICK",
        "LOW_PRIORITY",
        "low_priority quick ignore",
    ] {
        assert_eq!(
            needs(&format!("DELETE {modifier} FROM users WHERE id = 1")),
            ["Delete users", "Select users"],
            "{modifier}"
        );
    }
    assert_eq!(needs("UPDATE IGNORE users SET id = 1"), ["Update users"]);
    assert_eq!(
        needs("UPDATE LOW_PRIORITY IGNORE users SET id = 1"),
        ["Update users"]
    );
    assert_eq!(warnings("DELETE IGNORE FROM users"), [Warning::NoWhere]);
}

#[test]
fn a_dropped_column_is_a_warning() {
    for sql in [
        "ALTER TABLE a DROP COLUMN x",
        "ALTER TABLE a DROP x",
        "ALTER TABLE a ADD y INT, DROP COLUMN x",
    ] {
        assert_eq!(warnings(sql), [Warning::Drop], "{sql}");
    }
    assert!(warnings("ALTER TABLE a ADD y INT").is_empty());
}

#[test]
fn show_knows_its_table() {
    for sql in [
        "SHOW CREATE TABLE app_db.users",
        "SHOW COLUMNS FROM app_db.users",
        "SHOW COLUMNS FROM users FROM app_db",
        "SHOW FULL COLUMNS FROM users IN app_db",
        "SHOW INDEX FROM app_db.users",
        "SHOW KEYS IN users FROM app_db",
        "SHOW CREATE VIEW app_db.users",
    ] {
        assert_eq!(needs(sql), ["Select app_db.users"], "{sql}");
    }
}

#[test]
fn changes_name_everything_they_read() {
    let sorted = |sql: &str| {
        let mut needs = needs(sql);
        needs.sort();
        needs
    };
    for (sql, expected) in [
        (
            "INSERT INTO a SET id = 50, x = (SELECT MAX(id) FROM b)",
            vec!["Insert a", "Select b"],
        ),
        (
            "INSERT INTO a (id) VALUES (1) ON DUPLICATE KEY UPDATE x = (SELECT 1 FROM b)",
            vec!["Insert a", "Select b", "Update a"],
        ),
        (
            "INSERT INTO a (id) VALUES ((SELECT 1 FROM b))",
            vec!["Insert a", "Select b"],
        ),
        (
            "CREATE TABLE new_t LIKE b",
            vec!["Create new_t", "Select b"],
        ),
        (
            "WITH a AS (SELECT * FROM a) DELETE FROM b WHERE id IN (SELECT id FROM a)",
            vec!["Delete b", "Select a", "Select b"],
        ),
        (
            "CREATE OR REPLACE VIEW v AS SELECT 1",
            vec!["CreateView v", "Drop v"],
        ),
        (
            "ALTER TABLE a RENAME TO b",
            vec!["Alter a", "Create b", "Drop a"],
        ),
        ("UPDATE a SET x = x + 1", vec!["Select a", "Update a"]),
    ] {
        assert_eq!(sorted(sql), expected, "{sql}");
    }
}

#[test]
fn names_from_with_are_never_tables() {
    for (sql, expected) in [
        (
            "INSERT INTO t WITH n AS (SELECT id FROM users) SELECT id FROM n",
            "Insert t, Select users",
        ),
        (
            "DELETE FROM t WHERE id IN (WITH n AS (SELECT 1 id) SELECT id FROM n)",
            "Delete t, Select t",
        ),
        (
            "CREATE TABLE t AS WITH n AS (SELECT 1) SELECT * FROM n",
            "Create t",
        ),
        (
            "CREATE VIEW t AS WITH n AS (SELECT 1) SELECT * FROM n",
            "CreateView t",
        ),
        ("WITH n AS (SELECT 1) SELECT * FROM n FOR UPDATE", ""),
    ] {
        assert_eq!(needs(sql).join(", "), expected, "{sql}");
    }
}

#[test]
fn a_backslash_at_the_end_of_a_string_is_ordinary() {
    for sql in [
        r"SELECT REPLACE(name, '\\', '/') AS p FROM products",
        r"SELECT 1 FROM t WHERE name LIKE '%\\'",
        r"SELECT CONCAT('a', '\\'), 'b'",
    ] {
        assert!(matches!(classify(sql), StatementKind::Read { .. }), "{sql}");
    }
}

#[test]
fn hidden_code_is_a_warning_and_leaves_no_needs() {
    for sql in [
        "/*!40000 DROP TABLE a */",
        "DROP TABLE a /*!50000 , b */",
        "DELETE a /*!50000 , b */ FROM a JOIN b ON a.id = b.id WHERE a.id = 1",
        "DELETE FROM a WHERE id = 1 /*!50000 OR 1 = 1 */",
        "SELECT 1 /*! INTO OUTFILE '/tmp/x' */",
    ] {
        let StatementKind::Change(change) = classify(sql) else {
            panic!("not a change: {sql}");
        };
        assert!(change.warnings.contains(&Warning::HiddenCode), "{sql}");
        assert_eq!(change.needs, None, "{sql}");
    }
}

#[test]
fn an_unreadable_statement_still_warns() {
    let warnings = |sql: &str| match classify(sql) {
        StatementKind::Unreadable { warnings, .. } => warnings,
        other => panic!("{sql}\n{other:?}"),
    };

    assert_eq!(
        warnings("ALTER TABLE p TRUNCATE PARTITION p0"),
        [Warning::Truncate]
    );
    assert_eq!(warnings("ALTER TABLE p DROP PARTITION p0"), [Warning::Drop]);
    assert_eq!(warnings("SELECT id FROM t LOCK IN SHARE MODE"), []);
}

#[test]
fn a_view_that_calls_a_function_makes_a_read_unproven() {
    let calls = "select `app_db`.`touch`() AS `t` from `app_db`.`products`";
    let around = "select `t` AS `t` from `app_db`.`price_list`";
    let plain = "select `id` AS `t` from `app_db`.`products`";
    let catalog = catalog(vec![database(
        "app_db",
        vec![
            table("products", "id"),
            view("price_list", "t", Some(calls)),
            view("around", "t", Some(around)),
            view("plain", "t", Some(plain)),
            view("closed", "t", None),
        ],
    )]);
    let kind = |sql: &str| classify(sql).in_catalog(&catalog, Some("app_db"));

    for sql in [
        "SELECT * FROM price_list",
        "SELECT * FROM around",
        "SELECT 1 FROM products WHERE id IN (SELECT t FROM app_db.price_list)",
        "EXPLAIN SELECT * FROM price_list",
        "EXPLAIN UPDATE products SET id = 1 WHERE id = (SELECT t FROM price_list LIMIT 1)",
    ] {
        let StatementKind::UnprovenRead { reason, .. } = kind(sql) else {
            panic!("runs without a question: {sql}");
        };
        assert!(reason.to_string().contains("app_db.price_list"), "{reason}");
        assert!(reason.to_string().contains("touch"), "{reason}");
    }
    // Nothing about a view that cannot be read says that it does more than read.
    for sql in [
        "SELECT * FROM plain",
        "SELECT * FROM closed",
        "SELECT * FROM nothing",
    ] {
        assert!(matches!(kind(sql), StatementKind::Read { .. }), "{sql}");
    }
}
