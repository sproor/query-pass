//! Names that can be seen at one place of a query, and how MySQL finds them.
//!
//! A wrong guess here shows personal data under a harmless name, so every doubt is an answer of
//! its own: [`Found::Unsure`].

use std::sync::Arc;

use sqlparser::ast::Ident;

use crate::schema::TableNames;

use super::{
    origin::Origin,
    probe::{Mix, Probes},
};

/// A column of a table, a subquery or a join.
#[derive(Debug, Clone)]
pub(super) struct Output {
    /// `None` if it is not certain what MySQL calls it. Such a column can match any name.
    pub(super) name: Option<String>,
    pub(super) origin: Origin,
    /// Found by its name, but not part of `*`.
    pub(super) invisible: bool,
    /// The unchanged value of a column of a table or view.
    pub(super) is_stored: bool,
    /// Has no name but the text of a function, such as `COUNT(*)`.
    pub(super) is_call: bool,
    /// What becomes known when something depends on this value.
    pub(super) probes: Arc<Probes>,
}

impl Output {
    pub(super) fn new(name: Option<String>, origin: Origin) -> Self {
        Self {
            name,
            origin,
            invisible: false,
            is_stored: false,
            is_call: false,
            probes: Arc::default(),
        }
    }

    /// One value that comes from either of the two.
    pub(super) fn or(self, other: Self) -> Self {
        let mut probes = (*self.probes).clone();
        probes.extend(&other.probes);
        probes.mixed.extend(Mix::new([&self.origin, &other.origin]));
        Self {
            origin: self.origin.or(other.origin),
            is_stored: self.is_stored && other.is_stored,
            probes: Arc::new(probes),
            is_call: false,
            invisible: false,
            name: self.name,
        }
    }
}

/// The columns that `USING` or `NATURAL` joins.
type Pairs = Vec<(Output, Output)>;

/// `None` if it is not certain which columns there are.
pub(super) type Outputs = Option<Vec<Output>>;

/// A table or a subquery with the name it has in the query.
#[derive(Debug, Clone)]
pub(super) struct Source {
    pub(super) database: Option<String>,
    pub(super) name: String,
    pub(super) columns: Outputs,
}

/// Joined tables.
#[derive(Debug, Clone)]
pub(super) struct Joined {
    pub(super) sources: Vec<Source>,
    /// What `*` gives, plus invisible columns. Names without a table are looked up here, because
    /// `USING` and `NATURAL JOIN` turn two columns into one.
    pub(super) columns: Outputs,
    /// Holds a `RIGHT JOIN` without `USING`. When such a join becomes a part of one with `USING`,
    /// MySQL puts its columns in another order than `*` shows for the join alone.
    pub(super) has_right_join: bool,
}

#[derive(Debug)]
pub(super) struct Scope {
    pub(super) joined: Joined,
    /// Names from the `SELECT` list. An inner query can see them.
    pub(super) list_names: Vec<Option<String>>,
    /// The `SELECT` list itself, where it can be used: in `HAVING` and `ORDER BY`.
    pub(super) list: Outputs,
    /// Everything used by the `WINDOW` clause.
    pub(super) windows: Origin,
}

#[derive(Debug)]
pub(super) enum Found {
    Column(Output),
    /// Certainly not here, look further outside.
    Absent,
    Unsure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
}

/// The longest name of a table or column.
const MAX_NAME: usize = 64;

/// A name that MySQL certainly keeps as it is written. It drops spaces from the start of an alias
/// and compares other alphabets by rules of its own.
pub(super) fn certain_name(name: &str) -> Option<String> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$';
    let certain = !name.is_empty() && name.len() <= MAX_NAME && name.bytes().all(plain);
    certain.then(|| name.to_owned())
}

/// The same for a new name in a query. An alias in quotes is a string, and MySQL and the parser
/// read backslashes in it differently.
pub(super) fn certain_alias(alias: &Ident) -> Option<String> {
    match alias.quote_style {
        None | Some('`') => certain_name(&alias.value),
        Some(_) => None,
    }
}

/// Looks for a column of the `SELECT` list in the `GROUP BY`, `HAVING` or `ORDER BY` next to it.
/// The text of a function has parentheses, so an ordinary name never means it.
pub(super) fn find_listed(columns: &Outputs, name: &str) -> Found {
    let named = columns.as_ref().map(|columns| {
        let named = columns.iter().filter(|column| !column.is_call);
        named.cloned().collect()
    });
    find(&named, name)
}

/// Looks for a column by its name alone.
pub(super) fn find(columns: &Outputs, name: &str) -> Found {
    let Some(columns) = columns else {
        return Found::Unsure;
    };
    let mut same = columns.iter().filter(|column| {
        column
            .name
            .as_deref()
            .is_some_and(|known| is_same(known, name))
    });
    match (same.next(), same.next()) {
        (Some(column), None) => Found::Column(column.clone()),
        (Some(_), Some(_)) => Found::Unsure,
        (None, _) => {
            let certain = |name: &str| certain_name(name).is_some();
            let other = |column: &Output| column.name.as_deref().is_some_and(certain);
            if certain(name) && columns.iter().all(other) {
                Found::Absent
            } else {
                Found::Unsure
            }
        }
    }
}

/// Column names never depend on case.
fn is_same(left: &str, right: &str) -> bool {
    left == right || left.eq_ignore_ascii_case(right)
}

impl Joined {
    pub(super) fn nothing() -> Self {
        Self {
            sources: Vec::new(),
            columns: Some(Vec::new()),
            has_right_join: false,
        }
    }

    pub(super) fn one(source: Source) -> Self {
        Self {
            columns: source.columns.clone(),
            sources: vec![source],
            has_right_join: false,
        }
    }

    /// Joins without `USING`: the columns of both, one after the other.
    pub(super) fn beside(mut self, other: Self) -> Self {
        self.sources.extend(other.sources);
        self.has_right_join |= other.has_right_join;
        self.columns = match (self.columns, other.columns) {
            (Some(mut left), Some(right)) => {
                left.extend(right);
                Some(left)
            }
            _ => None,
        };
        self
    }

    /// Joins with `USING` or `NATURAL`. The joined columns come first, in the order of the left
    /// table, then the rest of the left table, then the rest of the right one. For `RIGHT JOIN`
    /// the tables swap places.
    ///
    /// `names` is `None` for `NATURAL`. Also returns the pairs of joined columns, `None` if they
    /// are not certain.
    pub(super) fn merged(
        self,
        other: Self,
        names: Option<&[String]>,
        first: Side,
    ) -> (Self, Option<Pairs>) {
        let is_certain = !self.has_right_join && !other.has_right_join;
        let columns = match (self.columns, other.columns) {
            (Some(left), Some(right)) if is_certain => match first {
                Side::Left => merge(left, right, names),
                Side::Right => merge(right, left, names),
            },
            _ => None,
        };
        let mut sources = self.sources;
        sources.extend(other.sources);
        let (columns, joined) = match columns {
            Some((columns, joined)) => (Some(columns), Some(joined)),
            None => (None, None),
        };
        let merged = Self {
            sources,
            columns,
            has_right_join: false,
        };
        (merged, joined)
    }

    /// The table that `name`, or `database.name`, means here.
    pub(super) fn source(
        &self,
        database: Option<&str>,
        name: &str,
        table_names: TableNames,
    ) -> Result<Option<&Source>, Doubt> {
        let mut found = None;
        for source in &self.sources {
            let same = same_table(&source.name, name, table_names)?
                && match (database, &source.database) {
                    (None, _) => true,
                    (Some(wanted), Some(database)) => same_table(database, wanted, table_names)?,
                    // MySQL can take `db.t.x` for a subquery or a `WITH` name `t`.
                    (Some(_), None) if same_table(&source.name, name, table_names)? => {
                        return Err(Doubt);
                    }
                    (Some(_), None) => false,
                };
            if same && found.replace(source).is_some() {
                return Err(Doubt);
            }
        }
        Ok(found)
    }
}

/// It is not certain which table MySQL means.
#[derive(Debug)]
pub(super) struct Doubt;

fn same_table(known: &str, name: &str, table_names: TableNames) -> Result<bool, Doubt> {
    if known == name {
        return Ok(true);
    }
    let certain = certain_name(known).is_some() && certain_name(name).is_some();
    match (known.eq_ignore_ascii_case(name), table_names) {
        _ if !certain => Err(Doubt),
        (false, _) => Ok(false),
        (true, TableNames::CaseInsensitive) => Ok(true),
        (true, TableNames::CaseSensitive) => Err(Doubt),
    }
}

/// The columns of a join and the joined ones among them. `None` if the order is not certain.
fn merge(
    first: Vec<Output>,
    second: Vec<Output>,
    names: Option<&[String]>,
) -> Option<(Vec<Output>, Pairs)> {
    let names = match names {
        Some(names) => names.to_vec(),
        None => common_names(&first, &second)?,
    };
    // Exactly one column on each side, and not an invisible one.
    let position = |columns: &[Output], name: &str| {
        let mut same = columns.iter().enumerate().filter(|(_, column)| {
            column
                .name
                .as_deref()
                .is_some_and(|known| is_same(known, name))
        });
        match (same.next(), same.next()) {
            (Some((index, column)), None) if !column.invisible => Some(index),
            _ => None,
        }
    };
    let mut pairs = Vec::new();
    for name in &names {
        pairs.push((position(&first, name)?, position(&second, name)?));
    }
    pairs.sort_unstable();
    pairs.dedup();

    let mut result: Vec<_> = pairs
        .iter()
        .map(|(left, right)| first[*left].clone().or(second[*right].clone()))
        .collect();
    let joined = pairs
        .iter()
        .map(|(left, right)| (first[*left].clone(), second[*right].clone()))
        .collect();
    let rest = |columns: Vec<Output>, used: Vec<usize>| {
        let columns = columns.into_iter().enumerate();
        columns.filter_map(move |(index, column)| (!used.contains(&index)).then_some(column))
    };
    result.extend(rest(first, pairs.iter().map(|pair| pair.0).collect()));
    result.extend(rest(second, pairs.iter().map(|pair| pair.1).collect()));
    Some((result, joined))
}

/// Names on both sides of a `NATURAL JOIN`. `None` if a name is not certain.
fn common_names(first: &[Output], second: &[Output]) -> Option<Vec<String>> {
    let names = |columns: &[Output]| {
        let certain = |column: &Output| certain_name(column.name.as_deref()?);
        columns.iter().map(certain).collect::<Option<Vec<_>>>()
    };
    let (first, second) = (names(first)?, names(second)?);
    let mut common = first;
    common.retain(|name| second.iter().any(|other| is_same(name, other)));
    Some(common)
}
