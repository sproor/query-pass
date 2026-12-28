//! What an SQL text is and whether it may run.

mod allowlist;
mod checked;
mod cleared;
mod dialect;
mod error;
mod functions;
mod kind;
pub(crate) mod parse;
mod permit;
mod read;
mod secrets;
mod split;
mod tokens;
mod write;

use std::fmt;

use sqlparser::ast::{Query, Statement};

pub use allowlist::INTRODUCERS;
pub(crate) use allowlist::{is_dual, is_introducer, is_typed_literal, table_ref};
pub(crate) use checked::clean_definition;
pub use checked::{CheckError, CheckedRead, Shape, TableShape};
pub use cleared::{Approval, ApprovalRequest, ClearanceError, ClearedRead};
pub use error::{Effect, StatementError};
pub use functions::ALLOWED_FUNCTIONS;
pub(crate) use functions::{is_allowed as is_allowed_function, plain_name};
pub use kind::{ShownDatabase, StatementKind, classify};
pub use permit::{Moment, PERMIT_LASTS, Permit, Permits};
pub use read::ReadStatement;
pub use secrets::{has_left_out_password, without_passwords};
pub use split::{may_be_sent_as_text, single_statement, statement_at};
pub(crate) use tokens::is_row_id;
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

/// The query of an already accepted statement.
pub(crate) fn read_query(statements: &[Statement]) -> Option<&Query> {
    match statements {
        [statement] => match allowlist::read(statement).ok()? {
            allowlist::Read::Query(query) | allowlist::Read::Explain(query) => Some(query),
        },
        _ => None,
    }
}
