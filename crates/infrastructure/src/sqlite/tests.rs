use query_pass_domain::{
    activity::{
        ActivityFilter, AgentOutcome, Completion, EntryId, NewEntry, OutcomeFilter, Question,
    },
    history::{EditorTab, EditorTabs, HistoryEntry, Outcome},
    masking::Rules,
    ports::{ActivityLog, CatalogStore, ConnectionStore, HistoryStore, SettingsStore},
    profile::{Connection as Server, ConnectionSettings, Environment, ProfileId, Tls},
    schema::{Catalog, Column, Database, ServerInfo, Table, TableNames, View},
    statement::Right,
};
use tempfile::TempDir;

use super::*;

fn storage() -> (TempDir, Storage) {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(&dir.path().join("query-pass")).unwrap();
    (dir, storage)
}

fn connection(id: &str) -> Server {
    let settings = ConnectionSettings {
        id: ProfileId(id.to_owned()),
        name: format!("Connection {id}"),
        environment: Environment::Prod,
        host: "db.example.com".to_owned(),
        port: 3306,
        user: "app_user".to_owned(),
        tunnel: Some("gate.example.com".to_owned()),
        tls: Tls::RequiredWithCa("/etc/ssl/ca.pem".into()),
        available_to_agents: true,
    };
    Server::new(settings).unwrap()
}

fn catalog() -> Catalog {
    Catalog {
        table_names: TableNames::CaseInsensitive,
        read_only: true,
        server: ServerInfo::default(),
        databases: vec![Database {
            name: "app_db".to_owned(),
            rights: [Right::Create].into(),
            tables: vec![Table {
                name: "users".to_owned(),
                view: Some(View {
                    definition: Some("select 1".to_owned()),
                }),
                rights: [Right::Delete].into(),
                has_hidden_columns: true,
                columns: vec![Column {
                    name: "email".to_owned(),
                    invisible: true,
                    generated: None,
                    data_type: "varchar(100)".to_owned(),
                    rights: [Right::Select, Right::Update].into(),
                    ..Column::default()
                }],
            }],
        }],
    }
}

async fn ids(storage: &Storage) -> Vec<String> {
    let connections = storage.connections().await.unwrap();
    connections.iter().map(|c| c.id().0.clone()).collect()
}

#[tokio::test]
async fn connections_survive_a_restart() {
    let (dir, storage) = storage();
    storage
        .save_connection(&connection("a"), None)
        .await
        .unwrap();
    drop(storage);

    let storage = Storage::open(&dir.path().join("query-pass")).unwrap();

    assert_eq!(storage.connections().await.unwrap(), [connection("a")]);
}

#[tokio::test]
async fn saving_again_replaces_a_connection_in_its_place() {
    let (_dir, storage) = storage();
    for id in ["a", "b"] {
        storage
            .save_connection(&connection(id), None)
            .await
            .unwrap();
    }

    let mut changed = connection("a").settings().clone();
    changed.name = "Renamed".to_owned();
    let changed = Server::new(changed).unwrap();
    storage.save_connection(&changed, None).await.unwrap();

    assert_eq!(
        storage.connections().await.unwrap(),
        [changed, connection("b")]
    );
}

#[tokio::test]
async fn connections_keep_the_order_of_the_user() {
    let (_dir, storage) = storage();
    for id in ["a", "b", "c", "d"] {
        storage
            .save_connection(&connection(id), None)
            .await
            .unwrap();
    }

    let order = ["c", "a"].map(|id| ProfileId(id.to_owned()));
    storage.reorder_connections(&order).await.unwrap();
    assert_eq!(ids(&storage).await, ["c", "a", "b", "d"]);

    storage
        .save_connection(&connection("e"), None)
        .await
        .unwrap();
    assert_eq!(ids(&storage).await, ["c", "a", "b", "d", "e"]);
}

#[tokio::test]
async fn the_structure_belongs_to_its_connection() {
    let (_dir, storage) = storage();
    let id = ProfileId("a".to_owned());
    let old = connection("a");
    let saved = storage.save_catalog(&old, &catalog()).await.unwrap();
    assert!(!saved, "no such connection");

    storage.save_connection(&old, None).await.unwrap();
    assert_eq!(storage.catalog(&id).await.unwrap(), None);
    assert!(storage.save_catalog(&old, &catalog()).await.unwrap());
    assert_eq!(storage.catalog(&id).await.unwrap(), Some(catalog()));

    // The connection leads elsewhere now, and a check of the old place ends late.
    let mut settings = old.settings().clone();
    settings.port += 1;
    let new = Server::new(settings).unwrap();
    let mut structure = catalog();
    structure.server.uuid = "another server".to_owned();
    storage
        .save_connection(&new, Some(&structure))
        .await
        .unwrap();
    assert!(!storage.save_catalog(&old, &catalog()).await.unwrap());
    assert_eq!(storage.catalog(&id).await.unwrap(), Some(structure));

    // Saved without a check, so nothing is known about its server.
    storage.save_connection(&old, None).await.unwrap();
    assert_eq!(storage.catalog(&id).await.unwrap(), None);
    storage
        .save_connection(&old, Some(&catalog()))
        .await
        .unwrap();
    storage.delete_connection(&id).await.unwrap();
    assert!(!storage.save_catalog(&old, &catalog()).await.unwrap());
    assert_eq!(storage.catalog(&id).await.unwrap(), None);
}

#[tokio::test]
async fn masking_rules_and_tabs_have_defaults_until_they_are_saved() {
    let (_dir, storage) = storage();
    assert_eq!(storage.masking_rules().await.unwrap(), Rules::default());
    assert_eq!(storage.editor_tabs().await.unwrap(), EditorTabs::default());

    let rules = Rules {
        rules: Vec::new(),
        exceptions: vec!["products.name".parse().unwrap()],
    };
    let tab = EditorTab {
        title: "Query 1".to_owned(),
        text: "SELECT 'o''neil';\n".to_owned(),
    };
    let tabs = EditorTabs {
        tabs: vec![tab],
        active: 0,
    };
    storage.save_masking_rules(&rules).await.unwrap();
    storage.save_editor_tabs(&tabs).await.unwrap();

    assert_eq!(storage.masking_rules().await.unwrap(), rules);
    assert_eq!(storage.editor_tabs().await.unwrap(), tabs);
}

#[tokio::test]
async fn history_is_read_from_the_newest_and_can_be_searched() {
    let (_dir, storage) = storage();
    let outcomes = [
        Outcome::Succeeded,
        Outcome::Failed("no such table".to_owned()),
        Outcome::Cancelled,
        Outcome::Unknown,
    ];
    for (at, outcome) in (0..).zip(outcomes.clone()) {
        let entry = HistoryEntry {
            at,
            profile: ProfileId("a".to_owned()),
            profile_name: "Main".to_owned(),
            environment: Some(Environment::Local),
            sql: format!("SELECT {at} FROM Users WHERE name LIKE '100%'"),
            outcome,
        };
        storage.add_to_history(&entry).await.unwrap();
    }

    let all = storage.history("", None, 10).await.unwrap();
    let found: Vec<_> = all
        .iter()
        .rev()
        .map(|saved| saved.entry.outcome.clone())
        .collect();
    assert_eq!(found, outcomes);

    let page = storage.history("", Some(all[0].id), 2).await.unwrap();
    assert_eq!(page, all[1..3]);
    assert_eq!(
        storage
            .history("select 2 from users", None, 10)
            .await
            .unwrap(),
        all[1..2]
    );
    assert_eq!(storage.history("100%", None, 10).await.unwrap().len(), 4);
    assert!(storage.history("200%", None, 10).await.unwrap().is_empty());

    let sql = "SELECT id FROM users WHERE city = 'Київ' OR city = 'KÖLN'";
    let entry = HistoryEntry {
        sql: sql.to_owned(),
        ..all[0].entry.clone()
    };
    storage.add_to_history(&entry).await.unwrap();
    for text in [sql, "Київ", "київ", "Köln", "CITY"] {
        let found = storage.history(text, None, 10).await.unwrap();
        assert_eq!(found.len(), 1, "{text}");
    }
}

#[tokio::test]
async fn only_the_user_can_read_the_files() {
    let outer = tempfile::tempdir().unwrap();
    let dir = outer.path().join("query-pass");
    // Left with a wider mode by something else.
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();

    let storage = Storage::open(&dir).unwrap();
    storage
        .save_connection(&connection("a"), None)
        .await
        .unwrap();

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    let files: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
    assert!(files.len() > 1, "the write-ahead log is a file of its own");
    for file in files {
        assert_eq!(mode(&file.path()), 0o600, "{:?}", file.path());
    }
}

#[test]
fn a_file_of_a_newer_version_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    drop(Storage::open(dir.path()).unwrap());
    let file = Connection::open(dir.path().join("query-pass.db")).unwrap();
    file.pragma_update(None, "user_version", 1000).unwrap();
    drop(file);

    let refused = Storage::open(dir.path()).unwrap_err();

    assert!(matches!(refused, OpenError::NewerVersion));
}

#[tokio::test]
async fn there_is_no_place_for_a_password() {
    let (_dir, storage) = storage();
    storage
        .save_connection(&connection("a"), None)
        .await
        .unwrap();

    let database = storage.connection.lock().unwrap();
    let mut names = database
        .prepare("SELECT lower(sql) FROM sqlite_schema WHERE sql IS NOT NULL")
        .unwrap();
    let schema: Vec<String> = names
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let settings: String = database
        .query_row("SELECT settings FROM connections", [], |row| row.get(0))
        .unwrap();
    let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
    let mut fields: Vec<_> = settings.as_object().unwrap().keys().collect();
    fields.sort();

    // The word is only in the comment that says so.
    assert!(
        schema
            .iter()
            .all(|sql| !sql.replace("except the password", "").contains("passw"))
    );
    assert_eq!(
        fields,
        [
            "available_to_agents",
            "environment",
            "host",
            "id",
            "name",
            "port",
            "tls",
            "tunnel",
            "user"
        ]
    );
}

#[tokio::test]
async fn an_unsafe_connection_in_the_file_is_not_accepted() {
    let (_dir, storage) = storage();
    storage
        .save_connection(&connection("a"), None)
        .await
        .unwrap();
    let change = r#"UPDATE connections SET settings = replace(settings, '"prod"', '"local"')"#;
    storage
        .connection
        .lock()
        .unwrap()
        .execute(change, [])
        .unwrap();

    let error = storage.connections().await.unwrap_err();

    assert_eq!(
        error.to_string(),
        "cannot read the connections: the saved data is damaged"
    );
}

fn asked(at: i64, environment: Environment, sql: &str) -> NewEntry {
    NewEntry {
        at,
        agent: "sample agent".to_owned(),
        environment,
        question: Question::Query {
            sql: sql.to_owned(),
        },
    }
}

fn ended(outcome: AgentOutcome) -> Completion {
    Completion {
        took_ms: 12,
        outcome,
        connection: Some("Main".to_owned()),
        rows: Some(3),
        is_unmasked: true,
        note: Some("more for the user".to_owned()),
    }
}

#[tokio::test]
async fn the_activity_log_keeps_every_kind_of_end_and_the_exact_answer() {
    let (_dir, storage) = storage();
    let outcomes = [
        AgentOutcome::Answered,
        AgentOutcome::Refused,
        AgentOutcome::RefusedByUser,
        AgentOutcome::Expired,
        AgentOutcome::Cancelled,
        AgentOutcome::Failed,
    ];
    let answer = "{\"rows\":[[\"naïve ☂\\n\",null]]}\u{0}\u{202e}";
    let mut ids = Vec::new();
    for (at, outcome) in (1..).zip(outcomes) {
        let entry = asked(at, Environment::Prod, "SELECT 1");
        let id = storage.open_entry(&entry).await.unwrap();
        let completion = ended(outcome);
        storage
            .complete_entry(id, &completion, answer)
            .await
            .unwrap();
        ids.push(id);
    }
    let tables = NewEntry {
        question: Question::ListTables { database: None },
        ..asked(7, Environment::Local, "")
    };
    let open = storage.open_entry(&tables).await.unwrap();

    let all = ActivityFilter::default();
    let entries = storage.entries(all, None, 100).await.unwrap();
    assert_eq!(entries.len(), 7);
    assert_eq!((entries[0].id, &entries[0].entry), (open, &tables));
    assert_eq!(entries[0].completion, None);
    assert_eq!(entries[6].completion, Some(ended(AgentOutcome::Answered)));
    assert_eq!(
        storage.answer(ids[0]).await.unwrap().as_deref(),
        Some(answer)
    );
    assert_eq!(storage.answer(open).await.unwrap(), None);

    for (index, outcome) in outcomes.into_iter().enumerate() {
        let filter = ActivityFilter {
            environment: Some(Environment::Prod),
            outcome: Some(OutcomeFilter::Ended(outcome)),
        };
        let found = storage.entries(filter, None, 100).await.unwrap();
        assert_eq!(found.iter().map(|e| e.id).collect::<Vec<_>>(), [ids[index]]);
    }
    let unfinished = ActivityFilter {
        environment: None,
        outcome: Some(OutcomeFilter::Unfinished),
    };
    let found = storage.entries(unfinished, None, 100).await.unwrap();
    assert_eq!(found.iter().map(|e| e.id).collect::<Vec<_>>(), [open]);

    let page = storage.entries(all, Some(ids[4]), 2).await.unwrap();
    assert_eq!(
        page.iter().map(|e| e.id).collect::<Vec<_>>(),
        [ids[3], ids[2]]
    );
}

#[tokio::test]
async fn an_entry_is_completed_once() {
    let (_dir, storage) = storage();
    let entry = asked(1, Environment::Local, "SELECT 1");
    let id = storage.open_entry(&entry).await.unwrap();
    let completion = ended(AgentOutcome::Answered);
    storage
        .complete_entry(id, &completion, "first")
        .await
        .unwrap();

    assert!(
        storage
            .complete_entry(id, &completion, "second")
            .await
            .is_err()
    );
    assert!(
        storage
            .complete_entry(EntryId(99), &completion, "none")
            .await
            .is_err()
    );
    assert_eq!(storage.answer(id).await.unwrap().as_deref(), Some("first"));
}

#[tokio::test]
async fn old_entries_are_deleted_also_unfinished_ones() {
    let (_dir, storage) = storage();
    for at in [10, 20, 30] {
        storage
            .open_entry(&asked(at, Environment::Local, "SELECT 1"))
            .await
            .unwrap();
    }

    assert_eq!(storage.delete_entries_before(20).await.unwrap(), 1);

    let entries = storage.entries(ActivityFilter::default(), None, 100).await;
    let left: Vec<_> = entries.unwrap().iter().map(|e| e.entry.at).collect();
    assert_eq!(left, [30, 20]);
}

#[tokio::test]
async fn a_file_of_the_first_version_is_brought_up_to_date() {
    let dir = tempfile::tempdir().unwrap();
    let old = Connection::open(dir.path().join("query-pass.db")).unwrap();
    old.execute_batch(include_str!("migrations/0001_init.sql"))
        .unwrap();
    old.pragma_update(None, "user_version", 1).unwrap();
    old.execute(
        "INSERT INTO history (at, profile_id, profile_name, sql, outcome)
         VALUES (1, 'a', 'Main', 'SELECT 1', 'succeeded')",
        [],
    )
    .unwrap();
    drop(old);

    let storage = Storage::open(dir.path()).unwrap();

    let history = storage.history("", None, 10).await.unwrap();
    assert_eq!(history[0].entry.sql, "SELECT 1");
    assert_eq!(history[0].entry.environment, None);
    let entry = asked(1, Environment::Local, "SELECT 1");
    assert!(storage.open_entry(&entry).await.is_ok());
}

#[tokio::test]
async fn the_activity_log_stops_growing() {
    let (dir, mut storage) = storage();
    storage.size_limit = 2 * 1024 * 1024;
    let mut ids = Vec::new();
    let waiting = storage
        .open_entry(&asked(0, Environment::Local, "SELECT 0"))
        .await
        .unwrap();
    for at in 1..=100 {
        let id = storage
            .open_entry(&asked(at, Environment::Local, "SELECT 1"))
            .await
            .unwrap();
        let answer = "x".repeat(100_000);
        let done = ended(AgentOutcome::Answered);
        storage.complete_entry(id, &done, &answer).await.unwrap();
        ids.push(id);
    }

    let filter = ActivityFilter::default();
    let left = storage.entries(filter, None, 1000).await.unwrap();
    let left: Vec<_> = left.into_iter().map(|entry| entry.id).collect();
    assert!((2..40).contains(&left.len()), "{}", left.len());
    // The oldest are gone, and the one without an answer is there.
    assert_eq!(left[0], ids[99]);
    assert_eq!(left.last(), Some(&waiting));
    let size = std::fs::metadata(dir.path().join("query-pass/query-pass.db")).unwrap();
    assert!(size.len() < 5 * 1024 * 1024, "{}", size.len());
}

#[tokio::test]
async fn deleted_answers_are_not_in_the_file_any_more() {
    let (dir, storage) = storage();
    let id = storage
        .open_entry(&asked(1, Environment::Local, "SELECT 1"))
        .await
        .unwrap();
    let answer = "real-value-of-a-person ".repeat(500);
    let done = ended(AgentOutcome::Answered);
    storage.complete_entry(id, &done, &answer).await.unwrap();

    assert_eq!(storage.delete_entries_before(2).await.unwrap(), 1);
    drop(storage);

    // Closing the last connection moves everything into the one file.
    let folder = std::fs::read_dir(dir.path().join("query-pass")).unwrap();
    for file in folder.flatten() {
        let bytes = std::fs::read(file.path()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("real-value-of-a-person"), "{file:?}");
    }
}
