//! Everything outside the use cases, held in memory.

#![allow(dead_code, reason = "each test uses a part of it")]

use std::{
    collections::HashMap,
    future::pending,
    sync::{Arc, Mutex, MutexGuard},
};

use query_pass_domain::{
    activity::{ActivityFilter, Completion, EntryId, NewEntry, SavedActivity},
    history::{EditorTabs, HistoryEntry},
    masking::Rules,
    ports::{
        ActivityLog, Address, CatalogStore, ConnectError, ConnectionStore, RightsReader,
        SecretError, SecretStore, SettingsStore, Standing, StoreError, TunnelError, Tunnels,
    },
    profile::{Connection, ProfileId, Secret},
    schema::{Catalog, Column, Table},
    statement::{Right, Shape, TableShape},
};
use tokio::sync::Notify;

pub type Meanwhile = Box<dyn FnOnce(&mut Outside) + Send>;

/// Everything outside the use cases. Each switch makes one part fail.
#[derive(Default)]
pub struct Outside {
    /// What a check of the rights finds.
    pub server: Option<Catalog>,
    pub connections: Vec<Connection>,
    pub catalogs: HashMap<String, Catalog>,
    pub passwords: HashMap<String, Secret>,
    pub closed_tunnels: Vec<String>,
    pub history: Vec<HistoryEntry>,
    pub rules: Rules,
    pub activity: Vec<(NewEntry, Option<(Completion, String)>)>,
    /// Happens while the rights are being read.
    pub meanwhile: Option<Meanwhile>,
    pub log_is_broken: bool,
    pub log_breaks_later: bool,
    pub checked_with: Vec<Secret>,
    /// What happened to passwords and settings, in this order.
    pub steps: Vec<&'static str>,
    pub server_is_down: bool,
    pub disk_is_full: bool,
    pub keyring_is_locked: bool,
    /// Reading fails as well.
    pub keyring_hides_passwords: bool,
    /// Reading a password waits until somebody unlocks the keyring.
    pub keyring_waits: bool,
    /// The rights are read only after a signal, as on a very large server.
    pub slow_rights: Option<Arc<Notify>>,
}

#[derive(Default)]
pub struct Memory(Mutex<Outside>);

impl Memory {
    pub fn get(&self) -> MutexGuard<'_, Outside> {
        self.0.lock().unwrap()
    }
}

pub fn disk_error() -> StoreError {
    StoreError {
        operation: "save the connection",
        reason: "the disk is full".to_owned(),
    }
}

impl ConnectionStore for &Memory {
    async fn connections(&self) -> Result<Vec<Connection>, StoreError> {
        Ok(self.get().connections.clone())
    }

    async fn save_connection(
        &self,
        connection: &Connection,
        structure: Option<&Catalog>,
    ) -> Result<(), StoreError> {
        let mut outside = self.get();
        if outside.disk_is_full {
            return Err(disk_error());
        }
        outside.steps.push("settings saved");
        outside
            .connections
            .retain(|known| known.id() != connection.id());
        outside.connections.push(connection.clone());
        outside.catalogs.remove(&connection.id().0);
        if let Some(structure) = structure {
            let id = connection.id().0.clone();
            outside.catalogs.insert(id, structure.clone());
        }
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

    async fn save_catalog(
        &self,
        connection: &Connection,
        catalog: &Catalog,
    ) -> Result<bool, StoreError> {
        let mut outside = self.get();
        let is_same = outside.connections.contains(connection);
        if is_same {
            let id = connection.id().0.clone();
            outside.catalogs.insert(id, catalog.clone());
        }
        Ok(is_same)
    }
}

impl SecretStore for &Memory {
    async fn password(&self, id: &ProfileId) -> Result<Option<Secret>, SecretError> {
        if self.get().keyring_waits {
            pending::<()>().await;
        }
        if self.get().keyring_hides_passwords {
            return Err(SecretError::Locked);
        }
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
        self.get().checked_with.push(password.clone());
        let signal = self.get().slow_rights.clone();
        if let Some(signal) = signal {
            signal.notified().await;
        }
        let mut outside = self.get();
        if outside.server_is_down {
            return Err(ConnectError::TooSlow);
        }
        let found = outside.server.clone().ok_or(ConnectError::AccessDenied);
        if let Some(meanwhile) = outside.meanwhile.take() {
            meanwhile(&mut outside);
        }
        found
    }

    async fn compare(
        &self,
        _connection: &Connection,
        _password: &Secret,
        known: &Shape,
    ) -> Result<Standing, ConnectError> {
        let outside = self.get();
        if outside.server_is_down {
            return Err(ConnectError::TooSlow);
        }
        let Some(server) = &outside.server else {
            return Err(ConnectError::AccessDenied);
        };
        if server.server.uuid != known.server_uuid {
            return Ok(Standing::OtherServer);
        }
        let is_same = known.tables.iter().all(|known| {
            let found = server.table(&known.database, &known.name);
            found.is_some_and(|table| {
                let view = table.view.as_ref();
                *known == TableShape::new(&known.database, &known.name, &table.columns, view)
            })
        });
        Ok(if is_same {
            Standing::Same
        } else {
            Standing::Changed
        })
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

pub fn column(name: &str, rights: &[Right]) -> Column {
    Column {
        name: name.to_owned(),
        invisible: false,
        generated: None,
        data_type: "varchar(100)".to_owned(),
        rights: rights.iter().copied().collect(),
        ..Column::default()
    }
}

pub fn table(name: &str, columns: Vec<Column>, rights: &[Right]) -> Table {
    Table {
        name: name.to_owned(),
        view: None,
        rights: rights.iter().copied().collect(),
        has_hidden_columns: false,
        columns,
    }
}

impl SettingsStore for &Memory {
    async fn masking_rules(&self) -> Result<Rules, StoreError> {
        Ok(self.get().rules.clone())
    }

    async fn save_masking_rules(&self, rules: &Rules) -> Result<(), StoreError> {
        self.get().rules = rules.clone();
        Ok(())
    }

    async fn editor_tabs(&self) -> Result<EditorTabs, StoreError> {
        Ok(EditorTabs::default())
    }

    async fn save_editor_tabs(&self, _tabs: &EditorTabs) -> Result<(), StoreError> {
        Ok(())
    }
}

impl ActivityLog for &Memory {
    async fn open_entry(&self, entry: &NewEntry) -> Result<EntryId, StoreError> {
        let mut outside = self.get();
        outside.steps.push("entry opened");
        if outside.log_is_broken {
            return Err(disk_error());
        }
        outside.activity.push((entry.clone(), None));
        Ok(EntryId(i64::try_from(outside.activity.len()).unwrap()))
    }

    async fn complete_entry(
        &self,
        id: EntryId,
        completion: &Completion,
        answer: &str,
    ) -> Result<(), StoreError> {
        let mut outside = self.get();
        outside.steps.push("entry completed");
        if outside.log_breaks_later {
            return Err(disk_error());
        }
        let place = usize::try_from(id.0 - 1).unwrap();
        outside.activity[place].1 = Some((completion.clone(), answer.to_owned()));
        Ok(())
    }

    async fn entries(
        &self,
        _filter: ActivityFilter,
        _before: Option<EntryId>,
        _limit: usize,
    ) -> Result<Vec<SavedActivity>, StoreError> {
        Ok(Vec::new())
    }

    async fn answer(&self, _id: EntryId) -> Result<Option<String>, StoreError> {
        Ok(None)
    }

    async fn delete_entries_before(&self, at: i64) -> Result<usize, StoreError> {
        let mut outside = self.get();
        let before = outside.activity.len();
        outside.activity.retain(|(entry, _)| entry.at >= at);
        Ok(before - outside.activity.len())
    }
}
