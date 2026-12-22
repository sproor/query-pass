//! The user's path as a whole: real servers, a real local storage and the real use cases. Only
//! the keyring is replaced.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use query_pass_application::{
    connections::{Connections, SaveRequest},
    manual_query::{
        ConfirmError, Confirmation, ConfirmationReason, Finished, ManualQueries, NoTarget,
        Prepared, Request, RunError, Why,
    },
};
use query_pass_domain::{
    history::{EditorTab, EditorTabs, Outcome},
    ports::{Answer, ExecuteError, HistoryStore, RunId, SecretError, SecretStore, SettingsStore},
    profile::{ConnectionSettings, Environment, ProfileId, Secret, Tls},
    result::Value,
    statement::Warning,
};
use query_pass_infrastructure::{
    clock::SystemClock,
    mysql::{MySql, UserQueries},
    sqlite::Storage,
    ssh::SshTunnels,
};
use query_pass_testkit::{
    MySql as Server,
    fixtures::{DIRECT, Login, THROUGH_ROLE},
};
use tempfile::TempDir;
use tokio::time::sleep;
use tracing_subscriber::{Layer, filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};

use Environment::{Local, Prod};

#[derive(Debug, Clone, Default)]
struct MemoryKeyring(Arc<Mutex<HashMap<String, Secret>>>);

impl SecretStore for MemoryKeyring {
    async fn password(&self, id: &ProfileId) -> Result<Option<Secret>, SecretError> {
        Ok(self.0.lock().unwrap().get(&id.0).cloned())
    }

    async fn save_password(&self, id: &ProfileId, password: &Secret) -> Result<(), SecretError> {
        let mut passwords = self.0.lock().unwrap();
        passwords.insert(id.0.clone(), password.clone());
        Ok(())
    }

    async fn delete_password(&self, id: &ProfileId) -> Result<(), SecretError> {
        self.0.lock().unwrap().remove(&id.0);
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// Like `LOG_LEVEL=trace` in the app: libraries stay at warnings.
    fn start() -> Self {
        let log = Self::default();
        let writer = log.clone();
        let filter = Targets::new()
            .with_default(tracing_subscriber::filter::LevelFilter::WARN)
            .with_target("query_pass", tracing_subscriber::filter::LevelFilter::TRACE);
        let lines = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(move || writer.clone());
        tracing_subscriber::registry()
            .with(lines.with_filter(filter))
            .init();
        log
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

type Queries = ManualQueries<
    Storage,
    MemoryKeyring,
    MySql<SshTunnels>,
    SshTunnels,
    UserQueries<SshTunnels>,
    SystemClock,
>;

struct App {
    queries: Arc<Queries>,
    store: Storage,
    main: Server,
    copy: Server,
    _dir: TempDir,
}

impl App {
    /// `Prod` has a normal server, its read-only copy and a second login with a role. `Local` is
    /// the normal server under another name.
    async fn start() -> Self {
        let (main, copy) = (Server::start().unwrap(), Server::start().unwrap());
        for server in [&main, &copy] {
            server
                .run_as_root(
                    "CREATE FUNCTION app_db.twice(n INT) RETURNS INT DETERMINISTIC RETURN 2 * n;
                     CREATE PROCEDURE app_db.clean_up() DELETE FROM app_db.orders;
                     GRANT EXECUTE ON app_db.* TO app_user@'%'",
                )
                .unwrap();
        }
        copy.run_as_root("SET GLOBAL super_read_only = ON").unwrap();

        let dir = tempfile::tempdir().unwrap();
        let store = Storage::open(dir.path()).unwrap();
        let mysql = MySql::new(SshTunnels::default());
        let connections = Connections {
            store: store.clone(),
            secrets: MemoryKeyring::default(),
            rights: mysql.clone(),
            tunnels: SshTunnels::default(),
        };
        let all: [(&str, Environment, &Server, Login); 4] = [
            ("main", Prod, &main, DIRECT),
            ("copy", Prod, &copy, DIRECT),
            ("role", Prod, &main, THROUGH_ROLE),
            ("local", Local, &main, DIRECT),
        ];
        for (id, environment, server, login) in all {
            let settings = ConnectionSettings {
                id: ProfileId(id.to_owned()),
                name: id.to_owned(),
                environment,
                host: server.host().to_owned(),
                port: server.port(),
                user: login.user.to_owned(),
                tunnel: None,
                tls: Tls::Off,
                available_to_agents: false,
            };
            let request = SaveRequest {
                settings,
                password: Some(Secret::new(login.password.to_owned())),
                without_check: false,
            };
            connections.save(request).await.unwrap();
        }
        let executor = UserQueries::new(mysql);
        Self {
            queries: Arc::new(ManualQueries::new(connections, executor, SystemClock)),
            store,
            main,
            copy,
            _dir: dir,
        }
    }

    async fn prepare(&self, request: Request) -> Prepared {
        self.queries.prepare(request).await.unwrap()
    }

    async fn finished(&self, environment: Environment, sql: &str) -> Finished {
        match self.prepare(request(environment, sql)).await {
            Prepared::Finished(finished) => finished,
            other => panic!("{sql} did not run: {other:?}"),
        }
    }

    async fn confirmation(&self, request: Request) -> Confirmation {
        match self.prepare(request).await {
            Prepared::Confirm(confirmation) => confirmation,
            other => panic!("no confirmation: {other:?}"),
        }
    }

    fn count(&self, table: &str) -> String {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        self.main.run_as_root(&sql).unwrap().trim().to_owned()
    }

    /// The newest entries first.
    async fn history(&self) -> Vec<(String, String, Outcome)> {
        let saved = self.store.history("", None, 100).await.unwrap();
        let entries = saved.into_iter().map(|saved| saved.entry);
        entries
            .map(|entry| (entry.sql, entry.profile_name, entry.outcome))
            .collect()
    }

    async fn assert_nothing_is_left(&self) {
        let sql = "SELECT COUNT(*) FROM performance_schema.processlist WHERE USER LIKE 'app%'";
        let deadline = Instant::now() + Duration::from_secs(5);
        for server in [&self.main, &self.copy] {
            while server.run_as_root(sql).unwrap() != "0\n" {
                assert!(Instant::now() < deadline, "a connection stayed open");
                sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

fn request(environment: Environment, sql: &str) -> Request {
    Request {
        run: run("prepare"),
        text: sql.to_owned(),
        cursor: 0,
        selection: None,
        environment,
        profile: None,
        database: None,
    }
}

fn picked(environment: Environment, sql: &str, profile: &str) -> Request {
    Request {
        profile: Some(ProfileId(profile.to_owned())),
        ..request(environment, sql)
    }
}

fn run(id: &str) -> RunId {
    RunId(id.to_owned())
}

fn first_cell(finished: &Finished) -> &str {
    let Ok(Answer::Rows { page, .. }) = &finished.result else {
        panic!("no rows: {:?}", finished.result)
    };
    match &page.rows[0][0] {
        Value::Text(text) => text,
        Value::Null => "NULL",
    }
}

fn affected(finished: &Finished) -> u64 {
    match &finished.result {
        Ok(Answer::Done { affected, .. }) => *affected,
        other => panic!("not a change: {other:?}"),
    }
}

/// One after the other on the same servers: starting them takes longer than all the rows.
#[tokio::test(flavor = "multi_thread")]
async fn every_kind_of_statement_takes_its_path() {
    let log = Log::start();
    let app = App::start().await;

    reads_and_inspections_run_at_once(&app).await;
    an_unproven_read_waits_and_runs_on_the_copy(&app).await;
    changes_wait_in_both_environments(&app).await;
    an_unreadable_statement_needs_a_picked_connection(&app).await;
    a_running_statement_can_be_stopped(&app).await;
    an_old_right_is_noticed(&app).await;

    app.assert_nothing_is_left().await;
    let text = log.text();
    assert!(text.contains("statement done") && text.contains("confirmed"));
    for secret in [
        DIRECT.password,
        THROUGH_ROLE.password,
        "ivy@example.com",
        "Ivy Example",
        "sample-token-ivy",
        "Written By The Test",
        "duplicate@example.com",
    ] {
        assert!(!text.contains(secret), "{secret} is in the log:\n{text}");
    }
}

async fn reads_and_inspections_run_at_once(app: &App) {
    for (environment, connection, why) in [
        (Prod, "copy", Why::ReadOnlyServer),
        (Local, "local", Why::OnlyOne),
    ] {
        // The user sees everything as it is.
        let read = app.finished(environment, "SELECT email FROM users ORDER BY id;");
        let read = read.await;
        assert_eq!(first_cell(&read), "ivy@example.com");
        assert_eq!(read.target.connection.id().0, connection);
        assert_eq!(read.target.why, why);
        assert_eq!(read.target.database.as_deref(), Some("app_db"));
        assert_eq!(app.history().await[0].1, connection);

        for sql in [
            "DESCRIBE users",
            "SHOW CREATE TABLE users",
            "EXPLAIN SELECT * FROM users WHERE id = 1",
            "EXPLAIN DELETE FROM app_db.orders",
        ] {
            let finished = app.finished(environment, sql).await;
            assert!(finished.result.is_ok(), "{sql}: {:?}", finished.result);
            let (saved, _, outcome) = app.history().await.remove(0);
            assert_eq!((saved.as_str(), outcome), (sql, Outcome::Succeeded));
        }
    }
    assert_eq!(app.count("app_db.orders"), "2");

    // Only the role sees the other database, so there the name means two tables.
    let asked = app
        .prepare(request(Prod, "SELECT value FROM settings"))
        .await;
    let both = vec!["app_db".to_owned(), "other_db".to_owned()];
    assert_eq!(asked, Prepared::NoTarget(NoTarget::ChooseDatabase(both)));
    let answered = Request {
        database: Some("other_db".to_owned()),
        ..request(Prod, "SELECT value FROM settings")
    };
    let Prepared::Finished(finished) = app.prepare(answered).await else {
        panic!("did not run")
    };
    assert_eq!(first_cell(&finished), "USD");
    assert_eq!(finished.target.connection.id().0, "role");
}

async fn an_unproven_read_waits_and_runs_on_the_copy(app: &App) {
    for (environment, connection) in [(Prod, "copy"), (Local, "local")] {
        let sql = "SELECT app_db.twice(id) FROM users ORDER BY id";
        let shown = app.confirmation(request(environment, sql)).await;
        assert!(matches!(shown.reason, ConfirmationReason::UnprovenRead(_)));

        let done = app.queries.confirm(shown.id, &run("read")).await.unwrap();

        assert_eq!(first_cell(&done), "2");
        assert_eq!(done.target.connection.id().0, connection);
        assert_eq!(done.target.server_is_read_only, environment == Prod);
    }
}

async fn changes_wait_in_both_environments(app: &App) {
    for environment in [Prod, Local] {
        let before = app.count("app_db.users");
        let insert = "INSERT INTO users (name, email) \
                      VALUES ('Written By The Test', 'duplicate@example.com')";
        let shown = app.confirmation(request(environment, insert)).await;
        assert_eq!(shown.reason, ConfirmationReason::Change);
        assert_eq!(app.count("app_db.users"), before, "nothing has run yet");

        let done = app.queries.confirm(shown.id, &run("change")).await.unwrap();
        assert_eq!(affected(&done), 1);
        assert_ne!(app.count("app_db.users"), before);
        let again = app.queries.confirm(shown.id, &run("again")).await;
        assert_eq!(again, Err(ConfirmError::Gone));

        let delete = "DELETE FROM users WHERE name = 'Written By The Test'";
        let shown = app.confirmation(request(environment, delete)).await;
        assert_eq!(shown.warnings, []);
        let done = app.queries.confirm(shown.id, &run("undo")).await.unwrap();
        assert_eq!(affected(&done), 1);
        assert_eq!(app.count("app_db.users"), before);

        let everything = request(environment, "UPDATE users SET phone = NULL");
        let shown = app.confirmation(everything).await;
        assert_eq!(shown.warnings, [Warning::NoWhere]);
        app.queries.reject(shown.id);
    }
    let with_phone = "SELECT COUNT(phone) FROM app_db.users";
    assert_eq!(app.main.run_as_root(with_phone).unwrap(), "1\n");

    // An error of the server can hold a value. It is for the user, not for the log.
    app.main
        .run_as_root("CREATE UNIQUE INDEX one_email ON app_db.users (email)")
        .unwrap();
    let sql = "UPDATE users SET email = 'ivy@example.com' WHERE id = 2";
    let shown = app.confirmation(request(Prod, sql)).await;
    let failed = app.queries.confirm(shown.id, &run("fails")).await.unwrap();
    let error = failed.result.unwrap_err().to_string();
    assert!(error.contains("ivy@example.com"), "{error}");
    assert_eq!(app.history().await[0].2, Outcome::Failed(error));
}

async fn an_unreadable_statement_needs_a_picked_connection(app: &App) {
    for (environment, profile) in [(Prod, "main"), (Local, "local")] {
        let sql = "SELECT name FROM users ORDER BY id LOCK IN SHARE MODE";
        let asked = app.prepare(request(environment, sql)).await;
        assert!(matches!(
            asked,
            Prepared::NoTarget(NoTarget::PickProfile(Some(_)))
        ));

        let shown = app.confirmation(picked(environment, sql, profile)).await;
        assert!(matches!(shown.reason, ConfirmationReason::Unreadable(_)));
        assert_eq!(shown.target.database.as_deref(), Some("app_db"));
        let done = app.queries.confirm(shown.id, &run("picked")).await.unwrap();
        assert_eq!(first_cell(&done), "Ivy Example");
        assert_eq!(done.target.why, Why::PickedByHand);
    }

    // The read-only copy refuses a change by itself, whatever the user confirms.
    let call = picked(Prod, "CALL app_db.clean_up()", "copy");
    let shown = app.confirmation(call).await;
    let refused = app.queries.confirm(shown.id, &run("copy")).await.unwrap();
    assert!(matches!(
        refused.result,
        Err(RunError::Execute(ExecuteError::Server { code: 1290, .. }))
    ));
}

async fn a_running_statement_can_be_stopped(app: &App) {
    let sql = "DELETE FROM orders WHERE SLEEP(60) = 0";
    let shown = app.confirmation(request(Prod, sql)).await;
    let running = {
        let queries = Arc::clone(&app.queries);
        tokio::spawn(async move { queries.confirm(shown.id, &run("slow")).await })
    };
    let is_running = "SELECT COUNT(*) FROM performance_schema.processlist \
                      WHERE USER = 'app_user' AND INFO LIKE '%SLEEP(60)%'";
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.main.run_as_root(is_running).unwrap() == "0\n" {
        assert!(Instant::now() < deadline, "it never started");
        sleep(Duration::from_millis(50)).await;
    }

    app.queries.stop(&run("slow"));

    let stopped = running.await.unwrap().unwrap();
    let expected = Err(RunError::Execute(ExecuteError::Stopped));
    assert_eq!(stopped.result, expected);
    assert_eq!(app.history().await[0].2, Outcome::Cancelled);
    assert_eq!(app.count("app_db.orders"), "2");
}

async fn an_old_right_is_noticed(app: &App) {
    app.main
        .run_as_root("REVOKE DELETE ON app_db.* FROM app_user@'%'")
        .unwrap();
    let sql = "DELETE FROM orders WHERE id = 1";
    let shown = app.confirmation(request(Prod, sql)).await;

    let refused = app.queries.confirm(shown.id, &run("old")).await.unwrap();

    assert!(refused.result.is_err());
    assert!(refused.recheck.is_some());
    // Now the app knows better.
    let next = app.prepare(request(Prod, sql)).await;
    let Prepared::NoTarget(NoTarget::NotCovered { missing, .. }) = next else {
        panic!("{next:?}")
    };
    assert_eq!(missing[0].needs[0].table.name, "orders");
}

/// Whatever the app knows about a view: a read changes nothing without a confirmation.
#[tokio::test(flavor = "multi_thread")]
async fn a_view_that_changes_data_needs_a_confirmation() {
    let app = App::start().await;
    app.main
        .run_as_root(
            "CREATE TABLE app_db.log (x INT);
             GRANT ALL ON app_db.* TO app_user@'%';
             DELIMITER //
             CREATE FUNCTION app_db.touch() RETURNS INT DETERMINISTIC MODIFIES SQL DATA
                 BEGIN INSERT INTO app_db.log VALUES (1); RETURN 1; END //
             DELIMITER ;
             CREATE OR REPLACE VIEW app_db.user_contacts AS
                 SELECT id, app_db.touch() AS contact FROM app_db.users;
             CREATE VIEW app_db.fresh AS SELECT id, app_db.touch() AS t FROM app_db.products",
        )
        .unwrap();

    // The definition is an old one, and the other view is not known at all.
    for (sql, profile) in [
        ("SELECT * FROM user_contacts", "main"),
        ("SELECT * FROM app_db.fresh", "main"),
        ("EXPLAIN SELECT 1 FROM app_db.fresh", "main"),
    ] {
        let confirmation = app.confirmation(picked(Prod, sql, profile)).await;
        assert!(matches!(
            confirmation.reason,
            ConfirmationReason::UnprovenRead(_)
        ));
        assert_eq!(app.count("app_db.log"), "0", "{sql}");
    }

    let confirmation = app
        .confirmation(picked(Prod, "SELECT * FROM app_db.fresh", "main"))
        .await;
    let done = app.queries.confirm(confirmation.id, &run("confirm")).await;
    assert!(done.unwrap().result.is_ok());
    assert_eq!(app.count("app_db.log"), "2");
    // Only what has run is in the history.
    let sql: Vec<_> = app.history().await.into_iter().map(|e| e.0).collect();
    assert_eq!(sql, ["SELECT * FROM app_db.fresh"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_history_and_the_tabs_keep_no_password() {
    let app = App::start().await;
    let secret = "brand-new-sample-secret";
    let sql = format!("ALTER USER USER() IDENTIFIED BY '{secret}'");
    let confirmation = app.confirmation(picked(Prod, &sql, "main")).await;
    let done = app.queries.confirm(confirmation.id, &run("confirm")).await;
    assert!(done.unwrap().result.is_ok());
    let broken = format!("ALTER USER USER() IDENTIFIED BY '{secret}' nonsense");
    let confirmation = app.confirmation(picked(Prod, &broken, "main")).await;
    let _ = app.queries.confirm(confirmation.id, &run("confirm")).await;
    let tab = |text: &str| EditorTab {
        title: "Query 1".to_owned(),
        text: text.to_owned(),
    };
    let tabs = EditorTabs {
        tabs: vec![tab(&sql), tab("SELECT 'Ivy'")],
        active: 0,
    };
    app.store.save_editor_tabs(&tabs).await.unwrap();

    let kept = "ALTER USER USER() IDENTIFIED BY '***'";
    assert_eq!(app.history().await[1].0, kept);
    let tabs = app.store.editor_tabs().await.unwrap();
    assert_eq!(tabs.tabs, [tab(kept), tab("SELECT 'Ivy'")]);
    for file in std::fs::read_dir(app._dir.path()).unwrap().flatten() {
        let bytes = std::fs::read(file.path()).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(secret),
            "{file:?}"
        );
    }
}
