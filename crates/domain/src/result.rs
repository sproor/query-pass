//! Rows as they come from the server.

/// A value ready to be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Text(String),
}

pub type Row = Vec<Value>;

/// What the server says about a result column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultColumn {
    pub name: String,
    /// The database, table and column behind it. Empty when the server names none.
    pub database: String,
    pub table: String,
    pub column: String,
}
