//! Which columns are hidden from agents, and the switch that shows them for a while.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use query_pass_domain::{
    masking::{ColumnRef, Kind, MaskingSwitch, Rules},
    ports::{CatalogStore, ConnectionStore, SettingsStore, StoreError},
    statement::{Right, is_system_database},
};

/// The switch, shared by everything that needs it. Only the user's own window can turn it off.
#[derive(Debug, Default)]
pub struct MaskingState(Mutex<MaskingSwitch>);

impl MaskingState {
    fn switch(&self) -> MutexGuard<'_, MaskingSwitch> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Agents see real values for the next 30 minutes.
    pub fn turn_off(&self, now: SystemTime) {
        self.switch().turn_off(now);
        tracing::info!("masking turned off");
    }

    pub fn turn_on(&self) {
        self.switch().turn_on();
        tracing::info!("masking turned on");
    }

    /// How long masking still stays off. `None` if it is on.
    pub fn off_for(&self, now: SystemTime) -> Option<Duration> {
        self.switch().off_for(now)
    }
}

/// Whether agents can see a column, by its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenColumn {
    pub column: ColumnRef,
    pub kind: Kind,
}

/// What the rules do to the real columns behind the connections that agents may use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    pub hidden: Vec<HiddenColumn>,
    /// Shown because of an exception.
    pub excepted: Vec<ColumnRef>,
    /// Columns with text that no rule matches. Something personal may be among them.
    pub open_texts: Vec<ColumnRef>,
}

/// Views are left out: their columns are hidden by what is behind them, whatever their names.
pub async fn coverage<S>(store: &S, rules: &Rules) -> Result<Coverage, StoreError>
where
    S: ConnectionStore + CatalogStore + Sync,
{
    let mut columns = BTreeMap::new();
    for connection in store.connections().await? {
        if !connection.settings().available_to_agents {
            continue;
        }
        let Some(catalog) = store.catalog(connection.id()).await? else {
            continue;
        };
        for database in catalog.databases {
            if is_system_database(&database.name) {
                continue;
            }
            for table in database.tables {
                if table.view.is_some() {
                    continue;
                }
                for column in table.columns {
                    if !column.rights.contains(&Right::Select) {
                        continue;
                    }
                    let is_text_column = column.is_text();
                    let name = ColumnRef {
                        holds: column.holds(),
                        database: database.name.clone(),
                        table: table.name.clone(),
                        column: column.name,
                    };
                    let is_text = columns.entry(name).or_insert(false);
                    *is_text |= is_text_column;
                }
            }
        }
    }

    let without_exceptions = Rules {
        rules: rules.rules.clone(),
        exceptions: Vec::new(),
    };
    let mut coverage = Coverage::default();
    for (column, is_text) in columns {
        if let Some(kind) = rules.kind_of(&column) {
            coverage.hidden.push(HiddenColumn { column, kind });
        } else if without_exceptions.kind_of(&column).is_some() {
            coverage.excepted.push(column);
        } else if is_text {
            coverage.open_texts.push(column);
        }
    }
    Ok(coverage)
}

/// The next answer to an agent already follows them.
pub async fn save_rules<S: SettingsStore + Sync>(
    store: &S,
    rules: &Rules,
) -> Result<(), StoreError> {
    store.save_masking_rules(rules).await?;
    tracing::info!(
        rules = rules.rules.len(),
        exceptions = rules.exceptions.len(),
        "masking rules saved"
    );
    Ok(())
}
