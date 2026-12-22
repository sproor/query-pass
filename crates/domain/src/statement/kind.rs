//! What a statement typed by the user is.

use std::ops::ControlFlow;

use sqlparser::{
    ast::{Expr, Function, Statement, visit_expressions},
    tokenizer::Token,
};

use crate::schema::Catalog;

use super::{
    TableRef,
    allowlist::{self, Findings, Walker},
    checked,
    error::{Effect, StatementError},
    functions,
    parse::{Source, on_large_stack},
    split::{self, NotSplit},
    tokens,
    write::{self, Change, Need, Right, Warning},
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
    Unreadable {
        reason: StatementError,
        warnings: Vec<Warning>,
    },
}

impl StatementKind {
    /// Looks at the statement again once its server is known. A read of a view that calls a
    /// function outside the list needs a confirmation, like a read that calls it directly.
    pub fn in_catalog(self, catalog: &Catalog, database: Option<&str>) -> Self {
        let (Self::Read { needs } | Self::Inspection { needs }) = &self else {
            return self;
        };
        let tables = needs.iter().map(|need| &need.table);
        match checked::called_function(tables, catalog, database) {
            Some(reason) => Self::UnprovenRead {
                needs: needs.clone(),
                reason,
            },
            None => self,
        }
    }
}

pub fn classify(sql: &str) -> StatementKind {
    let kind =
        on_large_stack(|| Ok(read(sql))).unwrap_or_else(|reason| StatementKind::Unreadable {
            reason,
            warnings: Vec::new(),
        });
    log(&kind);
    kind
}

fn read(sql: &str) -> StatementKind {
    // Counted before anything else: a confirmed statement is sent as text, and then the server
    // runs everything in it, whatever the parser makes of it.
    match split::pieces(sql) {
        Ok(pieces) if pieces.len() > 1 => return several(),
        Err(NotSplit) if sql.contains(';') => return several(),
        _ => {}
    }

    let source = match Source::read(sql) {
        Ok(source) => source.without_modifiers(),
        Err(reason) => {
            return StatementKind::Unreadable {
                reason,
                warnings: Vec::new(),
            };
        }
    };
    let in_text = tokens::findings(&source);
    if plain_words(&source)
        .first()
        .is_some_and(|word| word == "SHOW")
    {
        return show(&source, in_text);
    }
    let statements = match source.statements() {
        Ok(statements) => statements,
        Err(reason) => {
            let is_mod = in_text.contains(&StatementError::InfixMod);
            return StatementKind::Unreadable {
                reason: if is_mod {
                    StatementError::InfixMod
                } else {
                    reason
                },
                warnings: warnings_by_words(&source, &in_text),
            };
        }
    };
    match statements.as_slice() {
        [statement] => of_statement(statement, in_text),
        // A lone `/*! ... */` is a statement for MySQL.
        [] if in_text.contains(&StatementError::ExecutableComment) => {
            StatementKind::Change(Change::default().warn(Warning::HiddenCode))
        }
        [] => StatementKind::Unsupported {
            reason: StatementError::Empty,
        },
        _ => several(),
    }
}

fn several() -> StatementKind {
    StatementKind::Unsupported {
        reason: StatementError::SeveralStatements,
    }
}

/// The parser knows nothing about the statement, but these words are worth a warning.
fn warnings_by_words(source: &Source<'_>, in_text: &[StatementError]) -> Vec<Warning> {
    let words = plain_words(source);
    let has = |wanted: &str| words.iter().any(|word| word == wanted);
    [
        (has("DROP"), Warning::Drop),
        (has("TRUNCATE"), Warning::Truncate),
        (
            in_text.contains(&StatementError::ExecutableComment),
            Warning::HiddenCode,
        ),
    ]
    .into_iter()
    .filter_map(|(found, warning)| found.then_some(warning))
    .collect()
}

/// Unquoted words in upper case.
fn plain_words(source: &Source<'_>) -> Vec<String> {
    let words = source
        .tokens()
        .iter()
        .filter_map(|token| match &token.token {
            Token::Word(word) if word.quote_style.is_none() => Some(word.value.to_uppercase()),
            _ => None,
        });
    words.collect()
}

/// A change with everything known about it, or without needs if the server runs more than the app
/// can read.
fn change(statement: &Statement, in_text: &[StatementError]) -> StatementKind {
    let mut change = write::analyse(statement, Walker::default());
    if in_text.contains(&StatementError::ExecutableComment) {
        change.needs = None;
        change = change.warn(Warning::HiddenCode);
    }
    StatementKind::Change(change)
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
            match worst(in_text.iter().cloned().chain(problems)) {
                None => StatementKind::Read { needs },
                Some(reason) if reason.effect() == Effect::Unproven => {
                    StatementKind::UnprovenRead { needs, reason }
                }
                Some(_) => change(statement, &in_text),
            }
        }
        Statement::Explain {
            analyze, statement, ..
        } if is_change_of_rows(statement) && !analyze => {
            let needs = write::analyse(statement, Walker::default()).needs;
            let needs = needs.unwrap_or_default();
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
        _ => change(statement, &in_text),
    }
}

/// `SHOW` is judged by its words. For most of its forms the parser keeps only a list of names and
/// loses the rest, a function in a filter included, and some forms it does not know at all. None
/// of them changes anything by itself.
fn show(source: &Source<'_>, mut in_text: Vec<StatementError>) -> StatementKind {
    if has_call(source) {
        in_text.push(StatementError::ShowFilter);
    }
    let needs = shown_table(source).into_iter().map(|table| Need {
        right: Right::Select,
        table,
    });
    let needs = needs.collect();
    match worst(in_text) {
        None => StatementKind::Inspection { needs },
        Some(reason) if reason.effect() == Effect::Unproven => {
            StatementKind::UnprovenRead { needs, reason }
        }
        Some(_) => StatementKind::Change(Change::default().warn(Warning::HiddenCode)),
    }
}

/// Whether a function or a query stands in the filter. `IN ('a', 'b')` is neither.
fn has_call(source: &Source<'_>) -> bool {
    let harmless = ["AND", "IN", "NOT", "OR", "WHERE"];
    let mut last: Option<&Token> = None;
    for token in source.tokens().iter().map(|token| &token.token) {
        match (last, token) {
            (_, Token::Whitespace(_)) => continue,
            (Some(Token::Word(word)), Token::LParen) => {
                let known = harmless
                    .iter()
                    .any(|known| word.value.eq_ignore_ascii_case(known));
                if word.quote_style.is_some() || !known {
                    return true;
                }
            }
            (_, Token::Word(word)) if word.value.eq_ignore_ascii_case("SELECT") => return true,
            _ => {}
        }
        last = Some(token);
    }
    false
}

/// The table in `SHOW CREATE TABLE t`, `SHOW COLUMNS FROM t FROM db`, `SHOW INDEX IN db.t`.
fn shown_table(source: &Source<'_>) -> Option<TableRef> {
    let tokens = source.tokens().iter().map(|token| &token.token);
    let tokens: Vec<_> = tokens
        .filter(|token| !matches!(token, Token::Whitespace(_)))
        .collect();
    let is = |index: usize, words: &[&str]| match tokens.get(index) {
        Some(Token::Word(word)) if word.quote_style.is_none() => words
            .iter()
            .any(|known| word.value.eq_ignore_ascii_case(known)),
        _ => false,
    };
    let name = |index: usize| match tokens.get(index) {
        Some(Token::Word(word)) => Some(word.value.clone()),
        _ => None,
    };

    let mut at = 1;
    while is(at, &["FULL", "EXTENDED"]) {
        at += 1;
    }
    let lists = ["COLUMNS", "FIELDS", "INDEX", "INDEXES", "KEYS"];
    let created = is(at, &["CREATE"]) && is(at + 1, &["TABLE", "VIEW"]);
    if !created && !(is(at, &lists) && is(at + 1, &["FROM", "IN"])) {
        return None;
    }
    at += 2;
    let first = name(at)?;
    if tokens.get(at + 1) == Some(&&Token::Period) {
        return Some(TableRef {
            database: Some(first),
            name: name(at + 2)?,
        });
    }
    let database = is(at + 1, &["FROM", "IN"]).then(|| name(at + 2)).flatten();
    Some(TableRef {
        database,
        name: first,
    })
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
        StatementKind::Unreadable { warnings, .. } => ("unreadable", warnings),
    };
    tracing::debug!(kind = name, ?warnings, "statement classified");
}
