//! What a changing statement touches and what the user should be warned about.

use std::{collections::HashSet, ops::ControlFlow};

use serde::{Deserialize, Serialize};
use sqlparser::ast::{
    Assignment, AssignmentTarget, Delete, FromTable, Insert, ObjectName, ObjectNamePart,
    ObjectType, OnInsert, Query, SetExpr, Statement, TableFactor, TableObject, TableWithJoins,
    Update, Visit, visit_relations,
};

use super::{TableRef, allowlist::table_ref};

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

    fn warn(mut self, warning: Warning) -> Self {
        self.warnings.push(warning);
        self
    }
}

pub(super) fn analyse(statement: &Statement) -> Change {
    match statement {
        // `WITH ... UPDATE` and `WITH ... DELETE`
        Statement::Query(query) => match query.body.as_ref() {
            SetExpr::Insert(inner) | SetExpr::Update(inner) | SetExpr::Delete(inner) => {
                let mut change = analyse(inner);
                if let Some(needs) = &mut change.needs {
                    let with_names = with_names(query);
                    needs.extend(reads(query.as_ref(), needs));
                    needs.retain(|need| !is_with_name(&need.table, &with_names));
                }
                change
            }
            _ => Change::new(reads(query.as_ref(), &[])),
        },
        Statement::Insert(insert) => self::insert(insert),
        Statement::Update(update) => self::update(update),
        Statement::Delete(delete) => self::delete(delete),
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
        Statement::CreateTable(table) => with_reads(&table.name, Right::Create, statement),
        Statement::CreateView(view) => with_reads(&view.name, Right::CreateView, statement),
        Statement::CreateIndex(index) => on_tables([&index.table_name], &[Right::Index]),
        Statement::AlterTable(alter) => on_tables([&alter.name], &[Right::Alter]),
        Statement::RenameTable(renames) => {
            let mut change = on_tables(
                renames.iter().map(|rename| &rename.old_name),
                &[Right::Alter, Right::Drop],
            );
            let new_names = renames.iter().map(|rename| &rename.new_name);
            let created = on_tables(new_names, &[Right::Create]);
            if let (Some(needs), Some(created)) = (&mut change.needs, created.needs) {
                needs.extend(created);
            }
            change
        }
        _ => Change::default(),
    }
}

fn insert(insert: &Insert) -> Change {
    let TableObject::TableName(name) = &insert.table else {
        return Change::default();
    };
    let mut rights = vec![Right::Insert];
    if insert.replace_into {
        rights.push(Right::Delete);
    }
    if matches!(insert.on, Some(OnInsert::DuplicateKeyUpdate(_))) {
        rights.push(Right::Update);
    }
    let mut change = on_tables([name], &rights);
    if let (Some(needs), Some(source)) = (&mut change.needs, &insert.source) {
        needs.extend(reads(source.as_ref(), &[]));
    }
    change
}

fn update(update: &Update) -> Change {
    let named = named_tables(std::slice::from_ref(&update.table));
    let targets: Vec<_> = named
        .iter()
        .filter(|(name, _)| match assigned(&update.assignments) {
            Some(qualifiers) => qualifiers.contains(&name.to_lowercase()),
            None => true,
        })
        .map(|(_, table)| table.clone())
        .collect();

    let reads_target = update.selection.is_some() || named.len() > 1;
    let change = change_of_rows(update, targets, Right::Update, reads_target);
    match update.selection {
        Some(_) => change,
        None => change.warn(Warning::NoWhere),
    }
}

fn delete(delete: &Delete) -> Change {
    let (FromTable::WithFromKeyword(from) | FromTable::WithoutKeyword(from)) = &delete.from;
    let using = delete.using.as_deref().unwrap_or_default();
    let named = named_tables(from.iter().chain(using));
    // `DELETE a FROM a JOIN b` changes `a` only, `DELETE FROM a USING a JOIN b` the same.
    let targets: Option<Vec<_>> = if !delete.tables.is_empty() {
        delete
            .tables
            .iter()
            .map(|name| behind_alias(name, &named))
            .collect()
    } else if !using.is_empty() {
        let targets = named_tables(from);
        Some(targets.into_iter().map(|(_, table)| table).collect())
    } else {
        Some(named.iter().map(|(_, table)| table.clone()).collect())
    };
    let Some(targets) = targets else {
        return Change::default();
    };

    let reads_target = delete.selection.is_some() || named.len() > 1;
    let change = change_of_rows(delete, targets, Right::Delete, reads_target);
    match delete.selection {
        Some(_) => change,
        None => change.warn(Warning::NoWhere),
    }
}

fn change_of_rows(
    statement: &impl Visit,
    targets: Vec<TableRef>,
    right: Right,
    reads_target: bool,
) -> Change {
    let mut needs: Vec<_> = targets
        .iter()
        .map(|table| Need {
            right,
            table: table.clone(),
        })
        .collect();
    let read = reads(statement, &[]).into_iter();
    needs.extend(read.filter(|need| reads_target || !targets.contains(&need.table)));
    Change::new(needs)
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

fn behind_alias(name: &ObjectName, named: &[(String, TableRef)]) -> Option<TableRef> {
    let written = table_ref(name)?;
    let same = |alias: &str| alias.eq_ignore_ascii_case(&written.name);
    match named.iter().find(|(alias, _)| same(alias)) {
        Some((_, table)) if written.database.is_none() => Some(table.clone()),
        _ => Some(written),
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

/// The new object, and the tables its definition reads.
fn with_reads(name: &ObjectName, right: Right, statement: &Statement) -> Change {
    let mut change = on_tables([name], &[right]);
    if let Some(needs) = &mut change.needs {
        let created = needs.first().map(|need| need.table.clone());
        let read = reads(statement, &[]).into_iter();
        needs.extend(read.filter(|need| Some(&need.table) != created.as_ref()));
    }
    change
}

/// `SELECT` for every table named anywhere inside, unless `known` already has the table.
fn reads(part: &impl Visit, known: &[Need]) -> Vec<Need> {
    let mut names = Vec::new();
    let _ = visit_relations(part, |name| {
        names.extend(table_ref(name));
        ControlFlow::<()>::Continue(())
    });

    let mut needs: Vec<Need> = Vec::new();
    for table in names {
        let repeated = known.iter().chain(&needs).any(|need| need.table == table);
        if !repeated {
            needs.push(Need {
                right: Right::Select,
                table,
            });
        }
    }
    needs
}

fn with_names(query: &Query) -> Vec<String> {
    let with = query.with.iter();
    with.flat_map(|with| &with.cte_tables)
        .map(|cte| cte.alias.name.value.clone())
        .collect()
}

fn is_with_name(table: &TableRef, with_names: &[String]) -> bool {
    table.database.is_none() && with_names.contains(&table.name)
}
