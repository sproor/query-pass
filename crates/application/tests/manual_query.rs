//! What runs at once, what waits for the user, and what a confirmation really runs.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

mod common;

use std::{
    sync::Mutex,
    time::{Duration, SystemTime},
};

use query_pass_application::{
    connections::Connections,
    manual_query::{
        ConfirmError, Confirmation, ConfirmationId, ConfirmationReason, Finished, ManualQueries,
        NoTarget, Prepared, Recheck, Request, RunError, Why,
    },
    structure::structure,
};
use query_pass_domain::{
    history::{HistoryEntry, Outcome, SavedEntry},
    ports::{
        Answer, Clock, ExecuteError, HistoryStore, Page, RunAs, RunId, StoreError, UserExecutor,
        UserStatement,
    },
    profile::{Connection, ConnectionSettings, Environment, ProfileId, Secret, Tls},
    result::Value,
    schema::{Catalog, Database, ServerInfo, Table, TableNames, View},
    statement::{
        Right::{self, Create, Delete, Drop, Insert, Select, Update},
        StatementError, Warning,
    },
};

use common::{Memory, column, table};

impl HistoryStore for &Memory {
    async fn add_to_history(&self, entry: &HistoryEntry) -> Result<(), StoreError> {
        if self.get().disk_is_full {
            return Err(common::disk_error());
        }
        self.get().history.push(entry.clone());
        Ok(())
    }

    async fn history(
        &self,
        _text: &str,
        _before: Option<i64>,
        _limit: usize,
    ) -> Result<Vec<SavedEntry>, StoreError> {
        Ok(Vec::new())
    }
}

/// Writes down what would have reached a server.
#[derive(Default)]
struct Executor {
    received: Mutex<Vec<UserStatement>>,
    closed: Mutex<Vec<String>>,
    /// The next answer. Otherwise one row comes back.
    answer: Mutex<Option<Result<Answer, ExecuteError>>>,
}

impl Executor {
    fn answers(&self, answer: Result<Answer, ExecuteError>) {
        *self.answer.lock().unwrap() = Some(answer);
    }

    /// Text, connection and database of everything that ran.
    fn received(&self) -> Vec<(String, String, Option<String>)> {
        let received = self.received.lock().unwrap();
        let received = received.iter();
        received
            .map(|s| {
                (
                    s.sql.clone(),
                    s.connection.id().0.clone(),
                    s.database.clone(),
                )
            })
            .collect()
    }

    fn run_as(&self) -> Vec<RunAs> {
        let received = self.received.lock().unwrap();
        received.iter().map(|statement| statement.run_as).collect()
    }
}

fn one_row() -> Page {
    Page {
        rows: vec![vec![Value::Text("1".to_owned())]],
        has_more: true,
    }
}

impl UserExecutor for &Executor {
    async fn run(&self, _run: &RunId, statement: UserStatement) -> Result<Answer, ExecuteError> {
        self.received.lock().unwrap().push(statement);
        let answer = self.answer.lock().unwrap().take();
        answer.unwrap_or_else(|| {
            Ok(Answer::Rows {
                columns: Vec::new(),
                page: one_row(),
                left_out: false,
            })
        })
    }

    async fn more(&self, _run: &RunId) -> Result<Page, ExecuteError> {
        Ok(one_row())
    }

    fn stop(&self, run: &RunId) {
        self.closed.lock().unwrap().push(format!("stop {run}"));
    }

    fn close(&self, run: &RunId) {
        self.closed.lock().unwrap().push(format!("close {run}"));
    }
}

struct Time(Mutex<SystemTime>);

impl Default for Time {
    fn default() -> Self {
        Self(Mutex::new(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1000),
        ))
    }
}

impl Time {
    fn passes(&self, seconds: u64) {
        *self.0.lock().unwrap() += Duration::from_secs(seconds);
    }

    fn goes_back(&self, seconds: u64) {
        *self.0.lock().unwrap() -= Duration::from_secs(seconds);
    }
}

impl Clock for &Time {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }

    async fn sleep(&self, _time: Duration) {
        std::future::pending().await
    }
}

#[derive(Default)]
struct World {
    memory: Memory,
    executor: Executor,
    time: Time,
}

type Queries<'a> =
    ManualQueries<&'a Memory, &'a Memory, &'a Memory, &'a Memory, &'a Executor, &'a Time>;

const ALL: &[Right] = &[Select, Insert, Update];

fn database(name: &str, tables: Vec<Table>) -> Database {
    Database {
        name: name.to_owned(),
        rights: [Create].into(),
        tables,
    }
}

fn server(read_only: bool, databases: Vec<Database>) -> Catalog {
    Catalog {
        table_names: TableNames::CaseSensitive,
        read_only,
        server: ServerInfo::default(),
        databases,
    }
}

fn users(rights: &[Right]) -> Table {
    let columns = vec![column("id", rights), column("name", rights)];
    table("users", columns, &[Delete, Drop])
}

fn settings(id: &str, environment: Environment) -> ConnectionSettings {
    ConnectionSettings {
        id: ProfileId(id.to_owned()),
        name: format!("Connection {id}"),
        environment,
        host: "127.0.0.1".to_owned(),
        port: 3307,
        user: "app_user".to_owned(),
        tunnel: None,
        tls: Tls::Off,
        available_to_agents: false,
    }
}

impl World {
    fn with(self, id: &str, environment: Environment, catalog: Option<Catalog>) -> Self {
        {
            let mut outside = self.memory.get();
            let connection = Connection::new(settings(id, environment)).unwrap();
            outside.connections.push(connection);
            if let Some(catalog) = catalog {
                outside.catalogs.insert(id.to_owned(), catalog);
            }
            let password = Secret::new("one".to_owned());
            outside.passwords.insert(id.to_owned(), password);
        }
        self
    }

    /// A server that accepts changes and a read-only copy of it, both in `Prod` and `Local`.
    fn usual() -> Self {
        let tables = || vec![database("app_db", vec![users(ALL)])];
        Self::default()
            .with("main", Environment::Prod, Some(server(false, tables())))
            .with("copy", Environment::Prod, Some(server(true, tables())))
            .with("local", Environment::Local, Some(server(false, tables())))
    }

    fn queries(&self) -> Queries<'_> {
        let connections = Connections {
            store: &self.memory,
            secrets: &self.memory,
            rights: &self.memory,
            tunnels: &self.memory,
        };
        ManualQueries::new(connections, &self.executor, &self.time)
    }

    fn history(&self) -> Vec<(String, Outcome)> {
        let outside = self.memory.get();
        let entries = outside.history.iter();
        entries
            .map(|entry| (entry.sql.clone(), entry.outcome.clone()))
            .collect()
    }
}

fn request(sql: &str) -> Request {
    Request {
        run: run_id("run"),
        text: sql.to_owned(),
        cursor: 0,
        selection: None,
        environment: Environment::Prod,
        profile: None,
        database: None,
    }
}

fn picked(sql: &str, profile: &str) -> Request {
    Request {
        profile: Some(ProfileId(profile.to_owned())),
        ..request(sql)
    }
}

fn run_id(id: &str) -> RunId {
    RunId(id.to_owned())
}

fn finished(prepared: Prepared) -> Finished {
    match prepared {
        Prepared::Finished(finished) => finished,
        other => panic!("did not run: {other:?}"),
    }
}

fn confirmation(prepared: Prepared) -> Confirmation {
    match prepared {
        Prepared::Confirm(confirmation) => confirmation,
        other => panic!("no confirmation: {other:?}"),
    }
}

fn access_denied() -> ExecuteError {
    ExecuteError::Server {
        code: 1142,
        message: "SELECT command denied".to_owned(),
    }
}

#[tokio::test]
async fn a_plain_read_runs_at_once() {
    let world = World::usual();
    let queries = world.queries();

    let prepared = queries.prepare(request("SELECT id FROM users;")).await;

    let finished = finished(prepared.unwrap());
    assert_eq!(finished.target.connection.id().0, "copy");
    assert_eq!(finished.target.why, Why::ReadOnlyServer);
    assert!(finished.target.server_is_read_only);
    assert!(finished.result.is_ok());
    let app_db = Some("app_db".to_owned());
    assert_eq!(
        world.executor.received(),
        [("SELECT id FROM users".to_owned(), "copy".to_owned(), app_db)]
    );
    assert_eq!(world.executor.run_as(), [RunAs::Read]);
    assert!(!queries.is_busy());
}

#[tokio::test]
async fn nothing_but_a_plain_read_reaches_the_server_without_a_confirmation() {
    for environment in [Environment::Prod, Environment::Local] {
        for profile in [None, Some("main"), Some("local")] {
            let world = World::usual();
            for sql in [
                "UPDATE users SET name = 'x' WHERE id = 1",
                "DELETE FROM users",
                "INSERT INTO users (id) VALUES (3)",
                "DROP TABLE users",
                "CREATE TABLE app_db.fresh (id INT)",
                "CALL app_db.clean_up()",
                "SELECT touch(id) FROM users",
                "SELECT @x := id FROM users",
                "SELECT id FROM users FOR UPDATE",
                "SELECT id FROM users INTO OUTFILE '/tmp/x'",
                "EXPLAIN ANALYZE SELECT id FROM users",
                "SELECT id FROM users LOCK IN SHARE MODE",
                "/*!50000 DELETE FROM users */",
                "SELECT 1; DELETE FROM users",
                "SET GLOBAL read_only = OFF",
                "COMMIT",
            ] {
                let request = Request {
                    environment,
                    profile: profile.map(|id| ProfileId(id.to_owned())),
                    selection: Some(0..sql.len()),
                    ..request(sql)
                };
                let prepared = world.queries().prepare(request).await.unwrap();
                assert!(!matches!(prepared, Prepared::Finished(_)), "{sql}");
            }
            assert_eq!(world.executor.received(), []);
        }
    }
}

#[tokio::test]
async fn a_confirmation_shows_everything_and_runs_exactly_that() {
    let world = World::usual();
    let queries = world.queries();
    let text = "SELECT 1; DELETE FROM users; SELECT 2";

    let prepared = queries
        .prepare(Request {
            cursor: 15,
            ..request(text)
        })
        .await;
    let shown = confirmation(prepared.unwrap());

    assert_eq!(shown.sql, "DELETE FROM users");
    assert_eq!(shown.reason, ConfirmationReason::Change);
    assert_eq!(shown.warnings, [Warning::NoWhere]);
    assert_eq!(shown.target.connection.id().0, "main");
    assert_eq!(shown.target.why, Why::OnlyOne);
    assert_eq!(shown.target.database.as_deref(), Some("app_db"));
    assert_eq!(world.executor.received(), []);

    let done = queries.confirm(shown.id, &run_id("b")).await.unwrap();

    assert_eq!((&done.sql, &done.target), (&shown.sql, &shown.target));
    let app_db = Some("app_db".to_owned());
    assert_eq!(
        world.executor.received(),
        [("DELETE FROM users".to_owned(), "main".to_owned(), app_db)]
    );
    assert_eq!(world.executor.run_as(), [RunAs::Change]);
}

#[tokio::test]
async fn a_confirmation_works_once() {
    let world = World::usual();
    let queries = world.queries();
    let prepared = queries.prepare(request("DELETE FROM users")).await;
    let id = confirmation(prepared.unwrap()).id;

    // Also when both calls come at the same time.
    let (first, second) = (run_id("a"), run_id("b"));
    let answers = tokio::join!(queries.confirm(id, &first), queries.confirm(id, &second));
    let third = queries.confirm(id, &run_id("c")).await;

    assert!(answers.0.is_ok());
    assert_eq!(answers.1, Err(ConfirmError::Gone));
    assert_eq!(third, Err(ConfirmError::Gone));
    assert_eq!(world.executor.received().len(), 1);
    assert_eq!(world.history().len(), 1);
}

#[tokio::test]
async fn a_failed_change_needs_a_new_confirmation() {
    let world = World::usual();
    let queries = world.queries();
    let prepared = queries.prepare(request("DELETE FROM users")).await;
    let id = confirmation(prepared.unwrap()).id;
    world.executor.answers(Err(ExecuteError::Unknown));

    let done = queries.confirm(id, &run_id("a")).await.unwrap();

    assert_eq!(done.result, Err(RunError::Execute(ExecuteError::Unknown)));
    let again = queries.confirm(id, &run_id("b")).await;
    assert_eq!(again, Err(ConfirmError::Gone));
    assert_eq!(world.executor.received().len(), 1);
    assert_eq!(world.history()[0].1, Outcome::Unknown);
}

#[tokio::test]
async fn a_later_request_does_not_touch_an_earlier_confirmation() {
    let world = World::usual();
    let queries = world.queries();
    let first = queries.prepare(request("DELETE FROM users WHERE id = 1"));
    let first = confirmation(first.await.unwrap());

    // The same run id, another text, another connection and another database.
    let other = Request {
        environment: Environment::Local,
        database: Some("app_db".to_owned()),
        ..picked("DELETE FROM users", "local")
    };
    let other = confirmation(queries.prepare(other).await.unwrap());
    assert_ne!(first.id, other.id);
    queries.confirm(first.id, &run_id("run")).await.unwrap();

    let (sql, connection, _) = world.executor.received().remove(0);
    assert_eq!(
        (sql.as_str(), connection.as_str()),
        ("DELETE FROM users WHERE id = 1", "main")
    );
}

#[tokio::test]
async fn an_invented_or_rejected_confirmation_runs_nothing() {
    let world = World::usual();
    let queries = world.queries();
    let prepared = queries.prepare(request("DELETE FROM users")).await;
    let id = confirmation(prepared.unwrap()).id;
    queries.reject(id);

    for id in [id, ConfirmationId(0), ConfirmationId(id.0 + 1)] {
        let refused = queries.confirm(id, &run_id("a")).await;
        assert_eq!(refused, Err(ConfirmError::Gone));
    }
    assert_eq!(world.executor.received(), []);
}

#[tokio::test]
async fn a_confirmation_expires_after_five_minutes() {
    let world = World::usual();
    let queries = world.queries();

    for (seconds, is_valid) in [(299, true), (300, false), (30_000, false)] {
        let prepared = queries.prepare(request("DELETE FROM users")).await;
        let id = confirmation(prepared.unwrap()).id;
        world.time.passes(seconds);
        let answer = queries.confirm(id, &run_id("a")).await;
        assert_eq!(answer.is_ok(), is_valid, "{seconds}");
    }
    let prepared = queries.prepare(request("DELETE FROM users")).await;
    let id = confirmation(prepared.unwrap()).id;
    world.time.goes_back(60);
    let answer = queries.confirm(id, &run_id("a")).await;
    assert_eq!(answer, Err(ConfirmError::Gone));
    assert_eq!(world.executor.received().len(), 1);
}

#[tokio::test]
async fn a_changed_connection_makes_its_confirmations_useless() {
    let world = World::usual();
    let queries = world.queries();
    let prepared = queries.prepare(request("DELETE FROM users")).await;
    let id = confirmation(prepared.unwrap()).id;
    let mut moved = settings("main", Environment::Prod);
    moved.host = "db.example.com".to_owned();
    world.memory.get().connections[0] = Connection::new(moved).unwrap();

    let refused = queries.confirm(id, &run_id("a")).await;

    assert_eq!(refused, Err(ConfirmError::ConnectionChanged));
    assert_eq!(world.executor.received(), []);
}

#[tokio::test]
async fn an_unproven_read_runs_on_the_read_only_server_after_a_confirmation() {
    let world = World::usual();
    let queries = world.queries();

    let prepared = queries.prepare(request("SELECT touch(id) FROM users"));
    let shown = confirmation(prepared.await.unwrap());

    let reason = StatementError::UnknownFunction("touch".to_owned());
    assert_eq!(shown.reason, ConfirmationReason::UnprovenRead(reason));
    assert!(shown.target.server_is_read_only);
    queries.confirm(shown.id, &run_id("a")).await.unwrap();
    assert_eq!(world.executor.received()[0].1, "copy");
    assert_eq!(world.executor.run_as(), [RunAs::UnprovenRead]);
}

#[tokio::test]
async fn the_plan_of_a_change_runs_at_once_where_the_change_could() {
    let world = World::usual();
    let queries = world.queries();

    for (sql, connection) in [
        ("EXPLAIN DELETE FROM users", "main"),
        ("EXPLAIN SELECT id FROM users", "copy"),
    ] {
        let prepared = queries.prepare(request(sql)).await;
        let target = finished(prepared.unwrap()).target;
        assert_eq!(target.connection.id().0, connection, "{sql}");
    }
}

#[tokio::test]
async fn a_view_that_calls_a_function_needs_a_confirmation() {
    let mut view = table("report", vec![column("id", ALL)], &[]);
    view.view = Some(View {
        definition: Some("select `app_db`.`touch`(1) AS `id`".to_owned()),
    });
    let catalog = server(false, vec![database("app_db", vec![view])]);
    let world = World::default().with("main", Environment::Prod, Some(catalog));

    let queries = world.queries();
    let prepared = queries.prepare(request("SELECT id FROM report"));

    let shown = confirmation(prepared.await.unwrap());
    assert!(matches!(shown.reason, ConfirmationReason::UnprovenRead(_)));
}

#[tokio::test]
async fn the_app_asks_for_the_database_and_uses_the_answer() {
    let tables = || vec![users(ALL)];
    let databases = vec![database("app_db", tables()), database("other_db", tables())];
    let world = World::default().with("main", Environment::Prod, Some(server(false, databases)));
    let queries = world.queries();
    let both = NoTarget::ChooseDatabase(vec!["app_db".to_owned(), "other_db".to_owned()]);

    for asked in [
        request("SELECT id FROM users"),
        request("DELETE FROM users"),
        picked("SELECT id FROM users", "main"),
        picked("SELECT id FROM users LOCK IN SHARE MODE", "main"),
        // The table may be newer than the last check.
        picked("SELECT id FROM brand_new", "main"),
        picked("CREATE TABLE brand_new (id INT)", "main"),
    ] {
        let sql = asked.text.clone();
        let prepared = queries.prepare(asked).await.unwrap();
        assert_eq!(prepared, Prepared::NoTarget(both.clone()), "{sql}");
    }

    let answered = Request {
        database: Some("other_db".to_owned()),
        ..request("DELETE FROM users WHERE id = 1")
    };
    let shown = confirmation(queries.prepare(answered).await.unwrap());
    assert_eq!(shown.target.database.as_deref(), Some("other_db"));
    queries.confirm(shown.id, &run_id("a")).await.unwrap();
    assert_eq!(world.executor.received()[0].2.as_deref(), Some("other_db"));
}

#[tokio::test]
async fn a_statement_about_a_database_gets_one() {
    let one = |name: &str| server(false, vec![database(name, vec![users(ALL)])]);
    let world = World::default()
        .with("first", Environment::Prod, Some(one("app_db")))
        .with("second", Environment::Prod, Some(one("other_db")));
    let queries = world.queries();

    for (asked, databases) in [
        (request("SHOW TABLES"), vec!["app_db", "other_db"]),
        (picked("SHOW TABLES", "second"), vec!["other_db"]),
    ] {
        let prepared = queries.prepare(asked).await.unwrap();
        let databases = databases.into_iter().map(str::to_owned).collect();
        let choose = NoTarget::ChooseDatabase(databases);
        assert_eq!(prepared, Prepared::NoTarget(choose));
    }
    assert_eq!(world.executor.received(), []);

    let answered = Request {
        database: Some("other_db".to_owned()),
        ..request("SHOW TABLES")
    };
    for asked in [answered, request("SHOW TABLES FROM other_db")] {
        let target = finished(queries.prepare(asked).await.unwrap()).target;
        assert_eq!(target.connection.id().0, "second");
    }
}

#[tokio::test]
async fn a_routine_is_confirmed_as_a_whole_with_a_warning() {
    let world = World::usual();
    let queries = world.queries();
    let sql = "CREATE PROCEDURE clean() BEGIN START TRANSACTION; DELETE FROM users; COMMIT; END";

    // The cursor stands inside of the body.
    let asked = Request {
        cursor: 60,
        ..picked(sql, "main")
    };
    let shown = confirmation(queries.prepare(asked).await.unwrap());

    assert_eq!(shown.sql, sql);
    assert_eq!(shown.warnings, [Warning::Routine]);
}

#[tokio::test]
async fn the_user_learns_what_is_missing_where() {
    let read_only = server(true, vec![database("app_db", vec![users(ALL)])]);
    let reads = server(false, vec![database("app_db", vec![users(&[Select])])]);
    let world = World::default()
        .with("copy", Environment::Prod, Some(read_only))
        .with("reader", Environment::Prod, Some(reads))
        .with("new", Environment::Prod, None);
    let queries = world.queries();

    let prepared = queries
        .prepare(request("UPDATE users SET name = 'x' WHERE id = 1"))
        .await;
    let Prepared::NoTarget(NoTarget::NotCovered { missing, unchecked }) = prepared.unwrap() else {
        panic!("a connection was found")
    };
    let missing: Vec<_> = missing
        .iter()
        .map(|missing| {
            let needs = missing.needs.iter().map(|need| need.right);
            let needs: Vec<_> = needs.collect();
            (missing.name.as_str(), missing.server_is_read_only, needs)
        })
        .collect();
    assert_eq!(
        missing,
        [
            ("Connection copy", true, vec![]),
            ("Connection reader", false, vec![Update]),
        ]
    );
    assert_eq!(unchecked, ["Connection new"]);

    let prepared = queries.prepare(request("SELECT 1 FROM app_db.missing"));
    let Prepared::NoTarget(NoTarget::UnknownTables { tables, .. }) = prepared.await.unwrap() else {
        panic!("the table was found")
    };
    assert_eq!(tables[0].to_string(), "app_db.missing");

    let nothing = Request {
        environment: Environment::Local,
        ..request("SELECT 1")
    };
    let prepared = queries.prepare(nothing).await.unwrap();
    let empty = NoTarget::NotCovered {
        missing: vec![],
        unchecked: vec![],
    };
    assert_eq!(prepared, Prepared::NoTarget(empty));
}

#[tokio::test]
async fn an_unreadable_statement_needs_a_picked_connection_and_a_confirmation() {
    let world = World::usual();
    let queries = world.queries();
    let sql = "SELECT id FROM users LOCK IN SHARE MODE";

    let prepared = queries.prepare(request(sql)).await.unwrap();
    assert!(
        matches!(prepared, Prepared::NoTarget(NoTarget::PickProfile(Some(_)))),
        "{prepared:?}"
    );
    let prepared = queries.prepare(request("CALL app_db.clean_up()")).await;
    assert_eq!(
        prepared,
        Ok(Prepared::NoTarget(NoTarget::PickProfile(None)))
    );

    let shown = confirmation(queries.prepare(picked(sql, "main")).await.unwrap());
    assert!(matches!(shown.reason, ConfirmationReason::Unreadable(_)));
    assert_eq!(shown.target.why, Why::PickedByHand);
    assert_eq!(shown.target.database.as_deref(), Some("app_db"));
    queries.confirm(shown.id, &run_id("a")).await.unwrap();
    assert_eq!(world.executor.run_as(), [RunAs::Change]);
}

#[tokio::test]
async fn a_picked_connection_is_used_whatever_is_remembered_about_it() {
    let world = World::usual().with("new", Environment::Prod, None);
    let queries = world.queries();

    let prepared = queries.prepare(picked("SELECT id FROM users", "main"));
    assert_eq!(
        finished(prepared.await.unwrap()).target.why,
        Why::PickedByHand
    );
    // Nothing is known about this server, so the table could be a view that changes data.
    let prepared = queries.prepare(picked("SELECT id FROM app_db.unseen", "new"));
    let Prepared::Confirm(confirmation) = prepared.await.unwrap() else {
        panic!("no confirmation");
    };
    let reason = StatementError::UnknownTable("app_db.unseen".to_owned());
    assert_eq!(
        confirmation.reason,
        ConfirmationReason::UnprovenRead(reason)
    );
    let run = RunId("confirm".to_owned());
    queries.confirm(confirmation.id, &run).await.unwrap();

    let received = world.executor.received();
    assert_eq!(
        (received[0].1.as_str(), received[1].1.as_str()),
        ("main", "new")
    );
    // One of the other environment is never used, also if the window asks for it.
    let prepared = queries.prepare(picked("SELECT id FROM users", "local"));
    assert_eq!(
        prepared.await,
        Ok(Prepared::NoTarget(NoTarget::ProfileGone))
    );
}

#[tokio::test]
async fn the_reason_for_a_connection_is_told() {
    let tables = |rights| vec![database("app_db", vec![users(rights)])];
    let mut partly = server(false, tables(ALL));
    partly.databases[0].tables[0].has_hidden_columns = true;
    let whole = || server(false, tables(ALL));
    for (first, second, read, change) in [
        (whole(), whole(), Why::FirstInList, Why::FirstInList),
        (
            whole(),
            server(true, tables(ALL)),
            Why::ReadOnlyServer,
            Why::OnlyOne,
        ),
        (
            server(true, tables(ALL)),
            whole(),
            Why::ReadOnlyServer,
            Why::OnlyOne,
        ),
        (partly, whole(), Why::SeesMoreColumns, Why::SeesMoreColumns),
    ] {
        let world = World::default()
            .with("a", Environment::Prod, Some(first))
            .with("b", Environment::Prod, Some(second));
        let queries = world.queries();
        let prepared = queries.prepare(request("SELECT id FROM users"));
        assert_eq!(finished(prepared.await.unwrap()).target.why, read);
        let prepared = queries.prepare(request("UPDATE users SET name = 'x' WHERE id = 1"));
        assert_eq!(confirmation(prepared.await.unwrap()).target.why, change);
    }
}

#[tokio::test]
async fn the_history_tells_how_each_run_ended() {
    let world = World::usual();
    let queries = world.queries();
    let failed = || ExecuteError::Server {
        code: 1054,
        message: "Unknown column".to_owned(),
    };

    for answer in [
        Err(failed()),
        Err(ExecuteError::Stopped),
        Err(ExecuteError::Unknown),
    ] {
        world.executor.answers(answer);
        let prepared = queries.prepare(request("SELECT id FROM users")).await;
        finished(prepared.unwrap());
    }
    // Neither of these has run.
    queries.prepare(request("DELETE FROM users")).await.unwrap();
    queries
        .prepare(request("SELECT 1 FROM missing"))
        .await
        .unwrap();

    let outcomes: Vec<_> = world.history().into_iter().map(|entry| entry.1).collect();
    let failed = Outcome::Failed(failed().to_string());
    assert_eq!(outcomes, [failed, Outcome::Cancelled, Outcome::Unknown]);
    let outside = world.memory.get();
    assert_eq!(outside.history[0].at, 1_000_000);
    assert_eq!(outside.history[0].profile_name, "Connection copy");
}

#[tokio::test]
async fn a_full_disk_does_not_hide_the_result() {
    let world = World::usual();
    world.memory.get().disk_is_full = true;

    let queries = world.queries();
    let prepared = queries.prepare(request("SELECT id FROM users"));

    assert!(finished(prepared.await.unwrap()).result.is_ok());
}

#[tokio::test]
async fn a_refused_access_checks_the_rights_again() {
    let world = World::usual();
    let queries = world.queries();
    let old = world.memory.get().catalogs["copy"].clone();
    let fewer = server(true, vec![]);

    for (found, expected) in [
        (Some(old), Recheck::Same),
        (Some(fewer.clone()), Recheck::Changed),
    ] {
        world.memory.get().server = found;
        world.executor.answers(Err(access_denied()));
        let prepared = queries.prepare(request("SELECT id FROM users")).await;
        assert_eq!(finished(prepared.unwrap()).recheck, Some(expected));
    }
    assert_eq!(world.memory.get().catalogs["copy"], fewer);
    // The new rights already count for the next query.
    world.memory.get().server = None;
    world.executor.answers(Err(access_denied()));
    let prepared = queries.prepare(request("SELECT id FROM users")).await;
    let finished = finished(prepared.unwrap());
    assert_eq!(finished.target.connection.id().0, "main");
    assert_eq!(finished.recheck, Some(Recheck::Failed));
}

#[tokio::test]
async fn a_connection_without_a_password_says_so() {
    let world = World::usual();
    world.memory.get().passwords.clear();

    let queries = world.queries();
    let prepared = queries.prepare(request("SELECT id FROM users"));

    let result = finished(prepared.await.unwrap()).result;
    assert_eq!(result, Err(RunError::NoPassword));
    assert_eq!(world.executor.received(), []);
}

#[tokio::test]
async fn loaded_rows_stay_until_the_result_is_closed() {
    let world = World::usual();
    let queries = world.queries();
    let run = run_id("run");
    queries
        .prepare(request("SELECT id FROM users"))
        .await
        .unwrap();

    queries.more(&run).await.unwrap();

    assert_eq!(queries.loaded(&run).unwrap().rows().count(), 2);
    queries.close(&run);
    assert!(queries.loaded(&run).is_none());
    assert_eq!(*world.executor.closed.lock().unwrap(), ["close run"]);
}

#[tokio::test]
async fn suggestions_come_from_every_connection_of_the_environment() {
    let first = server(false, vec![database("app_db", vec![users(ALL)])]);
    let orders = table("orders", vec![column("total", ALL)], &[]);
    let second = server(false, vec![database("app_db", vec![orders])]);
    let other = server(false, vec![database("local_db", vec![users(ALL)])]);
    let world = World::default()
        .with("a", Environment::Prod, Some(first))
        .with("b", Environment::Prod, Some(second))
        .with("c", Environment::Local, Some(other))
        .with("d", Environment::Prod, None);

    let found = structure(&&world.memory, Environment::Prod).await.unwrap();

    assert_eq!(found.keys().collect::<Vec<_>>(), ["app_db"]);
    let tables = &found["app_db"];
    assert_eq!(tables.keys().collect::<Vec<_>>(), ["orders", "users"]);
    assert!(tables["users"].contains("name"));
}

#[tokio::test]
async fn a_password_that_was_left_out_never_runs() {
    let world = World::usual();
    let queries = world.queries();

    let sql = "ALTER USER USER() IDENTIFIED BY '***'";
    let prepared = queries.prepare(picked(sql, "main")).await.unwrap();

    assert_eq!(prepared, Prepared::Refused(StatementError::PasswordLeftOut));
}
