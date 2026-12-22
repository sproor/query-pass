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

use sqlparser::ast::{Query, Statement};

pub(crate) use allowlist::table_ref;
pub use error::{Effect, StatementError};
pub use functions::ALLOWED_FUNCTIONS;
pub(crate) use functions::plain_name;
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

/// The query of an already accepted statement.
pub(crate) fn read_query(statements: &[Statement]) -> Option<&Query> {
    match statements {
        [statement] => match allowlist::read(statement).ok()? {
            allowlist::Read::Query(query) | allowlist::Read::Explain(query) => Some(query),
        },
        _ => None,
    }
}

/// The query behind a view, if all of it is understood. Its functions do not matter here: the
/// definition is only used to find out where values come from.
///
/// Call it inside [`parse::on_large_stack`] only.
pub(crate) fn view_query(definition: &str) -> Option<Query> {
    let source = parse::Source::read(definition).ok()?;
    let mut statements = source.statements().ok()?;
    let query = match (statements.pop(), statements.is_empty()) {
        (Some(Statement::Query(query)), true) => *query,
        _ => return None,
    };
    let is_known = |problem| {
        matches!(
            problem,
            StatementError::UnknownFunction(_)
                | StatementError::FunctionSpelling(_)
                | StatementError::SystemDatabase(_)
        )
    };
    let mut problems = tokens::findings(&source)
        .into_iter()
        .chain(allowlist::check(&query).problems);
    problems.all(is_known).then_some(query)
}
