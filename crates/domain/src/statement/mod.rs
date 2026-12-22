//! What an SQL text is and whether it may run.

mod allowlist;
mod dialect;
mod error;
mod functions;
mod kind;
pub(crate) mod parse;
mod read;
mod split;
mod tokens;
mod write;

use std::fmt;

pub use error::{Effect, StatementError};
pub use functions::ALLOWED_FUNCTIONS;
pub use kind::{StatementKind, classify};
pub use read::ReadStatement;
pub use split::statement_at;
pub use write::{Change, Need, Right, Warning};

/// A table as it is written in a statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TableRef {
    pub database: Option<String>,
    pub name: String,
}

impl fmt::Display for TableRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(database) = &self.database {
            write!(f, "{database}.")?;
        }
        f.write_str(&self.name)
    }
}

/// Databases that belong to MySQL itself. They can show other users' queries and column statistics
/// with real values, so agents never reach them.
pub fn is_system_database(name: &str) -> bool {
    ["information_schema", "mysql", "performance_schema", "sys"]
        .iter()
        .any(|system| name.eq_ignore_ascii_case(system))
}
