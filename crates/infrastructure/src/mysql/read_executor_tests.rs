use query_pass_domain::{
    profile::{ConnectionSettings, ProfileId, Tls},
    result::Value,
};
use query_pass_testkit::{MySql as Server, fixtures};

use super::*;
use crate::ssh::SshTunnels;

fn reads(limits: Limits) -> AgentReads<SshTunnels> {
    AgentReads {
        limits,
        ..AgentReads::new(MySql::new(SshTunnels::default()))
    }
}

/// Any text at all, as if the rules had let it through.
fn order(server: &Server, sql: &str) -> Order {
    let settings = ConnectionSettings {
        id: ProfileId("main".to_owned()),
        name: "Main".to_owned(),
        environment: query_pass_domain::profile::Environment::Prod,
        host: server.host().to_owned(),
        port: server.port(),
        user: fixtures::DIRECT.user.to_owned(),
        tunnel: None,
        tls: Tls::Off,
        available_to_agents: true,
    };
    let uuid = server.run_as_root("SELECT @@server_uuid").unwrap();
    Order {
        connection: Connection::new(settings).unwrap(),
        password: Secret::new(fixtures::DIRECT.password.to_owned()),
        database: Some("app_db".to_owned()),
        sql: sql.to_owned(),
        shape: Shape {
            server_uuid: uuid.trim().to_owned(),
            tables: Vec::new(),
        },
    }
}

const SHORT: Limits = Limits {
    place: Duration::from_millis(300),
    stop: Duration::from_secs(1),
    cut: Duration::from_secs(2),
    stuck: Duration::from_secs(120),
};
/// `LOCATE` is one call for the server, and no kind of `KILL` stops it in the middle.
const STUBBORN: &str = "SELECT LOCATE(needle, hay) FROM long_texts";

fn make_long_texts(server: &Server) {
    server
        .run_as_root(
            "CREATE TABLE app_db.long_texts (hay LONGTEXT, needle LONGTEXT);
             INSERT INTO app_db.long_texts
             VALUES (REPEAT('a', 1002500), CONCAT(REPEAT('a', 1000000), 'b'))",
        )
        .unwrap();
}

fn count(server: &Server, sql: &str) -> u64 {
    server.run_as_root(sql).unwrap().trim().parse().unwrap()
}

fn connections(server: &Server) -> u64 {
    let sql = "SELECT COUNT(*) FROM performance_schema.processlist WHERE USER = 'app_user'";
    count(server, sql)
}

async fn wait_until(what: &str, seconds: u64, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !check() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_refuses_changes_that_the_rules_let_through() {
    let server = Server::start().unwrap();
    server
        .run_as_root(
            "GRANT ALL ON *.* TO app_user@'%' WITH GRANT OPTION;
             SET GLOBAL log_bin_trust_function_creators = 1;
             CREATE TABLE app_db.log (n INT);
             DELIMITER //
             CREATE FUNCTION app_db.touch() RETURNS INT MODIFIES SQL DATA
             BEGIN INSERT INTO app_db.log VALUES (1); RETURN 1; END//",
        )
        .unwrap();
    let checksums = "CHECKSUM TABLE app_db.users, app_db.orders, app_db.log";
    let before = server.run_as_root(checksums).unwrap();
    let reads = reads(LIMITS);

    for sql in [
        "INSERT INTO orders (user_id, email, total) VALUES (1, 'x', 1)",
        "UPDATE users SET name = 'x'",
        "DELETE FROM orders",
        "REPLACE INTO settings VALUES ('currency', 'x')",
        "TRUNCATE orders",
        "DROP TABLE orders",
        "CREATE TABLE fresh (id INT)",
        "ALTER TABLE orders ADD note INT",
        "GRANT SELECT ON app_db.* TO app_user_role@'%'",
        "SELECT touch()",
        "SELECT id FROM users FOR UPDATE; DELETE FROM orders",
    ] {
        let refused = reads.run(AgentId(1), order(&server, sql)).await;
        let code = match refused {
            Err(ReadError::Server { code, .. }) => code,
            other => panic!("{sql}\n{other:?}"),
        };
        // `Cannot execute statement in a READ ONLY transaction`, or two statements in one.
        let expected = if sql.contains(';') { 1064 } else { 1792 };
        assert_eq!(code, expected, "{sql}");
    }

    assert_eq!(server.run_as_root(checksums).unwrap(), before);
    let tables = "SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_NAME = 'fresh'";
    assert_eq!(count(&server, tables), 0);
    wait_until("the end of all connections", 5, || {
        connections(&server) == 0
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn at_most_500_rows_come_back() {
    let server = Server::start().unwrap();
    server
        .run_as_root(
            "CREATE TABLE app_db.many (id INT PRIMARY KEY AUTO_INCREMENT, filler CHAR(200));
             INSERT INTO app_db.many (filler) VALUES ('x'), ('x'), ('x'), ('x'), ('x'), ('x'), ('x'), ('x');
             INSERT INTO app_db.many (filler) SELECT a.filler FROM app_db.many a, app_db.many b, app_db.many c;",
        )
        .unwrap();
    let reads = reads(LIMITS);

    for (wanted, rows, truncated) in [(499, 499, false), (500, 500, false), (501, 500, true)] {
        let sql = format!("SELECT id FROM many ORDER BY id LIMIT {wanted}");
        let read = reads.run(AgentId(1), order(&server, &sql)).await.unwrap();
        assert_eq!((read.rows.len(), read.truncated), (rows, truncated));
        assert_eq!(read.columns[0].table, "many");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rest_of_a_large_table_is_not_downloaded() {
    let server = Server::start().unwrap();
    // 200 MB
    server
        .run_as_root(
            "CREATE TABLE app_db.large (id INT PRIMARY KEY AUTO_INCREMENT, filler MEDIUMTEXT);
             INSERT INTO app_db.large (filler) VALUES (REPEAT('x', 1000));
             INSERT INTO app_db.large (filler)
             WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 900)
             SELECT REPEAT('x', 220000) FROM n;",
        )
        .unwrap();
    let sent = "SELECT VARIABLE_VALUE FROM performance_schema.global_status \
                WHERE VARIABLE_NAME = 'Bytes_sent'";
    let before = count(&server, sent);

    let reads = reads(LIMITS);
    let read = reads
        .run(AgentId(1), order(&server, "SELECT * FROM large"))
        .await
        .unwrap();

    assert!(read.truncated);
    // Whole rows of 220 kB fit into 1 MiB.
    assert_eq!(read.rows.len(), 5);
    wait_until("the end of all connections", 5, || {
        connections(&server) == 0
    })
    .await;
    let after = count(&server, sent) - before;
    assert!(after < 20_000_000, "{after} bytes were sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_huge_value_is_left_out_as_a_whole() {
    let server = Server::start().unwrap();
    server
        .run_as_root(
            "CREATE TABLE app_db.docs (id INT, body LONGTEXT);
             INSERT INTO app_db.docs VALUES (1, REPEAT('y', 3000000)), (2, 'short')",
        )
        .unwrap();

    let reads = reads(LIMITS);
    let read = reads
        .run(AgentId(1), order(&server, "SELECT id, body FROM docs"))
        .await
        .unwrap();

    let note = "<too long: 3000000 bytes>".to_owned();
    assert_eq!(
        read.rows,
        [[Value::Text("1".to_owned()), Value::Text(note)]]
    );
    assert!(read.truncated);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_query_is_stopped_and_gone() {
    let server = Server::start().unwrap();
    let started = Instant::now();

    let sql = "SELECT id FROM users WHERE SLEEP(60) = 0";
    let stopped = reads(SHORT).run(AgentId(1), order(&server, sql)).await;

    let error = ReadError::TooSlow {
        may_still_run: false,
    };
    assert_eq!(stopped, Err(error));
    assert!(started.elapsed() < Duration::from_secs(3));
    wait_until("the end of all connections", 5, || {
        connections(&server) == 0
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_query_that_nobody_waits_for_is_stopped() {
    let server = Server::start().unwrap();
    let reads = reads(LIMITS);
    let sql = "SELECT id FROM users WHERE SLEEP(20) = 0";
    let running = "SELECT COUNT(*) FROM performance_schema.processlist WHERE INFO LIKE '%SLEEP(20)%' \
                   AND USER = 'app_user'";
    {
        let read = reads.run(AgentId(1), order(&server, sql));
        let started = wait_until("the start", 5, || count(&server, running) == 1);
        tokio::select! {
            _ = read => panic!("it ended by itself"),
            () = started => {}
        }
    }

    wait_until("the end of all connections", 5, || {
        connections(&server) == 0
    })
    .await;
    wait_until("a free place", 5, || !reads.is_busy()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stuck_queries_keep_their_places() {
    let server = Server::start().unwrap();
    make_long_texts(&server);
    let reads = reads(SHORT);
    let stuck = |agent| {
        let (reads, order) = (reads.clone(), order(&server, STUBBORN));
        tokio::spawn(async move { reads.run(AgentId(agent), order).await })
    };
    let stuck: Vec<_> = (0..4).map(stuck).collect();
    for read in stuck {
        let error = ReadError::TooSlow {
            may_still_run: true,
        };
        assert_eq!(read.await.unwrap(), Err(error));
    }

    // All four have their answers, but the server still works on them.
    let fifth = reads.run(AgentId(5), order(&server, "SELECT 1")).await;
    assert_eq!(fifth, Err(ReadError::Busy));

    wait_until("a free place", 100, || !reads.is_busy()).await;
    assert!(
        reads
            .run(AgentId(1), order(&server, "SELECT 1"))
            .await
            .is_ok()
    );
}

fn local(order: Order) -> Order {
    let mut settings = order.connection.settings().clone();
    settings.environment = Environment::Local;
    Order {
        connection: Connection::new(settings).unwrap(),
        ..order
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_agent_cannot_take_all_places() {
    let server = Server::start().unwrap();
    let reads = reads(Limits {
        place: Duration::from_secs(1),
        ..LIMITS
    });
    let running = "SELECT COUNT(*) FROM performance_schema.processlist WHERE INFO LIKE '%SLEEP(%' \
                   AND USER = 'app_user'";
    let start = |agent, order: Order| {
        let reads = reads.clone();
        tokio::spawn(async move { reads.run(AgentId(agent), order).await })
    };
    let slow = || local(order(&server, "SELECT id FROM users WHERE SLEEP(15) = 1"));
    let quick = || order(&server, "SELECT 1");

    let looping: Vec<_> = (0..8).map(|_| start(1, slow())).collect();
    wait_until("two of them", 5, || count(&server, running) == 2).await;
    assert!(start(2, local(quick())).await.unwrap().is_ok());

    // A second agent does the same. An approved read still finds a place.
    let other: Vec<_> = (0..8).map(|_| start(2, slow())).collect();
    wait_until("three of them", 5, || count(&server, running) == 3).await;
    let busy = start(3, local(quick())).await.unwrap();
    assert_eq!(busy, Err(ReadError::Busy));
    assert!(start(3, quick()).await.unwrap().is_ok());
    // Also when all others are turned away, there are never more.
    assert_eq!(count(&server, running), 3);
    for task in looping.into_iter().chain(other) {
        task.abort();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_values_count_as_well() {
    let server = Server::start().unwrap();
    let from = (0..9).map(|index| format!("users t{index}"));
    let from = from.collect::<Vec<_>>().join(", ");
    let select = |columns: usize| {
        let sql = format!("SELECT {} FROM {from}", vec!["''"; columns].join(", "));
        order(&server, &sql)
    };
    let reads = reads(LIMITS);

    let read = reads.run(AgentId(1), select(4000)).await.unwrap();
    assert!(read.truncated);
    assert_eq!(read.rows.len(), MAX_BYTES / (4000 * CELL_COST));

    let refused = reads.run(AgentId(1), select(4097)).await;
    assert_eq!(refused, Err(ReadError::TooManyColumns));
    wait_until("a free place", 5, || !reads.is_busy()).await;
}
