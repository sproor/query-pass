//! What the app makes of statements typed by the user.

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
        [Warning::NoWhere]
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
