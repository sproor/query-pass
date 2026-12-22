//! Looks behind the names of a statement: into the views it reads, and the views inside them.
//!
//! A view can call a stored function, and a stored function can do anything, also inside a
//! read-only transaction: hold a lock, write a file, change a setting of the server.

use std::collections::HashSet;

use sqlparser::ast::{Query, Statement};

use crate::schema::{Catalog, Column, View};

use super::{
    ReadStatement, TableRef,
    allowlist::{self, Findings},
    error::{Effect, StatementError},
    is_system_database,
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

/// Everything the analysis of a statement was built on: its tables and the views and tables behind
/// them. If one of them is different on the server, the masks would sit on the wrong columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shape {
    /// The server that the structure comes from.
    pub server_uuid: String,
    pub tables: Vec<TableShape>,
}

/// What one table or view looked like. Rights are left out: the server checks them itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableShape {
    pub database: String,
    pub name: String,
    columns: Vec<ColumnShape>,
    /// The definition of a view.
    view: Option<View>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ColumnShape {
    name: String,
    data_type: String,
    invisible: bool,
    generated: Option<String>,
}

impl TableShape {
    pub fn new(database: &str, name: &str, columns: &[Column], view: Option<&View>) -> Self {
        // Nothing is known about the others, and nothing of them comes out.
        let readable = columns.iter().filter(|column| column.is_readable());
        let columns = readable.map(|column| ColumnShape {
            name: column.name.clone(),
            data_type: column.data_type.clone(),
            invisible: column.invisible,
            generated: column.generated.clone(),
        });
        Self {
            database: database.to_owned(),
            name: name.to_owned(),
            columns: columns.collect(),
            view: view.cloned(),
        }
    }
}

/// A read of an agent whose tables are all known and whose views do nothing but read. The fields
/// are private, so nothing else can be analysed, masked or run for an agent.
#[derive(Debug, Clone)]
pub struct CheckedRead {
    statement: ReadStatement,
    database: Option<String>,
    shape: Shape,
}

impl CheckedRead {
    /// `database` is the one that table names without a database belong to.
    pub fn new(
        statement: ReadStatement,
        catalog: &Catalog,
        database: Option<&str>,
    ) -> Result<Self, CheckError> {
        let behind = behind(
            statement.tables(),
            statement.with_names(),
            catalog,
            database,
        );
        match behind.problems.into_iter().next() {
            Some(problem) => {
                tracing::debug!("statement refused because of a table or view");
                Err(problem)
            }
            None => Ok(Self {
                statement,
                database: database.map(str::to_owned),
                shape: Shape {
                    server_uuid: catalog.server.uuid.clone(),
                    tables: behind.tables,
                },
            }),
        }
    }

    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    pub fn statement(&self) -> &ReadStatement {
        &self.statement
    }

    pub fn database(&self) -> Option<&str> {
        self.database.as_deref()
    }
}

/// The first view behind these tables that could do more than read. For the user it makes a read
/// unproven, and so does a table that the app does not know: it can be a new view. A view whose
/// definition the login may not see is no reason to ask, because the session is read-only.
pub(super) fn called_function<'a>(
    tables: impl IntoIterator<Item = &'a TableRef>,
    with_names: &[TableRef],
    catalog: &Catalog,
    database: Option<&str>,
) -> Option<StatementError> {
    behind(tables, with_names, catalog, database)
        .problems
        .into_iter()
        .find_map(|problem| match problem {
            CheckError::View { view, reason } if reason.effect() >= Effect::Unproven => {
                Some(StatementError::View {
                    view,
                    reason: Box::new(reason),
                })
            }
            // Everybody can read these, and nothing about them is remembered.
            CheckError::Unknown(table)
                if !table.database.as_deref().is_some_and(is_system_database) =>
            {
                Some(StatementError::UnknownTable(table.to_string()))
            }
            _ => None,
        })
}

/// What a statement reads, through all views.
struct Behind {
    tables: Vec<TableShape>,
    problems: Vec<CheckError>,
}

/// `with_names` are looked at only where the catalog has a view of that name.
fn behind<'a>(
    tables: impl IntoIterator<Item = &'a TableRef>,
    with_names: &[TableRef],
    catalog: &Catalog,
    database: Option<&str>,
) -> Behind {
    let mut shapes = Vec::new();
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    let views = |names: &[TableRef], database: Option<&str>| {
        let is_view = |name: &&TableRef| {
            let found = database.and_then(|database| catalog.table(database, &name.name));
            found.is_some_and(|table| table.view.is_some())
        };
        names.iter().filter(is_view).cloned().collect::<Vec<_>>()
    };
    // Each table with the database of the place that names it, and the view it is named in.
    let mut left: Vec<_> = tables
        .into_iter()
        .cloned()
        .chain(views(with_names, database))
        .map(|table| (table, database.map(str::to_owned), None::<String>))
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
        if !seen.insert((database.clone(), found.name.clone())) {
            continue;
        }
        let view = found.view.as_ref();
        shapes.push(TableShape::new(
            &database,
            &found.name,
            &found.columns,
            view,
        ));
        let Some(view) = view else {
            continue;
        };
        let name = format!("{database}.{}", found.name);

        let read = match &view.definition {
            Some(definition) => on_large_stack(|| findings(definition)),
            None => Err(StatementError::HiddenDefinition),
        };
        match read {
            Ok(Findings {
                mut tables,
                with_names,
                problems: found,
            }) => {
                problems.extend(found.into_iter().map(|reason| CheckError::View {
                    view: name.clone(),
                    reason,
                }));
                tables.extend(views(&with_names, Some(&database)));
                let inner = tables.into_iter().rev();
                left.extend(inner.map(|table| (table, Some(database.clone()), Some(name.clone()))));
            }
            Err(reason) => problems.push(CheckError::View { view: name, reason }),
        }
    }
    Behind {
        tables: shapes,
        problems,
    }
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
    let Findings {
        tables,
        with_names,
        problems,
    } = allowlist::check(&query);
    let mut all = tokens::findings(&source);
    all.extend(problems);
    // The first changes how the server works, not what it reads. The second is a column of
    // unknown origin.
    let is_harmless = |problem: &StatementError| {
        matches!(problem, StatementError::Modifier | StatementError::RowId)
    };
    all.retain(|problem| !is_harmless(problem));
    let findings = Findings {
        tables,
        with_names,
        problems: all,
    };
    Ok((query, findings))
}
