//! Ways to learn a masked value although no result column shows it.
//!
//! `SELECT d.digit FROM cards c JOIN digits d ON d.digit = SUBSTRING(c.number, 1, 1)` gives a
//! masked number digit by digit, and nothing in the result comes from the masked column. What
//! matters is where a masked column decides about rows, groups, their order or a count. There it
//! may only meet a value written in the statement, which is no more than a guess, or a column of
//! the same kind, as in an ordinary join.

use std::{collections::BTreeSet, sync::Arc};

use sqlparser::ast::{BinaryOperator, Expr, Function, UnaryOperator};

use crate::statement::plain_name;

use super::{
    origin::{Analyser, ColumnRef, Origin},
    rules::{Kind, Rules},
};

type Columns = BTreeSet<ColumnRef>;

/// Uses of columns that are harmless only if none of the columns is masked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probes {
    /// Changed by a function, or compared with something that is not written in the statement.
    pub(super) applied: Columns,
    /// `=` and `<>` between two unchanged columns. Fine if both are masked in the same way.
    pub(super) compared: BTreeSet<(Columns, Columns)>,
    /// Values that stand in one column or one text. Next to values that everybody can see, the
    /// place of a masked one in an order tells what it is.
    pub(super) mixed: BTreeSet<Mix>,
    /// Something that cannot be traced to a column.
    pub(super) unknown: bool,
}

/// The columns behind each of the values. None for a value that comes from no table, such as one
/// from a list in a subquery.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Mix(BTreeSet<Columns>);

impl Mix {
    /// `None` if there is nothing to tell apart.
    pub(super) fn new<'a>(origins: impl IntoIterator<Item = &'a Origin>) -> Option<Self> {
        let values: BTreeSet<_> = origins.into_iter().map(Origin::set).collect();
        (values.len() > 1).then_some(Self(values))
    }
}

impl Probes {
    pub(super) fn extend(&mut self, other: &Self) {
        self.applied.extend(other.applied.iter().cloned());
        self.compared.extend(other.compared.iter().cloned());
        self.mixed.extend(other.mixed.iter().cloned());
        self.unknown |= other.unknown;
    }

    /// Runs `change` on every set of columns.
    pub(super) fn widen(&mut self, change: impl Fn(&Columns) -> Columns) {
        self.applied = change(&self.applied);
        let compared = self.compared.iter();
        self.compared = compared.map(|(a, b)| (change(a), change(b))).collect();
        let mixed = self.mixed.iter();
        let mixed = mixed.map(|mix| Mix(mix.0.iter().map(&change).collect()));
        self.mixed = mixed.collect();
    }

    /// Whether the statement could bring out a value that these rules mask.
    pub(super) fn reveal(&self, rules: &Rules) -> bool {
        let is_masked = |column: &ColumnRef| rules.kind_of(column).is_some();
        let kind = |columns: &Columns| -> Option<Kind> {
            columns.iter().filter_map(|c| rules.kind_of(c)).max()
        };
        self.unknown
            || self.applied.iter().any(is_masked)
            || self.compared.iter().any(|(a, b)| kind(a) != kind(b))
            || self.mixed.iter().any(|mix| {
                let hidden = mix.0.iter().filter(|value| kind(value).is_some());
                (1..mix.0.len()).contains(&hidden.count())
            })
    }
}

/// A part of an expression.
#[derive(Debug, Clone)]
pub(super) struct Part {
    pub(super) origin: Origin,
    pub(super) form: Form,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    /// Written in the statement, no column in it.
    Literal,
    /// The unchanged value of a column of a table or view.
    Stored,
    /// Anything else.
    Other,
}

impl Part {
    pub(super) fn other(origin: Origin) -> Self {
        Self {
            origin,
            form: Form::Other,
        }
    }

    pub(super) fn literal() -> Self {
        Self {
            origin: Origin::Safe,
            form: Form::Literal,
        }
    }
}

impl Analyser<'_> {
    /// Where the next findings go: to the statement, or to the result column that is being read.
    /// A masked column protects them itself until something else depends on its value.
    pub(super) fn sink(&mut self) -> &mut Probes {
        self.pending.as_mut().unwrap_or(&mut self.probes)
    }

    pub(super) fn probe(&mut self, probes: &Probes) {
        if *probes != Probes::default() {
            self.sink().extend(probes);
        }
    }

    /// Runs `work` for something that no mask protects, and returns what it gives.
    pub(super) fn unprotected<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let pending = self.pending.take();
        let result = work(self);
        self.pending = pending;
        result
    }

    /// Runs `work` for one result column and also returns what depends on its value.
    pub(super) fn protected<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> (T, Arc<Probes>) {
        let pending = self.pending.replace(Probes::default());
        let result = work(self);
        let probes = std::mem::replace(&mut self.pending, pending);
        (result, Arc::new(probes.unwrap_or_default()))
    }

    /// An expression that decides something by being true or not.
    pub(super) fn condition(&mut self, expr: &Expr) -> Origin {
        let part = self.part(expr);
        if !is_comparison(expr) {
            // `WHERE LENGTH(email)` stands for `LENGTH(email) <> 0`.
            self.compare(&[part.clone(), Part::literal()], false);
        }
        part.origin
    }

    /// Values that meet in a comparison.
    pub(super) fn compare(&mut self, parts: &[Part], is_equality: bool) {
        let with_columns: Vec<_> = parts
            .iter()
            .filter(|part| part.form != Form::Literal)
            .collect();
        match with_columns.as_slice() {
            [] => {}
            // A guess with a value from the statement.
            [one] if one.form == Form::Stored => {}
            [one] if one.origin == Origin::Unknown => self.sink().unknown = true,
            [one, other]
                if is_equality
                    && [one, other]
                        .iter()
                        .all(|p| p.form == Form::Stored && p.origin != Origin::Unknown) =>
            {
                let pair = (one.origin.set(), other.origin.set());
                self.sink().compared.insert(pair);
            }
            _ => self.apply(parts),
        }
    }

    /// Values of which one comes out, or several in one text.
    pub(super) fn blend(&mut self, parts: &[Part]) {
        let values = parts.iter().filter(|part| part.form != Form::Literal);
        if let Some(mix) = Mix::new(values.map(|part| &part.origin)) {
            self.sink().mixed.insert(mix);
        }
    }

    /// Values that a function or an operator changes. `GROUP BY SUBSTRING(number, 1, 1)` sorts
    /// all rows by a digit, although no digit is shown.
    pub(super) fn apply(&mut self, parts: &[Part]) {
        for part in parts.iter().filter(|part| part.form != Form::Literal) {
            let columns = part.origin.set();
            let is_unknown = part.origin == Origin::Unknown;
            let sink = self.sink();
            sink.applied.extend(columns);
            sink.unknown |= is_unknown;
        }
    }
}

/// What a function does to the values it gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    /// Gives a number that no mask covers.
    Count,
    /// `IF`: the first value decides, the others are passed on.
    Choice,
    /// `NULLIF`: compares.
    Comparison,
    /// Whole values come out, alone or in a row, so an order or a group learns no more than with
    /// the values themselves.
    Whole,
    /// A place in an order.
    Rank,
    /// Equal values stay equal, so a comparison learns no more than with the value itself.
    Unchanged,
    Any,
}

pub(super) fn effect(function: &Function) -> Effect {
    let Some(name) = plain_name(function) else {
        return Effect::Any;
    };
    match name.value.to_ascii_uppercase().as_str() {
        "COUNT" => Effect::Count,
        "IF" => Effect::Choice,
        "NULLIF" => Effect::Comparison,
        // Not JSON: the server sorts arrays and objects by their length.
        "CONCAT" | "CONCAT_WS" | "GROUP_CONCAT" | "MIN" | "MAX" | "ANY_VALUE" | "FIRST_VALUE"
        | "LAST_VALUE" | "NTH_VALUE" | "LAG" | "LEAD" => Effect::Whole,
        "ROW_NUMBER" | "RANK" | "DENSE_RANK" | "PERCENT_RANK" | "CUME_DIST" | "NTILE" => {
            Effect::Rank
        }
        "LOWER" | "LCASE" | "UPPER" | "UCASE" | "LTRIM" | "RTRIM" | "COALESCE" | "IFNULL" => {
            Effect::Unchanged
        }
        _ => Effect::Any,
    }
}

pub(super) fn is_logical(operator: &BinaryOperator) -> bool {
    matches!(
        operator,
        BinaryOperator::And
            | BinaryOperator::Or
            | BinaryOperator::Xor
            // `||` is `OR` for MySQL.
            | BinaryOperator::StringConcat
    )
}

/// `None` if the operator compares nothing. Otherwise whether it only asks for equality.
pub(super) fn comparison(operator: &BinaryOperator) -> Option<bool> {
    match operator {
        BinaryOperator::Eq | BinaryOperator::NotEq | BinaryOperator::Spaceship => Some(true),
        BinaryOperator::Lt
        | BinaryOperator::LtEq
        | BinaryOperator::Gt
        | BinaryOperator::GtEq
        | BinaryOperator::Regexp => Some(false),
        _ => None,
    }
}

/// Whether the expression has looked at its own conditions already.
fn is_comparison(expr: &Expr) -> bool {
    match expr {
        Expr::Nested(expr) => is_comparison(expr),
        Expr::UnaryOp { op, expr } => *op == UnaryOperator::Not && is_comparison(expr),
        Expr::BinaryOp { op, .. } => is_logical(op) || comparison(op).is_some(),
        Expr::IsNull(_)
        | Expr::IsNotNull(_)
        | Expr::IsTrue(_)
        | Expr::IsNotTrue(_)
        | Expr::IsFalse(_)
        | Expr::IsNotFalse(_)
        | Expr::IsUnknown(_)
        | Expr::IsNotUnknown(_)
        | Expr::Exists { .. }
        | Expr::In { .. }
        | Expr::Between { .. }
        | Expr::Like { .. }
        | Expr::RLike { .. }
        | Expr::AnyOp { .. }
        | Expr::AllOp { .. }
        | Expr::MatchAgainst { .. } => true,
        _ => false,
    }
}
