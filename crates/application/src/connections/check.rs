use query_pass_domain::{
    ports::{
        CatalogStore, ConnectError, ConnectionStore, RightsReader, SecretError, SecretStore,
        StoreError,
    },
    profile::{Coverage, ProfileId, coverage},
    schema::{Catalog, Table},
    statement::{Need, Right, TableRef, is_system_database},
};

use super::Connections;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    #[error("this connection does not exist any more")]
    Deleted,
    #[error("the connection was changed while it was checked: check it again")]
    Outdated,
    #[error("there is no password for this connection: open it and enter the password")]
    NoPassword,
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl<S, K, R, T> Connections<S, K, R, T>
where
    S: ConnectionStore + CatalogStore + Sync,
    K: SecretStore + Sync,
    R: RightsReader + Sync,
    T: Sync,
{
    /// Reads the rights again and remembers them. If that fails, the old ones stay.
    pub async fn check(&self, id: &ProfileId) -> Result<Catalog, CheckError> {
        let connections = self.store.connections().await?;
        let connection = connections.iter().find(|known| known.id() == id);
        let connection = connection.ok_or(CheckError::Deleted)?;
        let password = self.secrets.password(id).await?;
        let password = password.ok_or(CheckError::NoPassword)?;

        let catalog = self.rights.read_rights(connection, &password).await?;
        if !self.store.save_catalog(connection, &catalog).await? {
            tracing::info!(connection = %id, "a late check was thrown away");
            return Err(CheckError::Outdated);
        }
        tracing::info!(connection = %id, "connection checked");
        Ok(catalog)
    }
}

/// What a login can do on its server, for the user to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    pub server_version: String,
    pub server_is_read_only: bool,
    pub tables: Vec<TableAccess>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableAccess {
    pub database: String,
    pub name: String,
    pub is_view: bool,
    /// Without the definition the columns of a view are masked for agents.
    pub definition_is_hidden: bool,
    pub read: Access,
    pub change: Access,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    No,
    Partly,
    Yes,
}

pub fn overview(catalog: &Catalog) -> Overview {
    let databases = catalog.databases.iter();
    let own = databases.filter(|database| !is_system_database(&database.name));
    let tables = own.flat_map(|database| {
        let tables = database.tables.iter();
        tables.map(|table| table_access(catalog, &database.name, table))
    });
    Overview {
        server_version: catalog.server.version.clone(),
        server_is_read_only: catalog.read_only,
        tables: tables.collect(),
    }
}

fn table_access(catalog: &Catalog, database: &str, table: &Table) -> TableAccess {
    let covered = |right| {
        let need = Need {
            right,
            table: TableRef {
                database: Some(database.to_owned()),
                name: table.name.clone(),
            },
        };
        coverage(catalog, &need, None)
    };
    let changes = [Right::Insert, Right::Update, Right::Delete].map(covered);
    let change = if catalog.read_only || changes.iter().all(|c| *c == Coverage::None) {
        Access::No
    } else if changes.iter().all(|c| *c == Coverage::Full) {
        Access::Yes
    } else {
        Access::Partly
    };
    let view = table.view.as_ref();
    TableAccess {
        database: database.to_owned(),
        name: table.name.clone(),
        is_view: view.is_some(),
        definition_is_hidden: view.is_some_and(|view| view.definition.is_none()),
        read: match covered(Right::Select) {
            Coverage::None => Access::No,
            Coverage::SomeColumns => Access::Partly,
            Coverage::Full => Access::Yes,
        },
        change,
    }
}
