//! Walks the whole syntax tree and collects everything that is not a plain read.
//!
//! Structures are taken apart field by field, without `..`: when a new version of the parser adds
//! a field, this file stops compiling until someone decides what the field means. For enums the
//! last arm refuses, so a new variant is refused by itself.

use sqlparser::ast::{
    BinaryOperator, CaseWhen, CastKind, CeilFloorKind, Cte, DataType, DateTimeField, DescribeAlias,
    Distinct, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentClause,
    FunctionArgumentList, FunctionArguments, GroupByExpr, GroupByWithModifier, Ident, InTarget,
    Interval, Join, JoinConstraint, JoinOperator, JsonTableColumn, JsonTableNamedColumn,
    JsonTableNestedColumn, LimitClause, MemberOf, NamedWindowDefinition, NamedWindowExpr,
    ObjectName, ObjectNamePart, Offset, OrderBy, OrderByExpr, OrderByKind, Query, Select,
    SelectFlavor, SelectItem, SelectItemQualifiedWildcardKind, SetExpr, SetOperator, SetQuantifier,
    Statement, TableAlias, TableAliasColumnDef, TableFactor, TableIndexDirective, TableWithJoins,
    TimezoneInfo, TypedString, UnaryOperator, Value, ValueWithSpan, Values,
    WildcardAdditionalOptions, WindowFrame, WindowFrameBound, WindowSpec, WindowType, With,
};

use super::{TableRef, error::StatementError, functions, is_system_database};

/// MySQL joins no more tables than this. The analysis of more would take too much memory.
const MAX_TABLES: usize = 61;
/// `testkit` checks that the server knows them.
pub const INTRODUCERS: [&str; 9] = [
    "_ascii", "_binary", "_latin1", "_ucs2", "_utf16", "_utf32", "_utf8", "_utf8mb3", "_utf8mb4",
];
/// The longest text that `LPAD` and `RPAD` may make.
const MAX_PADDING: u32 = 1000;

/// What a query reads and why it might be more than a read.
#[derive(Debug, Default)]
pub(super) struct Findings {
    pub(super) tables: Vec<TableRef>,
    /// Names without a database that equal a name from `WITH`. MySQL looks for a name in a
    /// definition anew in every place that uses it, and can then find a view of that name.
    pub(super) with_names: Vec<TableRef>,
    pub(super) problems: Vec<StatementError>,
}

/// The query inside a statement, when the statement is a query or an `EXPLAIN` without options.
pub(crate) enum Read<'a> {
    Query(&'a Query),
    Explain(&'a Query),
}

pub(crate) fn read(statement: &Statement) -> Result<Read<'_>, StatementError> {
    match statement {
        Statement::Query(query) => Ok(Read::Query(query)),
        Statement::Explain {
            describe_alias: DescribeAlias::Explain,
            analyze,
            verbose,
            query_plan,
            estimate,
            statement,
            format,
            options,
        } => {
            if *analyze
                || *verbose
                || *query_plan
                || *estimate
                || format.is_some()
                || options.is_some()
            {
                return Err(StatementError::ExplainOption);
            }
            match statement.as_ref() {
                Statement::Query(query) => Ok(Read::Explain(query)),
                _ => Err(StatementError::NotARead),
            }
        }
        _ => Err(StatementError::NotARead),
    }
}

pub(super) fn check(query: &Query) -> Findings {
    let mut walker = Walker::default();
    walker.query(query);
    walker.findings
}

/// Collects what every part it is shown reads. The parts of a changing statement are shown to it
/// one by one.
#[derive(Default)]
pub(super) struct Walker {
    /// Names from `WITH` that can be seen from here, the innermost last.
    pub(super) with_names: Vec<String>,
    pub(super) findings: Findings,
    tables_seen: usize,
}

impl Walker {
    fn refuse(&mut self, problem: StatementError) {
        self.findings.problems.push(problem);
    }

    fn unsupported(&mut self, what: &'static str) {
        self.refuse(StatementError::Unsupported(what));
    }

    fn require(&mut self, absent: bool, what: &'static str) {
        if !absent {
            self.unsupported(what);
        }
    }

    pub(super) fn query(&mut self, query: &Query) {
        let Query {
            with,
            body,
            order_by,
            limit_clause,
            fetch,
            locks,
            for_clause,
            settings,
            format_clause,
            pipe_operators,
        } = query;

        let outer_names = self.with_names.len();
        if let Some(with) = with {
            self.with(with);
        }
        self.body(body);
        if let Some(order_by) = order_by {
            self.order_by(order_by);
        }
        match limit_clause {
            None => {}
            Some(LimitClause::LimitOffset {
                limit,
                offset,
                limit_by,
            }) => {
                self.exprs(limit);
                if let Some(Offset { value, rows: _ }) = offset {
                    self.expr(value);
                }
                self.require(limit_by.is_empty(), "LIMIT BY");
            }
            Some(LimitClause::OffsetCommaLimit { offset, limit }) => {
                self.expr(offset);
                self.expr(limit);
            }
        }
        if !locks.is_empty() {
            self.refuse(StatementError::Lock);
        }
        self.require(fetch.is_none(), "FETCH");
        self.require(for_clause.is_none(), "FOR XML and FOR JSON");
        self.require(settings.is_none(), "SETTINGS");
        self.require(format_clause.is_none(), "FORMAT");
        self.require(pipe_operators.is_empty(), "a pipe operator");
        self.with_names.truncate(outer_names);
    }

    pub(super) fn with(&mut self, with: &With) {
        let With {
            with_token: _,
            recursive,
            cte_tables,
        } = with;

        for cte in cte_tables {
            let Cte {
                alias,
                query,
                from,
                materialized,
                closing_paren_token: _,
            } = cte;
            self.alias(Some(alias));
            self.require(from.is_none(), "FROM after WITH");
            self.require(materialized.is_none(), "MATERIALIZED");

            // Without RECURSIVE the name inside its own definition is an ordinary table.
            if *recursive {
                self.with_names.push(alias.name.value.clone());
                self.query(query);
            } else {
                self.query(query);
                self.with_names.push(alias.name.value.clone());
            }
        }
    }

    fn body(&mut self, body: &SetExpr) {
        match body {
            SetExpr::Select(select) => self.select(select),
            SetExpr::Query(query) => self.query(query),
            SetExpr::SetOperation {
                left,
                op,
                set_quantifier,
                right,
            } => {
                let known = matches!(
                    op,
                    SetOperator::Union | SetOperator::Except | SetOperator::Intersect
                );
                self.require(known, "this set operation");
                let known = matches!(
                    set_quantifier,
                    SetQuantifier::None | SetQuantifier::All | SetQuantifier::Distinct
                );
                self.require(known, "UNION BY NAME");
                self.body(left);
                self.body(right);
            }
            SetExpr::Values(Values {
                explicit_row: _,
                value_keyword: _,
                rows,
            }) => {
                self.unsupported("VALUES as a query");
                self.exprs(rows.iter().flat_map(|row| &row.content));
            }
            SetExpr::Table(table) => {
                self.refuse(StatementError::NotARead);
                if let Some(name) = &table.table_name {
                    let parts = table.schema_name.iter().chain([name]);
                    self.table_name(&ObjectName::from(parts.cloned().collect::<Vec<_>>()));
                }
            }
            _ => self.refuse(StatementError::NotARead),
        }
    }

    fn select(&mut self, select: &Select) {
        let Select {
            select_token: _,
            optimizer_hints,
            distinct,
            select_modifiers,
            top,
            top_before_distinct: _,
            projection,
            exclude,
            into,
            from,
            lateral_views,
            prewhere,
            selection,
            connect_by,
            group_by,
            cluster_by,
            distribute_by,
            sort_by,
            having,
            named_window,
            qualify,
            window_before_qualify: _,
            value_table_mode,
            flavor,
        } = select;

        if !optimizer_hints.is_empty() {
            self.refuse(StatementError::OptimizerHint);
        }
        match distinct {
            None | Some(Distinct::All | Distinct::Distinct) => {}
            Some(Distinct::On(_)) => self.unsupported("DISTINCT ON"),
        }
        if select_modifiers.as_ref().is_some_and(|m| m.is_any_set()) {
            self.refuse(StatementError::Modifier);
        }
        if into.is_some() {
            self.refuse(StatementError::Into);
        }
        self.require(top.is_none(), "TOP");
        self.require(exclude.is_none(), "EXCLUDE");
        self.require(lateral_views.is_empty(), "LATERAL VIEW");
        self.require(prewhere.is_none(), "PREWHERE");
        self.require(connect_by.is_empty(), "CONNECT BY");
        self.require(cluster_by.is_empty(), "CLUSTER BY");
        self.require(distribute_by.is_empty(), "DISTRIBUTE BY");
        self.require(sort_by.is_empty(), "SORT BY");
        self.require(qualify.is_none(), "QUALIFY");
        self.require(value_table_mode.is_none(), "SELECT AS");
        self.require(*flavor == SelectFlavor::Standard, "FROM before SELECT");

        for item in projection {
            self.select_item(item);
        }
        for table in from {
            self.table_with_joins(table);
        }
        self.exprs(selection);
        match group_by {
            GroupByExpr::Expressions(exprs, modifiers) => {
                self.exprs(exprs);
                let known = modifiers
                    .iter()
                    .all(|modifier| matches!(modifier, GroupByWithModifier::Rollup));
                self.require(known, "this GROUP BY modifier");
            }
            GroupByExpr::All(_) => self.unsupported("GROUP BY ALL"),
        }
        self.exprs(having);
        for NamedWindowDefinition(_, window) in named_window {
            match window {
                NamedWindowExpr::NamedWindow(_) => {}
                NamedWindowExpr::WindowSpec(spec) => self.window(spec),
            }
        }
    }

    fn select_item(&mut self, item: &SelectItem) {
        match item {
            SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, alias: _ } => {
                self.expr(expr);
            }
            SelectItem::Wildcard(options) => self.wildcard(options),
            SelectItem::QualifiedWildcard(
                SelectItemQualifiedWildcardKind::ObjectName(name),
                options,
            ) => {
                self.plain_parts(name);
                self.wildcard(options);
            }
            _ => self.unsupported("this form of a result column"),
        }
    }

    fn wildcard(&mut self, options: &WildcardAdditionalOptions) {
        let WildcardAdditionalOptions {
            wildcard_token: _,
            opt_ilike,
            opt_exclude,
            opt_except,
            opt_replace,
            opt_rename,
            opt_alias,
        } = options;
        let plain = opt_ilike.is_none()
            && opt_exclude.is_none()
            && opt_except.is_none()
            && opt_replace.is_none()
            && opt_rename.is_none()
            && opt_alias.is_none();
        self.require(plain, "an option after *");
    }

    pub(super) fn table_with_joins(&mut self, table: &TableWithJoins) {
        let TableWithJoins { relation, joins } = table;
        self.table(relation);
        for join in joins {
            let Join {
                relation,
                global,
                join_operator,
            } = join;
            self.require(!global, "GLOBAL JOIN");
            self.table(relation);
            match join_operator {
                JoinOperator::Join(constraint)
                | JoinOperator::Inner(constraint)
                | JoinOperator::Left(constraint)
                | JoinOperator::LeftOuter(constraint)
                | JoinOperator::Right(constraint)
                | JoinOperator::RightOuter(constraint)
                | JoinOperator::CrossJoin(constraint)
                | JoinOperator::StraightJoin(constraint) => self.join_constraint(constraint),
                _ => self.unsupported("this kind of JOIN"),
            }
        }
    }

    fn join_constraint(&mut self, constraint: &JoinConstraint) {
        match constraint {
            JoinConstraint::On(expr) => self.expr(expr),
            JoinConstraint::Using(columns) => {
                for column in columns {
                    self.require(column.0.len() == 1, "a qualified name in USING");
                    self.plain_parts(column);
                }
            }
            JoinConstraint::Natural | JoinConstraint::None => {}
            JoinConstraint::UsingAlias(..) => self.unsupported("an alias after USING"),
        }
    }

    fn table(&mut self, table: &TableFactor) {
        if !matches!(table, TableFactor::NestedJoin { .. }) {
            self.tables_seen += 1;
        }
        if self.tables_seen == MAX_TABLES + 1 {
            self.refuse(StatementError::TooManyTables);
        }
        match table {
            TableFactor::Table {
                name,
                alias,
                args,
                with_hints,
                version,
                with_ordinality,
                partitions: _,
                json_path,
                sample,
                index_directives,
                inheritance,
            } => {
                self.alias(alias.as_ref());
                self.require(args.is_none(), "a table function");
                self.require(with_hints.is_empty(), "WITH after a table");
                self.require(version.is_none(), "a table version");
                self.require(!with_ordinality, "WITH ORDINALITY");
                self.require(json_path.is_none(), "a path after a table");
                self.require(sample.is_none(), "TABLESAMPLE");
                self.require(inheritance.is_none(), "ONLY");
                let known = index_directives
                    .iter()
                    .all(|directive| matches!(directive, TableIndexDirective::MySql(_)));
                self.require(known, "this index hint");
                self.table_name(name);
            }
            TableFactor::Derived {
                lateral,
                subquery,
                alias,
                sample,
            } => {
                self.alias(alias.as_ref());
                self.require(sample.is_none(), "TABLESAMPLE");
                if *lateral {
                    self.refuse(StatementError::Lateral);
                }
                self.query(subquery);
            }
            TableFactor::JsonTable {
                json_expr,
                json_path,
                columns,
                alias,
            } => {
                self.alias(alias.as_ref());
                self.expr(json_expr);
                self.value(json_path);
                self.json_columns(columns);
            }
            TableFactor::NestedJoin {
                table_with_joins,
                alias,
            } => {
                self.require(alias.is_none(), "an alias after a join in parentheses");
                self.table_with_joins(table_with_joins);
            }
            _ => self.unsupported("a table function"),
        }
    }

    pub(super) fn table_name(&mut self, name: &ObjectName) {
        if is_dual(name) {
            return;
        }
        let Some(table) = table_ref(name) else {
            self.unsupported("this form of a table name");
            return;
        };
        if let Some(database) = &table.database {
            if is_system_database(database) {
                self.refuse(StatementError::SystemDatabase(database.clone()));
            }
        } else {
            if self.with_names.contains(&table.name) {
                if !self.findings.with_names.contains(&table) {
                    self.findings.with_names.push(table);
                }
                return;
            }
            // Whether MySQL takes this for the WITH name depends on a setting of the server.
            let similar = |name: &String| fold(name) == fold(&table.name);
            if self.with_names.iter().any(similar) {
                self.refuse(StatementError::AmbiguousName(table.name.clone()));
            }
        }
        if !self.findings.tables.contains(&table) {
            self.findings.tables.push(table);
        }
    }

    fn alias(&mut self, alias: Option<&TableAlias>) {
        let Some(TableAlias {
            explicit: _,
            name: _,
            columns,
            at,
        }) = alias
        else {
            return;
        };
        self.require(at.is_none(), "AT after an alias");
        for TableAliasColumnDef { name: _, data_type } in columns {
            self.require(data_type.is_none(), "a type in an alias");
        }
    }

    fn json_columns(&mut self, columns: &[JsonTableColumn]) {
        for column in columns {
            match column {
                JsonTableColumn::Named(JsonTableNamedColumn {
                    name: _,
                    r#type: _,
                    path,
                    exists: _,
                    on_empty: _,
                    on_error: _,
                }) => self.value(path),
                JsonTableColumn::ForOrdinality(_) => {}
                JsonTableColumn::Nested(JsonTableNestedColumn { path, columns }) => {
                    self.value(path);
                    self.json_columns(columns);
                }
            }
        }
    }

    fn order_by(&mut self, order_by: &OrderBy) {
        let OrderBy { kind, interpolate } = order_by;
        self.require(interpolate.is_none(), "INTERPOLATE");
        match kind {
            OrderByKind::Expressions(exprs) => self.order_by_exprs(exprs),
            OrderByKind::All(_) => self.unsupported("ORDER BY ALL"),
        }
    }

    fn order_by_exprs(&mut self, exprs: &[OrderByExpr]) {
        for OrderByExpr {
            expr,
            options: _,
            with_fill,
        } in exprs
        {
            self.expr(expr);
            self.require(with_fill.is_none(), "WITH FILL");
        }
    }

    fn window(&mut self, spec: &WindowSpec) {
        let WindowSpec {
            window_name: _,
            partition_by,
            order_by,
            window_frame,
        } = spec;
        self.exprs(partition_by);
        self.order_by_exprs(order_by);
        let Some(WindowFrame {
            units: _,
            start_bound,
            end_bound,
        }) = window_frame
        else {
            return;
        };
        for bound in std::iter::once(start_bound).chain(end_bound) {
            match bound {
                WindowFrameBound::CurrentRow => {}
                WindowFrameBound::Preceding(expr) | WindowFrameBound::Following(expr) => {
                    self.exprs(expr.as_deref());
                }
            }
        }
    }

    pub(super) fn exprs<'a>(&mut self, exprs: impl IntoIterator<Item = &'a Expr>) {
        for expr in exprs {
            self.expr(expr);
        }
    }

    fn expr(&mut self, expr: &Expr) {
        match expr {
            // A function without parentheses, which the parser takes for a column.
            Expr::Identifier(name)
                if name.quote_style.is_none()
                    && name.value.eq_ignore_ascii_case("CURRENT_USER") =>
            {
                self.refuse(StatementError::UnknownFunction(name.value.clone()));
            }
            Expr::Identifier(_) => {}
            Expr::CompoundIdentifier(parts) => {
                self.require(parts.len() <= 3, "a name with more than three parts");
            }
            Expr::Value(value) => self.value(value),
            Expr::TypedString(literal) => {
                self.require(is_typed_literal(literal), "this kind of literal");
                self.value(&literal.value);
            }
            Expr::Prefixed { prefix, value } => {
                self.require(is_introducer(prefix, value), "this kind of literal");
                self.expr(value);
            }
            Expr::Nested(expr)
            | Expr::IsFalse(expr)
            | Expr::IsNotFalse(expr)
            | Expr::IsTrue(expr)
            | Expr::IsNotTrue(expr)
            | Expr::IsNull(expr)
            | Expr::IsNotNull(expr)
            | Expr::IsUnknown(expr)
            | Expr::IsNotUnknown(expr)
            | Expr::Collate { expr, collation: _ } => self.expr(expr),
            Expr::In {
                expr,
                target,
                negated: _,
                global,
            } => {
                self.require(!global, "GLOBAL IN");
                self.expr(expr);
                match target {
                    InTarget::List(items) => self.exprs(items),
                    InTarget::Subquery(query) => self.query(query),
                    _ => self.unsupported("this form of IN"),
                }
            }
            Expr::Between {
                expr,
                negated: _,
                low,
                high,
            } => self.exprs([expr.as_ref(), low.as_ref(), high.as_ref()]),
            Expr::BinaryOp { left, op, right } => {
                self.require(is_known_operator(op), "this operator");
                self.expr(left);
                self.expr(right);
            }
            Expr::Like {
                negated: _,
                any,
                expr,
                pattern,
                escape_char,
            } => {
                self.require(!any, "LIKE ANY");
                self.expr(expr);
                self.expr(pattern);
                self.exprs(escape_char.as_deref());
            }
            Expr::RLike {
                negated: _,
                expr,
                pattern,
                regexp: _,
            } => self.exprs([expr.as_ref(), pattern.as_ref()]),
            Expr::AnyOp {
                left,
                compare_op,
                right,
                is_some: _,
            }
            | Expr::AllOp {
                left,
                compare_op,
                right,
            } => {
                self.require(is_known_operator(compare_op), "this operator");
                self.expr(left);
                self.expr(right);
            }
            Expr::UnaryOp { op, expr } => {
                let known = matches!(
                    op,
                    UnaryOperator::Plus
                        | UnaryOperator::Minus
                        | UnaryOperator::Not
                        | UnaryOperator::BitwiseNot
                );
                self.require(known, "this operator");
                self.expr(expr);
            }
            Expr::Convert {
                is_try,
                expr,
                data_type,
                charset: _,
                target_before_value,
                styles,
            } => {
                let plain = !is_try && !target_before_value && styles.is_empty();
                self.require(plain, "this form of CONVERT");
                if let Some(data_type) = data_type {
                    self.data_type(data_type);
                }
                self.expr(expr);
            }
            Expr::Cast {
                kind,
                expr,
                data_type,
                format,
            } => {
                let plain = *kind == CastKind::Cast && format.is_none();
                self.require(plain, "this form of CAST");
                self.data_type(data_type);
                self.expr(expr);
            }
            Expr::Extract {
                field: _,
                syntax: _,
                expr,
            } => self.expr(expr),
            Expr::Ceil { expr, field } | Expr::Floor { expr, field } => {
                let plain = matches!(
                    field,
                    CeilFloorKind::DateTimeField(DateTimeField::NoDateTime)
                );
                self.require(plain, "this form of CEIL and FLOOR");
                self.expr(expr);
            }
            Expr::Position { expr, r#in } => self.exprs([expr.as_ref(), r#in.as_ref()]),
            Expr::Substring {
                expr,
                substring_from,
                substring_for,
                special: _,
                shorthand: _,
            } => {
                self.expr(expr);
                self.exprs(substring_from.as_deref());
                self.exprs(substring_for.as_deref());
            }
            Expr::Trim {
                trim_where: _,
                trim_what,
                expr,
                trim_characters,
            } => {
                self.require(trim_characters.is_none(), "this form of TRIM");
                self.exprs(trim_what.as_deref());
                self.expr(expr);
            }
            Expr::Function(function) => self.function(function),
            Expr::Case {
                case_token: _,
                end_token: _,
                operand,
                conditions,
                else_result,
            } => {
                self.exprs(operand.as_deref());
                for CaseWhen { condition, result } in conditions {
                    self.expr(condition);
                    self.expr(result);
                }
                self.exprs(else_result.as_deref());
            }
            Expr::Exists {
                subquery,
                negated: _,
            }
            | Expr::Subquery(subquery) => self.query(subquery),
            Expr::Tuple(items) => self.exprs(items),
            Expr::Interval(Interval {
                value,
                leading_field,
                leading_precision,
                last_field,
                fractional_seconds_precision,
            }) => {
                let plain = leading_field.is_some()
                    && leading_precision.is_none()
                    && last_field.is_none()
                    && fractional_seconds_precision.is_none();
                self.require(plain, "this form of INTERVAL");
                self.expr(value);
            }
            Expr::MatchAgainst {
                columns,
                match_value,
                opt_search_modifier: _,
            } => {
                for column in columns {
                    self.plain_parts(column);
                }
                self.value(match_value);
            }
            Expr::MemberOf(MemberOf { value, array }) => {
                self.exprs([value.as_ref(), array.as_ref()]);
            }
            _ => self.unsupported("this expression"),
        }
    }

    fn function(&mut self, function: &Function) {
        let Function {
            name,
            uses_odbc_syntax,
            parameters,
            args,
            within_group,
            filter,
            null_treatment,
            over,
        } = function;

        match functions::plain_name(function) {
            None => self.refuse(StatementError::UnknownFunction(name.to_string())),
            Some(name) if !functions::is_allowed(&name.value) => {
                self.refuse(StatementError::UnknownFunction(name.value.clone()));
            }
            Some(name) => {
                if let Some(padding) = functions::padding(&name.value)
                    && !has_short_length(args)
                {
                    self.refuse(StatementError::Length(padding));
                }
            }
        }
        self.require(!uses_odbc_syntax, "{fn ...}");
        let plain = matches!(parameters, FunctionArguments::None);
        self.require(plain, "a function with parameters");
        self.require(within_group.is_empty(), "WITHIN GROUP");
        self.require(filter.is_none(), "FILTER");
        self.require(null_treatment.is_none(), "IGNORE NULLS and RESPECT NULLS");

        match args {
            // For MySQL any other name without parentheses is a column.
            FunctionArguments::None => {
                let name = functions::plain_name(function).map(|name| name.value.as_str());
                self.require(
                    name.is_some_and(is_reserved),
                    "a function without parentheses",
                );
            }
            FunctionArguments::Subquery(query) => self.query(query),
            FunctionArguments::List(list) => self.function_arguments(list),
        }
        match over {
            None | Some(WindowType::NamedWindow(_)) => {}
            Some(WindowType::WindowSpec(spec)) => self.window(spec),
        }
    }

    fn function_arguments(&mut self, list: &FunctionArgumentList) {
        let FunctionArgumentList {
            duplicate_treatment: _,
            args,
            clauses,
        } = list;
        for arg in args {
            match arg {
                FunctionArg::Unnamed(FunctionArgExpr::Expr(expr)) => self.expr(expr),
                FunctionArg::Unnamed(FunctionArgExpr::Wildcard) => {}
                _ => self.unsupported("this form of an argument"),
            }
        }
        for clause in clauses {
            match clause {
                FunctionArgumentClause::OrderBy(exprs) => self.order_by_exprs(exprs),
                FunctionArgumentClause::Separator(value) => self.value(value),
                _ => self.unsupported("this clause of a function"),
            }
        }
    }

    fn value(&mut self, value: &ValueWithSpan) {
        let ValueWithSpan { value, span: _ } = value;
        let known = matches!(
            value,
            Value::Number(..)
                | Value::SingleQuotedString(_)
                | Value::DoubleQuotedString(_)
                | Value::NationalStringLiteral(_)
                | Value::HexStringLiteral(_)
                | Value::SingleQuotedByteStringLiteral(_)
                | Value::Boolean(_)
                | Value::Null
        );
        self.require(known, "this kind of literal");
    }

    /// Some types of other databases hold expressions, so only the types of `CAST` are accepted.
    fn data_type(&mut self, data_type: &DataType) {
        let known = matches!(
            data_type,
            DataType::Binary(_)
                | DataType::Char(_)
                | DataType::Date
                | DataType::Datetime(_)
                | DataType::Time(..)
                | DataType::Decimal(_)
                | DataType::Double(_)
                | DataType::Float(_)
                | DataType::Real
                | DataType::JSON
                | DataType::Signed
                | DataType::SignedInteger
                | DataType::Unsigned
                | DataType::UnsignedInteger
        );
        self.require(known, "this type");
    }

    fn plain_parts(&mut self, name: &ObjectName) {
        let plain = name
            .0
            .iter()
            .all(|part| matches!(part, ObjectNamePart::Identifier(_)));
        self.require(plain && name.0.len() <= 3, "this form of a name");
    }
}

/// Makes names equal that some rule for comparing letters could take for equal: a long s and an s,
/// the Kelvin sign and a k.
fn fold(name: &str) -> String {
    name.to_uppercase().to_lowercase()
}

/// Whether the second argument is a number of at most [`MAX_PADDING`].
fn has_short_length(args: &FunctionArguments) -> bool {
    let FunctionArguments::List(list) = args else {
        return false;
    };
    let Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::Value(length)))) = list.args.get(1)
    else {
        return false;
    };
    match &length.value {
        Value::Number(number, _) => number
            .parse()
            .is_ok_and(|length: u32| length <= MAX_PADDING),
        _ => false,
    }
}

/// `DATE 'text'`, `TIME 'text'` or `TIMESTAMP 'text'`. The parser has more words of this kind. For
/// MySQL they are columns or stored functions, and the text is an alias.
pub(crate) fn is_typed_literal(literal: &TypedString) -> bool {
    let TypedString {
        data_type,
        value: _,
        uses_odbc_syntax,
    } = literal;
    let known = matches!(
        data_type,
        DataType::Date
            | DataType::Time(None, TimezoneInfo::None)
            | DataType::Timestamp(None, TimezoneInfo::None)
    );
    known && !uses_odbc_syntax
}

/// `_utf8mb4'text'`. MySQL reads any other name in front of a text as a column with an alias, so
/// only character sets that every MySQL 8 has are accepted.
pub(crate) fn is_introducer(prefix: &Ident, value: &Expr) -> bool {
    let is_charset = INTRODUCERS
        .iter()
        .any(|known| prefix.value.eq_ignore_ascii_case(known));
    prefix.quote_style.is_none() && is_charset && matches!(value, Expr::Value(_))
}

fn is_reserved(function: &str) -> bool {
    [
        "CURRENT_DATE",
        "CURRENT_TIME",
        "CURRENT_TIMESTAMP",
        "LOCALTIME",
        "LOCALTIMESTAMP",
        "UTC_DATE",
        "UTC_TIME",
        "UTC_TIMESTAMP",
    ]
    .iter()
    .any(|name| function.eq_ignore_ascii_case(name))
}

/// `DUAL` without quotes is a word of the language and means no table.
pub(crate) fn is_dual(name: &ObjectName) -> bool {
    match name.0.as_slice() {
        [ObjectNamePart::Identifier(name)] => {
            name.quote_style.is_none() && name.value.eq_ignore_ascii_case("DUAL")
        }
        _ => false,
    }
}

pub(crate) fn table_ref(name: &ObjectName) -> Option<TableRef> {
    let identifier = |part: &ObjectNamePart| match part {
        ObjectNamePart::Identifier(Ident { value, .. }) => Some(value.clone()),
        ObjectNamePart::Function(_) => None,
    };
    match name.0.as_slice() {
        [name] => Some(TableRef {
            database: None,
            name: identifier(name)?,
        }),
        [database, name] => Some(TableRef {
            database: Some(identifier(database)?),
            name: identifier(name)?,
        }),
        _ => None,
    }
}

fn is_known_operator(operator: &BinaryOperator) -> bool {
    matches!(
        operator,
        BinaryOperator::Plus
            | BinaryOperator::Minus
            | BinaryOperator::Multiply
            | BinaryOperator::Divide
            | BinaryOperator::Modulo
            | BinaryOperator::MyIntegerDivide
            | BinaryOperator::Gt
            | BinaryOperator::Lt
            | BinaryOperator::GtEq
            | BinaryOperator::LtEq
            | BinaryOperator::Spaceship
            | BinaryOperator::Eq
            | BinaryOperator::NotEq
            | BinaryOperator::And
            | BinaryOperator::Or
            | BinaryOperator::Xor
            | BinaryOperator::StringConcat
            | BinaryOperator::BitwiseOr
            | BinaryOperator::BitwiseAnd
            | BinaryOperator::BitwiseXor
            | BinaryOperator::PGBitwiseShiftLeft
            | BinaryOperator::PGBitwiseShiftRight
            // `&&` is AND in MySQL.
            | BinaryOperator::PGOverlap
            | BinaryOperator::Arrow
            | BinaryOperator::LongArrow
    )
}
