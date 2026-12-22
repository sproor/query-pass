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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    /// `INVISIBLE` columns are not part of `*`.
    #[serde(default)]
    pub invisible: bool,
    /// The expression of a generated column, as the server writes it.
    #[serde(default)]
    pub generated: Option<String>,
    /// As the server writes it, for example `varchar(100)` or `enum('new','paid')`. Empty in a
    /// structure that was remembered by an older version.
    #[serde(default)]
    pub data_type: String,
    #[serde(default)]
    pub nullable: bool,
    /// `PRI`, `UNI`, `MUL` or nothing.
    #[serde(default)]
    pub key: String,
    pub rights: BTreeSet<Right>,
}

/// What the type of a column says about its values. Some names look personal, but the type shows
/// that nothing personal can stand there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Holds {
    /// Text, or not known.
    #[default]
    Anything,
    /// Yes or no.
    Flag,
    WholeNumber,
    /// A number with digits after the point: an amount or a rate, never a number of a document.
    Fraction,
    /// A date, with or without a time.
    Moment,
}

impl Column {
    pub fn holds(&self) -> Holds {
        let data_type = self.data_type.to_ascii_lowercase();
        let (name, rest) = data_type
            .split_once(['(', ' '])
            .unwrap_or((data_type.as_str(), ""));
        match name {
            "tinyint" | "bit" if rest.starts_with("1)") => Holds::Flag,
            "tinyint" | "smallint" | "mediumint" | "int" | "bigint" => Holds::WholeNumber,
            "float" | "double" => Holds::Fraction,
            "decimal" => {
                let scale = rest.split(')').next().and_then(|size| size.split_once(','));
                match scale {
                    Some((_, scale)) if scale.trim() != "0" => Holds::Fraction,
                    _ => Holds::Anything,
                }
            }
            "date" | "datetime" | "timestamp" => Holds::Moment,
            _ => Holds::Anything,
        }
    }

    pub fn is_readable(&self) -> bool {
        self.rights.contains(&Right::Select)
    }

    /// Holds text, so it could hold personal data.
    pub fn is_text(&self) -> bool {
        let data_type = self.data_type.to_ascii_lowercase();
        let name = data_type.split(['(', ' ']).next().unwrap_or_default();
        ["char", "varchar", "json"].contains(&name) || name.ends_with("text")
    }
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
