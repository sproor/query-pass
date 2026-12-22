//! What a statement typed by the user is.

use std::ops::ControlFlow;

use sqlparser::{
    ast::{
        Expr, FromTable, Query, SetExpr, Statement, TableFactor, TableWithJoins, visit_expressions,
    },
    tokenizer::Token,
};

use crate::schema::Catalog;

use super::{
    TableRef,
    allowlist::{self, Findings, Walker},
    checked,
    error::{Effect, StatementError},
    functions,
    parse::{self, Source, on_large_stack},
    split, tokens,
    write::{self, Change, Need, Right, Warning},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatementKind {
    /// Proven to be a read. Runs at once.
    Read {
        needs: Vec<Need>,
        /// Names from `WITH` that are used as tables. The catalog can have a view of that name.
        with_names: Vec<TableRef>,
    },
    /// Probably a read, but something in it could do more. Needs a confirmation that shows
    /// `reason`; the profile is chosen as for a read.
    UnprovenRead {
        needs: Vec<Need>,
        reason: StatementError,
    },
    /// `SHOW`, `DESCRIBE` and `EXPLAIN` without `ANALYZE`. Runs at once.
    Inspection {
        needs: Vec<Need>,
        with_names: Vec<TableRef>,
        database: ShownDatabase,
    },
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

/// The database that a statement such as `SHOW TABLES` is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShownDatabase {
    NotNeeded,
    Named(String),
    /// It needs one and names none.
    Missing,
}

impl StatementKind {
    /// Looks at the statement again once its server is known. A read of a view that calls a
    /// function outside the list, or that the app cannot read, needs a confirmation.
    pub fn in_catalog(self, catalog: &Catalog, database: Option<&str>) -> Self {
        let (Self::Read { needs, with_names }
        | Self::Inspection {
            needs, with_names, ..
        }) = &self
        else {
            return self;
        };
        let tables = needs.iter().map(|need| &need.table);
        match checked::called_function(tables, with_names, catalog, database) {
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
    if split::single_statement(sql) == Err(StatementError::SeveralStatements) {
        return several();
    }

    let source = match Source::read(sql) {
        Ok(source) if split::is_routine(&source) => return routine(sql),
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
        [Statement::Set(_)] if is_set_that_lasts(&source) => StatementKind::Unsupported {
            reason: StatementError::SetThatLasts,
        },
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

/// The body of a routine can do anything, and later. The app does not look into it.
fn routine(sql: &str) -> StatementKind {
    let is_simple = !sql.trim_end().trim_end_matches(';').contains(';');
    StatementKind::Change(if is_simple {
        Change::default()
    } else {
        Change::default().warn(Warning::Routine)
    })
}

/// Whether an `UPDATE` or `DELETE` has no `WHERE` of its own.
fn has_no_where(source: &Source<'_>) -> bool {
    let mut parentheses = 0_usize;
    let mut words = Vec::new();
    for token in source.tokens() {
        match &token.token {
            Token::LParen => parentheses += 1,
            Token::RParen => parentheses = parentheses.saturating_sub(1),
            Token::Word(word) if parentheses == 0 && word.quote_style.is_none() => {
                words.push(word.value.to_uppercase());
            }
            _ => {}
        }
    }
    let changes_rows = match words.first().map(String::as_str) {
        Some("UPDATE" | "DELETE") => true,
        // Behind the definitions the first of these words is the statement.
        Some("WITH") => {
            let mut words = words.iter().map(String::as_str);
            let found = words.find(|word| ["SELECT", "UPDATE", "DELETE", "TABLE"].contains(word));
            matches!(found, Some("UPDATE" | "DELETE"))
        }
        _ => false,
    };
    changes_rows && !words.iter().any(|word| word == "WHERE")
}

/// The parser knows nothing about the statement, but these words are worth a warning.
fn warnings_by_words(source: &Source<'_>, in_text: &[StatementError]) -> Vec<Warning> {
    let words = plain_words(source);
    let has = |wanted: &str| words.iter().any(|word| word == wanted);
    [
        (has_no_where(source), Warning::NoWhere),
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

/// `SET GLOBAL` and `SET PASSWORD = 'x'`. All other forms that the parser reads end with their
/// connection.
fn is_set_that_lasts(source: &Source<'_>) -> bool {
    let words = plain_words(source);
    let mut words = words.iter().map(String::as_str);
    words.next() == Some("SET")
        && match words.next() {
            Some("PASSWORD" | "GLOBAL" | "@@GLOBAL") => true,
            _ => words.any(|word| ["GLOBAL", "@@GLOBAL"].contains(&word)),
        }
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
            let Findings {
                tables,
                with_names,
                problems,
            } = allowlist::check(query);
            let needs = tables.into_iter().map(|table| Need {
                right: Right::Select,
                table,
            });
            let needs = needs.collect();
            match worst(in_text.iter().cloned().chain(problems)) {
                None => StatementKind::Read { needs, with_names },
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
            // The server can run a subquery to plan the statement.
            let mut problems = in_text;
            if !is_simple_change(statement) {
                problems.push(StatementError::PlanOfChange);
            }
            inspection(problems, with_definitions(needs), Vec::new())
        }
        Statement::Explain {
            analyze, statement, ..
        } => match of_statement(statement, in_text) {
            // `EXPLAIN ANALYZE` runs the query.
            StatementKind::Read { needs, .. } if *analyze => StatementKind::UnprovenRead {
                needs: with_definitions(needs),
                reason: StatementError::ExplainOption,
            },
            StatementKind::Read { needs, with_names } => StatementKind::Inspection {
                needs: with_definitions(needs),
                with_names,
                database: ShownDatabase::NotNeeded,
            },
            other => other,
        },
        Statement::ExplainTable { table_name, .. } => {
            let table = allowlist::table_ref(table_name);
            let needs = table.into_iter().map(|table| Need {
                right: Right::Select,
                table,
            });
            inspection(in_text, needs.collect(), Vec::new())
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

/// The plan of a view shows its definition, so the server asks for the right to see it.
fn with_definitions(mut needs: Vec<Need>) -> Vec<Need> {
    let tables: Vec<_> = needs
        .iter()
        .filter(|need| need.right == Right::Select)
        .map(|need| need.table.clone())
        .collect();
    needs.extend(tables.into_iter().map(|table| Need {
        right: Right::ShowView,
        table,
    }));
    needs
}

/// `SHOW` is judged by its words. For most of its forms the parser keeps only a list of names and
/// loses the rest, a function in a filter included, and some forms it does not know at all. None
/// of them changes anything by itself.
fn show(source: &Source<'_>, mut in_text: Vec<StatementError>) -> StatementKind {
    let tokens = source.tokens().iter().map(|token| &token.token);
    let is_space = |token: &&Token| matches!(token, Token::Whitespace(_) | Token::EOF);
    let mut tokens: Vec<_> = tokens.filter(|token| !is_space(token)).collect();
    while tokens.last() == Some(&&Token::SemiColon) {
        tokens.pop();
    }

    let filter = tokens.iter().position(|token| is_word(token, &["WHERE"]));
    let (head, filter) = tokens.split_at(filter.unwrap_or(tokens.len()));
    let is_harmless = !has_call(head) && filter.get(1..).is_none_or(is_simple_filter);
    if !is_harmless {
        in_text.push(StatementError::ShowFilter);
    }
    let (needs, database) = match shown(head) {
        Shown::Table(table, rights) => {
            let need = |right: &Right| Need {
                right: *right,
                table: table.clone(),
            };
            let needs = rights.iter().map(need).collect();
            (needs, ShownDatabase::NotNeeded)
        }
        Shown::Database(database) => (Vec::new(), database),
    };
    let is = |index: usize, name: &str| tokens.get(index).is_some_and(|t| is_word(t, &[name]));
    let names_accounts = (is(1, "GRANTS") && is(2, "FOR")) || (is(1, "CREATE") && is(2, "USER"));
    if names_accounts && filter.is_empty() {
        // The sign between the two parts of an account: 'app_user'@'%'.
        in_text.retain(|finding| {
            !matches!(finding, StatementError::UserVariable(_))
                && *finding != StatementError::Token("@".to_owned())
        });
    }
    let has_hidden_code = in_text.contains(&StatementError::ExecutableComment);
    match worst(in_text) {
        None => StatementKind::Inspection {
            needs,
            with_names: Vec::new(),
            database,
        },
        Some(reason) if reason.effect() == Effect::Unproven => {
            StatementKind::UnprovenRead { needs, reason }
        }
        Some(_) if has_hidden_code => {
            StatementKind::Change(Change::default().warn(Warning::HiddenCode))
        }
        Some(_) => StatementKind::Change(Change::default()),
    }
}

fn is_word(token: &Token, words: &[&str]) -> bool {
    match token {
        Token::Word(word) if word.quote_style.is_none() => words
            .iter()
            .any(|known| word.value.eq_ignore_ascii_case(known)),
        _ => false,
    }
}

/// `name = 'text'` or `name LIKE 'text'`, also several of them joined by `AND` and `OR`.
fn is_simple_filter(tokens: &[&Token]) -> bool {
    let mut left = tokens.iter().copied().peekable();
    loop {
        if !matches!(left.next(), Some(Token::Word(_))) {
            return false;
        }
        left.next_if(|token| is_word(token, &["NOT"]));
        let is_comparison = left.next().is_some_and(|token| {
            is_word(token, &["LIKE"])
                || matches!(
                    token,
                    Token::Eq | Token::Neq | Token::Lt | Token::Gt | Token::LtEq | Token::GtEq
                )
        });
        if !is_comparison || !left.next().is_some_and(parse::is_literal) {
            return false;
        }
        match left.next() {
            None => return true,
            Some(token) if is_word(token, &["AND", "OR"]) => {}
            Some(_) => return false,
        }
    }
}

/// Whether a function or a query stands in front of the filter.
fn has_call(tokens: &[&Token]) -> bool {
    let has_parentheses = tokens
        .windows(2)
        .any(|pair| matches!(pair, [Token::Word(_), Token::LParen]));
    has_parentheses || tokens.iter().any(|token| is_word(token, &["SELECT"]))
}

enum Shown {
    /// The rights that the server asks for as well.
    Table(TableRef, &'static [Right]),
    Database(ShownDatabase),
}

/// What `SHOW CREATE TABLE t`, `SHOW COLUMNS FROM t FROM db`, `SHOW INDEX IN db.t` and
/// `SHOW TABLES FROM db` are about.
fn shown(tokens: &[&Token]) -> Shown {
    let is = |index: usize, words: &[&str]| tokens.get(index).is_some_and(|t| is_word(t, words));
    let name = |index: usize| match tokens.get(index) {
        Some(Token::Word(word)) => Some(word.value.clone()),
        _ => None,
    };
    let from = ["FROM", "IN"];

    let mut at = 1;
    while is(at, &["FULL", "EXTENDED"]) {
        at += 1;
    }
    let in_database = is(at, &["TABLES", "TRIGGERS", "EVENTS"])
        || (is(at, &["TABLE"]) && is(at + 1, &["STATUS"]));
    if in_database {
        at += if is(at, &["TABLE"]) { 2 } else { 1 };
        return Shown::Database(match name(at + 1) {
            Some(name) if is(at, &from) => ShownDatabase::Named(name),
            _ => ShownDatabase::Missing,
        });
    }

    let other = Shown::Database(ShownDatabase::NotNeeded);
    let lists = ["COLUMNS", "FIELDS", "INDEX", "INDEXES", "KEYS"];
    let created = is(at, &["CREATE"]) && is(at + 1, &["TABLE", "VIEW"]);
    if !created && !(is(at, &lists) && is(at + 1, &from)) {
        return other;
    }
    let rights: &[_] = if created && is(at + 1, &["VIEW"]) {
        &[Right::Select, Right::ShowView]
    } else {
        &[Right::Select]
    };
    at += 2;
    let Some(first) = name(at) else {
        return other;
    };
    let table = if tokens.get(at + 1) == Some(&&Token::Period) {
        name(at + 2).map(|name| TableRef {
            database: Some(first),
            name,
        })
    } else {
        Some(TableRef {
            database: is(at + 1, &from).then(|| name(at + 2)).flatten(),
            name: first,
        })
    };
    table.map_or(other, |table| Shown::Table(table, rights))
}

/// `EXPLAIN` plans these without running them.
fn is_change_of_rows(statement: &Statement) -> bool {
    match statement {
        Statement::Insert(_) | Statement::Update(_) | Statement::Delete(_) => true,
        // `WITH ... UPDATE`
        Statement::Query(query) => {
            matches!(
                query.body.as_ref(),
                SetExpr::Insert(_) | SetExpr::Update(_) | SetExpr::Delete(_)
            )
        }
        _ => false,
    }
}

/// A change of plain tables whose conditions compare columns with columns or literals. Then there
/// is nothing in it that the server could run to plan it.
fn is_simple_change(statement: &Statement) -> bool {
    let are_plain = |tables: &[TableWithJoins]| {
        tables.iter().all(|table| {
            let joined = table.joins.iter().map(|join| &join.relation);
            std::iter::once(&table.relation)
                .chain(joined)
                .all(|table| matches!(table, TableFactor::Table { .. }))
        })
    };
    let has_plain_tables = match statement {
        Statement::Insert(insert) => {
            let is_values = |query: &Query| {
                query.with.is_none() && matches!(query.body.as_ref(), SetExpr::Values(_))
            };
            insert.source.as_deref().is_none_or(is_values)
        }
        Statement::Update(update) => are_plain(std::slice::from_ref(&update.table)),
        Statement::Delete(delete) => {
            let (FromTable::WithFromKeyword(from) | FromTable::WithoutKeyword(from)) = &delete.from;
            are_plain(from) && delete.using.as_deref().is_none_or(are_plain)
        }
        _ => false,
    };
    has_plain_tables
        && visit_expressions(statement, |expr| {
            if is_simple_part(expr) {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })
        .is_continue()
}

fn is_simple_part(expr: &Expr) -> bool {
    match expr {
        Expr::Identifier(_)
        | Expr::CompoundIdentifier(_)
        | Expr::Value(_)
        | Expr::Nested(_)
        | Expr::Tuple(_)
        | Expr::BinaryOp { .. }
        | Expr::UnaryOp { .. }
        | Expr::IsNull(_)
        | Expr::IsNotNull(_)
        | Expr::Like { .. } => true,
        // `VALUES(x)` in `ON DUPLICATE KEY UPDATE`
        Expr::Function(function) => functions::plain_name(function)
            .is_some_and(|name| name.value.eq_ignore_ascii_case("VALUES")),
        _ => false,
    }
}

fn inspection(
    problems: Vec<StatementError>,
    needs: Vec<Need>,
    with_names: Vec<TableRef>,
) -> StatementKind {
    match worst(problems) {
        None => StatementKind::Inspection {
            needs,
            with_names,
            database: ShownDatabase::NotNeeded,
        },
        Some(reason) if reason.effect() == Effect::Unproven => {
            StatementKind::UnprovenRead { needs, reason }
        }
        Some(_) => StatementKind::Change(Change::default()),
    }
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
