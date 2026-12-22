use super::{
    TableRef,
    allowlist::{self, Read},
    error::StatementError,
    parse::{Source, on_large_stack},
    tokens,
};

/// A statement accepted by the allowlist as a plain read.
///
/// The fields are private, so [`ReadStatement::parse`] is the only way to get one.
#[derive(Debug, Clone)]
pub struct ReadStatement {
    sql: String,
    tables: Vec<TableRef>,
    with_names: Vec<TableRef>,
    explain: bool,
}

impl ReadStatement {
    /// The longest text of an agent, in bytes. The user has to be able to read it.
    pub const MAX_TEXT: usize = 32 * 1024;

    pub fn parse(sql: &str) -> Result<Self, StatementError> {
        let read = on_large_stack(|| {
            if sql.len() > Self::MAX_TEXT {
                return Err(StatementError::TooLong);
            }
            let source = Source::read(sql)?;
            if let Some(problem) = tokens::findings(&source).into_iter().next() {
                return Err(problem);
            }

            let statements = source.statements()?;
            let [statement] = statements.as_slice() else {
                return Err(match statements.len() {
                    0 => StatementError::Empty,
                    _ => StatementError::SeveralStatements,
                });
            };
            let (query, explain) = match allowlist::read(statement)? {
                Read::Query(query) => (query, false),
                Read::Explain(query) => (query, true),
            };
            let findings = allowlist::check(query);
            match findings.problems.into_iter().next() {
                Some(problem) => Err(problem),
                None => Ok(Self {
                    sql: sql.to_owned(),
                    tables: findings.tables,
                    with_names: findings.with_names,
                    explain,
                }),
            }
        });
        // Only the name of the reason: the rest can quote the statement and hold personal data.
        if let Err(problem) = &read {
            let reason = format!("{problem:?}");
            let reason = reason.split('(').next();
            tracing::debug!(reason, "statement refused");
        }
        read
    }

    pub fn sql(&self) -> &str {
        &self.sql
    }

    /// Tables named in the statement, without names from `WITH`.
    pub fn tables(&self) -> &[TableRef] {
        &self.tables
    }

    /// Names from `WITH` that are used as tables.
    pub(super) fn with_names(&self) -> &[TableRef] {
        &self.with_names
    }

    pub fn is_explain(&self) -> bool {
        self.explain
    }
}
