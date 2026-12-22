use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::statement::Right;

/// What one login can see on its server, as it was at the last check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub table_names: TableNames,
    /// The server refuses changes from everybody.
    pub read_only: bool,
    #[serde(default)]
    pub server: ServerInfo,
    pub databases: Vec<Database>,
}

/// What tells one server from another.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInfo {
    pub version: String,
    pub hostname: String,
    /// Different for every server, also when one is a copy of the other.
    pub uuid: String,
}

/// How the server compares names of databases, tables and table aliases
/// (`lower_case_table_names`). Column names never depend on case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableNames {
    CaseSensitive,
    CaseInsensitive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Database {
    pub name: String,
    /// Rights to create something new in it.
    #[serde(default)]
    pub rights: BTreeSet<Right>,
    pub tables: Vec<Table>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    /// `None` for an ordinary table.
    #[serde(default)]
    pub view: Option<View>,
    /// Rights that do not depend on columns. `SELECT`, `INSERT` and `UPDATE` belong to columns.
    #[serde(default)]
    pub rights: BTreeSet<Right>,
    /// The table has more columns than the login can see.
    #[serde(default)]
    pub has_hidden_columns: bool,
    /// In the order of the table.
    pub columns: Vec<Column>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    /// `None` when the login may not read it.
    pub definition: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    /// `INVISIBLE` columns are not part of `*`.
    #[serde(default)]
    pub invisible: bool,
    /// The expression of a generated column, as the server writes it.
    #[serde(default)]
    pub generated: Option<String>,
    /// Holds text, so it could hold personal data.
    #[serde(default)]
    pub is_text: bool,
    pub rights: BTreeSet<Right>,
}

impl TableNames {
    pub fn same(self, left: &str, right: &str) -> bool {
        match self {
            Self::CaseSensitive => left == right,
            Self::CaseInsensitive => left.to_lowercase() == right.to_lowercase(),
        }
    }
}

impl Catalog {
    pub fn database(&self, name: &str) -> Option<&Database> {
        self.databases
            .iter()
            .find(|database| self.table_names.same(&database.name, name))
    }

    pub fn table(&self, database: &str, name: &str) -> Option<&Table> {
        self.database(database)?
            .tables
            .iter()
            .find(|table| self.table_names.same(&table.name, name))
    }
}
