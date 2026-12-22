//! Works out where each result column comes from.
//!
//! The statement has passed the allowlist, but a view definition has not, so everything this file
//! does not know ends as [`Origin::Unknown`].

use std::{collections::BTreeSet, ops::ControlFlow};

use sqlparser::ast::{
    CaseWhen, Cte, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentClause,
    FunctionArguments, GroupByExpr, Ident, InTarget, Join, JoinConstraint, JoinOperator,
    JsonTableColumn, LimitClause, NamedWindowDefinition, NamedWindowExpr, ObjectName,
    ObjectNamePart, OrderByExpr, OrderByKind, Query, Select, SelectItem,
    SelectItemQualifiedWildcardKind, SetExpr, TableAlias, TableFactor, TableWithJoins,
    WindowFrameBound, WindowSpec, WindowType, With, visit_relations,
};

use crate::{
    schema::{Catalog, Table},
    statement::{
        ReadStatement,
        parse::{Source as Text, on_large_stack},
        plain_name, read_query, table_ref, view_query,
    },
};

use super::scope::{Found, Joined, Output, Outputs, Scope, Side, Source, certain_alias, find};

/// Views inside views.
const MAX_VIEW_DEPTH: usize = 10;
/// The most columns MySQL allows in one table.
const MAX_COLUMNS: usize = 4096;
/// Subqueries can double their columns at each level. After this many columns, those inside
/// computed origins included, the analysis gives up.
const MAX_COLUMNS_IN_TOTAL: usize = 200_000;

/// A column of a real table or view, spelled as in the remembered structure.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ColumnRef {
    pub database: String,
    pub table: String,
    pub column: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The unchanged value of one column.
    Direct {
        column: ColumnRef,
        /// The same column under the names it has in views.
        through: Vec<ColumnRef>,
    },
    /// Worked out from these columns, never empty.
    Computed(BTreeSet<ColumnRef>),
    /// Holds no value of any column: a literal, `COUNT` or `EXISTS`.
    Safe,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Analysis {
    /// One origin for each result column. `None` if even their number is not certain.
    pub columns: Option<Vec<Origin>>,
    /// Every column named anywhere in the statement, `WHERE` and views included.
    pub used: BTreeSet<ColumnRef>,
    /// Some name could not be traced to a column, so `used` is not complete.
    pub has_unresolved: bool,
}

/// `database` is the one that table names without a database belong to.
pub fn analyse(statement: &ReadStatement, catalog: &Catalog, database: Option<&str>) -> Analysis {
    let analysis = on_large_stack(|| {
        let text = Text::read(statement.sql())?;
        let statements = text.statements()?;
        let mut analyser = Analyser::new(catalog, database);
        let columns = read_query(&statements).and_then(|query| analyser.query(query));
        Ok(Analysis {
            columns: columns.map(|columns| columns.into_iter().map(|c| c.origin).collect()),
            used: analyser.used,
            has_unresolved: analyser.has_unresolved,
        })
    });
    let analysis = analysis.unwrap_or(Analysis {
        columns: None,
        used: BTreeSet::new(),
        has_unresolved: true,
    });
    log(&analysis);
    analysis
}

fn log(analysis: &Analysis) {
    let columns = analysis.columns.as_deref().unwrap_or_default();
    let count = |wanted: fn(&Origin) -> bool| columns.iter().filter(|c| wanted(c)).count();
    tracing::debug!(
        columns_known = analysis.columns.is_some(),
        direct = count(|origin| matches!(origin, Origin::Direct { .. })),
        computed = count(|origin| matches!(origin, Origin::Computed(_))),
        safe = count(|origin| matches!(origin, Origin::Safe)),
        unknown = count(|origin| matches!(origin, Origin::Unknown)),
        has_unresolved = analysis.has_unresolved,
        "column origins"
    );
}

impl Origin {
    fn columns(&self) -> Vec<&ColumnRef> {
        match self {
            Self::Direct { column, through } => std::iter::once(column).chain(through).collect(),
            Self::Computed(columns) => columns.iter().collect(),
            Self::Safe | Self::Unknown => Vec::new(),
        }
    }

    /// A value worked out from all of these.
    fn computed(origins: impl IntoIterator<Item = Self>) -> Self {
        let mut columns = BTreeSet::new();
        for origin in origins {
            if origin == Self::Unknown {
                return Self::Unknown;
            }
            columns.extend(origin.columns().into_iter().cloned());
        }
        if columns.is_empty() {
            Self::Safe
        } else {
            Self::Computed(columns)
        }
    }

    /// A value that comes from one of the two.
    pub(super) fn or(self, other: Self) -> Self {
        if self == other {
            self
        } else {
            Self::computed([self, other])
        }
    }

    /// The same value read through a column of a view.
    fn through(self, view_column: ColumnRef) -> Self {
        match self {
            Self::Direct {
                column,
                mut through,
            } => {
                through.push(view_column);
                Self::Direct { column, through }
            }
            Self::Computed(mut columns) => {
                columns.insert(view_column);
                Self::Computed(columns)
            }
            Self::Safe => Self::Computed([view_column].into()),
            Self::Unknown => Self::Unknown,
        }
    }
}

/// A name from `WITH`.
struct Named {
    name: String,
    columns: Outputs,
}

struct Analyser<'a> {
    catalog: &'a Catalog,
    database: Option<&'a str>,
    /// The innermost last.
    scopes: Vec<Scope>,
    named: Vec<Named>,
    used: BTreeSet<ColumnRef>,
    has_unresolved: bool,
    view_depth: usize,
    columns_left: usize,
}

impl<'a> Analyser<'a> {
    fn new(catalog: &'a Catalog, database: Option<&'a str>) -> Self {
        Self {
            catalog,
            database,
            scopes: Vec::new(),
            named: Vec::new(),
            used: BTreeSet::new(),
            has_unresolved: false,
            view_depth: 0,
            columns_left: MAX_COLUMNS_IN_TOTAL,
        }
    }

    /// Everything that is read goes through here, so nothing is missing in `used`.
    fn note(&mut self, origin: Origin) -> Origin {
        self.used.extend(origin.columns().into_iter().cloned());
        self.has_unresolved |= origin == Origin::Unknown;
        origin
    }

    fn unknown(&mut self) -> Origin {
        self.note(Origin::Unknown)
    }

    fn limited(&mut self, columns: Outputs) -> Outputs {
        let columns = columns.filter(|columns| columns.len() <= MAX_COLUMNS);
        let size = |column: &Output| 1 + column.origin.columns().len();
        let count = columns.iter().flatten().map(size).sum();
        match self.columns_left.checked_sub(count) {
            Some(left) => {
                self.columns_left = left;
                columns
            }
            None => {
                self.columns_left = 0;
                None
            }
        }
    }

    // Queries

    fn query(&mut self, query: &Query) -> Outputs {
        let outer_names = self.named.len();
        if let Some(with) = &query.with {
            self.with(with);
        }

        let order_by: &[OrderByExpr] = match query.order_by.as_ref().map(|order| &order.kind) {
            Some(OrderByKind::Expressions(exprs)) => exprs,
            Some(OrderByKind::All(_)) => {
                self.unknown();
                &[]
            }
            None => &[],
        };
        let columns = match query.body.as_ref() {
            SetExpr::Select(select) => self.select(select, order_by),
            body => {
                let columns = self.body(body);
                // Here `ORDER BY` sees only the result.
                self.scopes.push(Scope {
                    joined: Joined {
                        columns: columns.clone(),
                        ..Joined::nothing()
                    },
                    list_names: Vec::new(),
                    list: None,
                    windows: Origin::Safe,
                });
                self.order_by(order_by);
                self.scopes.pop();
                columns
            }
        };
        match &query.limit_clause {
            None => {}
            Some(LimitClause::LimitOffset { limit, offset, .. }) => {
                self.exprs(limit);
                self.exprs(offset.as_ref().map(|offset| &offset.value));
            }
            Some(LimitClause::OffsetCommaLimit { offset, limit }) => {
                self.exprs([offset, limit]);
            }
        }

        self.named.truncate(outer_names);
        self.limited(columns)
    }

    fn body(&mut self, body: &SetExpr) -> Outputs {
        match body {
            SetExpr::Select(select) => self.select(select, &[]),
            SetExpr::Query(query) => self.query(query),
            SetExpr::SetOperation { left, right, .. } => {
                let left = self.body(left);
                let right = self.body(right);
                let (left, right) = (left?, right?);
                if left.len() != right.len() {
                    return None;
                }
                let pairs = left.into_iter().zip(right);
                Some(
                    pairs
                        .map(|(left, right)| Output {
                            name: left.name,
                            origin: left.origin.or(right.origin),
                            invisible: false,
                        })
                        .collect(),
                )
            }
            _ => {
                self.unknown();
                None
            }
        }
    }

    fn with(&mut self, with: &With) {
        for Cte { alias, query, .. } in &with.cte_tables {
            let name = alias.name.value.clone();
            let columns = if with.recursive && reads_table(query, &name) {
                self.recursive(alias, query)
            } else {
                let columns = self.query(query);
                renamed(columns, alias)
            };
            self.named.push(Named { name, columns });
        }
    }

    /// Values go round in circles here, so every column counts as made from everything the whole
    /// definition uses.
    fn recursive(&mut self, alias: &TableAlias, query: &Query) -> Outputs {
        let names = first_names(&query.body);
        let itself = names.map(|names| {
            let safe = |name| Output {
                name,
                origin: Origin::Safe,
                invisible: false,
            };
            names.into_iter().map(safe).collect()
        });
        let itself = renamed(itself, alias);

        let used_before = std::mem::take(&mut self.used);
        let unresolved_before = std::mem::take(&mut self.has_unresolved);
        self.named.push(Named {
            name: alias.name.value.clone(),
            columns: itself.clone(),
        });
        let columns = self.query(query);
        self.named.pop();

        let origin = if self.has_unresolved {
            Origin::Unknown
        } else {
            Origin::computed([Origin::Computed(self.used.clone())])
        };
        self.used.extend(used_before);
        self.has_unresolved |= unresolved_before;

        // Both must agree on the number of columns.
        let (itself, columns) = (itself?, columns?);
        (itself.len() == columns.len()).then(|| {
            itself
                .into_iter()
                .map(|column| Output {
                    origin: origin.clone(),
                    ..column
                })
                .collect()
        })
    }

    fn select(&mut self, select: &Select, order_by: &[OrderByExpr]) -> Outputs {
        let joined = self.from(&select.from);
        self.scopes.push(Scope {
            joined,
            list_names: select.projection.iter().map(item_name).collect(),
            list: None,
            windows: Origin::Safe,
        });

        let mut windows = Vec::new();
        for NamedWindowDefinition(_, window) in &select.named_window {
            if let NamedWindowExpr::WindowSpec(spec) = window {
                windows.push(self.window(spec));
            }
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.windows = Origin::computed(windows);
        }

        let columns = self.projection(&select.projection);
        self.exprs(&select.selection);
        if let Some(scope) = self.scopes.last_mut() {
            scope.list.clone_from(&columns);
        }
        match &select.group_by {
            GroupByExpr::Expressions(exprs, _) => {
                self.exprs(exprs);
            }
            GroupByExpr::All(_) => {
                self.unknown();
            }
        }
        self.exprs(&select.having);
        self.order_by(order_by);
        self.scopes.pop();
        columns
    }

    fn projection(&mut self, items: &[SelectItem]) -> Outputs {
        let mut columns = Some(Vec::new());
        for item in items {
            let added = match item {
                SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, .. } => {
                    Some(vec![Output {
                        name: item_name(item),
                        origin: self.expr(expr),
                        invisible: false,
                    }])
                }
                SelectItem::Wildcard(_) => {
                    let scope = self.scopes.last();
                    visible(scope.and_then(|scope| scope.joined.columns.clone()))
                }
                SelectItem::QualifiedWildcard(
                    SelectItemQualifiedWildcardKind::ObjectName(name),
                    _,
                ) => visible(self.columns_of(name)),
                _ => None,
            };
            match &added {
                // Also what `*` brings in is used.
                Some(added) => {
                    for column in added {
                        self.note(column.origin.clone());
                    }
                }
                None => {
                    self.unknown();
                }
            }
            columns = columns.zip(added).map(|(mut columns, added)| {
                columns.extend(added);
                columns
            });
        }
        columns
    }

    /// What `name.*` means.
    fn columns_of(&self, name: &ObjectName) -> Outputs {
        let table = table_ref(name)?;
        let scope = self.scopes.last()?;
        let source = scope.joined.source(
            table.database.as_deref(),
            &table.name,
            self.catalog.table_names,
        );
        source.ok()??.columns.clone()
    }

    // Tables

    fn from(&mut self, tables: &[TableWithJoins]) -> Joined {
        let mut joined = Joined::nothing();
        for table in tables {
            let next = self.table_with_joins(table, &joined);
            joined = joined.beside(next);
            joined.columns = self.limited(joined.columns);
        }
        joined
    }

    /// `before` holds the tables to the left, which `LATERAL` can see.
    fn table_with_joins(&mut self, table: &TableWithJoins, before: &Joined) -> Joined {
        let mut joined = self.table(&table.relation, before);
        for Join {
            relation,
            join_operator,
            ..
        } in &table.joins
        {
            let left = before.clone().beside(joined.clone());
            let right = self.table(relation, &left);
            joined = self.join(joined, right, join_operator, before);
            joined.columns = self.limited(joined.columns);
        }
        joined
    }

    fn join(
        &mut self,
        left: Joined,
        right: Joined,
        operator: &JoinOperator,
        before: &Joined,
    ) -> Joined {
        let (constraint, first) = match operator {
            JoinOperator::Join(constraint)
            | JoinOperator::Inner(constraint)
            | JoinOperator::Left(constraint)
            | JoinOperator::LeftOuter(constraint)
            | JoinOperator::CrossJoin(constraint)
            | JoinOperator::StraightJoin(constraint) => (constraint, Side::Left),
            JoinOperator::Right(constraint) | JoinOperator::RightOuter(constraint) => {
                (constraint, Side::Right)
            }
            _ => {
                self.unknown();
                let mut joined = left.beside(right);
                joined.columns = None;
                return joined;
            }
        };

        let (mut joined, merged) = match constraint {
            JoinConstraint::None => (left.beside(right), Vec::new()),
            JoinConstraint::On(expr) => {
                let joined = left.beside(right);
                self.inside(before.clone().beside(joined.clone()), |this| {
                    this.expr(expr)
                });
                (joined, Vec::new())
            }
            JoinConstraint::Natural => left.merged(right, None, first),
            JoinConstraint::Using(columns) | JoinConstraint::UsingAlias(columns, _) => {
                let names: Vec<_> = columns
                    .iter()
                    .flat_map(parts)
                    .map(|name| name.value.clone())
                    .collect();
                left.merged(right, Some(&names), first)
            }
        };
        for origin in merged {
            self.note(origin);
        }
        let by_condition = matches!(constraint, JoinConstraint::On(_) | JoinConstraint::None);
        joined.has_right_join |= by_condition && first == Side::Right;
        joined
    }

    /// Runs `work` where the columns of `joined` can be seen.
    fn inside<T>(&mut self, joined: Joined, work: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(Scope {
            joined,
            list_names: Vec::new(),
            list: None,
            windows: Origin::Safe,
        });
        let result = work(self);
        self.scopes.pop();
        result
    }

    fn table(&mut self, table: &TableFactor, before: &Joined) -> Joined {
        match table {
            TableFactor::Table { name, alias, .. } => Joined::one(self.named_table(name, alias)),
            TableFactor::Derived {
                lateral,
                subquery,
                alias,
                ..
            } => {
                let columns = if *lateral {
                    self.inside(before.clone(), |this| this.query(subquery))
                } else {
                    self.query(subquery)
                };
                Joined::one(derived(columns, alias.as_ref()))
            }
            TableFactor::JsonTable {
                json_expr,
                columns,
                alias,
                ..
            } => {
                let origin = self.inside(before.clone(), |this| this.expr(json_expr));
                let origin = Origin::computed([origin]);
                let mut names = Vec::new();
                json_names(columns, &mut names);
                let columns = names.into_iter().map(|name| Output {
                    name,
                    origin: origin.clone(),
                    invisible: false,
                });
                Joined::one(derived(Some(columns.collect()), alias.as_ref()))
            }
            TableFactor::NestedJoin {
                table_with_joins,
                alias: None,
            } => self.table_with_joins(table_with_joins, before),
            _ => {
                self.unknown();
                Joined::one(derived(None, None))
            }
        }
    }

    fn named_table(&mut self, name: &ObjectName, alias: &Option<TableAlias>) -> Source {
        let Some(table) = table_ref(name) else {
            return derived(None, alias.as_ref());
        };
        let shown = alias
            .as_ref()
            .map_or_else(|| table.name.clone(), |alias| alias.name.value.clone());

        if table.database.is_none() {
            let same = |named: &&Named| named.name == table.name;
            if let Some(named) = self.named.iter().rev().find(same) {
                let columns = named.columns.clone();
                return Source {
                    database: None,
                    name: shown,
                    columns: self.limited(columns),
                };
            }
        }

        let database = table.database.as_deref().or(self.database);
        let columns = database.and_then(|name| {
            let catalog = self.catalog;
            let database = catalog.database(name)?;
            let table = catalog.table(name, &table.name)?;
            Some(self.columns_of_table(&database.name, table))
        });
        let columns = columns.flatten();
        Source {
            database: database.map(str::to_owned),
            name: shown,
            columns: self.limited(columns),
        }
    }

    fn columns_of_table(&mut self, database: &str, table: &'a Table) -> Outputs {
        let column_ref = |column: &str| ColumnRef {
            database: database.to_owned(),
            table: table.name.clone(),
            column: column.to_owned(),
        };
        let origins: Vec<_> = match &table.view {
            None => table
                .columns
                .iter()
                .map(|column| Origin::Direct {
                    column: column_ref(&column.name),
                    through: Vec::new(),
                })
                .collect(),
            Some(view) => {
                let definition = view.definition.as_deref();
                let inner = definition.and_then(|text| self.view(database, text));
                match inner {
                    Some(inner) if inner.len() == table.columns.len() => inner
                        .into_iter()
                        .zip(&table.columns)
                        .map(|(inner, column)| inner.origin.through(column_ref(&column.name)))
                        .collect(),
                    _ => {
                        self.unknown();
                        vec![Origin::Unknown; table.columns.len()]
                    }
                }
            }
        };

        let columns = table.columns.iter().zip(origins);
        let mut columns: Vec<_> = columns
            .map(|(column, origin)| Output {
                name: Some(column.name.clone()),
                origin,
                invisible: column.invisible,
            })
            .collect();
        if table.has_hidden_columns {
            // Stands for the columns this login cannot see. Any unknown name may be one of them.
            columns.push(Output {
                name: None,
                origin: Origin::Unknown,
                invisible: true,
            });
        }
        Some(columns)
    }

    /// The columns of a view definition. It sees nothing of the query around it.
    fn view(&mut self, database: &str, definition: &str) -> Outputs {
        if self.view_depth >= MAX_VIEW_DEPTH || self.columns_left == 0 {
            return None;
        }
        let query = view_query(definition)?;

        let mut inner = Analyser {
            view_depth: self.view_depth + 1,
            columns_left: self.columns_left,
            ..Analyser::new(self.catalog, Some(database))
        };
        let columns = inner.query(&query);
        self.columns_left = inner.columns_left;
        // The server can put values from the conditions of a view into an error text too.
        self.used.extend(inner.used);
        self.has_unresolved |= inner.has_unresolved;
        columns
    }

    // Expressions

    fn exprs<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) -> Origin {
        let origins: Vec<_> = exprs.into_iter().map(|expr| self.expr(expr)).collect();
        Origin::computed(origins)
    }

    fn expr(&mut self, expr: &Expr) -> Origin {
        match expr {
            Expr::Identifier(name) => self.column(std::slice::from_ref(name)),
            Expr::CompoundIdentifier(parts) => self.column(parts),
            Expr::Nested(expr) => self.expr(expr),
            Expr::Value(_) | Expr::TypedString(_) => Origin::Safe,
            Expr::Prefixed { value, .. } => self.expr(value),
            Expr::Subquery(query) => match self.query(query) {
                // A single column keeps its origin.
                Some(columns) if columns.len() == 1 => {
                    let origin = columns.into_iter().next().map(|column| column.origin);
                    origin.unwrap_or(Origin::Unknown)
                }
                Some(columns) => Origin::computed(columns.into_iter().map(|c| c.origin)),
                None => self.unknown(),
            },
            Expr::Exists { subquery, .. } => {
                self.query(subquery);
                Origin::Safe
            }
            Expr::Function(function) => self.function(function),

            Expr::IsFalse(expr)
            | Expr::IsNotFalse(expr)
            | Expr::IsTrue(expr)
            | Expr::IsNotTrue(expr)
            | Expr::IsNull(expr)
            | Expr::IsNotNull(expr)
            | Expr::IsUnknown(expr)
            | Expr::IsNotUnknown(expr)
            | Expr::Collate { expr, .. }
            | Expr::UnaryOp { expr, .. }
            | Expr::Convert { expr, .. }
            | Expr::Cast { expr, .. }
            | Expr::Extract { expr, .. }
            | Expr::Ceil { expr, .. }
            | Expr::Floor { expr, .. } => self.exprs([expr.as_ref()]),
            Expr::BinaryOp { left, right, .. }
            | Expr::AnyOp { left, right, .. }
            | Expr::AllOp { left, right, .. } => self.exprs([left.as_ref(), right.as_ref()]),
            Expr::Between {
                expr, low, high, ..
            } => self.exprs([expr.as_ref(), low.as_ref(), high.as_ref()]),
            Expr::RLike { expr, pattern, .. } => self.exprs([expr.as_ref(), pattern.as_ref()]),
            Expr::Position { expr, r#in } => self.exprs([expr.as_ref(), r#in.as_ref()]),
            Expr::MemberOf(member) => self.exprs([member.value.as_ref(), member.array.as_ref()]),
            Expr::Interval(interval) => self.exprs([interval.value.as_ref()]),
            Expr::Tuple(items) => self.exprs(items),
            Expr::Like {
                expr,
                pattern,
                escape_char,
                ..
            } => {
                let all = [expr.as_ref(), pattern.as_ref()].into_iter();
                self.exprs(all.chain(escape_char.as_deref()))
            }
            Expr::Substring {
                expr,
                substring_from,
                substring_for,
                ..
            } => {
                let range = substring_from.as_deref().into_iter();
                let range = range.chain(substring_for.as_deref());
                self.exprs(std::iter::once(expr.as_ref()).chain(range))
            }
            Expr::Trim {
                trim_what, expr, ..
            } => self.exprs(std::iter::once(expr.as_ref()).chain(trim_what.as_deref())),
            Expr::In { expr, target, .. } => {
                let left = self.expr(expr);
                let right = match target {
                    InTarget::List(items) => self.exprs(items),
                    InTarget::Subquery(query) => match self.query(query) {
                        Some(columns) => Origin::computed(columns.into_iter().map(|c| c.origin)),
                        None => self.unknown(),
                    },
                    _ => self.unknown(),
                };
                Origin::computed([left, right])
            }
            Expr::Case {
                operand,
                conditions,
                else_result,
                ..
            } => {
                let when = conditions
                    .iter()
                    .flat_map(|CaseWhen { condition, result }| [condition, result]);
                let rest = operand.as_deref().into_iter();
                self.exprs(rest.chain(when).chain(else_result.as_deref()))
            }
            Expr::MatchAgainst { columns, .. } => {
                let origins: Vec<_> = columns
                    .iter()
                    .map(|column| {
                        let name: Vec<_> = parts(column).cloned().collect();
                        self.column(&name)
                    })
                    .collect();
                Origin::computed(origins)
            }
            _ => self.unknown(),
        }
    }

    fn function(&mut self, function: &Function) -> Origin {
        let mut origins = Vec::new();
        match &function.args {
            FunctionArguments::None => {}
            FunctionArguments::Subquery(query) => {
                let columns = self.query(query);
                origins.push(match columns {
                    Some(columns) => Origin::computed(columns.into_iter().map(|c| c.origin)),
                    None => self.unknown(),
                });
            }
            FunctionArguments::List(list) => {
                for arg in &list.args {
                    origins.push(match arg {
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(expr)) => self.expr(expr),
                        FunctionArg::Unnamed(FunctionArgExpr::Wildcard) => Origin::Safe,
                        _ => self.unknown(),
                    });
                }
                for clause in &list.clauses {
                    origins.push(match clause {
                        FunctionArgumentClause::OrderBy(exprs) => self.order_by(exprs),
                        FunctionArgumentClause::Separator(_) => Origin::Safe,
                        _ => self.unknown(),
                    });
                }
            }
        }
        origins.push(match &function.over {
            None => Origin::Safe,
            Some(WindowType::WindowSpec(spec)) => self.window(spec),
            Some(WindowType::NamedWindow(_)) => {
                let scope = self.scopes.last();
                scope.map_or(Origin::Unknown, |scope| scope.windows.clone())
            }
        });

        let name = plain_name(function).map(|name| name.value.as_str());
        if name.is_some_and(|name| name.eq_ignore_ascii_case("COUNT")) {
            return Origin::Safe;
        }
        Origin::computed(origins)
    }

    fn window(&mut self, spec: &WindowSpec) -> Origin {
        let partition = self.exprs(&spec.partition_by);
        let order = self.order_by(&spec.order_by);
        let frame = spec.window_frame.iter();
        let bounds =
            frame.flat_map(|frame| std::iter::once(&frame.start_bound).chain(&frame.end_bound));
        let bounds: Vec<_> = bounds
            .filter_map(|bound| match bound {
                WindowFrameBound::CurrentRow => None,
                WindowFrameBound::Preceding(expr) | WindowFrameBound::Following(expr) => {
                    expr.as_deref()
                }
            })
            .collect();
        let frame = self.exprs(bounds);
        // A window can be based on a named one.
        let base = match (&spec.window_name, self.scopes.last()) {
            (Some(_), Some(scope)) => scope.windows.clone(),
            _ => Origin::Safe,
        };
        Origin::computed([partition, order, frame, base])
    }

    fn order_by(&mut self, exprs: &[OrderByExpr]) -> Origin {
        self.exprs(exprs.iter().map(|order| &order.expr))
    }

    /// Finds the column that a name means, from the innermost query outwards.
    fn column(&mut self, name: &[Ident]) -> Origin {
        let origin = match name {
            [column] if is_reserved_function(column) => Origin::Safe,
            [column] => self.short_name(&column.value),
            [table, column] => self.long_name(None, &table.value, &column.value),
            [database, table, column] => {
                self.long_name(Some(&database.value), &table.value, &column.value)
            }
            _ => Origin::Unknown,
        };
        self.note(origin)
    }

    fn short_name(&self, name: &str) -> Origin {
        for (depth, scope) in self.scopes.iter().rev().enumerate() {
            let here = find(&scope.joined.columns, name);
            // In HAVING and ORDER BY the name can mean the SELECT list as well.
            if scope.list.is_some() {
                match (here, find(&scope.list, name)) {
                    (Found::Column(column), Found::Column(listed)) => return column.or(listed),
                    (Found::Column(origin), Found::Absent)
                    | (Found::Absent, Found::Column(origin)) => return origin,
                    (Found::Absent, Found::Absent) => continue,
                    _ => return Origin::Unknown,
                }
            }
            match here {
                Found::Column(origin) => return origin,
                Found::Unsure => return Origin::Unknown,
                Found::Absent => {}
            }
            // An inner query also sees the names of the SELECT list outside.
            let listed = |listed: &Option<String>| match listed {
                Some(listed) => listed.eq_ignore_ascii_case(name),
                None => true,
            };
            if depth > 0 && scope.list_names.iter().any(listed) {
                return Origin::Unknown;
            }
        }
        Origin::Unknown
    }

    fn long_name(&self, database: Option<&str>, table: &str, column: &str) -> Origin {
        let table_names = self.catalog.table_names;
        for scope in self.scopes.iter().rev() {
            match scope.joined.source(database, table, table_names) {
                Err(_) => return Origin::Unknown,
                Ok(None) => {}
                Ok(Some(source)) => {
                    return match find(&source.columns, column) {
                        Found::Column(origin) => origin,
                        Found::Absent | Found::Unsure => Origin::Unknown,
                    };
                }
            }
        }
        Origin::Unknown
    }
}

/// Functions without parentheses that the parser takes for columns. The words are reserved, so
/// MySQL never takes them for a column.
fn is_reserved_function(name: &Ident) -> bool {
    name.quote_style.is_none()
        && ["UTC_DATE", "UTC_TIME", "UTC_TIMESTAMP"]
            .iter()
            .any(|function| name.value.eq_ignore_ascii_case(function))
}

fn parts(name: &ObjectName) -> impl Iterator<Item = &Ident> {
    name.0.iter().filter_map(|part| match part {
        ObjectNamePart::Identifier(name) => Some(name),
        ObjectNamePart::Function(_) => None,
    })
}

/// What MySQL calls a column of the `SELECT` list. `None` if that is not certain.
fn item_name(item: &SelectItem) -> Option<String> {
    match item {
        SelectItem::ExprWithAlias { alias, .. } => certain_alias(alias),
        SelectItem::UnnamedExpr(Expr::Identifier(name)) => certain_alias(name),
        SelectItem::UnnamedExpr(Expr::CompoundIdentifier(parts)) => certain_alias(parts.last()?),
        _ => None,
    }
}

/// Names of the first `SELECT`, which gives a `UNION` its names. `None` if it has a `*`.
fn first_names(body: &SetExpr) -> Option<Vec<Option<String>>> {
    match body {
        SetExpr::Select(select) => {
            let has_star = select.projection.iter().any(|item| {
                matches!(
                    item,
                    SelectItem::Wildcard(_) | SelectItem::QualifiedWildcard(..)
                )
            });
            (!has_star).then(|| select.projection.iter().map(item_name).collect())
        }
        SetExpr::Query(query) => first_names(&query.body),
        SetExpr::SetOperation { left, .. } => first_names(left),
        _ => None,
    }
}

fn visible(columns: Outputs) -> Outputs {
    let mut columns = columns?;
    columns.retain(|column| !column.invisible);
    Some(columns)
}

fn derived(columns: Outputs, alias: Option<&TableAlias>) -> Source {
    match alias {
        Some(alias) => Source {
            database: None,
            name: alias.name.value.clone(),
            columns: renamed(columns, alias),
        },
        None => Source {
            database: None,
            name: String::new(),
            columns,
        },
    }
}

/// Applies the column list of an alias, such as `t (a, b)`.
fn renamed(columns: Outputs, alias: &TableAlias) -> Outputs {
    let mut columns = columns?;
    if alias.columns.is_empty() {
        return Some(columns);
    }
    if alias.columns.len() != columns.len() {
        return None;
    }
    for (column, new) in columns.iter_mut().zip(&alias.columns) {
        column.name = certain_alias(&new.name);
    }
    Some(columns)
}

fn json_names(columns: &[JsonTableColumn], names: &mut Vec<Option<String>>) {
    for column in columns {
        match column {
            JsonTableColumn::Named(column) => names.push(certain_alias(&column.name)),
            JsonTableColumn::ForOrdinality(name) => names.push(certain_alias(name)),
            JsonTableColumn::Nested(nested) => json_names(&nested.columns, names),
        }
    }
}

/// Whether the query reads `name` anywhere, also where an inner `WITH` hides it.
fn reads_table(query: &Query, name: &str) -> bool {
    visit_relations(query, |relation| {
        let same =
            table_ref(relation).is_some_and(|table| table.database.is_none() && table.name == name);
        if same {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
    .is_break()
}
