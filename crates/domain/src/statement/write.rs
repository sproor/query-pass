//! What a changing statement touches and what the user should be warned about.

use std::{collections::HashSet, ops::ControlFlow};

use serde::{Deserialize, Serialize};
use sqlparser::ast::{
    AlterTableOperation, Assignment, AssignmentTarget, CreateTableLikeKind, Delete, Expr,
    FromTable, Insert, ObjectName, ObjectNamePart, ObjectType, OnInsert, RenameTableNameKind,
    SetExpr, Statement, TableFactor, TableObject, TableWithJoins, Update, visit_expressions,
};

use super::{
    TableRef,
    allowlist::{Walker, table_ref},
};

/// A right on a table, named as in `GRANT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Right {
    Select,
    Insert,
    Update,
    Delete,
    Create,
    Drop,
    Alter,
    Index,
    CreateView,
}

/// A right that the login must have for a statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Need {
    pub right: Right,
    pub table: TableRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// `UPDATE` or `DELETE` that changes every row.
    NoWhere,
    Drop,
    Truncate,
    /// An executable comment, which the server runs and the app does not read.
    HiddenCode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    /// `None` when the statement does not show what it needs. The user then picks the profile.
    pub needs: Option<Vec<Need>>,
    pub warnings: Vec<Warning>,
}

impl Change {
    fn new(needs: Vec<Need>) -> Self {
        Self {
            needs: Some(needs),
            warnings: Vec::new(),
        }
    }

    pub(super) fn warn(mut self, warning: Warning) -> Self {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
        self
    }

    /// Adds `SELECT` for everything the walker has found.
    fn reading(self, walker: Walker) -> Self {
        let read = walker.findings.tables.into_iter().map(|table| Need {
            right: Right::Select,
            table,
        });
        self.and(Self::new(read.collect()))
    }

    fn and(mut self, other: Self) -> Self {
        self.needs = self.needs.zip(other.needs).map(|(mut needs, other)| {
            for need in other {
                if !needs.contains(&need) {
                    needs.push(need);
                }
            }
            needs
        });
        self
    }
}

/// `walker` has seen nothing yet, except names from a `WITH` around the statement.
pub(super) fn analyse(statement: &Statement, mut walker: Walker) -> Change {
    match statement {
        Statement::Query(query) => match query.body.as_ref() {
            // `WITH ... UPDATE` and `WITH ... DELETE`
            SetExpr::Insert(inner) | SetExpr::Update(inner) | SetExpr::Delete(inner) => {
                if let Some(with) = &query.with {
                    walker.with(with);
                }
                analyse(inner, walker)
            }
            _ => {
                walker.query(query);
                Change::new(Vec::new()).reading(walker)
            }
        },
        Statement::Insert(insert) => self::insert(insert, walker),
        Statement::Update(update) => self::update(update, walker),
        Statement::Delete(delete) => self::delete(delete, walker),
        Statement::Truncate(truncate) => {
            let names = truncate.table_names.iter().map(|target| &target.name);
            on_tables(names, &[Right::Drop]).warn(Warning::Truncate)
        }
        Statement::Drop {
            object_type,
            names,
            table,
            ..
        } => {
            let change = match (object_type, table) {
                (ObjectType::Table | ObjectType::View, _) => on_tables(names, &[Right::Drop]),
                (ObjectType::Index, Some(table)) => on_tables([table], &[Right::Index]),
                _ => Change::default(),
            };
            change.warn(Warning::Drop)
        }
        Statement::DropFunction(_)
        | Statement::DropProcedure { .. }
        | Statement::DropTrigger(_) => Change::default().warn(Warning::Drop),
        Statement::CreateTable(table) => {
            if let Some(query) = &table.query {
                walker.query(query);
            }
            if let Some(
                CreateTableLikeKind::Plain(like) | CreateTableLikeKind::Parenthesized(like),
            ) = &table.like
            {
                walker.table_name(&like.name);
            }
            on_tables([&table.name], &[Right::Create]).reading(walker)
        }
        Statement::CreateView(view) => {
            walker.query(&view.query);
            let rights: &[_] = if view.or_replace {
                &[Right::CreateView, Right::Drop]
            } else {
                &[Right::CreateView]
            };
            on_tables([&view.name], rights).reading(walker)
        }
        Statement::CreateIndex(index) => on_tables([&index.table_name], &[Right::Index]),
        Statement::AlterTable(alter) => {
            let mut change = on_tables([&alter.name], &[Right::Alter]);
            for operation in &alter.operations {
                match operation {
                    AlterTableOperation::DropColumn { .. }
                    | AlterTableOperation::DropPartitions { .. } => {
                        change = change.warn(Warning::Drop);
                    }
                    AlterTableOperation::RenameTable {
                        table_name: RenameTableNameKind::As(name) | RenameTableNameKind::To(name),
                    } => {
                        change = change
                            .and(on_tables([&alter.name], &[Right::Drop]))
                            .and(on_tables([name], &[Right::Create]));
                    }
                    _ => {}
                }
            }
            change
        }
        Statement::RenameTable(renames) => {
            let old = renames.iter().map(|rename| &rename.old_name);
            let new = renames.iter().map(|rename| &rename.new_name);
            on_tables(old, &[Right::Alter, Right::Drop]).and(on_tables(new, &[Right::Create]))
        }
        _ => Change::default(),
    }
}

fn insert(insert: &Insert, mut walker: Walker) -> Change {
    let TableObject::TableName(name) = &insert.table else {
        return Change::default();
    };
    let mut rights = vec![Right::Insert];
    if insert.replace_into {
        rights.push(Right::Delete);
    }
    if let Some(source) = &insert.source {
        walker.query(source);
    }
    walker.exprs(values(&insert.assignments));
    if let Some(OnInsert::DuplicateKeyUpdate(assignments)) = &insert.on {
        rights.push(Right::Update);
        walker.exprs(values(assignments));
    }
    on_tables([name], &rights).reading(walker)
}

fn update(update: &Update, mut walker: Walker) -> Change {
    let named = named_tables(std::slice::from_ref(&update.table));
    let assigned = assigned(&update.assignments);
    let targets: Vec<_> = named
        .iter()
        .filter(|(name, _)| match &assigned {
            Some(qualifiers) => qualifiers.contains(&name.to_lowercase()),
            None => true,
        })
        .map(|(_, table)| table.clone())
        .filter(|table| table.database.is_some() || !walker.with_names.contains(&table.name))
        .collect();

    walker.exprs(values(&update.assignments));
    walker.exprs(&update.selection);
    walker.exprs(update.order_by.iter().map(|order| &order.expr));
    let reads_target = update.selection.is_some()
        || named.len() > 1
        || values(&update.assignments).any(names_a_column);
    if reads_target {
        walker.table_with_joins(&update.table);
    }

    let change = on_rows(targets, Right::Update).reading(walker);
    match update.selection {
        Some(_) => change,
        None => change.warn(Warning::NoWhere),
    }
}

fn delete(delete: &Delete, mut walker: Walker) -> Change {
    let (FromTable::WithFromKeyword(from) | FromTable::WithoutKeyword(from)) = &delete.from;
    let using = delete.using.as_deref().unwrap_or_default();
    // `DELETE a FROM a JOIN b` and `DELETE FROM a USING a JOIN b` change `a` only. The name can be
    // an alias of the tables behind it.
    let (read, targets) = if !using.is_empty() {
        let named = named_tables(using);
        let from = named_tables(from).into_iter();
        let targets: Option<Vec<_>> = from.map(|(_, table)| behind_alias(table, &named)).collect();
        (using, targets)
    } else if !delete.tables.is_empty() {
        let named = named_tables(from);
        let names = delete.tables.iter();
        let targets = names.map(|name| behind_alias(table_ref(name)?, &named));
        (from.as_slice(), targets.collect())
    } else {
        let targets = named_tables(from).into_iter().map(|(_, table)| table);
        (from.as_slice(), Some(targets.collect()))
    };

    walker.exprs(&delete.selection);
    walker.exprs(delete.order_by.iter().map(|order| &order.expr));
    let joins = read.len() > 1 || read.iter().any(|table| !table.joins.is_empty());
    if delete.selection.is_some() || joins {
        for table in read {
            walker.table_with_joins(table);
        }
    }

    let change = match targets {
        Some(targets) => on_rows(targets, Right::Delete).reading(walker),
        None => Change::default(),
    };
    match delete.selection {
        Some(_) => change,
        None => change.warn(Warning::NoWhere),
    }
}

fn on_rows(targets: Vec<TableRef>, right: Right) -> Change {
    let needs = targets.into_iter().map(|table| Need { right, table });
    Change::new(needs.collect())
}

fn values(assignments: &[Assignment]) -> impl Iterator<Item = &Expr> {
    assignments.iter().map(|assignment| &assignment.value)
}

fn names_a_column(expr: &Expr) -> bool {
    visit_expressions(expr, |expr| match expr {
        Expr::Identifier(_) | Expr::CompoundIdentifier(_) => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    })
    .is_break()
}

/// Lower-case names in front of the assigned columns. `None` if one has no name in front.
fn assigned(assignments: &[Assignment]) -> Option<HashSet<String>> {
    assignments
        .iter()
        .flat_map(|assignment| match &assignment.target {
            AssignmentTarget::ColumnName(name) => std::slice::from_ref(name),
            AssignmentTarget::Tuple(names) => names,
        })
        .map(|column| match column.0.as_slice() {
            [.., ObjectNamePart::Identifier(table), _] => Some(table.value.to_lowercase()),
            _ => None,
        })
        .collect()
}

/// `None` if several tables have this name. MySQL then prefers the current database, which is not
/// known here.
fn behind_alias(written: TableRef, named: &[(String, TableRef)]) -> Option<TableRef> {
    if written.database.is_some() {
        return Some(written);
    }
    let mut same = named
        .iter()
        .filter(|(alias, _)| alias.eq_ignore_ascii_case(&written.name));
    match (same.next(), same.next()) {
        (Some((_, table)), None) => Some(table.clone()),
        (Some(_), Some(_)) => None,
        (None, _) => Some(written),
    }
}

/// Tables with the name they have inside the statement: the alias if there is one.
fn named_tables<'a>(
    tables: impl IntoIterator<Item = &'a TableWithJoins>,
) -> Vec<(String, TableRef)> {
    let mut named = Vec::new();
    for TableWithJoins { relation, joins } in tables {
        let joined = joins.iter().map(|join| &join.relation);
        for factor in std::iter::once(relation).chain(joined) {
            match factor {
                TableFactor::Table { name, alias, .. } => {
                    named.extend(table_ref(name).map(|table| {
                        let alias = alias.as_ref().map(|alias| alias.name.value.clone());
                        (alias.unwrap_or_else(|| table.name.clone()), table)
                    }));
                }
                TableFactor::NestedJoin {
                    table_with_joins, ..
                } => named.extend(named_tables([table_with_joins.as_ref()])),
                _ => {}
            }
        }
    }
    named
}

fn on_tables<'a>(names: impl IntoIterator<Item = &'a ObjectName>, rights: &[Right]) -> Change {
    let mut needs = Vec::new();
    for name in names {
        let Some(table) = table_ref(name) else {
            return Change::default();
        };
        needs.extend(rights.iter().map(|right| Need {
            right: *right,
            table: table.clone(),
        }));
    }
    Change::new(needs)
}
