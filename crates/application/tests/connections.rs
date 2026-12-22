//! Adding, changing and deleting connections, with everything outside held in memory.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

mod common;

use query_pass_application::connections::{
    Access, CheckError, Connections, DeleteError, SaveError, SaveRequest, overview,
};
use query_pass_domain::{
    ports::{ConnectError, SecretError},
    profile::{
        Connection, ConnectionError, ConnectionSettings, Environment, ProfileId, Secret, Tls,
    },
    schema::{Catalog, Database, ServerInfo, TableNames, View},
    statement::Right,
};

use common::{Memory, column, disk_error, table};

/// Every check of a connection finds [`catalog`].
fn memory() -> Memory {
    let memory = Memory::default();
    memory.get().server = Some(catalog());
    memory
}

type InMemory<'a> = Connections<&'a Memory, &'a Memory, &'a Memory, &'a Memory>;

fn use_cases(memory: &Memory) -> InMemory<'_> {
    Connections {
        store: memory,
        secrets: memory,
        rights: memory,
        tunnels: memory,
    }
}

fn catalog() -> Catalog {
    use Right::{Delete, Insert, Select, Update};
    let mut hidden_view = table("contacts", vec![column("id", &[Select])], &[]);
    hidden_view.view = Some(View { definition: None });
    let tables = vec![
        table(
            "users",
            vec![column("id", &[Select, Insert, Update])],
            &[Delete],
        ),
        table(
            "orders",
            vec![column("id", &[Select]), column("total", &[Update])],
            &[],
        ),
        table("secrets", vec![], &[]),
        hidden_view,
    ];
    let database = |name: &str, tables| Database {
        name: name.to_owned(),
        rights: [].into(),
        tables,
    };
    Catalog {
        table_names: TableNames::CaseSensitive,
        read_only: false,
        server: ServerInfo::default(),
        databases: vec![
            database("app_db", tables),
            database(
                "mysql",
                vec![table("user", vec![column("id", &[Select])], &[])],
            ),
        ],
    }
}

fn settings(id: &str) -> ConnectionSettings {
    ConnectionSettings {
        id: ProfileId(id.to_owned()),
        name: "Main".to_owned(),
        environment: Environment::Prod,
        host: "db.example.com".to_owned(),
        port: 3306,
        user: "app_user".to_owned(),
        tunnel: None,
        tls: Tls::Off,
        available_to_agents: false,
    }
}

fn secret(password: &str) -> Secret {
    Secret::new(password.to_owned())
}

fn request(id: &str, password: Option<&str>) -> SaveRequest {
    SaveRequest {
        settings: settings(id),
        password: password.map(secret),
        without_check: false,
    }
}

fn id(id: &str) -> ProfileId {
    ProfileId(id.to_owned())
}

#[tokio::test]
async fn a_checked_connection_is_saved_with_its_structure() {
    let memory = memory();
    let use_cases = use_cases(&memory);

    let saved = use_cases.save(request("a", Some("one"))).await.unwrap();

    assert_eq!(saved, Some(catalog()));
    let listed = use_cases.list().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].connection.settings(), &settings("a"));
    assert_eq!(listed[0].catalog, Some(catalog()));
    assert_eq!(memory.get().passwords["a"], secret("one"));
    assert_eq!(memory.get().steps, ["password saved", "settings saved"]);
}

#[tokio::test]
async fn nothing_is_saved_when_the_check_fails() {
    let memory = memory();
    memory.get().server_is_down = true;
    let use_cases = use_cases(&memory);

    let refused = use_cases.save(request("a", Some("one"))).await;

    assert_eq!(refused, Err(SaveError::CheckFailed(ConnectError::TooSlow)));
    assert!(memory.get().steps.is_empty());
    assert!(use_cases.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn the_user_can_save_without_a_check() {
    let memory = memory();
    let use_cases = use_cases(&memory);
    use_cases.save(request("a", Some("one"))).await.unwrap();
    memory.get().server_is_down = true;

    let saved = use_cases
        .save(SaveRequest {
            without_check: true,
            ..request("a", Some("two"))
        })
        .await;

    assert_eq!(saved, Ok(None));
    // The old structure could belong to another server.
    assert_eq!(use_cases.list().await.unwrap()[0].catalog, None);
    assert_eq!(memory.get().passwords["a"], secret("two"));
}

#[tokio::test]
async fn an_unsafe_local_connection_is_refused_before_anything_else() {
    let memory = memory();
    let mut request = request("a", Some("one"));
    request.settings.environment = Environment::Local;
    request.without_check = true;

    let refused = use_cases(&memory).save(request).await;

    assert_eq!(
        refused,
        Err(SaveError::Invalid(ConnectionError::NotThisComputer))
    );
    assert!(memory.get().steps.is_empty());
}

#[tokio::test]
async fn a_change_without_a_password_uses_the_saved_one() {
    let memory = memory();
    let use_cases = use_cases(&memory);
    assert_eq!(
        use_cases.save(request("a", None)).await,
        Err(SaveError::NoPassword)
    );
    use_cases.save(request("a", Some("one"))).await.unwrap();

    use_cases.save(request("a", None)).await.unwrap();

    assert_eq!(memory.get().checked_with, [secret("one"), secret("one")]);
    assert_eq!(memory.get().passwords["a"], secret("one"));
}

#[tokio::test]
async fn the_password_is_removed_when_the_settings_cannot_be_saved() {
    let memory = memory();
    memory.get().disk_is_full = true;

    let refused = use_cases(&memory).save(request("a", Some("one"))).await;

    assert_eq!(refused, Err(SaveError::Store(disk_error())));
    assert_eq!(memory.get().steps, ["password saved", "password deleted"]);
    assert!(memory.get().passwords.is_empty());
}

#[tokio::test]
async fn the_old_password_comes_back_when_a_change_cannot_be_saved() {
    let memory = memory();
    let use_cases = use_cases(&memory);
    use_cases.save(request("a", Some("one"))).await.unwrap();
    memory.get().disk_is_full = true;

    assert!(use_cases.save(request("a", Some("two"))).await.is_err());

    assert_eq!(memory.get().passwords["a"], secret("one"));
}

#[tokio::test]
async fn a_locked_keyring_saves_and_deletes_nothing() {
    let memory = memory();
    let use_cases = use_cases(&memory);
    use_cases.save(request("a", Some("one"))).await.unwrap();
    memory.get().keyring_is_locked = true;

    let refused = use_cases.save(request("b", Some("two"))).await;
    assert_eq!(refused, Err(SaveError::Secret(SecretError::Locked)));
    let refused = use_cases.delete(&id("a")).await;
    assert_eq!(refused, Err(DeleteError::Secret(SecretError::Locked)));

    assert_eq!(use_cases.list().await.unwrap().len(), 1);
}

#[tokio::test]
async fn deleting_removes_the_password_and_closes_the_tunnel() {
    let memory = memory();
    let use_cases = use_cases(&memory);
    use_cases.save(request("a", Some("one"))).await.unwrap();

    use_cases.delete(&id("a")).await.unwrap();

    assert!(use_cases.list().await.unwrap().is_empty());
    assert!(memory.get().passwords.is_empty());
    assert_eq!(memory.get().closed_tunnels, ["a"]);
}

#[tokio::test]
async fn a_repeated_check_keeps_the_old_structure_on_failure() {
    let memory = memory();
    let use_cases = use_cases(&memory);
    assert_eq!(use_cases.check(&id("a")).await, Err(CheckError::Deleted));
    use_cases.save(request("a", Some("one"))).await.unwrap();
    assert_eq!(use_cases.check(&id("a")).await, Ok(catalog()));

    memory.get().server_is_down = true;
    let failed = use_cases.check(&id("a")).await;

    assert_eq!(failed, Err(CheckError::Connect(ConnectError::TooSlow)));
    assert_eq!(use_cases.list().await.unwrap()[0].catalog, Some(catalog()));
    memory.get().passwords.clear();
    assert_eq!(use_cases.check(&id("a")).await, Err(CheckError::NoPassword));
}

#[tokio::test]
async fn the_order_of_the_list_can_be_changed() {
    let memory = memory();
    let use_cases = use_cases(&memory);
    for name in ["a", "b"] {
        use_cases.save(request(name, Some("one"))).await.unwrap();
    }

    use_cases.reorder(&[id("b"), id("a")]).await.unwrap();

    let listed = use_cases.list().await.unwrap();
    let ids: Vec<_> = listed
        .iter()
        .map(|listed| listed.connection.id().clone())
        .collect();
    assert_eq!(ids, [id("b"), id("a")]);
}

#[test]
fn the_overview_shows_what_the_login_can_do() {
    let mut catalog = catalog();
    let rows = |catalog: &Catalog| -> Vec<_> {
        let tables = overview(catalog).tables.into_iter();
        tables
            .map(|t| (t.name, t.read, t.change, t.definition_is_hidden))
            .collect()
    };

    assert_eq!(
        rows(&catalog),
        [
            ("users".to_owned(), Access::Yes, Access::Yes, false),
            ("orders".to_owned(), Access::Partly, Access::Partly, false),
            ("secrets".to_owned(), Access::No, Access::No, false),
            ("contacts".to_owned(), Access::Yes, Access::No, true),
        ]
    );

    catalog.read_only = true;
    assert!(overview(&catalog).server_is_read_only);
    assert!(rows(&catalog).iter().all(|row| row.2 == Access::No));
}

/// The check was started for the old address, by the user or by an agent with an unknown table.
#[tokio::test]
async fn a_late_check_never_stands_behind_a_changed_connection() {
    let memory = memory();
    let connections = use_cases(&memory);
    connections.save(request("a", Some("one"))).await.unwrap();
    let mut structure_of_the_new_server = catalog();
    structure_of_the_new_server.server.uuid = "new".to_owned();
    let expected = structure_of_the_new_server.clone();
    memory.get().meanwhile = Some(Box::new(|outside| {
        let mut settings = outside.connections[0].settings().clone();
        settings.port += 1;
        outside.connections[0] = Connection::new(settings).unwrap();
        outside
            .catalogs
            .insert("a".to_owned(), structure_of_the_new_server);
    }));

    let checked = connections.check(&id("a")).await;

    assert_eq!(checked, Err(CheckError::Outdated));
    assert_eq!(memory.get().catalogs["a"], expected);
}
