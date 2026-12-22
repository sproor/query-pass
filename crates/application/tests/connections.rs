//! Adding, changing and deleting connections, with everything outside held in memory.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use query_pass_application::connections::{
    Access, CheckError, Connections, DeleteError, SaveError, SaveRequest, overview,
};
use query_pass_domain::{
    ports::{
        Address, CatalogStore, ConnectError, ConnectionStore, RightsReader, SecretError,
        SecretStore, StoreError, TunnelError, Tunnels,
    },
    profile::{
        Connection, ConnectionError, ConnectionSettings, Environment, ProfileId, Secret, Tls,
    },
    schema::{Catalog, Column, Database, ServerInfo, Table, TableNames, View},
    statement::Right,
};

/// Everything outside the use cases. Each switch makes one part fail.
#[derive(Default)]
struct Outside {
    connections: Vec<Connection>,
    catalogs: HashMap<String, Catalog>,
    passwords: HashMap<String, Secret>,
    closed_tunnels: Vec<String>,
    checked_with: Vec<Secret>,
    /// What happened to passwords and settings, in this order.
    steps: Vec<&'static str>,
    server_is_down: bool,
    disk_is_full: bool,
    keyring_is_locked: bool,
}

#[derive(Default)]
struct Memory(Mutex<Outside>);

impl Memory {
    fn get(&self) -> MutexGuard<'_, Outside> {
        self.0.lock().unwrap()
    }
}

fn disk_error() -> StoreError {
    StoreError {
        operation: "save the connection",
        reason: "the disk is full".to_owned(),
    }
}

impl ConnectionStore for &Memory {
    async fn connections(&self) -> Result<Vec<Connection>, StoreError> {
        Ok(self.get().connections.clone())
    }

    async fn save_connection(&self, connection: &Connection) -> Result<(), StoreError> {
        let mut outside = self.get();
        if outside.disk_is_full {
            return Err(disk_error());
        }
        outside.steps.push("settings saved");
        outside
            .connections
            .retain(|known| known.id() != connection.id());
        outside.connections.push(connection.clone());
        Ok(())
    }

    async fn delete_connection(&self, id: &ProfileId) -> Result<(), StoreError> {
        self.get().connections.retain(|known| known.id() != id);
        Ok(())
    }

    async fn reorder_connections(&self, order: &[ProfileId]) -> Result<(), StoreError> {
        let position = |c: &Connection| order.iter().position(|id| id == c.id());
        self.get().connections.sort_by_key(position);
        Ok(())
    }
}

impl CatalogStore for &Memory {
    async fn catalog(&self, id: &ProfileId) -> Result<Option<Catalog>, StoreError> {
        Ok(self.get().catalogs.get(&id.0).cloned())
    }

    async fn save_catalog(&self, id: &ProfileId, catalog: &Catalog) -> Result<(), StoreError> {
        self.get().catalogs.insert(id.0.clone(), catalog.clone());
        Ok(())
    }

    async fn forget_catalog(&self, id: &ProfileId) -> Result<(), StoreError> {
        self.get().catalogs.remove(&id.0);
        Ok(())
    }
}

impl SecretStore for &Memory {
    async fn password(&self, id: &ProfileId) -> Result<Option<Secret>, SecretError> {
        Ok(self.get().passwords.get(&id.0).cloned())
    }

    async fn save_password(&self, id: &ProfileId, password: &Secret) -> Result<(), SecretError> {
        let mut outside = self.get();
        if outside.keyring_is_locked {
            return Err(SecretError::Locked);
        }
        outside.steps.push("password saved");
        outside.passwords.insert(id.0.clone(), password.clone());
        Ok(())
    }

    async fn delete_password(&self, id: &ProfileId) -> Result<(), SecretError> {
        let mut outside = self.get();
        if outside.keyring_is_locked {
            return Err(SecretError::Locked);
        }
        outside.steps.push("password deleted");
        outside.passwords.remove(&id.0);
        Ok(())
    }
}

impl RightsReader for &Memory {
    async fn read_rights(
        &self,
        _connection: &Connection,
        password: &Secret,
    ) -> Result<Catalog, ConnectError> {
        let mut outside = self.get();
        outside.checked_with.push(password.clone());
        if outside.server_is_down {
            return Err(ConnectError::TooSlow);
        }
        Ok(catalog())
    }
}

impl Tunnels for &Memory {
    async fn address_for(&self, _connection: &Connection) -> Result<Address, TunnelError> {
        Err(TunnelError::TooSlow)
    }

    async fn close(&self, id: &ProfileId) {
        self.get().closed_tunnels.push(id.0.clone());
    }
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

fn column(name: &str, rights: &[Right]) -> Column {
    Column {
        name: name.to_owned(),
        invisible: false,
        generated: None,
        rights: rights.iter().copied().collect(),
    }
}

fn table(name: &str, columns: Vec<Column>, rights: &[Right]) -> Table {
    Table {
        name: name.to_owned(),
        view: None,
        rights: rights.iter().copied().collect(),
        has_hidden_columns: false,
        columns,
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
    let memory = Memory::default();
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
    let memory = Memory::default();
    memory.get().server_is_down = true;
    let use_cases = use_cases(&memory);

    let refused = use_cases.save(request("a", Some("one"))).await;

    assert_eq!(refused, Err(SaveError::CheckFailed(ConnectError::TooSlow)));
    assert!(memory.get().steps.is_empty());
    assert!(use_cases.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn the_user_can_save_without_a_check() {
    let memory = Memory::default();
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
    let memory = Memory::default();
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
    let memory = Memory::default();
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
    let memory = Memory::default();
    memory.get().disk_is_full = true;

    let refused = use_cases(&memory).save(request("a", Some("one"))).await;

    assert_eq!(refused, Err(SaveError::Store(disk_error())));
    assert_eq!(memory.get().steps, ["password saved", "password deleted"]);
    assert!(memory.get().passwords.is_empty());
}

#[tokio::test]
async fn the_old_password_comes_back_when_a_change_cannot_be_saved() {
    let memory = Memory::default();
    let use_cases = use_cases(&memory);
    use_cases.save(request("a", Some("one"))).await.unwrap();
    memory.get().disk_is_full = true;

    assert!(use_cases.save(request("a", Some("two"))).await.is_err());

    assert_eq!(memory.get().passwords["a"], secret("one"));
}

#[tokio::test]
async fn a_locked_keyring_saves_and_deletes_nothing() {
    let memory = Memory::default();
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
    let memory = Memory::default();
    let use_cases = use_cases(&memory);
    use_cases.save(request("a", Some("one"))).await.unwrap();

    use_cases.delete(&id("a")).await.unwrap();

    assert!(use_cases.list().await.unwrap().is_empty());
    assert!(memory.get().passwords.is_empty());
    assert_eq!(memory.get().closed_tunnels, ["a"]);
}

#[tokio::test]
async fn a_repeated_check_keeps_the_old_structure_on_failure() {
    let memory = Memory::default();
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
    let memory = Memory::default();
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
