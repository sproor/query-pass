//! Names of tables and columns for the suggestions of the editor.

use std::collections::{BTreeMap, BTreeSet};

use query_pass_domain::{
    ports::{CatalogStore, ConnectionStore, StoreError},
    profile::Environment,
};

/// Columns by table, tables by database.
pub type Structure = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

/// Everything that any connection of the environment can see, as it was at the last check.
pub async fn structure<S>(store: &S, environment: Environment) -> Result<Structure, StoreError>
where
    S: ConnectionStore + CatalogStore + Sync,
{
    let mut structure = Structure::new();
    for connection in store.connections().await? {
        if connection.environment() != environment {
            continue;
        }
        let Some(catalog) = store.catalog(connection.id()).await? else {
            continue;
        };
        for database in catalog.databases {
            let tables = structure.entry(database.name).or_default();
            for table in database.tables {
                let columns = table.columns.into_iter().map(|column| column.name);
                tables.entry(table.name).or_default().extend(columns);
            }
        }
    }
    Ok(structure)
}
