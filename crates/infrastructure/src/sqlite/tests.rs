use query_pass_domain::{
    history::{EditorTab, EditorTabs, HistoryEntry, Outcome},
    masking::Rules,
    ports::{CatalogStore, ConnectionStore, HistoryStore, SettingsStore},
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
                    rights: [Right::Select, Right::Update].into(),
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
    storage.save_connection(&connection("a")).await.unwrap();
    drop(storage);

    let storage = Storage::open(&dir.path().join("query-pass")).unwrap();

    assert_eq!(storage.connections().await.unwrap(), [connection("a")]);
}

#[tokio::test]
async fn saving_again_replaces_a_connection_in_its_place() {
    let (_dir, storage) = storage();
    for id in ["a", "b"] {
        storage.save_connection(&connection(id)).await.unwrap();
    }

    let mut changed = connection("a").settings().clone();
    changed.name = "Renamed".to_owned();
    let changed = Server::new(changed).unwrap();
    storage.save_connection(&changed).await.unwrap();

    assert_eq!(
        storage.connections().await.unwrap(),
        [changed, connection("b")]
    );
}

#[tokio::test]
async fn connections_keep_the_order_of_the_user() {
    let (_dir, storage) = storage();
    for id in ["a", "b", "c", "d"] {
        storage.save_connection(&connection(id)).await.unwrap();
    }

    let order = ["c", "a"].map(|id| ProfileId(id.to_owned()));
    storage.reorder_connections(&order).await.unwrap();
    assert_eq!(ids(&storage).await, ["c", "a", "b", "d"]);

    storage.save_connection(&connection("e")).await.unwrap();
    assert_eq!(ids(&storage).await, ["c", "a", "b", "d", "e"]);
}

#[tokio::test]
async fn the_structure_belongs_to_its_connection() {
    let (_dir, storage) = storage();
    let id = ProfileId("a".to_owned());
    assert!(
        storage.save_catalog(&id, &catalog()).await.is_err(),
        "no such connection"
    );

    storage.save_connection(&connection("a")).await.unwrap();
    assert_eq!(storage.catalog(&id).await.unwrap(), None);
    storage.save_catalog(&id, &catalog()).await.unwrap();
    assert_eq!(storage.catalog(&id).await.unwrap(), Some(catalog()));
    // Saving the settings again must not forget it.
    storage.save_connection(&connection("a")).await.unwrap();
    assert_eq!(storage.catalog(&id).await.unwrap(), Some(catalog()));

    storage.forget_catalog(&id).await.unwrap();
    assert_eq!(storage.catalog(&id).await.unwrap(), None);
    storage.save_catalog(&id, &catalog()).await.unwrap();
    storage.delete_connection(&id).await.unwrap();
    storage.save_connection(&connection("a")).await.unwrap();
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
}

#[tokio::test]
async fn only_the_user_can_read_the_files() {
    let outer = tempfile::tempdir().unwrap();
    let dir = outer.path().join("query-pass");
    // Left with a wider mode by something else.
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();

    let storage = Storage::open(&dir).unwrap();
    storage.save_connection(&connection("a")).await.unwrap();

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
    storage.save_connection(&connection("a")).await.unwrap();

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
    storage.save_connection(&connection("a")).await.unwrap();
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
