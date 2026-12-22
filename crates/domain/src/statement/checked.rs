//! Looks behind the names of a statement: into the views it reads, and the views inside them.
//!
//! A view can call a stored function, and a stored function can do anything, also inside a
//! read-only transaction: hold a lock, write a file, change a setting of the server.

use std::collections::HashSet;

use sqlparser::ast::{Query, Statement};

use crate::schema::Catalog;

use super::{
    ReadStatement, TableRef,
    allowlist::{self, Findings},
    error::{Effect, StatementError},
    parse::{Source, on_large_stack},
    tokens,
};

/// Why an agent may not read something that its statement names.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    #[error("this login cannot see the table {0}")]
    Unknown(TableRef),
    #[error("the view {view} cannot be used: {reason}")]
    View {
        view: String,
        reason: StatementError,
    },
}

/// A read of an agent whose tables are all known and whose views do nothing but read. The fields
/// are private, so nothing else can be analysed, masked or run for an agent.
#[derive(Debug, Clone)]
pub struct CheckedRead {
    statement: ReadStatement,
    database: Option<String>,
}

impl CheckedRead {
    /// `database` is the one that table names without a database belong to.
    pub fn new(
        statement: ReadStatement,
        catalog: &Catalog,
        database: Option<&str>,
    ) -> Result<Self, CheckError> {
        let problem = problems(statement.tables(), catalog, database)
            .into_iter()
            .next();
        match problem {
            Some(problem) => {
                tracing::debug!("statement refused because of a table or view");
                Err(problem)
            }
            None => Ok(Self {
                statement,
                database: database.map(str::to_owned),
            }),
        }
    }

    pub fn statement(&self) -> &ReadStatement {
        &self.statement
    }

    pub fn database(&self) -> Option<&str> {
        self.database.as_deref()
    }
}

/// The first view behind these tables that calls a function outside the list. For the user it
/// makes a read unproven. A view that cannot be read is no reason to ask.
pub(super) fn called_function<'a>(
    tables: impl IntoIterator<Item = &'a TableRef>,
    catalog: &Catalog,
    database: Option<&str>,
) -> Option<StatementError> {
    problems(tables, catalog, database)
        .into_iter()
        .find_map(|problem| match problem {
            CheckError::View { view, reason } if reason.effect() == Effect::Unproven => {
                Some(StatementError::View {
                    view,
                    reason: Box::new(reason),
                })
            }
            _ => None,
        })
}

fn problems<'a>(
    tables: impl IntoIterator<Item = &'a TableRef>,
    catalog: &Catalog,
    database: Option<&str>,
) -> Vec<CheckError> {
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    // Each table with the database of the place that names it, and the view it is named in.
    let mut left: Vec<_> = tables
        .into_iter()
        .map(|table| (table.clone(), database.map(str::to_owned), None::<String>))
        .collect();
    left.reverse();

    while let Some((table, database, inside)) = left.pop() {
        let found = table.database.clone().or(database).and_then(|database| {
            let table = catalog.table(&database, &table.name)?;
            Some((catalog.database(&database)?.name.clone(), table))
        });
        let Some((database, found)) = found else {
            problems.push(match inside {
                None => CheckError::Unknown(table),
                Some(view) => CheckError::View {
                    view,
                    reason: StatementError::OutOfSight(table.to_string()),
                },
            });
            continue;
        };
        let Some(view) = &found.view else {
            continue;
        };
        let name = format!("{database}.{}", found.name);
        if !seen.insert(name.clone()) {
            continue;
        }

        let read = match &view.definition {
            Some(definition) => on_large_stack(|| findings(definition)),
            None => Err(StatementError::HiddenDefinition),
        };
        match read {
            Ok(Findings {
                tables,
                problems: found,
            }) => {
                problems.extend(found.into_iter().map(|reason| CheckError::View {
                    view: name.clone(),
                    reason,
                }));
                let inner = tables.into_iter().rev();
                left.extend(inner.map(|table| (table, Some(database.clone()), Some(name.clone()))));
            }
            Err(reason) => problems.push(CheckError::View { view: name, reason }),
        }
    }
    problems
}

/// The query of a view that does nothing but read.
///
/// Call it inside [`on_large_stack`] only.
pub(crate) fn clean_definition(definition: &str) -> Option<Query> {
    let (query, findings) = read_definition(definition).ok()?;
    findings.problems.is_empty().then_some(query)
}

fn findings(definition: &str) -> Result<Findings, StatementError> {
    let (_, findings) = read_definition(definition)?;
    Ok(findings)
}

/// The query of a view and what stands in the way of using it. MySQL writes definitions itself,
/// so anything unusual in one is a reason to stop.
///
/// Call it inside [`on_large_stack`] only.
fn read_definition(definition: &str) -> Result<(Query, Findings), StatementError> {
    let source = Source::read(definition)?;
    let mut statements = source.statements()?;
    let query = match (statements.pop(), statements.is_empty()) {
        (Some(Statement::Query(query)), true) => *query,
        _ => return Err(StatementError::NotARead),
    };
    let Findings { tables, problems } = allowlist::check(&query);
    let mut all = tokens::findings(&source);
    all.extend(problems);
    // Changes how the server works, not what it reads.
    all.retain(|problem| *problem != StatementError::Modifier);
    let findings = Findings {
        tables,
        problems: all,
    };
    Ok((query, findings))
}
