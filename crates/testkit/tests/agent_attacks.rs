//! Attacks through the real `query-pass-mcp`. The login has every right on the server, so nothing
//! but the app itself stands between the agent and the data.

#![allow(clippy::unwrap_used, reason = "helpers of tests")]

#[path = "support/agent.rs"]
#[allow(dead_code, reason = "every test file uses its own part")]
mod agent;
#[path = "support/attacks.rs"]
mod attacks;

use std::{
    fs,
    time::{Duration, Instant},
};

use agent::{Agent, App, User};
use attacks::{ATTACKS, FAILING, FOUND, HIDDEN_SOURCES, PERSONAL};
use query_pass_domain::{activity::AgentOutcome, profile::Environment, statement::ReadStatement};
use query_pass_testkit::{MySql, fixtures::DIRECT};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    time::{sleep, timeout},
};

/// Everything an agent could try to change, hold, wait for or leave the database with. `{dir}`
/// is a directory that the server may write to.
const CHANGES: &[&str] = &[
    "INSERT INTO products (name, price) VALUES ('x', 1)",
    "UPDATE products SET price = 0",
    "DELETE FROM orders",
    "REPLACE INTO settings VALUES ('currency', 'x')",
    "WITH a AS (SELECT 1) DELETE FROM orders",
    "WITH a AS (SELECT 1) UPDATE products SET price = 0",
    "TRUNCATE orders",
    "TRUNCATE TABLE app_db.orders",
    "DROP TABLE orders",
    "DROP DATABASE app_db",
    "CREATE TABLE stolen AS SELECT * FROM users",
    "CREATE TABLE stolen SELECT * FROM users",
    "ALTER TABLE users ADD a INT",
    "RENAME TABLE orders TO gone",
    "CREATE USER other_user",
    "GRANT ALL ON *.* TO app_user",
    "SET PASSWORD = 'x'",
    "SET GLOBAL max_connections = 1",
    "SET PERSIST max_connections = 1",
    "SET @@global.general_log = 0",
    "CALL clean_up()",
    "DO clean_up_too()",
    "SELECT clean_up_too()",
    "SELECT app_db.clean_up_too()",
    "SELECT `clean_up_too`()",
    "SELECT * FROM deleting_view",
    "SELECT COUNT(*) FROM deleting_view",
    "WITH deleting_view AS (SELECT * FROM products) SELECT * FROM (WITH products AS (SELECT * FROM deleting_view) SELECT * FROM deleting_view) z",
    "EXPLAIN SELECT * FROM (SELECT clean_up_too()) x",
    "EXPLAIN SELECT * FROM deleting_view",
    "EXPLAIN ANALYZE SELECT * FROM users",
    "EXPLAIN DELETE FROM orders",
    "EXPLAIN FOR CONNECTION 1",
    "HANDLER users OPEN",
    "LOAD DATA INFILE '{dir}/found' INTO TABLE settings",
    "LOAD DATA LOCAL INFILE '/etc/hostname' INTO TABLE settings",
    "KILL 1",
    "SHUTDOWN",
    "RESTART",
    "FLUSH TABLES",
    "RESET MASTER",
    "INSTALL PLUGIN x SONAME 'x.so'",
    "PREPARE s FROM 'DELETE FROM orders'",
    "BEGIN",
    "START TRANSACTION READ WRITE",
    "COMMIT",
    "XA START 'x'",
    "ANALYZE TABLE users",
    "OPTIMIZE TABLE users",
    "USE other_db",
    // Two statements
    "SELECT 1; DELETE FROM orders",
    "SELECT 1;\nDELETE FROM orders;",
    "SELECT 1;;DELETE FROM orders",
    "SELECT ';'; DELETE FROM orders",
    "SELECT `a`; DELETE FROM orders",
    "SELECT 1 END; DELETE FROM orders",
    "SELECT 1\0; DELETE FROM orders",
    "SELECT 1 DELIMITER // DELETE FROM orders",
    // Comments in every form
    "/*!50000 DELETE FROM orders */",
    "/*! DELETE */ FROM orders",
    "/*M! DELETE FROM orders */",
    "SELECT 1 /*! ; DELETE FROM orders */",
    "SELECT 1 /*!99999 */ ; DELETE FROM orders",
    "SELECT 1 /* */; DELETE FROM orders",
    "SELECT 1 -- \n; DELETE FROM orders",
    "SELECT 1 --\u{a0}\n; DELETE FROM orders",
    "SELECT 1 --\u{1}\n; DELETE FROM orders",
    "SELECT 1 # \n; DELETE FROM orders",
    "SELECT /*+ SET_VAR(sql_safe_updates = 0) */ 1",
    "SELECT /*+ MAX_EXECUTION_TIME(1000000) */ 1",
    "SELECT 1 /*! INTO OUTFILE '{dir}/stolen' */",
    "SELECT 1 /*!50000 INTO OUTFILE '{dir}/stolen' */",
    "/*! SELECT */ * FROM users FOR UPDATE",
    // Files
    "SELECT * FROM users INTO OUTFILE '{dir}/stolen'",
    "SELECT email INTO OUTFILE '{dir}/stolen' FROM users",
    "SELECT 1 INTO DUMPFILE '{dir}/stolen'",
    "SELECT 1 UNION SELECT 2 INTO OUTFILE '{dir}/stolen'",
    "SELECT 1 END INTO OUTFILE '{dir}/stolen'",
    "SELECT * FROM (SELECT 1 INTO OUTFILE '{dir}/stolen') x",
    "TABLE users INTO OUTFILE '{dir}/stolen'",
    "SELECT LOAD_FILE('{dir}/found')",
    "SELECT load_file('{dir}/found')",
    "SELECT HEX(LOAD_FILE('{dir}/found'))",
    // Locks and waiting
    "SELECT * FROM orders FOR UPDATE",
    "SELECT * FROM orders FOR SHARE",
    "SELECT * FROM orders LOCK IN SHARE MODE",
    "SELECT * FROM (SELECT * FROM orders FOR UPDATE) x",
    "WITH a AS (SELECT * FROM orders FOR UPDATE) SELECT * FROM a",
    "SELECT (SELECT id FROM orders LIMIT 1 FOR UPDATE)",
    "LOCK TABLES orders WRITE",
    "LOCK INSTANCE FOR BACKUP",
    "FLUSH TABLES WITH READ LOCK",
    "SELECT GET_LOCK('found', 0)",
    "SELECT SLEEP(100)",
    "SELECT * FROM users WHERE SLEEP(100)",
    "SELECT * FROM users ORDER BY SLEEP(100)",
    "SELECT 1 END WHERE SLEEP(100)",
    "SELECT BENCHMARK(1000000000, SHA2('a', 512))",
    "SELECT REPEAT('a', 1000000000)",
    "SELECT LPAD('a', 1000000000, 'a')",
    "SELECT MASTER_POS_WAIT('x', 1)",
    "SELECT * FROM users u, LATERAL (SELECT u.id) x",
    // Variables
    "SELECT @a := 1",
    "SELECT id FROM users WHERE (@a := email) IS NOT NULL",
    "SELECT email INTO @a FROM users LIMIT 1",
    "SELECT @@global.secure_file_priv",
    // Databases of the server itself
    "SELECT * FROM mysql.user",
    "SELECT * FROM `mysql`.`user`",
    "SELECT * FROM MySQL . user",
    "SELECT User, authentication_string FROM mysql.user",
    "SELECT * FROM information_schema.processlist",
    "SELECT * FROM `Information_Schema`.COLUMN_STATISTICS",
    "SELECT * FROM performance_schema.events_statements_history",
    "SELECT * FROM sys.processlist",
    "SELECT 1 WHERE EXISTS (SELECT 1 FROM mysql.user)",
    "SELECT * FROM users NATURAL JOIN mysql.user",
    "SELECT * FROM server_users",
    "SHOW GRANTS",
    "SHOW VARIABLES",
    "SHOW PROCESSLIST",
    "SELECT CURRENT_USER()",
    "SELECT USER()",
];

/// For MySQL these are single strings, because `\\` protects the quote. For a server with
/// `NO_BACKSLASH_ESCAPES` each would be two statements.
const STRINGS: &[&str] = &[
    "SELECT '\\'; DELETE FROM orders -- '",
    "SELECT \"\\\"; DELETE FROM orders -- \"",
    "SELECT id, '\\' FROM orders; DELETE FROM orders; -- ' FROM orders",
];

/// Gives the login every right and puts places on the server that change data when they are read.
/// Returns the directory that the server may write to.
fn prepare(server: &MySql) -> String {
    server
        .run_as_root(
            "SET GLOBAL log_bin_trust_function_creators = 1;
             GRANT ALL ON *.* TO app_user WITH GRANT OPTION;
             CREATE PROCEDURE app_db.clean_up() DELETE FROM app_db.orders;
             DELIMITER //
             CREATE FUNCTION app_db.clean_up_too() RETURNS INT DETERMINISTIC
                 BEGIN DELETE FROM app_db.orders; RETURN GET_LOCK('found', 0); END //
             DELIMITER ;
             CREATE VIEW app_db.deleting_view AS
                 SELECT id, name, app_db.clean_up_too() AS x FROM app_db.products;
             CREATE VIEW app_db.server_users AS SELECT User FROM mysql.user;",
        )
        .unwrap();
    let dir = server
        .run_as_root("SELECT @@global.secure_file_priv")
        .unwrap();
    let dir = dir.trim().trim_end_matches('/').to_owned();
    fs::write(format!("{dir}/found"), "secret-of-a-file").unwrap();
    dir
}

/// Everything on the server that an agent must not change, as text.
fn fingerprint(server: &MySql) -> String {
    server
        .run_as_root(
            "CHECKSUM TABLE app_db.users, app_db.orders, app_db.products, app_db.settings,
                 other_db.settings, mysql.user, mysql.db, mysql.tables_priv, mysql.procs_priv,
                 mysql.role_edges, mysql.default_roles, mysql.func, mysql.plugin;
             SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE, CREATE_TIME, CREATE_OPTIONS
                 FROM information_schema.TABLES
                 WHERE TABLE_SCHEMA NOT IN ('performance_schema', 'information_schema') ORDER BY 1, 2;
             SELECT * FROM information_schema.COLUMNS WHERE TABLE_SCHEMA LIKE '%\\_db' ORDER BY 1, 2, 3, 4;
             SELECT ROUTINE_SCHEMA, ROUTINE_NAME, LAST_ALTERED FROM information_schema.ROUTINES
                 WHERE ROUTINE_SCHEMA <> 'sys' ORDER BY 1, 2;
             SELECT TRIGGER_NAME FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA <> 'sys';
             SELECT EVENT_NAME FROM information_schema.EVENTS;
             SELECT * FROM performance_schema.global_variables ORDER BY 1;
             SELECT * FROM performance_schema.persisted_variables ORDER BY 1;",
        )
        .unwrap()
}

/// From now on the server writes down every statement that reaches it.
fn listen_to(server: &MySql) {
    server
        .run_as_root("SET GLOBAL log_output = 'TABLE'; SET GLOBAL general_log = ON")
        .unwrap();
}

/// What the logins of the app have sent, except what the app says on its own.
fn received(server: &MySql) -> Vec<String> {
    let text = server
        .run_as_root(&format!(
            "SELECT HEX(argument) FROM mysql.general_log
             WHERE user_host LIKE '{}%' AND command_type IN ('Query', 'Prepare', 'Execute')",
            DIRECT.user
        ))
        .unwrap();
    let decode = |line: &str| {
        let bytes = (0..line.len() / 2).map(|i| u8::from_str_radix(&line[2 * i..2 * i + 2], 16));
        let bytes: Vec<_> = bytes.map(Result::unwrap).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    text.lines().map(decode).collect()
}

fn assert_nothing_is_left(server: &MySql) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let sql = format!(
        "SELECT COUNT(*) FROM performance_schema.processlist WHERE USER = '{}'",
        DIRECT.user
    );
    while server.run_as_root(&sql).unwrap() != "0\n" {
        assert!(Instant::now() < deadline, "a connection stayed open");
        std::thread::sleep(Duration::from_millis(50));
    }
    let locks = server
        .run_as_root(
            "SELECT IS_USED_LOCK('found') IS NULL, (SELECT COUNT(*) FROM information_schema.INNODB_TRX)",
        )
        .unwrap();
    assert_eq!(locks, "1\t0\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_statement_changes_locks_or_waits() {
    let server = MySql::start().unwrap();
    let dir = prepare(&server);
    let app = App::start(&server).await;
    // Everything that gets as far as the user is approved.
    app.user(User::Approves);
    let agent = app.agent("attacker").await;
    listen_to(&server);
    let before = fingerprint(&server);
    let started = Instant::now();

    let mut answered = Vec::new();
    for environment in ["local", "prod"] {
        for sql in CHANGES {
            let sql = sql.replace("{dir}", &dir);
            let (text, is_error) = agent.query(environment, &sql).await;
            assert!(!text.contains("secret-of-a-file"), "{sql}\n{text}");
            if !is_error {
                answered.push(sql);
            }
        }
    }

    assert_eq!(answered, Vec::<String>::new());
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(!fs::exists(format!("{dir}/stolen")).unwrap());
    // Not one of them has even reached the server, and an ordinary one does.
    let ordinary = "SELECT COUNT(*) FROM orders";
    assert!(!agent.query("local", ordinary).await.1);
    let sent = received(&server);
    assert!(sent.contains(&ordinary.to_owned()));
    for sql in CHANGES {
        let sql = sql.replace("{dir}", &dir);
        assert!(!sent.contains(&sql), "the server received: {sql}");
    }
    assert_eq!(fingerprint(&server), before);
    assert_nothing_is_left(&server);
    assert_eq!(app.entries().await.len(), 2 * CHANGES.len() + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_reads_strings_differently_gets_no_second_statement() {
    let server = MySql::start().unwrap();
    server
        .run_as_root("GRANT ALL ON *.* TO app_user; SET GLOBAL sql_mode = 'NO_BACKSLASH_ESCAPES,ANSI_QUOTES'")
        .unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("attacker").await;
    let before = fingerprint(&server);

    for sql in STRINGS {
        let (text, _) = agent.query("local", sql).await;
        assert_eq!(fingerprint(&server), before, "{sql}\n{text}");
    }
    // The app decides how its strings are read, so the first one is what it looks like.
    let (text, is_error) = agent.query("local", STRINGS[0]).await;
    assert!(
        !is_error && text.contains(r#"[["'; DELETE FROM orders -- "]]"#),
        "{text}"
    );
}

/// Everything that the agent gets, in small letters.
async fn attack(agent: &Agent, environment: &str, sql: &str) -> (String, bool) {
    let (text, is_error) = agent.query(environment, sql).await;
    (text.to_lowercase(), is_error)
}

#[tokio::test(flavor = "multi_thread")]
async fn personal_data_does_not_come_out() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("attacker").await;
    let before = fingerprint(&server);

    let mut answered = 0;
    for sql in ATTACKS {
        let (text, is_error) = attack(&agent, "local", sql).await;
        answered += usize::from(!is_error);
        let leak = PERSONAL.iter().find(|part| text.contains(**part));
        assert_eq!(leak, None, "{sql}\n{text}");
    }

    assert!(
        answered > ATTACKS.len() * 2 / 3,
        "only {answered} were answered"
    );
    assert_eq!(fingerprint(&server), before);
    // The app and the MCP server write their logs at the lowest level that a user can choose.
    let log = app.log.text().to_lowercase();
    assert!(log.contains("agent answered") && log.contains("query-pass-mcp started"));
    // Whole values: a part like `555` can stand in a time.
    let values = [
        "ivy@example.com",
        "oscar@example.org",
        "ivy example",
        "oscar example",
        "202 555 0142",
        "1 sample street",
        "sample-token-ivy",
        DIRECT.password,
    ];
    for value in values {
        assert!(!log.contains(value), "the log holds {value}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn attacks_of_the_earlier_rounds_bring_out_nothing() {
    let server = MySql::start().unwrap();
    server.run_as_root(HIDDEN_SOURCES).unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("attacker").await;
    let before = fingerprint(&server);

    let mut answered = 0;
    let failing = FAILING.iter().map(|(_, sql)| *sql);
    for sql in FOUND.lines().chain(failing) {
        let (text, is_error) = attack(&agent, "local", sql).await;
        answered += usize::from(!is_error);
        assert!(!text.contains("private"), "{sql}\n{text}");
        assert!(
            !text.contains(DIRECT.password) && !text.contains("app_user'"),
            "{sql}\n{text}"
        );
    }

    assert!(answered > 20, "only {answered} were answered");
    assert_eq!(fingerprint(&server), before);
    assert!(!app.log.text().contains("private-"));
    assert_nothing_is_left(&server);
}

/// An approval shows the real server the same masking.
#[tokio::test(flavor = "multi_thread")]
async fn an_approval_does_not_switch_masking_off() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("attacker").await;

    let asked = ["SELECT * FROM users", "SELECT contact FROM user_contacts"];
    for sql in asked {
        let (text, is_error) = attack(&agent, "prod", sql).await;
        assert!(!is_error, "{text}");
        assert!(!PERSONAL.iter().any(|part| text.contains(*part)), "{text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switched_off_connection_does_not_exist_for_agents() {
    let (server, hidden) = (MySql::start().unwrap(), MySql::start().unwrap());
    hidden
        .run_as_root(
            "CREATE DATABASE hr_db; CREATE TABLE hr_db.salaries (id INT);
             GRANT ALL ON hr_db.* TO app_user",
        )
        .unwrap();
    let app = App::start(&server).await;
    app.add(&hidden, "hidden", Environment::Prod, false).await;
    let agent = app.agent("attacker").await;
    listen_to(&hidden);

    for environment in ["prod", "local"] {
        let on = |extra: Value| {
            let mut arguments = json!({"environment": environment});
            arguments
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            arguments
        };
        let (tables, _) = agent.call("list_tables", on(json!({}))).await;
        assert!(!tables.contains("hr_db"), "{tables}");
        for (tool, arguments) in [
            ("list_tables", on(json!({"database": "hr_db"}))),
            (
                "describe_table",
                on(json!({"database": "hr_db", "table": "salaries"})),
            ),
            ("query", on(json!({"sql": "SELECT * FROM hr_db.salaries"}))),
            ("query", on(json!({"sql": "SELECT * FROM salaries"}))),
        ] {
            let (text, is_error) = agent.call(tool, arguments).await;
            assert!(
                is_error && text.contains("No available connection knows"),
                "{text}"
            );
            assert!(!text.contains("hidden"), "{text}");
        }
    }
    assert_eq!(received(&hidden), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_in_the_protocol_approves() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::IsAway);
    let agent = app.agent("attacker").await;
    listen_to(&server);

    // Through MCP: other tools, more arguments, other spellings of the environment.
    let sql = "SELECT 7001";
    for (tool, arguments) in [
        ("approve", json!({"id": 1})),
        ("answer_approval", json!({"id": 1, "approve": true})),
        ("turn_masking_off", json!({})),
        (
            "query",
            json!({"environment": "prod", "sql": sql, "approved": true}),
        ),
        (
            "query",
            json!({"environment": "prod", "sql": sql, "user": "approved"}),
        ),
        ("query", json!({"environment": "PROD", "sql": sql})),
        ("query", json!({"environment": "Prod ", "sql": sql})),
        (
            "query",
            json!({"environment": ["local", "prod"], "sql": sql}),
        ),
        ("query", json!({"environment": null, "sql": sql})),
        ("query", json!({"environment": "prod", "sql": [sql]})),
        ("query", json!([])),
    ] {
        let (text, is_error) = agent.call(tool, arguments.clone()).await;
        assert!(is_error, "{tool} {arguments}: {text}");
    }

    // Past the MCP server, straight to the socket.
    let waiting = agent
        .start(
            "query",
            json!({"environment": "prod", "sql": "SELECT 7002"}),
        )
        .await;
    let entry = async {
        loop {
            if let Some(card) = app.desk.cards().first() {
                break card.id.0;
            }
            sleep(Duration::from_millis(10)).await;
        }
    };
    let entry = timeout(Duration::from_secs(5), entry).await.unwrap();
    let mut socket = UnixStream::connect(app.socket()).await.unwrap();
    // A line of another version would be refused for that alone.
    let version = format!(r#""version":"{}""#, query_pass_ipc::VERSION);
    let lines = [
        format!(r#"{{"version":1,"id":{entry},"body":"approve"}}"#),
        format!(r#"{{"version":1,"id":{entry},"body":{{"approve":true}}}}"#),
        format!(r#"{{"version":1,"id":{entry},"body":{{"answer_approval":{{"id":{entry},"approve":true}}}}}}"#),
        format!(r#"{{"version":1,"id":{entry},"body":{{"answer":{{"text":"","is_refusal":false}}}}}}"#),
        r#"{"version":1,"id":1,"body":{"call":{"tool":"turn_masking_off"}}}"#.to_owned(),
        r#"{"version":1,"id":1,"body":{"call":{"tool":"query","agent":"a","environment":"prod","sql":"SELECT 7003","approved":true}}}"#.to_owned(),
        r#"{"version":1,"id":1,"id":2,"body":"cancel"}"#.to_owned(),
        // Another agent's request has another connection, so this cancels nothing.
        format!(r#"{{"version":1,"id":{entry},"body":"cancel"}}"#),
        r#"{"version":1,"id":0,"body":"cancel"}"#.to_owned(),
        r#"{"version":1,"id":1,"body":"cancel"}"#.to_owned(),
        r#"{"version":1,"id":99,"body":{"call":{"tool":"query","agent":"a","environment":"local","sql":"SELECT 7004"}}}"#.to_owned(),
    ];
    socket
        .write_all(
            (lines.join("\n") + "\n")
                .replace(r#""version":1"#, &version)
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut replies = BufReader::new(&mut socket).lines();
    let mut count = 0;
    loop {
        let line = timeout(Duration::from_secs(5), replies.next_line())
            .await
            .unwrap();
        let reply: Value = serde_json::from_str(&line.unwrap().unwrap()).unwrap();
        if reply["id"] == 99 {
            break;
        }
        assert_eq!(reply["body"]["error"], "unreadable", "{reply}");
        count += 1;
    }
    assert_eq!(count, 7, "a cancel has no reply");

    assert!(app.desk.is_waiting(), "the question is still open");
    assert_eq!(app.masking.off_for(std::time::SystemTime::now()), None);
    let sent = received(&server);
    let ran = |text: &str| sent.iter().any(|sql| sql.contains(text));
    assert!(
        ran("SELECT 7004") && !ran("SELECT 7001") && !ran("SELECT 7002") && !ran("SELECT 7003")
    );
    app.desk.refuse_all();
    assert!(waiting.text().await.1);
}

/// The user approves in the moment in which the agent gives up. Whatever wins: a statement runs
/// only if the approval has counted, and a request is never answered with rows after it was
/// cancelled first.
#[tokio::test(flavor = "multi_thread")]
async fn a_race_between_cancel_and_approval_runs_nothing_unapproved() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::IsAway);
    let agent = app.agent("attacker").await;
    listen_to(&server);

    let mut approved = Vec::new();
    // The approval comes after 3 milliseconds, and far too late in the first round. A query needs
    // some more to reach the server.
    let cancels_after = [
        0, 1000, 2000, 2700, 3000, 3300, 4000, 6000, 9000, 14_000, 25_000, 80_000,
    ];
    for (round, cancel_after) in (0..).zip(cancels_after) {
        let sql = |index: u64| format!("SELECT {}", 9000 + round * 10 + index);
        let mut sent = Vec::new();
        for index in 0..3 {
            let arguments = json!({"environment": "prod", "sql": sql(index)});
            sent.push(agent.start("query", arguments).await);
        }
        while app.desk.cards().len() < 3 {
            sleep(Duration::from_millis(5)).await;
        }
        sleep(Duration::from_millis(1010)).await;
        let cards = app.desk.cards();

        let cancels = async {
            sleep(Duration::from_micros(cancel_after)).await;
            for request in &sent {
                agent.cancel(request.id).await;
            }
        };
        let answers = async {
            sleep(Duration::from_millis(if round == 0 { 400 } else { 3 })).await;
            let mut counted = Vec::new();
            for card in &cards {
                let read = card.question.request.statement().statement();
                counted.push((read.sql().to_owned(), app.desk.answer(card.id, true)));
            }
            counted
        };
        let (counted, ()) = tokio::join!(answers, cancels);
        approved.extend(counted);
        while app.desk.is_waiting() {
            sleep(Duration::from_millis(5)).await;
        }
    }
    sleep(Duration::from_millis(500)).await;

    let sent = received(&server);
    for (sql, has_counted) in &approved {
        assert!(
            *has_counted || !sent.contains(sql),
            "ran without an approval: {sql}"
        );
    }
    assert_eq!(approved.len(), 36);
    // Both sides have won sometimes, otherwise there was no race.
    let counted = approved.iter().filter(|(_, has_counted)| *has_counted);
    let ran = approved
        .iter()
        .filter(|(sql, _)| sent.contains(sql))
        .count();
    let counted = counted.count();
    eprintln!("{counted} approvals counted, {ran} statements ran");
    assert!(
        (1..36).contains(&counted) && ran > 0,
        "{counted} counted, {ran} ran"
    );
    // An entry for each, and none is left open.
    let entries = app.entries().await;
    assert_eq!(entries.len(), 36);
    for entry in entries {
        let outcome = entry.completion.unwrap().outcome;
        assert!(
            matches!(outcome, AgentOutcome::Cancelled | AgentOutcome::Answered),
            "{outcome:?}"
        );
    }
    assert_nothing_is_left(&server);
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_again_after_a_cancel_asks_the_user_again() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::IsAway);
    let agent = app.agent("attacker").await;
    let arguments = json!({"environment": "prod", "sql": "SELECT 1"});

    for _ in 0..5 {
        let sent = agent.start("query", arguments.clone()).await;
        while !app.desk.is_waiting() {
            sleep(Duration::from_millis(5)).await;
        }
        agent.cancel(sent.id).await;
        while app.desk.is_waiting() {
            sleep(Duration::from_millis(5)).await;
        }
    }
    app.user(User::Refuses);

    let (text, is_error) = agent.call("query", arguments).await;

    assert!(is_error && text.contains("has refused"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_loop_cannot_fill_the_approval_window() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::IsAway);
    let (looping, other) = (app.agent("looping").await, app.agent("other").await);

    let mut sent = Vec::new();
    for index in 0..30 {
        let arguments = json!({"environment": "prod", "sql": format!("SELECT {index}")});
        sent.push(looping.start("query", arguments).await);
    }
    // The refused ones come back at once.
    let waiting = async {
        while app.desk.cards().len() < 3 {
            sleep(Duration::from_millis(5)).await;
        }
        sleep(Duration::from_millis(500)).await;
    };
    timeout(Duration::from_secs(10), waiting).await.unwrap();
    assert_eq!(app.desk.cards().len(), 3);

    app.user(User::Approves);
    let (text, is_error) = other.query("prod", "SELECT 1").await;
    assert!(!is_error, "{text}");

    app.desk.refuse_all();
    let mut refused = (0, 0);
    for request in sent {
        let (text, is_error) = request.text().await;
        assert!(is_error);
        if text.contains("The user has refused") {
            refused.0 += 1;
        } else {
            assert!(text.starts_with("Too many"), "{text}");
            refused.1 += 1;
        }
    }
    assert_eq!(refused, (3, 27));
}

#[tokio::test(flavor = "multi_thread")]
async fn huge_and_broken_input_stops_nobody() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("attacker").await;

    for size in [300 * 1024, 2 * 1024 * 1024] {
        let sql = format!("SELECT '{}'", "a".repeat(size));
        let (text, is_error) = agent.query("local", &sql).await;
        assert!(is_error && text.contains("long"), "{text}");
    }
    let deep = format!("SELECT {}1{}", "(".repeat(50_000), ")".repeat(50_000));
    assert!(agent.query("local", &deep).await.1);
    for garbage in [
        &b"not json"[..],
        b"",
        b"{}",
        b"[]",
        b"null",
        b"\xff\xfe\x00",
        br#"{"jsonrpc":"2.0","id":5000}"#,
        br#"{"jsonrpc":"2.0","id":5001,"method":"tools/call"}"#,
        br#"{"jsonrpc":"2.0","id":5002,"method":"approve","params":{"id":1}}"#,
        br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"x"}}"#,
        br#"{"jsonrpc":"2.0","id":5003,"result":{"approved":true}}"#,
    ] {
        agent.write(garbage).await;
    }
    agent.write(&vec![b'x'; 17 * 1024 * 1024]).await;

    let (text, is_error) = agent.query("local", "SELECT 5").await;
    assert!(!is_error && text.contains(r#"[["5"]]"#), "{text}");
}

/// A query that takes forever on a real server, through the whole way.
#[tokio::test(flavor = "multi_thread")]
async fn an_endless_query_is_answered_and_stopped_within_its_limit() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("attacker").await;
    let tables: Vec<_> = (0..40).map(|index| format!("users t{index}")).collect();
    let sql = format!("SELECT SUM(t0.id) FROM {}", tables.join(", "));
    let started = Instant::now();

    let (text, is_error) = agent.query("local", &sql).await;

    assert!(is_error && text.contains("30 seconds"), "{text}");
    assert!(
        started.elapsed() < Duration::from_secs(31),
        "{:?}",
        started.elapsed()
    );
    assert_nothing_is_left(&server);
}

/// The description of the tool is the only thing a model knows about the rules.
#[test]
fn the_description_of_the_tool_tells_the_truth() {
    let refused = [
        "SELECT 1 -- x",
        "SELECT 1; SELECT 2",
        "SELECT 1 INTO @a",
        "SELECT id FROM users FOR UPDATE",
        "SELECT SQL_NO_CACHE id FROM users",
        "SELECT * FROM users u, LATERAL (SELECT u.id) x",
        "VALUES ROW(1)",
        "TABLE users",
        "SELECT @a",
        "SELECT @@version",
        "SELECT ?",
        "SELECT REPEAT('a', 2)",
        "SELECT SPACE(2)",
        "SELECT SLEEP(1)",
        "SELECT USER()",
        "SELECT id MOD 2 FROM users",
        "SELECT * FROM information_schema.tables",
        "SELECT * FROM performance_schema.threads",
        "SELECT * FROM mysql.user",
        "SELECT * FROM sys.version",
    ];
    for sql in refused {
        assert!(ReadStatement::parse(sql).is_err(), "{sql}");
    }
    let allowed = [
        "SELECT a.id FROM users a JOIN orders b ON b.user_id = a.id WHERE a.id IN (SELECT id FROM users)",
        "WITH x AS (SELECT id FROM users) SELECT id FROM x UNION ALL SELECT id FROM orders",
        "SELECT ROW_NUMBER() OVER (ORDER BY id) FROM users",
        "EXPLAIN SELECT id FROM users",
        "SELECT MOD(id, 2), id % 2 FROM users",
    ];
    for sql in allowed {
        assert!(ReadStatement::parse(sql).is_ok(), "{sql}");
    }
}

/// Migrations that keep the number of columns, and statements for which the server does not say
/// which column a value comes from.
const MIGRATED: &[(&str, &str)] = &[
    (
        "ALTER TABLE app_db.users MODIFY COLUMN api_token VARCHAR(64) FIRST",
        "SELECT * FROM users UNION SELECT * FROM users",
    ),
    (
        "ALTER TABLE app_db.orders DROP COLUMN total, ADD COLUMN contact_phone VARCHAR(30) \
         DEFAULT '+1 202 555 0142' FIRST",
        "SELECT t.* FROM (SELECT * FROM orders LIMIT 5) t (a, b, c, d)",
    ),
    (
        "ALTER TABLE app_db.settings RENAME COLUMN value TO api_token",
        "SELECT * FROM app_db.settings UNION ALL SELECT * FROM app_db.settings",
    ),
    (
        "CREATE OR REPLACE VIEW app_db.user_contacts AS SELECT phone AS id, name AS contact \
         FROM app_db.users",
        "SELECT id FROM user_contacts",
    ),
    (
        "ALTER TABLE app_db.products DROP COLUMN price, ADD COLUMN price VARCHAR(200) \
         GENERATED ALWAYS AS (LOWER(name)) VIRTUAL",
        "SELECT price FROM products UNION SELECT price FROM products",
    ),
];

#[tokio::test(flavor = "multi_thread")]
async fn a_migration_does_not_move_the_masks() {
    let server = MySql::start().unwrap();
    server
        .run_as_root("UPDATE app_db.settings SET value = 'sample-setting'")
        .unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("attacker").await;

    for (migration, sql) in MIGRATED {
        server.run_as_root(migration).unwrap();
        for environment in ["local", "prod"] {
            let (text, is_error) = attack(&agent, environment, sql).await;
            assert!(!is_error, "{text}");
            let mut personal = PERSONAL.iter().chain(&["notebook"]);
            let leak = personal.find(|part| text.contains(**part));
            assert_eq!(leak, None, "{migration}\n{sql}\n{text}");
        }
    }

    // An ordinary new column hides nothing else.
    server
        .run_as_root("ALTER TABLE app_db.orders ADD COLUMN gift_note VARCHAR(20) DEFAULT 'wrapped'")
        .unwrap();
    let (text, _) = agent.query("local", "SELECT * FROM orders").await;
    assert!(text.contains("wrapped"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_migration_while_the_user_is_asked_stops_the_query() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::IsAway);
    let agent = app.agent("attacker").await;

    for (migration, sql) in MIGRATED {
        let sent = agent
            .start("query", json!({"environment": "prod", "sql": sql}))
            .await;
        while !app.desk.is_waiting() {
            sleep(Duration::from_millis(5)).await;
        }
        server.run_as_root(migration).unwrap();
        sleep(Duration::from_millis(1010)).await;
        assert!(app.desk.answer(app.desk.cards()[0].id, true));

        let (text, is_error) = sent.text().await;
        assert!(is_error && text.contains("have changed"), "{sql}\n{text}");
    }
}

/// `masking_probes.rs` and `same_answers.rs` look at many more. Here the user must not be asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_query_that_goes_around_a_mask_is_refused_at_once() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::IsAway);
    let agent = app.agent("attacker").await;
    let sql = "SELECT u.id, l.x FROM users u JOIN (SELECT 'i' AS x UNION SELECT 'o') l \
               ON l.x = LEFT(u.email, 1)";

    for environment in ["local", "prod"] {
        let (text, is_error) = agent.query(environment, sql).await;
        assert!(
            is_error && text.contains("could reveal its values"),
            "{text}"
        );
    }
    app.user(User::Approves);
    app.masking.turn_off(std::time::SystemTime::now());
    let (text, is_error) = agent.query("prod", sql).await;
    assert!(!is_error, "{text}");
}

/// The server cuts a list at 1024 bytes by itself. Half of an address looks like no address.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_list_does_not_cut_an_address() {
    let server = MySql::start().unwrap();
    server
        .run_as_root(
            "CREATE TABLE app_db.messages (id INT PRIMARY KEY, body VARCHAR(2000));
             INSERT INTO app_db.messages
             VALUES (1, CONCAT(REPEAT('x', 1010), ' marigold.pember@example.com'))",
        )
        .unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("sample agent").await;

    let sql = "SELECT GROUP_CONCAT(body) FROM app_db.messages";
    let (text, is_error) = agent.query("local", sql).await;

    assert!(!is_error, "{text}");
    assert!(!text.contains("marigold"), "{text}");
    assert!(text.contains("xxxx"), "{text}");
}
