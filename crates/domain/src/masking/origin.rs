//! Works out where each result column comes from.
//!
//! The statement has passed the allowlist, but a view definition has not, so everything this file
//! does not know ends as [`Origin::Unknown`].

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::ControlFlow,
};

use sqlparser::ast::{
    CaseWhen, Cte, Distinct, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentClause,
    FunctionArguments, GroupByExpr, Ident, InTarget, Join, JoinConstraint, JoinOperator,
    JsonTableColumn, LimitClause, NamedWindowDefinition, NamedWindowExpr, ObjectName,
    ObjectNamePart, OrderByExpr, OrderByKind, Query, Select, SelectItem,
    SelectItemQualifiedWildcardKind, SetExpr, SetOperator, SetQuantifier, TableAlias, TableFactor,
    TableWithJoins, UnaryOperator, Value, ValueWithSpan, Visit, Visitor, WindowFrameBound,
    WindowSpec, WindowType, With, visit_relations,
};

use crate::{
    schema::{Catalog, Column, Holds, Table},
    statement::{
        CheckedRead, clean_definition, is_allowed_function, is_dual, is_introducer, is_row_id,
        is_system_database, is_typed_literal,
        parse::{Source as Text, on_large_stack},
        plain_name, read_query, table_ref,
    },
};

use super::{
    probe::{Effect, Form, Part, Probes, comparison, effect, is_logical},
    scope::{
        Found, Joined, Output, Outputs, Scope, Side, Source, certain_alias, find, find_listed,
    },
};

const UNITS: &[&str] = &[
    "MICROSECOND",
    "SECOND",
    "MINUTE",
    "HOUR",
    "DAY",
    "WEEK",
    "MONTH",
    "QUARTER",
    "YEAR",
    "SQL_TSI_SECOND",
    "SQL_TSI_MINUTE",
    "SQL_TSI_HOUR",
    "SQL_TSI_DAY",
    "SQL_TSI_WEEK",
    "SQL_TSI_MONTH",
    "SQL_TSI_QUARTER",
    "SQL_TSI_YEAR",
];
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
    pub holds: Holds,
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
    /// The statement holds a construct where MySQL finds names or orders columns in ways that this
    /// analysis does not know for certain. `used` then also holds columns with the same names from
    /// all tables of the statement.
    pub has_rare_form: bool,
    /// Which result columns are written as a literal or a `COUNT`. Empty if a `*` or a `UNION`
    /// makes their places uncertain.
    pub literals: Vec<bool>,
    /// Ways to learn a value that no result column shows.
    pub probes: Probes,
}

pub fn analyse(read: &CheckedRead, catalog: &Catalog) -> Analysis {
    let analysis = on_large_stack(|| {
        let text = Text::read(read.statement().sql())?;
        let statements = text.statements()?;
        let table_names = known_tables(catalog);
        let mut analyser = Analyser::new(catalog, &table_names, read.database());
        let query = read_query(&statements);
        let columns = query.and_then(|query| analyser.whole_query(query));
        let has_rare_form = analyser.has_rare_form();
        if has_rare_form {
            let namesakes = analyser.namesakes();
            analyser.used.extend(namesakes);
            let mut probes = std::mem::take(&mut analyser.probes);
            probes.widen(|columns| {
                let mut wider = columns.clone();
                wider.extend(analyser.namesakes_of(columns));
                wider
            });
            analyser.probes = probes;
        }
        Ok(Analysis {
            columns: columns.map(|columns| columns.into_iter().map(|c| c.origin).collect()),
            used: analyser.used,
            has_unresolved: analyser.has_unresolved,
            has_rare_form,
            literals: query.map(literals).unwrap_or_default(),
            probes: analyser.probes,
        })
    });
    let analysis = analysis.unwrap_or(Analysis {
        columns: None,
        used: BTreeSet::new(),
        has_unresolved: true,
        has_rare_form: true,
        literals: Vec::new(),
        probes: Probes {
            unknown: true,
            ..Probes::default()
        },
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
        has_rare_form = analysis.has_rare_form,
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

    pub(super) fn set(&self) -> BTreeSet<ColumnRef> {
        self.columns().into_iter().cloned().collect()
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
    /// Every name without a database that its definition reads, through other `WITH` names too.
    reads: HashSet<String>,
}

pub(super) struct Analyser<'a> {
    catalog: &'a Catalog,
    /// Names of all tables of the catalog, in lower case.
    table_names: &'a HashSet<String>,
    database: Option<&'a str>,
    /// The innermost last.
    scopes: Vec<Scope>,
    named: Vec<Named>,
    used: BTreeSet<ColumnRef>,
    has_unresolved: bool,
    view_depth: usize,
    columns_left: usize,
    /// Tables and views that are read, with their databases.
    read: BTreeSet<(String, String)>,
    /// Names given by `WITH` and by aliases so far, in lower case.
    with_names: HashSet<String>,
    aliases: HashSet<String>,
    /// How often each name of a table, an alias or a `WITH` name stands in the whole query, in
    /// lower case.
    name_counts: HashMap<String, usize>,
    is_rare: bool,
    has_using: bool,
    /// A join without a condition, or one in parentheses.
    has_loose_join: bool,
    pub(super) probes: Probes,
    /// While a result column is read: what becomes known once something depends on it.
    pub(super) pending: Option<Probes>,
}

impl<'a> Analyser<'a> {
    fn new(
        catalog: &'a Catalog,
        table_names: &'a HashSet<String>,
        database: Option<&'a str>,
    ) -> Self {
        Self {
            read: BTreeSet::new(),
            with_names: HashSet::new(),
            aliases: HashSet::new(),
            name_counts: HashMap::new(),
            is_rare: false,
            has_using: false,
            has_loose_join: false,
            probes: Probes::default(),
            pending: None,
            table_names,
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

    fn has_rare_form(&self) -> bool {
        self.is_rare || (self.has_using && self.has_loose_join)
    }

    /// Columns of the tables read here that have the name of a used one. In a rare form a name can
    /// mean another of them.
    fn namesakes(&self) -> Vec<ColumnRef> {
        self.namesakes_of(&self.used)
    }

    fn namesakes_of(&self, columns: &BTreeSet<ColumnRef>) -> Vec<ColumnRef> {
        let used: HashSet<_> = columns.iter().map(|c| c.column.to_lowercase()).collect();
        let read = self.read.iter();
        read.filter_map(|(database, name)| Some((database, self.catalog.table(database, name)?)))
            .flat_map(|(database, table)| {
                let columns = table.columns.iter();
                let same = columns.filter(|column| used.contains(&column.name.to_lowercase()));
                same.map(move |column| ColumnRef {
                    holds: column.holds(),
                    database: database.clone(),
                    table: table.name.clone(),
                    column: column.name.clone(),
                })
            })
            .collect()
    }

    /// A name that also belongs to something else is where MySQL surprises most.
    fn name_with(&mut self, name: &str) {
        let name = name.to_lowercase();
        self.is_rare |= self.table_names.contains(&name)
            || self.aliases.contains(&name)
            || !self.with_names.insert(name);
    }

    /// `table` is the name of the table that gets the alias.
    fn name_alias(&mut self, alias: Option<&TableAlias>, table: Option<&str>) {
        let Some(alias) = alias else {
            return;
        };
        let name = alias.name.value.to_lowercase();
        if table.is_some_and(|table| table.to_lowercase() == name) {
            return;
        }
        self.is_rare |= self.table_names.contains(&name) || self.with_names.contains(&name);
        self.aliases.insert(name);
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

    /// The outermost query.
    fn whole_query(&mut self, query: &Query) -> Outputs {
        let mut names = NameCounts::default();
        let _ = query.visit(&mut names);
        self.name_counts = names.0;
        self.query(query)
    }

    /// What a query leaves out or counts is not protected by the mask of a value around it.
    fn query(&mut self, query: &Query) -> Outputs {
        self.unprotected(|this| this.read_query(query))
    }

    fn read_query(&mut self, query: &Query) -> Outputs {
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
                self.order_or_group(order_by.iter().map(|order| &order.expr), &columns);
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
            SetExpr::SetOperation {
                op,
                set_quantifier,
                left,
                right,
            } => {
                let left = self.body(left);
                let right = self.body(right);
                let keeps_all = *op == SetOperator::Union && *set_quantifier == SetQuantifier::All;
                let columns = match (left, right) {
                    (Some(left), Some(right)) if left.len() == right.len() => {
                        let pairs = left.into_iter().zip(right);
                        Some(pairs.map(|(left, right)| left.or(right)).collect())
                    }
                    _ => None,
                };
                if !keeps_all {
                    // How many rows are left depends on every value.
                    self.depend_on(&columns);
                }
                columns
            }
            _ => {
                self.unknown();
                None
            }
        }
    }

    fn with(&mut self, with: &With) {
        self.is_rare |= with.recursive;
        for Cte { alias, query, .. } in &with.cte_tables {
            let name = alias.name.value.clone();
            self.name_with(&name);
            // MySQL reads the definition anew in every place that uses it, so a name from outside
            // can mean something else each time. Here it means nothing.
            let outside = std::mem::take(&mut self.scopes);
            let columns = if with.recursive && reads_table(query, &name) {
                self.recursive(alias, query)
            } else {
                let columns = self.query(query);
                renamed(columns, alias)
            };
            self.scopes = outside;
            let reads = self.names_behind(query);
            self.named.push(Named {
                name,
                columns,
                reads,
            });
        }
    }

    fn names_behind(&self, query: &Query) -> HashSet<String> {
        let mut names = HashSet::new();
        let _ = visit_relations(query, |relation| {
            let table = table_ref(relation).filter(|table| table.database.is_none());
            names.extend(table.map(|table| table.name));
            ControlFlow::<()>::Continue(())
        });
        let inner = self
            .named
            .iter()
            .filter(|named| names.contains(&named.name));
        let inner: Vec<_> = inner
            .flat_map(|named| named.reads.iter().cloned())
            .collect();
        names.extend(inner);
        names
    }

    /// Values go round in circles here, so every column counts as made from everything the whole
    /// definition uses.
    fn recursive(&mut self, alias: &TableAlias, query: &Query) -> Outputs {
        let names = first_names(&query.body);
        let itself = names.map(|names| {
            let safe = |name| Output::new(name, Origin::Safe);
            names.into_iter().map(safe).collect()
        });
        let itself = renamed(itself, alias);

        let used_before = std::mem::take(&mut self.used);
        let unresolved_before = std::mem::take(&mut self.has_unresolved);
        self.named.push(Named {
            name: alias.name.value.clone(),
            columns: itself.clone(),
            reads: HashSet::new(),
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
        self.depend_on(&Some(columns.clone()));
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
        if matches!(select.distinct, Some(Distinct::Distinct)) {
            self.depend_on(&columns);
        }
        if let Some(condition) = &select.selection {
            self.condition(condition);
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.list.clone_from(&columns);
        }
        match &select.group_by {
            GroupByExpr::Expressions(exprs, _) => self.order_or_group(exprs, &columns),
            GroupByExpr::All(_) => {
                self.unknown();
            }
        }
        if let Some(condition) = &select.having {
            self.condition(condition);
        }
        self.order_or_group(order_by.iter().map(|order| &order.expr), &columns);
        self.scopes.pop();
        columns
    }

    /// Something is decided by the values of these columns.
    fn depend_on(&mut self, columns: &Outputs) {
        for column in columns.iter().flatten() {
            self.probe(&column.probes);
        }
    }

    /// A number in `GROUP BY` or `ORDER BY` stands for a column of the result.
    fn order_or_group<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>, columns: &Outputs) {
        for expr in exprs {
            self.expr(expr);
            let Expr::Value(ValueWithSpan {
                value: Value::Number(number, _),
                ..
            }) = expr
            else {
                continue;
            };
            let place = number.to_string().parse::<usize>().ok();
            let column = place.and_then(|place| columns.as_ref()?.get(place.checked_sub(1)?));
            if let Some(column) = column {
                self.probe(&column.probes);
            }
        }
    }

    fn projection(&mut self, items: &[SelectItem]) -> Outputs {
        let mut columns = Some(Vec::new());
        for item in items {
            let added = match item {
                SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, .. } => {
                    let (part, probes) = self.protected(|this| this.part(expr));
                    Some(vec![Output {
                        is_stored: part.form == Form::Stored,
                        is_call: is_call(item),
                        probes,
                        ..Output::new(item_name(item), part.origin)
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
        self.has_loose_join |= tables.len() > 1;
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
            let mut left = before.clone().beside(joined.clone());
            if matches!(
                join_operator,
                JoinOperator::Right(_) | JoinOperator::RightOuter(_)
            ) {
                // The right side does not see the left one, and names in it mean something else.
                left.columns = None;
                for source in &mut left.sources {
                    source.columns = None;
                }
            }
            let is_nested = matches!(relation, TableFactor::NestedJoin { .. });
            let right = self.table(relation, &left);
            let is_ordinary = matches!(table.joins.as_slice(), [_])
                && self.is_plain_table(&table.relation)
                && self.is_plain_table(relation);
            joined = self.join(joined, right, join_operator, before, is_ordinary);
            // `a JOIN b JOIN c USING (x)` means `(a JOIN b) JOIN c` for MySQL. The parser gives
            // the same tree as for `a JOIN (b JOIN c)`, where the columns have another order.
            if is_nested && is_unconditional(join_operator) {
                joined.columns = None;
            }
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
        is_ordinary: bool,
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
            JoinConstraint::None => (left.beside(right), Some(Vec::new())),
            JoinConstraint::On(expr) => {
                let joined = left.beside(right);
                self.inside(before.clone().beside(joined.clone()), |this| {
                    this.condition(expr)
                });
                (joined, Some(Vec::new()))
            }
            JoinConstraint::Natural => {
                self.is_rare = true;
                left.merged(right, None, first)
            }
            JoinConstraint::Using(columns) | JoinConstraint::UsingAlias(columns, _) => {
                self.has_using = true;
                let names: Vec<_> = columns
                    .iter()
                    .flat_map(parts)
                    .map(|name| name.value.clone())
                    .collect();
                left.merged(right, Some(&names), first)
            }
        };
        match merged {
            Some(pairs) => {
                for (left, right) in pairs {
                    self.compare(&[part_of(&left), part_of(&right)], true);
                    self.note(left.or(right).origin);
                }
            }
            None => {
                self.unknown();
                self.probes.unknown = true;
            }
        }
        // `a RIGHT JOIN b ON ...` of two plain tables holds no surprises.
        let has_condition = matches!(constraint, JoinConstraint::On(_));
        self.is_rare |= first == Side::Right && !(is_ordinary && has_condition);
        self.has_loose_join |= matches!(constraint, JoinConstraint::None);
        let by_condition = matches!(constraint, JoinConstraint::On(_) | JoinConstraint::None);
        joined.has_right_join |= by_condition && first == Side::Right;
        joined
    }

    /// An ordinary table, no view and no `WITH` name.
    fn is_plain_table(&self, table: &TableFactor) -> bool {
        let TableFactor::Table { name, .. } = table else {
            return false;
        };
        let Some(table) = table_ref(name) else {
            return false;
        };
        let is_with_name =
            table.database.is_none() && self.named.iter().any(|named| named.name == table.name);
        let database = table.database.as_deref().or(self.database);
        let found = database.and_then(|database| self.catalog.table(database, &table.name));
        !is_with_name && found.is_some_and(|table| table.view.is_none())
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
                self.name_alias(alias.as_ref(), None);
                let columns = if *lateral {
                    self.unknown();
                    None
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
                self.is_rare = true;
                self.name_alias(alias.as_ref(), None);
                let origin = self.inside(before.clone(), |this| this.expr(json_expr));
                let origin = Origin::computed([origin]);
                let mut names = Vec::new();
                json_names(columns, &mut names);
                let columns = names
                    .into_iter()
                    .map(|name| Output::new(name, origin.clone()));
                Joined::one(derived(Some(columns.collect()), alias.as_ref()))
            }
            TableFactor::NestedJoin {
                table_with_joins,
                alias: None,
            } => {
                self.has_loose_join = true;
                self.table_with_joins(table_with_joins, before)
            }
            _ => {
                self.unknown();
                Joined::one(derived(None, None))
            }
        }
    }

    fn named_table(&mut self, name: &ObjectName, alias: &Option<TableAlias>) -> Source {
        if is_dual(name) {
            return derived(Some(Vec::new()), None);
        }
        let Some(table) = table_ref(name) else {
            self.unknown();
            return derived(None, alias.as_ref());
        };
        self.name_alias(alias.as_ref(), Some(&table.name));
        let shown = alias
            .as_ref()
            .map_or_else(|| table.name.clone(), |alias| alias.name.value.clone());

        if table.database.is_none() {
            let place = self
                .named
                .iter()
                .rposition(|named| named.name == table.name);
            if let Some(place) = place {
                // A name that the definition reads was given again since then. MySQL can take the
                // new meaning.
                let (known, later) = self.named.split_at(place + 1);
                let named = &known[place];
                let changed = later.iter().any(|later| named.reads.contains(&later.name));
                let columns = named.columns.clone().filter(|_| !changed);
                if changed {
                    self.unknown();
                }
                return Source {
                    database: None,
                    name: shown,
                    columns: self.limited(columns),
                };
            }
        }

        let database = table.database.as_deref().or(self.database);
        let known = database
            .filter(|name| !is_system_database(name))
            .and_then(|name| {
                let database = self.catalog.database(name)?;
                Some((&database.name, self.catalog.table(name, &table.name)?))
            });
        let columns = match known {
            Some((database, table)) => {
                self.read.insert((database.clone(), table.name.clone()));
                self.columns_of_table(database, table)
            }
            None => {
                // Also when none of its columns is named: `COUNT(*)` can fail with a value in the
                // text of the error.
                self.unknown();
                None
            }
        };
        Source {
            database: database.map(str::to_owned),
            name: shown,
            columns: self.limited(columns),
        }
    }

    fn columns_of_table(&mut self, database: &str, table: &'a Table) -> Outputs {
        let column_ref = |column: &Column| ColumnRef {
            database: database.to_owned(),
            table: table.name.clone(),
            column: column.name.clone(),
            holds: column.holds(),
        };
        let origins: Vec<_> = match &table.view {
            None => self.origins_of_columns(table, column_ref),
            Some(view) => {
                let definition = view.definition.as_deref();
                let inner = definition.and_then(|text| self.view(database, text));
                match inner {
                    Some(inner) if inner.len() == table.columns.len() => inner
                        .into_iter()
                        .zip(&table.columns)
                        .map(|(inner, column)| inner.origin.through(column_ref(column)))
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
                invisible: column.invisible,
                is_stored: true,
                ..Output::new(Some(column.name.clone()), origin)
            })
            .collect();
        if table.has_hidden_columns {
            // Stands for the columns this login cannot see. Any unknown name may be one of them.
            columns.push(Output {
                invisible: true,
                ..Output::new(None, Origin::Unknown)
            });
        }
        Some(columns)
    }

    /// The columns of a view definition. It sees nothing of the query around it.
    fn view(&mut self, database: &str, definition: &str) -> Outputs {
        if self.view_depth >= MAX_VIEW_DEPTH || self.columns_left == 0 {
            return None;
        }
        let query = clean_definition(definition)?;

        let mut inner = Analyser {
            view_depth: self.view_depth + 1,
            columns_left: self.columns_left,
            ..Analyser::new(self.catalog, self.table_names, Some(database))
        };
        let columns = inner.whole_query(&query);
        self.columns_left = inner.columns_left;
        // The server can put values from the conditions of a view into an error text too.
        self.is_rare |= inner.has_rare_form();
        self.used.extend(inner.used);
        self.has_unresolved |= inner.has_unresolved;
        self.read.extend(inner.read);
        columns
    }

    /// The columns of an ordinary table. A generated one is worked out from the columns in front
    /// of it, and like a column of a view it is as personal as they are.
    fn origins_of_columns(
        &self,
        table: &Table,
        column_ref: impl Fn(&Column) -> ColumnRef,
    ) -> Vec<Origin> {
        let mut known: Vec<Output> = Vec::new();
        for column in &table.columns {
            let origin = match &column.generated {
                None => Origin::Direct {
                    column: column_ref(column),
                    through: Vec::new(),
                },
                Some(expression) => self
                    .generated(expression, &known)
                    .through(column_ref(column)),
            };
            known.push(Output::new(Some(column.name.clone()), origin));
        }
        known.into_iter().map(|column| column.origin).collect()
    }

    fn generated(&self, expression: &str, known: &[Output]) -> Origin {
        // The server writes quotes with a backslash in front. If more of them are left, the text
        // is not certain.
        let expression = expression.replace("\\'", "'");
        if expression.contains('\\') {
            return Origin::Unknown;
        }
        let Some(query) = clean_definition(&format!("SELECT {expression}")) else {
            return Origin::Unknown;
        };

        let mut inner = Analyser::new(self.catalog, self.table_names, None);
        let source = Source {
            database: None,
            name: String::new(),
            columns: Some(known.to_vec()),
        };
        let columns = inner.inside(Joined::one(source), |inner| inner.query(&query));
        match columns {
            Some(columns) if columns.len() == 1 && !inner.has_unresolved => {
                let origin = columns.into_iter().next().map(|column| column.origin);
                origin.unwrap_or(Origin::Unknown)
            }
            _ => Origin::Unknown,
        }
    }

    // Expressions

    fn exprs<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) -> Origin {
        let origins: Vec<_> = exprs.into_iter().map(|expr| self.expr(expr)).collect();
        Origin::computed(origins)
    }

    fn expr(&mut self, expr: &Expr) -> Origin {
        self.part(expr).origin
    }

    fn parts<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) -> Vec<Part> {
        exprs.into_iter().map(|expr| self.part(expr)).collect()
    }

    /// Reads an expression and notes what a comparison in it could bring out.
    pub(super) fn part(&mut self, expr: &Expr) -> Part {
        match expr {
            Expr::Identifier(name) => self.named(std::slice::from_ref(name)),
            Expr::CompoundIdentifier(parts) => self.named(parts),
            Expr::Nested(expr) => self.part(expr),
            Expr::Value(_) => Part::literal(),
            Expr::TypedString(literal) if is_typed_literal(literal) => Part::literal(),
            Expr::Prefixed { prefix, value } if is_introducer(prefix, value) => Part::literal(),
            Expr::Subquery(query) => {
                let columns = self.query(query);
                self.single_value(columns)
            }
            Expr::Exists { subquery, .. } => {
                self.query(subquery);
                Part::other(Origin::Safe)
            }
            Expr::Function(function) => self.function(function),

            Expr::IsNull(expr) | Expr::IsNotNull(expr) => {
                let part = self.part(expr);
                if part.form == Form::Stored && part.origin != Origin::Unknown {
                    // Whether there is a value at all is shown everywhere else too.
                    return Part::other(Origin::Safe);
                }
                self.compare(&[part.clone(), Part::literal()], false);
                worked_out([part])
            }
            Expr::IsFalse(expr)
            | Expr::IsNotFalse(expr)
            | Expr::IsTrue(expr)
            | Expr::IsNotTrue(expr)
            | Expr::IsUnknown(expr)
            | Expr::IsNotUnknown(expr)
            | Expr::UnaryOp {
                op: UnaryOperator::Not,
                expr,
            } => Part::other(Origin::computed([self.condition(expr)])),
            Expr::Collate { expr, .. } => {
                let part = self.part(expr);
                Part {
                    form: part.form,
                    ..worked_out([part])
                }
            }
            Expr::UnaryOp { expr, .. }
            | Expr::Convert { expr, .. }
            | Expr::Cast { expr, .. }
            | Expr::Extract { expr, .. }
            | Expr::Ceil { expr, .. }
            | Expr::Floor { expr, .. } => self.changed([expr.as_ref()]),
            Expr::Interval(interval) => self.changed([interval.value.as_ref()]),
            Expr::Tuple(items) => worked_out(self.parts(items)),

            Expr::BinaryOp { left, op, right } if is_logical(op) => {
                let both = [left, right].map(|side| self.condition(side));
                Part::other(Origin::computed(both))
            }
            Expr::BinaryOp { left, op, right } => {
                let both = self.parts([left.as_ref(), right.as_ref()]);
                match comparison(op) {
                    Some(is_equality) => self.compare(&both, is_equality),
                    None => self.apply(&both),
                }
                worked_out(both)
            }
            Expr::AnyOp {
                left,
                compare_op,
                right,
                ..
            }
            | Expr::AllOp {
                left,
                compare_op,
                right,
            } => {
                let both = self.parts([left.as_ref(), right.as_ref()]);
                self.compare(&both, comparison(compare_op) == Some(true));
                worked_out(both)
            }
            Expr::Between {
                expr, low, high, ..
            } => self.compared([expr.as_ref(), low.as_ref(), high.as_ref()]),
            Expr::RLike { expr, pattern, .. } => self.compared([expr.as_ref(), pattern.as_ref()]),
            Expr::Like {
                expr,
                pattern,
                escape_char,
                ..
            } => {
                let all = [expr.as_ref(), pattern.as_ref()].into_iter();
                self.compared(all.chain(escape_char.as_deref()))
            }
            Expr::MemberOf(member) => self.compared([member.value.as_ref(), member.array.as_ref()]),
            Expr::Position { expr, r#in } => self.changed([expr.as_ref(), r#in.as_ref()]),
            Expr::Substring {
                expr,
                substring_from,
                substring_for,
                ..
            } => {
                let range = substring_from.as_deref().into_iter();
                let range = range.chain(substring_for.as_deref());
                self.changed(std::iter::once(expr.as_ref()).chain(range))
            }
            Expr::Trim {
                trim_what, expr, ..
            } => match trim_what {
                None => {
                    let part = self.part(expr);
                    Part {
                        form: part.form,
                        ..worked_out([part])
                    }
                }
                Some(what) => self.changed([expr.as_ref(), what.as_ref()]),
            },
            Expr::In { expr, target, .. } => {
                let left = self.part(expr);
                let mut all = match target {
                    InTarget::List(items) => self.parts(items),
                    InTarget::Subquery(query) => {
                        let columns = self.query(query);
                        vec![self.single_value(columns)]
                    }
                    _ => vec![Part::other(self.unknown())],
                };
                for right in &all {
                    self.compare(&[left.clone(), right.clone()], true);
                }
                all.push(left);
                worked_out(all)
            }
            Expr::Case {
                operand,
                conditions,
                else_result,
                ..
            } => {
                let operand = operand.as_deref().map(|operand| self.part(operand));
                let mut all = Vec::new();
                let mut results = Vec::new();
                for CaseWhen { condition, result } in conditions {
                    match &operand {
                        Some(operand) => {
                            let value = self.part(condition);
                            self.compare(&[operand.clone(), value.clone()], true);
                            all.push(value);
                        }
                        None => all.push(Part::other(self.condition(condition))),
                    }
                    results.push(self.part(result));
                }
                results.extend(else_result.as_deref().map(|result| self.part(result)));
                self.blend(&results);
                all.extend(operand);
                all.extend(results);
                worked_out(all)
            }
            Expr::MatchAgainst { columns, .. } => {
                let mut all = Vec::new();
                for column in columns {
                    let name: Vec<_> = parts(column).cloned().collect();
                    let part = self.named(&name);
                    self.compare(&[part.clone(), Part::literal()], false);
                    all.push(part);
                }
                worked_out(all)
            }
            _ => Part::other(self.unknown()),
        }
    }

    fn compared<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) -> Part {
        let all = self.parts(exprs);
        self.compare(&all, false);
        worked_out(all)
    }

    fn changed<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) -> Part {
        let all = self.parts(exprs);
        self.apply(&all);
        worked_out(all)
    }

    /// The value of a subquery. A single column keeps its origin.
    fn single_value(&mut self, columns: Outputs) -> Part {
        self.depend_on(&columns);
        match columns {
            Some(columns) if columns.len() == 1 => {
                let only = columns.first().map(part_of);
                only.unwrap_or_else(|| Part::other(Origin::Unknown))
            }
            Some(columns) => Part::other(Origin::computed(columns.into_iter().map(|c| c.origin))),
            None => Part::other(self.unknown()),
        }
    }

    fn function(&mut self, function: &Function) -> Part {
        let effect = effect(function);
        if effect == Effect::Count {
            // The number is shown whatever it counts.
            self.unprotected(|this| this.function_parts(function, effect));
            return Part::other(Origin::Safe);
        }
        let parts = self.function_parts(function, effect);
        match plain_name(function).map(|name| name.value.as_str()) {
            Some(name) if is_allowed_function(name) => {
                let is_unchanged = match effect {
                    Effect::Unchanged => {
                        parts.first().is_some_and(|part| part.form == Form::Stored)
                            && parts[1..].iter().all(|part| part.form == Form::Literal)
                    }
                    // `row_number = 1` is what `ORDER BY` with `LIMIT 1` gives.
                    Effect::Rank => true,
                    _ => false,
                };
                let value = worked_out(parts);
                if is_unchanged {
                    Part {
                        form: Form::Stored,
                        ..value
                    }
                } else {
                    value
                }
            }
            // A stored function can return anything.
            _ => Part::other(self.unknown()),
        }
    }

    fn function_parts(&mut self, function: &Function, effect: Effect) -> Vec<Part> {
        let mut parts = Vec::new();
        match &function.args {
            FunctionArguments::None => {}
            FunctionArguments::Subquery(query) => {
                let columns = self.query(query);
                parts.push(self.single_value(columns));
            }
            FunctionArguments::List(list) => {
                let units = usize::from(starts_with_unit(function));
                for (index, arg) in list.args.iter().skip(units).enumerate() {
                    parts.push(match arg {
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(expr))
                            if effect == Effect::Choice && index == 0 =>
                        {
                            Part::other(self.condition(expr))
                        }
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(expr)) => self.part(expr),
                        FunctionArg::Unnamed(FunctionArgExpr::Wildcard) => Part::literal(),
                        _ => Part::other(self.unknown()),
                    });
                }
                match effect {
                    Effect::Comparison => self.compare(&parts, true),
                    Effect::Any => self.apply(&parts),
                    // The first one only decides.
                    Effect::Choice => self.blend(parts.get(1..).unwrap_or_default()),
                    Effect::Whole | Effect::Unchanged => self.blend(&parts),
                    // Each of several is counted for itself.
                    Effect::Count | Effect::Rank => {}
                }
                for clause in &list.clauses {
                    match clause {
                        FunctionArgumentClause::OrderBy(exprs) => {
                            parts.push(Part::other(self.order_by(exprs)));
                        }
                        FunctionArgumentClause::Separator(_) => {}
                        _ => parts.push(Part::other(self.unknown())),
                    }
                }
            }
        }
        match &function.over {
            None => {}
            Some(WindowType::WindowSpec(spec)) => {
                let window = self.window(spec);
                parts.push(Part::other(window));
            }
            Some(WindowType::NamedWindow(_)) => {
                let scope = self.scopes.last();
                let window = scope.map_or(Origin::Unknown, |scope| scope.windows.clone());
                parts.push(Part::other(window));
            }
        }
        parts
    }

    /// The server sorts the rows for a window, and they can come out in this order.
    fn window(&mut self, spec: &WindowSpec) -> Origin {
        self.unprotected(|this| this.window_parts(spec))
    }

    fn window_parts(&mut self, spec: &WindowSpec) -> Origin {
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
    fn named(&mut self, name: &[Ident]) -> Part {
        let unknown = || Output::new(None, Origin::Unknown);
        let column = match name {
            // The key of a table, which no list of columns shows under this name.
            [.., column] if is_row_id(&column.value) => unknown(),
            [column] if is_reserved_function(column) => return Part::literal(),
            [column] => self.short_name(&column.value),
            [table, column] => self.long_name(None, &table.value, &column.value),
            [database, table, column] => {
                let name = table.value.to_lowercase();
                let is_new = self.aliases.contains(&name) || self.with_names.contains(&name);
                self.is_rare |= is_new && !self.is_clear_in_view(&database.value, &table.value);
                self.long_name(Some(&database.value), &table.value, &column.value)
            }
            _ => unknown(),
        };
        self.probe(&column.probes);
        if column.origin == Origin::Unknown {
            // Nobody knows what depends on it.
            self.sink().unknown = true;
        }
        self.note(column.origin.clone());
        part_of(&column)
    }

    /// In the definition of a view the server writes `database.alias.column` for an alias of
    /// another view. The name is clear when only one table there has it.
    fn is_clear_in_view(&self, database: &str, table: &str) -> bool {
        let Some(scope) = self.scopes.last().filter(|_| self.view_depth > 0) else {
            return false;
        };
        let mut same =
            scope.joined.sources.iter().filter(|source| {
                source.name == table && source.database.as_deref() == Some(database)
            });
        same.next().is_some() && same.next().is_none()
    }

    fn short_name(&mut self, name: &str) -> Output {
        let unknown = || Output::new(None, Origin::Unknown);
        for (depth, scope) in self.scopes.iter().rev().enumerate() {
            // A reference to an outer query without a table in front.
            self.is_rare |= depth > 0;
            let here = find(&scope.joined.columns, name);
            // In HAVING and ORDER BY the name can mean the SELECT list as well.
            if scope.list.is_some() {
                match (here, find_listed(&scope.list, name)) {
                    (Found::Column(column), Found::Column(listed)) => return column.or(listed),
                    (Found::Column(column), Found::Absent)
                    | (Found::Absent, Found::Column(column)) => return column,
                    (Found::Absent, Found::Absent) => continue,
                    _ => return unknown(),
                }
            }
            match here {
                Found::Column(column) => return column,
                Found::Unsure => return unknown(),
                Found::Absent => {}
            }
            // An inner query also sees the names of the SELECT list outside.
            let listed = |listed: &Option<String>| match listed {
                Some(listed) => listed.eq_ignore_ascii_case(name),
                None => true,
            };
            if depth > 0 && scope.list_names.iter().any(listed) {
                return unknown();
            }
        }
        unknown()
    }

    fn long_name(&mut self, database: Option<&str>, table: &str, column: &str) -> Output {
        let unknown = || Output::new(None, Origin::Unknown);
        let table_names = self.catalog.table_names;
        // Nothing else in the query has this name, so it is clear which table is meant.
        let count = self.name_counts.get(&table.to_lowercase());
        let is_clear = database.is_none() && count == Some(&1);
        for (depth, scope) in self.scopes.iter().rev().enumerate() {
            self.is_rare |= depth > 0 && !is_clear;
            match scope.joined.source(database, table, table_names) {
                Err(_) => return unknown(),
                Ok(None) => {}
                Ok(Some(source)) => {
                    return match find(&source.columns, column) {
                        Found::Column(column) => column,
                        Found::Absent | Found::Unsure => unknown(),
                    };
                }
            }
        }
        unknown()
    }
}

/// Counts every name that a table can have in a query.
#[derive(Default)]
struct NameCounts(HashMap<String, usize>);

impl NameCounts {
    fn add(&mut self, name: &str) {
        *self.0.entry(name.to_lowercase()).or_default() += 1;
    }
}

impl Visitor for NameCounts {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        for cte in query.with.iter().flat_map(|with| &with.cte_tables) {
            self.add(&cte.alias.name.value);
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, table: &TableFactor) -> ControlFlow<()> {
        let alias = match table {
            TableFactor::Table { name, alias, .. } => {
                if let Some(table) = table_ref(name) {
                    self.add(&table.name);
                }
                alias
            }
            TableFactor::Derived { alias, .. }
            | TableFactor::JsonTable { alias, .. }
            | TableFactor::NestedJoin { alias, .. } => alias,
            _ => &None,
        };
        if let Some(alias) = alias {
            self.add(&alias.name.value);
        }
        ControlFlow::Continue(())
    }
}

fn is_call(item: &SelectItem) -> bool {
    let SelectItem::UnnamedExpr(Expr::Function(function)) = item else {
        return false;
    };
    matches!(function.args, FunctionArguments::List(_))
}

fn part_of(column: &Output) -> Part {
    // A name that cannot be traced meets a value of the statement like any other column.
    let is_unchanged = column.is_stored || column.origin == Origin::Unknown;
    Part {
        origin: column.origin.clone(),
        form: if is_unchanged {
            Form::Stored
        } else {
            Form::Other
        },
    }
}

/// One value from several.
fn worked_out(parts: impl IntoIterator<Item = Part>) -> Part {
    let parts: Vec<_> = parts.into_iter().collect();
    let is_literal = parts.iter().all(|part| part.form == Form::Literal);
    Part {
        form: if is_literal {
            Form::Literal
        } else {
            Form::Other
        },
        origin: Origin::computed(parts.into_iter().map(|part| part.origin)),
    }
}

fn is_unconditional(operator: &JoinOperator) -> bool {
    matches!(
        operator,
        JoinOperator::Join(JoinConstraint::None)
            | JoinOperator::Inner(JoinConstraint::None)
            | JoinOperator::CrossJoin(JoinConstraint::None)
            | JoinOperator::StraightJoin(JoinConstraint::None)
    )
}

/// `TIMESTAMPDIFF(DAY, a, b)`: the first argument is a word of the language, not a column.
fn starts_with_unit(function: &Function) -> bool {
    let is_one = |name: &Ident, words: &[&str]| {
        name.quote_style.is_none()
            && words
                .iter()
                .any(|word| name.value.eq_ignore_ascii_case(word))
    };
    let FunctionArguments::List(list) = &function.args else {
        return false;
    };
    let Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::Identifier(unit)))) =
        list.args.first()
    else {
        return false;
    };
    plain_name(function).is_some_and(|name| {
        (is_one(name, &["TIMESTAMPDIFF", "TIMESTAMPADD"]) && is_one(unit, UNITS))
            || (is_one(name, &["GET_FORMAT"])
                && is_one(unit, &["DATE", "TIME", "DATETIME", "TIMESTAMP"]))
    })
}

fn known_tables(catalog: &Catalog) -> HashSet<String> {
    let databases = catalog.databases.iter();
    let own = databases.filter(|database| !is_system_database(&database.name));
    own.flat_map(|database| &database.tables)
        .map(|table| table.name.to_lowercase())
        .collect()
}

/// Which columns of the outermost `SELECT` are a literal or a `COUNT`.
fn literals(query: &Query) -> Vec<bool> {
    let SetExpr::Select(select) = query.body.as_ref() else {
        return Vec::new();
    };
    let is_literal = |item: &SelectItem| match item {
        SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, .. } => match expr {
            Expr::Value(_) => Some(true),
            Expr::Function(function) => Some(
                plain_name(function).is_some_and(|name| name.value.eq_ignore_ascii_case("COUNT")),
            ),
            _ => Some(false),
        },
        // How many columns this gives is not certain.
        _ => None,
    };
    let items = select.projection.iter().map(is_literal);
    items.collect::<Option<_>>().unwrap_or_default()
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
