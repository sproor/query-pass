//! What a statement typed by the user is.

use std::ops::ControlFlow;

use sqlparser::ast::{Expr, Function, Statement, visit_expressions};

use super::{
    allowlist::{self, Findings},
    error::{Effect, StatementError},
    functions,
    parse::{Source, on_large_stack},
    tokens,
    write::{self, Change, Need, Right},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatementKind {
    /// Proven to be a read. Runs at once.
    Read { needs: Vec<Need> },
    /// Probably a read, but something in it could do more. Needs a confirmation that shows
    /// `reason`; the profile is chosen as for a read.
    UnprovenRead {
        needs: Vec<Need>,
        reason: StatementError,
    },
    /// `SHOW`, `DESCRIBE` and `EXPLAIN` without `ANALYZE`. Runs at once.
    Inspection { needs: Vec<Need> },
    /// Everything that is not proven to be a read. Needs a confirmation.
    Change(Change),
    /// Never runs, also not after a confirmation.
    Unsupported { reason: StatementError },
    /// Nothing is known about it: the user picks the profile and confirms.
    Unreadable { reason: StatementError },
}

pub fn classify(sql: &str) -> StatementKind {
    let kind = on_large_stack(|| {
        let source = Source::read(sql)?;
        let in_text = tokens::findings(&source);
        let statements = source.statements()?;
        match statements.as_slice() {
            [statement] => Ok(of_statement(statement, in_text)),
            // A lone `/*! ... */` is a statement for MySQL.
            [] if in_text.contains(&StatementError::ExecutableComment) => {
                Ok(StatementKind::Change(Change::default()))
            }
            [] => Ok(StatementKind::Unsupported {
                reason: StatementError::Empty,
            }),
            _ => Ok(StatementKind::Unsupported {
                reason: StatementError::SeveralStatements,
            }),
        }
    })
    .unwrap_or_else(|reason| StatementKind::Unreadable { reason });
    log(&kind);
    kind
}

fn of_statement(statement: &Statement, in_text: Vec<StatementError>) -> StatementKind {
    match statement {
        Statement::Query(query) => {
            let Findings { tables, problems } = allowlist::check(query);
            let needs = tables.into_iter().map(|table| Need {
                right: Right::Select,
                table,
            });
            let needs = needs.collect();
            match worst(in_text.into_iter().chain(problems)) {
                None => StatementKind::Read { needs },
                Some(reason) if reason.effect() == Effect::Unproven => {
                    StatementKind::UnprovenRead { needs, reason }
                }
                Some(_) => StatementKind::Change(write::analyse(statement)),
            }
        }
        Statement::Explain {
            analyze, statement, ..
        } if is_change_of_rows(statement) && !analyze => {
            let needs = write::analyse(statement).needs.unwrap_or_default();
            inspection(statement, in_text, needs)
        }
        Statement::Explain {
            analyze, statement, ..
        } => match of_statement(statement, in_text) {
            // `EXPLAIN ANALYZE` runs the query.
            StatementKind::Read { needs } if *analyze => StatementKind::UnprovenRead {
                needs,
                reason: StatementError::ExplainOption,
            },
            StatementKind::Read { needs } => StatementKind::Inspection { needs },
            other => other,
        },
        Statement::ExplainTable { table_name, .. } => {
            let table = allowlist::table_ref(table_name);
            let needs = table.into_iter().map(|table| Need {
                right: Right::Select,
                table,
            });
            inspection(statement, in_text, needs.collect())
        }
        Statement::ShowFunctions { .. }
        | Statement::ShowVariable { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowProcessList { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowCharset(_)
        | Statement::ShowTables { .. }
        | Statement::ShowViews { .. }
        | Statement::ShowCollation { .. } => inspection(statement, in_text, Vec::new()),
        Statement::StartTransaction { .. }
        | Statement::Commit { .. }
        | Statement::Rollback { .. }
        | Statement::Savepoint { .. }
        | Statement::ReleaseSavepoint { .. }
        | Statement::Use(_)
        | Statement::Set(_)
        | Statement::Lock(_)
        | Statement::LockTables { .. }
        | Statement::UnlockTables => StatementKind::Unsupported {
            reason: StatementError::SessionStatement,
        },
        _ => StatementKind::Change(write::analyse(statement)),
    }
}

/// `EXPLAIN` plans these without running them.
fn is_change_of_rows(statement: &Statement) -> bool {
    matches!(
        statement,
        Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_)
    )
}

/// `SHOW ... WHERE` can call a function, so it is not harmless in every form.
fn inspection(
    statement: &Statement,
    in_text: Vec<StatementError>,
    needs: Vec<Need>,
) -> StatementKind {
    let mut problems = in_text;
    let _ = visit_expressions(statement, |expr| {
        match expr {
            Expr::Function(function) => problems.extend(unknown(function)),
            Expr::Subquery(query)
            | Expr::Exists {
                subquery: query, ..
            } => {
                problems.extend(allowlist::check(query).problems);
            }
            _ => {}
        }
        ControlFlow::<()>::Continue(())
    });
    match worst(problems) {
        None => StatementKind::Inspection { needs },
        Some(reason) if reason.effect() == Effect::Unproven => {
            StatementKind::UnprovenRead { needs, reason }
        }
        Some(_) => StatementKind::Change(Change::default()),
    }
}

fn unknown(function: &Function) -> Option<StatementError> {
    let name = functions::plain_name(function).map(|name| name.value.as_str());
    let allowed = name.is_some_and(functions::is_allowed);
    (!allowed).then(|| StatementError::UnknownFunction(function.name.to_string()))
}

/// The first of the heaviest problems, or `None` if they mean nothing to the user.
fn worst(problems: impl IntoIterator<Item = StatementError>) -> Option<StatementError> {
    let mut worst: Option<StatementError> = None;
    for problem in problems {
        let heaviest = worst
            .as_ref()
            .map_or(Effect::Harmless, StatementError::effect);
        if problem.effect() > heaviest {
            worst = Some(problem);
        }
    }
    worst
}

fn log(kind: &StatementKind) {
    let (name, warnings): (_, &[_]) = match kind {
        StatementKind::Read { .. } => ("read", &[]),
        StatementKind::UnprovenRead { .. } => ("unproven read", &[]),
        StatementKind::Inspection { .. } => ("inspection", &[]),
        StatementKind::Change(change) => ("change", &change.warnings),
        StatementKind::Unsupported { .. } => ("unsupported", &[]),
        StatementKind::Unreadable { .. } => ("unreadable", &[]),
    };
    tracing::debug!(kind = name, ?warnings, "statement classified");
}
