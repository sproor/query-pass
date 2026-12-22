//! The user's statements against a disposable server.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use query_pass_domain::{
    ports::{
        Address, Answer, ExecuteError, Page, RunAs, RunId, TunnelError, Tunnels, UserExecutor,
        UserStatement,
    },
    profile::{Connection, ConnectionSettings, Environment, ProfileId, Secret, Tls},
    result::Value,
};
use query_pass_infrastructure::{
    mysql::{MySql, UserQueries},
    ssh::SshTunnels,
};
use query_pass_testkit::{MySql as Server, fixtures};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    time::sleep,
};

fn queries() -> UserQueries<SshTunnels> {
    UserQueries::new(MySql::new(SshTunnels::default()))
}

fn statement(server: &Server, sql: &str, run_as: RunAs) -> UserStatement {
    let settings = ConnectionSettings {
        id: ProfileId("main".to_owned()),
        name: "Main".to_owned(),
        environment: Environment::Prod,
        host: server.host().to_owned(),
        port: server.port(),
        user: fixtures::DIRECT.user.to_owned(),
        tunnel: None,
        tls: Tls::Off,
        available_to_agents: false,
    };
    UserStatement {
        connection: Connection::new(settings).unwrap(),
        password: Secret::new(fixtures::DIRECT.password.to_owned()),
        database: Some("app_db".to_owned()),
        sql: sql.to_owned(),
        run_as,
    }
}

fn run_id(id: &str) -> RunId {
    RunId(id.to_owned())
}

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

fn page(answer: Answer) -> Page {
    match answer {
        Answer::Rows { page, .. } => page,
        Answer::Done { .. } => panic!("no rows: {answer:?}"),
    }
}

/// Numbers from 1 to `count`, each in a row with `width` letters.
fn numbers(count: usize, width: usize) -> String {
    let digits = "(SELECT 0 AS d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL \
                  SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL \
                  SELECT 8 UNION ALL SELECT 9)";
    format!(
        "SELECT 1 + a.d + 10 * b.d + 100 * c.d + 1000 * e.d + 10000 * f.d AS n, \
         REPEAT('x', {width}) AS filler \
         FROM {digits} a, {digits} b, {digits} c, {digits} e, {digits} f \
         ORDER BY n LIMIT {count}"
    )
}

/// Connections of the login, without the ones that only just say goodbye.
fn connections(server: &Server) -> String {
    let sql = "SELECT COUNT(*) FROM performance_schema.processlist WHERE USER = 'app_user'";
    server.run_as_root(sql).unwrap().trim().to_owned()
}

/// Nothing may stay on the server: neither a running statement nor an open connection.
async fn assert_nothing_is_left(server: &Server) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while connections(server) != "0" {
        let list = "SELECT * FROM performance_schema.processlist WHERE USER = 'app_user'";
        assert!(
            Instant::now() < deadline,
            "{}",
            server.run_as_root(list).unwrap()
        );
        sleep(Duration::from_millis(50)).await;
    }
}

/// Waits until the server runs a statement with this text.
async fn wait_for(server: &Server, part: &str) {
    let sql = format!(
        "SELECT COUNT(*) FROM performance_schema.processlist \
         WHERE USER = 'app_user' AND INFO LIKE '%{part}%'"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while server.run_as_root(&sql).unwrap().trim() == "0" {
        assert!(Instant::now() < deadline, "{part} never started");
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_result_comes_in_parts() {
    let server = Server::start().unwrap();
    let queries = queries();
    let run = run_id("a");

    let sql = numbers(2500, 1);
    let first = queries.run(&run, statement(&server, &sql, RunAs::Read));
    let first = page(first.await.unwrap());
    let second = queries.more(&run).await.unwrap();
    let third = queries.more(&run).await.unwrap();

    let sizes = [&first, &second, &third].map(|page| (page.rows.len(), page.has_more));
    assert_eq!(sizes, [(1000, true), (1000, true), (500, false)]);
    assert_eq!(first.rows[0][0], text("1"));
    assert_eq!(second.rows[0][0], text("1001"));
    assert_eq!(third.rows[499][0], text("2500"));
    assert_nothing_is_left(&server).await;
    assert!(!queries.is_busy());
    assert_eq!(queries.more(&run).await, Err(ExecuteError::Closed));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_of_exactly_one_page_has_no_more_rows() {
    let server = Server::start().unwrap();

    let sql = numbers(1000, 1);
    let answer = queries()
        .run(&run_id("a"), statement(&server, &sql, RunAs::Read))
        .await;

    let page = page(answer.unwrap());
    assert_eq!((page.rows.len(), page.has_more), (1000, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_large_rows_is_shorter() {
    let server = Server::start().unwrap();
    let queries = queries();
    let run = run_id("a");

    let sql = numbers(60, 1024 * 1024);
    let answer = queries.run(&run, statement(&server, &sql, RunAs::Read));
    let first = page(answer.await.unwrap());

    assert_eq!((first.rows.len(), first.has_more), (32, true));
    assert_eq!(queries.more(&run).await.unwrap().rows.len(), 28);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_statement_is_gone_from_the_server() {
    let server = Server::start().unwrap();
    let queries = queries();

    for run_as in [RunAs::Read, RunAs::UnprovenRead, RunAs::Change] {
        let run = run_id(&format!("{run_as:?}"));
        let running = {
            let (queries, run) = (queries.clone(), run.clone());
            let statement = statement(&server, "SELECT id FROM users WHERE SLEEP(60) = 0", run_as);
            tokio::spawn(async move { queries.run(&run, statement).await })
        };
        wait_for(&server, "SLEEP(60)").await;
        let asked = Instant::now();
        queries.stop(&run);

        assert_eq!(running.await.unwrap(), Err(ExecuteError::Stopped));
        assert!(asked.elapsed() < Duration::from_secs(5));
        assert_nothing_is_left(&server).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_statement_stopped_before_it_was_sent_never_runs() {
    let server = Server::start().unwrap();
    let queries = queries();
    let run = run_id("a");
    queries.stop(&run);

    let change = statement(&server, "DELETE FROM orders", RunAs::Change);
    let answer = queries.run(&run, change).await;

    assert_eq!(answer, Err(ExecuteError::Stopped));
    let left = server.run_as_root("SELECT COUNT(*) FROM app_db.orders");
    assert_eq!(left.unwrap(), "2\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_statement_that_does_not_react_loses_its_connection() {
    let server = Server::start().unwrap();
    let queries = queries();
    let run = run_id("a");
    // MySQL does not stop in the middle of a function.
    let sql = "SELECT LOCATE(CONCAT(REPEAT('a', 1000000), 'b'), REPEAT('a', 1012000))";
    let running = {
        let (queries, run) = (queries.clone(), run.clone());
        let statement = statement(&server, sql, RunAs::Change);
        tokio::spawn(async move { queries.run(&run, statement).await })
    };
    wait_for(&server, "LOCATE").await;
    let asked = Instant::now();
    queries.stop(&run);

    // Nobody can tell what the server will still do.
    assert_eq!(running.await.unwrap(), Err(ExecuteError::Unknown));
    assert!(asked.elapsed() < Duration::from_secs(15));
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_a_large_result_stops_it_on_the_server() {
    let server = Server::start().unwrap();
    let queries = queries();
    let run = run_id("a");
    let sent = || {
        let sql = "SELECT VARIABLE_VALUE FROM performance_schema.global_status \
                   WHERE VARIABLE_NAME = 'Bytes_sent'";
        let sent = server.run_as_root(sql).unwrap();
        sent.trim().parse::<u64>().unwrap()
    };

    // 500 MB
    let sql = numbers(50_000, 10_000);
    let before = sent();
    let answer = queries.run(&run, statement(&server, &sql, RunAs::Read));
    assert!(page(answer.await.unwrap()).has_more);
    queries.close(&run);

    assert_nothing_is_left(&server).await;
    assert!(!queries.is_busy());
    assert!(sent() - before < 100_000_000, "the rest was not downloaded");
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_everything_leaves_nothing_behind() {
    let server = Server::start().unwrap();
    let queries = queries();
    let sql = numbers(2500, 1);
    let run = run_id("a");
    let open = queries.run(&run, statement(&server, &sql, RunAs::Read));
    assert!(page(open.await.unwrap()).has_more);
    let running = {
        let queries = queries.clone();
        let sql = "SELECT id FROM users WHERE SLEEP(60) = 0";
        let statement = statement(&server, sql, RunAs::Change);
        tokio::spawn(async move { queries.run(&run_id("b"), statement).await })
    };
    wait_for(&server, "SLEEP(60)").await;
    assert!(queries.is_busy());

    queries.stop_all();

    assert_eq!(running.await.unwrap(), Err(ExecuteError::Stopped));
    assert_nothing_is_left(&server).await;
    assert!(!queries.is_busy());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_result_waits_longer_than_the_server_normally_does() {
    let server = Server::start().unwrap();
    server
        .run_as_root("SET GLOBAL net_write_timeout = 2")
        .unwrap();
    let queries = queries();
    let run = run_id("a");

    // 30 MB, more than all buffers on the way hold.
    let sql = numbers(3000, 10_000);
    let first = queries.run(&run, statement(&server, &sql, RunAs::Read));
    assert!(page(first.await.unwrap()).has_more);
    sleep(Duration::from_secs(5)).await;

    assert_eq!(queries.more(&run).await.unwrap().rows.len(), 1000);
    let last = queries.more(&run).await.unwrap();
    assert_eq!((last.rows.len(), last.has_more), (1000, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_tells_how_many_rows_it_touched() {
    let server = Server::start().unwrap();
    let queries = queries();
    let change = |sql| queries.run_once(&server, sql, RunAs::Change);

    let updated = change("UPDATE users SET name = 'Ivy Example';").await;
    let deleted = change("DELETE FROM orders").await;

    assert_eq!(
        updated,
        Ok(Answer::Done {
            affected: 1,
            info: "Rows matched: 2  Changed: 1  Warnings: 0".to_owned(),
        })
    );
    let deleted_two = Answer::Done {
        affected: 2,
        info: String::new(),
    };
    assert_eq!(deleted, Ok(deleted_two));
    assert_nothing_is_left(&server).await;
}

/// Texts that once looked like one statement to the app. Whatever it thinks of them, the server
/// must read each of them as one statement before anything runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_statement_never_runs_however_it_is_hidden() {
    let server = Server::start().unwrap();
    server
        .run_as_root(
            "CREATE TABLE app_db.begin (id INT PRIMARY KEY, x INT, `case` INT);
             GRANT ALL ON app_db.* TO app_user@'%';
             GRANT CREATE ROUTINE, ALTER ROUTINE, TRIGGER, EVENT ON *.* TO app_user@'%';
             SET GLOBAL log_bin_trust_function_creators = 1",
        )
        .unwrap();
    let queries = queries();

    for sql in [
        "UPDATE users SET name = 'x' WHERE id = 1; DELETE FROM orders",
        "UPDATE users SET name = 'x' WHERE id = 1 /*!; DELETE FROM orders */",
        "SELECT @;DELETE FROM orders",
        "UPDATE users SET name = @;DELETE FROM orders",
        "SELECT 1 FROM (SELECT 1 AS `\u{a0}`) t WHERE 1 --\u{a0}; DELETE FROM orders",
        "SELECT 1 --\u{1} '\n; DELETE FROM orders; --\u{1} '",
        "SELECT 1 /*!, '*/ + ' */ ; DELETE FROM orders; -- '",
        "CREATE VIEW event AS TABLE begin WITH CHECK OPTION; DELETE FROM orders;",
        // These cannot be prepared, so they could go out as text.
        "CREATE PROCEDURE p1() ANALYZE TABLE begin UPDATE HISTOGRAM ON x; DELETE FROM orders",
        "CREATE PROCEDURE p2() BEGIN SELECT begin.case FROM begin; END; DELETE FROM orders",
        "CREATE PROCEDURE p3() BEGIN SELECT 1; END; DELETE FROM orders",
        "CREATE TRIGGER t3 BEFORE INSERT ON users FOR EACH ROW SET NEW.id = 1; DELETE FROM orders",
        "ALTER VIEW user_contacts AS SELECT 1 AS a; DELETE FROM orders",
        "DROP PROCEDURE IF EXISTS p; DELETE FROM orders",
    ] {
        for run_as in [RunAs::Read, RunAs::UnprovenRead, RunAs::Change] {
            let refused = queries.run_once(&server, sql, run_as).await;
            assert!(
                matches!(refused, Err(ExecuteError::Server { code: 1064, .. })),
                "{sql}\n{refused:?}"
            );
        }
    }

    let left = "SELECT COUNT(*) FROM app_db.orders UNION ALL \
                SELECT COUNT(*) FROM app_db.users WHERE name IN ('x', '') UNION ALL \
                SELECT COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = 'app_db'";
    assert_eq!(server.run_as_root(left).unwrap(), "2\n0\n0\n");
    assert_nothing_is_left(&server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_statement_that_cannot_be_prepared_goes_out_as_text() {
    let server = Server::start().unwrap();
    server
        .run_as_root(
            "GRANT ALL ON app_db.* TO app_user@'%';
             GRANT CREATE ROUTINE, ALTER ROUTINE ON *.* TO app_user@'%';
             SET GLOBAL log_bin_trust_function_creators = 1",
        )
        .unwrap();
    let queries = queries();

    for sql in [
        "CREATE PROCEDURE p() BEGIN START TRANSACTION; DELETE FROM orders; COMMIT; END",
        "CREATE TRIGGER tr BEFORE INSERT ON users FOR EACH ROW \
         IF NEW.name IS NULL THEN SET NEW.name = 'x'; END IF;",
        "CREATE VIEW v AS SELECT 1 AS a",
        "ALTER VIEW v AS SELECT 2 AS a;",
        "CALL p()",
        "DROP PROCEDURE p",
    ] {
        let done = queries.run_once(&server, sql, RunAs::Change).await;
        assert!(done.is_ok(), "{sql}\n{done:?}");
    }
    let left = "SELECT COUNT(*) FROM app_db.orders";
    assert_eq!(server.run_as_root(left).unwrap(), "0\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_value_is_named_and_nothing_runs() {
    let server = Server::start().unwrap();

    for (sql, run_as) in [
        ("SELECT * FROM orders WHERE id > ?", RunAs::Read),
        ("DELETE FROM orders WHERE id > ?", RunAs::Change),
    ] {
        let refused = queries().run_once(&server, sql, run_as).await;
        assert_eq!(refused, Err(ExecuteError::Placeholder));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_procedure_runs_to_its_end_and_shows_its_first_rows() {
    let server = Server::start().unwrap();
    server
        .run_as_root(&format!(
            "DELIMITER //
             CREATE PROCEDURE app_db.report() BEGIN
                 {};
                 SELECT 'second';
                 DELETE FROM app_db.orders;
             END//
             CREATE PROCEDURE app_db.fails() BEGIN
                 SELECT 'first';
                 SELECT * FROM app_db.missing;
             END//
             DELIMITER ;
             GRANT EXECUTE ON app_db.* TO app_user@'%'",
            numbers(2500, 1000)
        ))
        .unwrap();
    let queries = queries();

    let answer = queries.run_once(&server, "CALL report()", RunAs::Change);
    let Answer::Rows { page, left_out, .. } = answer.await.unwrap() else {
        panic!("no rows")
    };

    assert_eq!((page.rows.len(), page.has_more), (1000, false));
    assert!(left_out);
    let left = server.run_as_root("SELECT COUNT(*) FROM app_db.orders");
    assert_eq!(left.unwrap(), "0\n");
    // An error behind the first rows is not lost.
    let failed = queries.run_once(&server, "CALL fails()", RunAs::Change);
    let failed = failed.await.unwrap_err();
    assert!(
        matches!(failed, ExecuteError::Server { code: 1146, .. }),
        "{failed:?}"
    );
    assert_nothing_is_left(&server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn inspections_can_be_prepared() {
    let server = Server::start().unwrap();
    let queries = queries();

    for sql in [
        "SHOW TABLES",
        "SHOW CREATE TABLE users",
        "SHOW FULL COLUMNS FROM users",
        "SHOW INDEX FROM users",
        "SHOW VARIABLES LIKE 'version'",
        "SHOW GRANTS",
        "SHOW DATABASES",
        "SHOW FULL PROCESSLIST",
        "DESCRIBE users",
        "EXPLAIN SELECT * FROM users",
    ] {
        let answer = queries.run_once(&server, sql, RunAs::Read).await;
        assert!(!page(answer.unwrap()).rows.is_empty(), "{sql}");
    }
    let sql = "EXPLAIN DELETE FROM users";
    let answer = queries.run_once(&server, sql, RunAs::PlanOfChange).await;
    assert!(!page(answer.unwrap()).rows.is_empty());
}

/// The app may be wrong about a view, so the server has to stop a change by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_runs_as_a_read_changes_nothing() {
    let server = Server::start().unwrap();
    let queries = queries();

    let sql = "DELETE FROM users";
    let refused = queries.run_once(&server, sql, RunAs::Read).await;
    assert!(matches!(
        refused,
        Err(ExecuteError::Server { code: 1792, .. })
    ));
    let _ = queries.run_once(&server, sql, RunAs::PlanOfChange).await;

    let left = "SELECT COUNT(*) > 0 FROM app_db.users";
    assert_eq!(server.run_as_root(left).unwrap(), "1\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_type_has_a_readable_form() {
    let server = Server::start().unwrap();
    server
        .run_as_root(
            "CREATE TABLE app_db.types (
                 a BIGINT UNSIGNED, b BIGINT, c DECIMAL(30, 10), d FLOAT, e DOUBLE, f DOUBLE,
                 g BIT(10), h BOOL, i YEAR,
                 j DATE, k DATETIME, l DATETIME(3), m TIMESTAMP NULL, n TIME, o TIME(2),
                 p CHAR(5), q VARCHAR(20), r TEXT, s ENUM('small', 'large'), t SET('x', 'y'),
                 u JSON, v BINARY(4), w VARBINARY(20), x BLOB, y POINT, z VARCHAR(5)
             );
             INSERT INTO app_db.types VALUES (
                 18446744073709551615, -9223372036854775808, 12345678901234567890.0123456789,
                 0.1, 1.5, 1e300, b'1000000001', TRUE, 2026,
                 '2026-12-22', '2026-12-22 10:11:12', '2026-12-22 10:11:12.345',
                 '2026-12-22 10:11:12', '-830:59:59', '01:02:03.45',
                 'abc', 'naïve ☂', 'line one\\nline two', 'large', 'x,y',
                 '{\"a\": 1}', 'ab', X'00FF', X'010203', POINT(1, 2), NULL
             )",
        )
        .unwrap();
    let expected = [
        "18446744073709551615",
        "-9223372036854775808",
        "12345678901234567890.0123456789",
        "0.1",
        "1.5",
        "1e300",
        "513",
        "1",
        "2026",
        "2026-12-22",
        "2026-12-22 10:11:12",
        "2026-12-22 10:11:12.345",
        "2026-12-22 10:11:12",
        "-830:59:59",
        "01:02:03.45",
        "abc",
        "naïve ☂",
        "line one\nline two",
        "large",
        "x,y",
        "{\"a\": 1}",
        "<binary, 4 bytes>",
        "<binary, 2 bytes>",
        "<binary, 3 bytes>",
        "<binary, 25 bytes>",
    ];
    let mut expected: Vec<_> = expected.into_iter().map(text).collect();
    expected.push(Value::Null);
    let queries = queries();

    // Both protocols, which send values in different forms.
    for run_as in [RunAs::Read, RunAs::Change] {
        let answer = queries.run_once(&server, "SELECT * FROM types", run_as);
        let Answer::Rows { columns, page, .. } = answer.await.unwrap() else {
            panic!("no rows")
        };
        let row = &page.rows[0];
        for ((column, value), expected) in columns.iter().zip(row).zip(&expected) {
            assert_eq!(value, expected, "{} {run_as:?}", column.name);
        }
        assert_eq!(row.len(), expected.len());
        assert_eq!(columns[0].table, "types");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_error_of_the_server_keeps_its_text() {
    let server = Server::start().unwrap();
    let queries = queries();

    let failed = queries.run_once(&server, "SELECT missing FROM users", RunAs::Read);

    let failed = failed.await.unwrap_err();
    let ExecuteError::Server { code, message } = failed else {
        panic!("{failed:?}")
    };
    assert_eq!(code, 1054);
    assert!(message.contains("missing"));
    assert_nothing_is_left(&server).await;
}

/// Leads to the server through a door that can be shut.
#[derive(Clone)]
struct Door {
    port: u16,
    /// Connections that came through so far.
    opened: Arc<AtomicUsize>,
}

impl Door {
    /// The first `refused` connections are closed at once.
    async fn to(server: &Server, refused: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let opened = Arc::new(AtomicUsize::new(0));
        let target = (server.host(), server.port());
        let count = Arc::clone(&opened);
        tokio::spawn(async move {
            loop {
                let (mut near, _) = listener.accept().await.unwrap();
                if count.fetch_add(1, Ordering::SeqCst) < refused {
                    continue;
                }
                tokio::spawn(async move {
                    let mut far = TcpStream::connect(target).await.unwrap();
                    let _ = copy_bidirectional(&mut near, &mut far).await;
                });
            }
        });
        Self { port, opened }
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }
}

impl Tunnels for Door {
    async fn address_for(&self, _connection: &Connection) -> Result<Address, TunnelError> {
        Ok(Address {
            host: "127.0.0.1".to_owned(),
            port: self.port,
            lease: None,
        })
    }

    async fn close(&self, _id: &ProfileId) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_loses_its_connection_is_unknown_and_not_repeated() {
    let server = Server::start().unwrap();

    for (run_as, expected) in [
        (RunAs::Change, ExecuteError::Unknown),
        (RunAs::UnprovenRead, ExecuteError::Unknown),
        (RunAs::Read, ExecuteError::Lost),
    ] {
        let door = Door::to(&server, 0).await;
        let queries = UserQueries::new(MySql::new(door.clone()));
        let sql = "SELECT id FROM users WHERE SLEEP(60) = 0";
        let statement = statement(&server, sql, run_as);
        let running = tokio::spawn(async move { queries.run(&run_id("a"), statement).await });
        wait_for(&server, "SLEEP(60)").await;
        let thread = "SELECT PROCESSLIST_ID FROM performance_schema.threads \
                      WHERE PROCESSLIST_USER = 'app_user' AND PROCESSLIST_INFO LIKE '%SLEEP(60)%'";
        let thread = server.run_as_root(thread).unwrap();
        server.run_as_root(&format!("KILL {thread}")).unwrap();

        assert_eq!(running.await.unwrap(), Err(expected));
        assert_eq!(door.opened(), 1);
        assert_nothing_is_left(&server).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_plain_read_connects_a_second_time() {
    let server = Server::start().unwrap();

    for (run_as, attempts) in [
        (RunAs::Read, 2),
        (RunAs::UnprovenRead, 1),
        (RunAs::Change, 1),
    ] {
        let door = Door::to(&server, 1).await;
        let queries = UserQueries::new(MySql::new(door.clone()));

        let answer = queries.run_once(&server, "SELECT 1", run_as).await;

        assert_eq!(answer.is_ok(), attempts == 2, "{answer:?}");
        assert_eq!(door.opened(), attempts);
    }
}

/// Runs a statement whose result is not needed any longer.
trait RunOnce {
    async fn run_once(
        &self,
        server: &Server,
        sql: &str,
        run_as: RunAs,
    ) -> Result<Answer, ExecuteError>;
}

impl<T: Tunnels + Clone + Send + Sync + 'static> RunOnce for UserQueries<T> {
    async fn run_once(
        &self,
        server: &Server,
        sql: &str,
        run_as: RunAs,
    ) -> Result<Answer, ExecuteError> {
        self.run(&run_id("once"), statement(server, sql, run_as))
            .await
    }
}
