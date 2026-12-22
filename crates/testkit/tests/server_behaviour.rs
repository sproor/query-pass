//! What MySQL and its driver really do. The safety rules rely on this behaviour, so an update that
//! changes it must fail here first.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::time::Duration;

use mysql_async::{Conn, Error, Opts, OptsBuilder, Row, consts::ColumnType, prelude::Queryable};
use query_pass_testkit::{
    MySql,
    fixtures::{self, Login},
};

/// Returned when a read-only session or transaction refuses a statement.
const READ_ONLY: u16 = 1792;
const ACCESS_DENIED_TO_DATABASE: u16 = 1044;
const PARSE_ERROR: u16 = 1064;

fn options(server: &MySql, login: Login) -> OptsBuilder {
    OptsBuilder::default()
        .ip_or_hostname(server.host())
        .tcp_port(server.port())
        .user(Some(login.user))
        .pass(Some(login.password))
        .prefer_socket(false)
}

async fn connect(server: &MySql, login: Login) -> Conn {
    Conn::new(options(server, login)).await.unwrap()
}

fn code(error: &Error) -> u16 {
    match error {
        Error::Server(error) => error.code,
        other => panic!("not an answer of the server: {other}"),
    }
}

/// Runs statements in one session of the administrator and returns the error, if there was one.
fn refusal(server: &MySql, sql: &str) -> Option<String> {
    server.run_as_root(sql).err().map(|error| error.to_string())
}

#[tokio::test]
async fn role_that_is_not_active_gives_nothing_until_it_is_set() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server, fixtures::THROUGH_ROLE).await;
    let visible = "SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = 'app_db'";
    let rights = "SELECT PRIVILEGES FROM information_schema.COLUMNS \
                  WHERE TABLE_SCHEMA = 'other_db' AND COLUMN_NAME = 'value'";

    let before: Option<u32> = conn.query_first(visible).await.unwrap();
    assert_eq!(before, Some(0));
    let grants: Vec<String> = conn.query("SHOW GRANTS").await.unwrap();
    assert!(!grants.iter().any(|grant| grant.contains("ON `app_db`.*")));

    conn.query_drop("SET ROLE ALL").await.unwrap();

    let after: Option<u32> = conn.query_first(visible).await.unwrap();
    assert!(after > Some(0));
    let rights: Option<String> = conn.query_first(rights).await.unwrap();
    assert_eq!(rights.as_deref(), Some("select,insert"));
    let grants: Vec<String> = conn.query("SHOW GRANTS").await.unwrap();
    assert!(grants.iter().any(|grant| grant.contains("ON `app_db`.*")));

    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn database_of_an_inactive_role_is_refused_at_connect_but_not_after_set_role() {
    let server = MySql::start().unwrap();

    let at_connect = options(&server, fixtures::THROUGH_ROLE).db_name(Some("app_db"));
    let refused = Conn::new(at_connect).await.unwrap_err();
    assert_eq!(code(&refused), ACCESS_DENIED_TO_DATABASE);

    let mut conn = connect(&server, fixtures::THROUGH_ROLE).await;
    conn.query_drop("SET ROLE ALL").await.unwrap();
    conn.query_drop("USE app_db").await.unwrap();
    let users: Option<u32> = conn
        .query_first("SELECT COUNT(*) FROM users")
        .await
        .unwrap();
    assert_eq!(users, Some(2));

    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn rights_to_columns_and_view_definitions_are_visible_as_granted() {
    let server = MySql::start().unwrap();
    let definition = "SELECT VIEW_DEFINITION FROM information_schema.VIEWS \
                      WHERE TABLE_NAME = 'user_contacts'";

    let mut some_columns = connect(&server, fixtures::SOME_COLUMNS).await;
    let columns: Vec<(String, String)> = some_columns
        .query(
            "SELECT COLUMN_NAME, PRIVILEGES FROM information_schema.COLUMNS \
             WHERE TABLE_NAME = 'users' ORDER BY COLUMN_NAME",
        )
        .await
        .unwrap();
    let expected = [("id", "select"), ("name", "select,update")];
    assert_eq!(columns, expected.map(|(a, b)| (a.to_owned(), b.to_owned())));

    // Without `SHOW VIEW` the definition is empty, not `NULL`.
    let hidden: Option<String> = some_columns.query_first(definition).await.unwrap();
    assert_eq!(hidden.as_deref(), Some(""));

    let mut direct = connect(&server, fixtures::DIRECT).await;
    let shown: Option<String> = direct.query_first(definition).await.unwrap();
    assert!(shown.unwrap().contains("`email` AS `contact`"));

    some_columns.disconnect().await.unwrap();
    direct.disconnect().await.unwrap();
}

/// The reason why metadata may add a mask but never remove one.
#[tokio::test]
async fn metadata_names_the_source_column_only_for_a_direct_select() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server, fixtures::DIRECT).await;
    conn.query_drop("USE app_db").await.unwrap();

    for (sql, table, column) in [
        ("SELECT email FROM users", "users", "email"),
        ("SELECT email AS id FROM users", "users", "email"),
        // From here on the answer looks like `users.id`, but the values are addresses.
        (
            "SELECT id FROM (SELECT email AS id FROM users) t",
            "users",
            "id",
        ),
        (
            "SELECT id FROM (SELECT DISTINCT email AS id FROM users) t",
            "users",
            "id",
        ),
        (
            "WITH t AS (SELECT email AS id FROM users) SELECT id FROM t",
            "users",
            "id",
        ),
        // No table. The name alone says nothing, it is the alias here too.
        (
            "SELECT email AS id FROM users UNION SELECT email FROM orders",
            "",
            "id",
        ),
        ("SELECT CONCAT(email) FROM users", "", ""),
        // The view, not the table under it.
        (
            "SELECT contact FROM user_contacts",
            "user_contacts",
            "contact",
        ),
    ] {
        let statement = conn.prep(sql).await.unwrap();
        let result = conn.exec_iter(&statement, ()).await.unwrap();
        let found = result.columns_ref()[0].clone();
        result.drop_result().await.unwrap();

        assert_eq!(found.org_table_str(), table, "table of {sql}");
        assert_eq!(found.org_name_str(), column, "column of {sql}");
        assert_eq!(found.column_type(), ColumnType::MYSQL_TYPE_VAR_STRING);
    }

    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn wildcard_puts_joined_columns_first() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server, fixtures::DIRECT).await;
    conn.query_drop("USE app_db").await.unwrap();
    let x = "(SELECT 1 a, 2 b, 3 c) x";
    let y = "(SELECT 9 z, 2 b, 1 a) y";

    for (from, expected) in [
        (
            "users JOIN orders USING (email)".to_owned(),
            "email id name phone address api_token id user_id total",
        ),
        (
            "users RIGHT JOIN orders USING (email)".to_owned(),
            "email id user_id total id name phone address api_token",
        ),
        // The order of the left table, not the one written in `USING`.
        (format!("{x} JOIN {y} USING (b, a)"), "a b c z"),
        (format!("{x} LEFT JOIN {y} USING (b, a)"), "a b c z"),
        (format!("{x} NATURAL JOIN {y}"), "a b c z"),
        // For `RIGHT JOIN` the right table takes that place.
        (format!("{x} RIGHT JOIN {y} USING (a, b)"), "b a z c"),
        (format!("{x} NATURAL RIGHT JOIN {y}"), "b a z c"),
        (format!("{x} JOIN {y} ON x.a = y.a"), "a b c z b a"),
    ] {
        let statement = conn.prep(format!("SELECT * FROM {from}")).await.unwrap();
        let columns = statement.columns();
        let names: Vec<_> = columns.iter().map(|c| c.name_str()).collect();

        assert_eq!(names.join(" "), expected, "{from}");
    }

    conn.disconnect().await.unwrap();
}

#[test]
fn read_only_transaction_alone_does_not_stop_statements_that_commit_implicitly() {
    let server = MySql::start().unwrap();
    let transaction = "START TRANSACTION READ ONLY;";
    let session = "SET SESSION TRANSACTION READ ONLY; START TRANSACTION READ ONLY;";
    let refused = |sql: String| {
        refusal(&server, &sql).is_some_and(|error| error.contains(&format!("ERROR {READ_ONLY}")))
    };

    for sql in [
        "CREATE TABLE app_db.new_table (id INT)",
        "ALTER TABLE app_db.settings COMMENT 'changed'",
        "TRUNCATE app_db.settings",
        "GRANT SELECT ON other_db.* TO app_user@'%'",
        "DROP TABLE app_db.settings",
    ] {
        // The refused one goes first, while its table still exists.
        assert!(refused(format!("{session} {sql}")), "session: {sql}");
        assert_eq!(refusal(&server, &format!("{transaction} {sql}")), None);
    }

    for sql in [
        "INSERT INTO app_db.products (name, price) VALUES ('Eraser', 1)",
        "UPDATE app_db.products SET price = 0",
        "DELETE FROM app_db.products",
    ] {
        assert!(
            refused(format!("{transaction} {sql}")),
            "transaction: {sql}"
        );
        assert!(refused(format!("{session} {sql}")), "session: {sql}");
    }
}

#[test]
fn read_only_session_does_not_stop_files_locks_and_server_settings() {
    let server = MySql::start().unwrap();
    let session = "SET SESSION TRANSACTION READ ONLY; START TRANSACTION READ ONLY;";
    let file = "SELECT CONCAT(@@secure_file_priv, 'written.txt') INTO @file; \
                SET @sql = CONCAT('SELECT 1 INTO OUTFILE ', QUOTE(@file)); \
                PREPARE statement FROM @sql; EXECUTE statement";

    for sql in [
        file,
        "SET GLOBAL max_connections = 100",
        "SET PERSIST max_connections = 100",
        "FLUSH TABLES",
        "SELECT GET_LOCK('name', 0)",
    ] {
        assert_eq!(refusal(&server, &format!("{session} {sql}")), None, "{sql}");
    }
}

#[tokio::test]
async fn explain_can_show_values_unless_its_format_is_traditional() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server, fixtures::DIRECT).await;
    let sql = "EXPLAIN SELECT o.id FROM app_db.users u JOIN app_db.orders o ON o.email = u.email \
               WHERE u.id = 1";

    let traditional: Row = conn.exec_first(sql, ()).await.unwrap().unwrap();
    let names: Vec<_> = traditional
        .columns_ref()
        .iter()
        .map(|column| column.name_str().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "id",
            "select_type",
            "table",
            "partitions",
            "type",
            "possible_keys",
            "key",
            "key_len",
            "ref",
            "rows",
            "filtered",
            "Extra"
        ]
    );

    conn.query_drop("SET explain_format = TREE").await.unwrap();
    // The user is found by the key while the plan is made, so the address becomes a constant.
    // The space matters: for the same text the driver would reuse the statement prepared above.
    let tree = conn.exec_first(format!("{sql} "), ()).await;
    let tree: String = tree.unwrap().unwrap();
    assert!(tree.contains("ivy@example.com"), "{tree}");

    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn prepared_protocol_refuses_several_statements() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server, fixtures::DIRECT).await;
    let sql = "SELECT 1; DELETE FROM app_db.orders";

    let refused = conn.exec_drop(sql, ()).await.unwrap_err();
    assert_eq!(code(&refused), PARSE_ERROR);
    assert_eq!(orders(&mut conn).await, 2);

    conn.query_drop(sql).await.unwrap();
    assert_eq!(orders(&mut conn).await, 0, "the text protocol runs both");

    conn.disconnect().await.unwrap();
}

async fn orders(conn: &mut Conn) -> u32 {
    conn.query_first("SELECT COUNT(*) FROM app_db.orders")
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn ansi_quotes_turn_a_string_into_a_column() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server, fixtures::DIRECT).await;
    let sql = r#"SELECT "email" FROM app_db.users ORDER BY id LIMIT 1"#;

    let text: Option<String> = conn.query_first(sql).await.unwrap();
    assert_eq!(text.as_deref(), Some("email"));

    conn.query_drop("SET sql_mode = 'ANSI_QUOTES'")
        .await
        .unwrap();
    let column: Option<String> = conn.query_first(sql).await.unwrap();
    assert_eq!(column.as_deref(), Some("ivy@example.com"));

    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn error_text_can_hold_a_value_from_the_table() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server, fixtures::DIRECT).await;

    let error = conn
        .query_drop("SELECT id FROM app_db.users WHERE UUID_TO_BIN(email) IS NULL")
        .await
        .unwrap_err();

    assert!(error.to_string().contains("ivy@example.com"), "{error}");
    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn driver_leaves_tcp_for_a_socket_unless_told_otherwise() {
    let server = MySql::start().unwrap();
    let client = "SELECT HOST FROM information_schema.PROCESSLIST WHERE ID = CONNECTION_ID()";

    let by_default = options(&server, fixtures::DIRECT).prefer_socket(true);
    assert!(Opts::from(OptsBuilder::default()).prefer_socket());
    let mut moved = Conn::new(by_default).await.unwrap();
    let host: Option<String> = moved.query_first(client).await.unwrap();
    assert_eq!(host.as_deref(), Some("localhost"));

    let mut stayed = connect(&server, fixtures::DIRECT).await;
    let host: Option<String> = stayed.query_first(client).await.unwrap();
    assert!(host.unwrap().contains(':'), "a TCP client has a port");

    moved.disconnect().await.unwrap();
    stayed.disconnect().await.unwrap();
}

#[tokio::test]
async fn driver_runs_its_setup_list_from_last_to_first() {
    let server = MySql::start().unwrap();
    let setup =
        options(&server, fixtures::DIRECT).setup(vec!["SET @x = 'first'", "SET @x = 'last'"]);

    let mut conn = Conn::new(setup).await.unwrap();
    let x: Option<String> = conn.query_first("SELECT @x").await.unwrap();

    assert_eq!(x.as_deref(), Some("first"));
    conn.disconnect().await.unwrap();
}

/// 20 000 rows of 1000 bytes.
const LARGE_RESULT: &str = "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000) \
     SELECT /*+ SET_VAR(cte_max_recursion_depth = 20000) */ i, REPEAT('x', 1000) FROM n";

#[tokio::test]
async fn driver_downloads_all_rows_of_a_result_that_is_dropped_early() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server, fixtures::DIRECT).await;
    let sent = || {
        let status = server.run_as_root("SHOW GLOBAL STATUS LIKE 'Bytes_sent'");
        let status = status.unwrap();
        status
            .trim()
            .rsplit('\t')
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    let before = sent();

    let mut result = conn.exec_iter(LARGE_RESULT, ()).await.unwrap();
    assert!(result.next().await.unwrap().is_some());
    drop(result);
    conn.query_drop("SELECT 1").await.unwrap();

    assert!(sent() - before > 20_000_000);
    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn server_drops_a_client_that_stops_reading() {
    let server = MySql::start().unwrap();
    let default = server.run_as_root("SELECT @@GLOBAL.net_write_timeout");
    assert_eq!(default.unwrap(), "60\n");
    server
        .run_as_root("SET GLOBAL net_write_timeout = 1")
        .unwrap();
    let mut conn = connect(&server, fixtures::DIRECT).await;

    let mut result = conn.exec_iter(LARGE_RESULT, ()).await.unwrap();
    assert!(result.next().await.unwrap().is_some());
    tokio::time::sleep(Duration::from_secs(4)).await;
    let end = loop {
        match result.next().await {
            Ok(Some(_)) => {}
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        }
    };

    assert!(end.is_err(), "the result was read to its end");
}
