use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use super::origin::{Analysis, ColumnRef};

/// What a column holds. Ordered from the most to the least that an agent may see of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Email,
    Phone,
    Name,
    /// Addresses, dates of birth and the like: nothing is shown.
    Address,
    /// Passwords, tokens, card and document numbers: nothing is shown.
    Secret,
}

/// A column name where `*` stands for any text. Case does not matter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Pattern(String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub pattern: Pattern,
    pub kind: Kind,
}

/// A single column that is shown although a rule matches its name. Without a database it covers
/// the table in every database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Exception {
    database: Option<String>,
    table: String,
    column: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleError {
    #[error("a pattern is a column name, where * stands for any text")]
    Pattern,
    #[error("an exception is written as table.column or database.table.column")]
    Exception,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    pub rules: Vec<Rule>,
    pub exceptions: Vec<Exception>,
}

impl Default for Rules {
    fn default() -> Self {
        // Wide on purpose: an extra mask can be lifted by an exception, a missed column is shown.
        let defaults: [(Kind, &[&str]); 5] = [
            (Kind::Email, &["*email*"]),
            (Kind::Phone, &["*phone*", "*mobile*"]),
            (
                Kind::Name,
                &[
                    "name",
                    "login",
                    "nick*",
                    "sur*name",
                    "*first*name",
                    "*last*name",
                    "*middle*name",
                    "*full*name",
                    "*user*name",
                    "*customer*name",
                    "*client*name",
                    "*contact*name",
                    "*holder*name",
                ],
            ),
            (
                Kind::Address,
                &["*address*", "street", "postcode", "*birth*"],
            ),
            (
                Kind::Secret,
                &[
                    "*password*",
                    "*passwd*",
                    "*token*",
                    "*secret*",
                    "*_hash",
                    "*passport*",
                    "*iban*",
                    "*api*key*",
                    "*card*number*",
                ],
            ),
        ];
        let rules = defaults.into_iter().flat_map(|(kind, patterns)| {
            patterns.iter().map(move |pattern| Rule {
                pattern: Pattern((*pattern).to_owned()),
                kind,
            })
        });
        Self {
            rules: rules.collect(),
            exceptions: Vec::new(),
        }
    }
}

impl Rules {
    /// The strictest rule that matches the column. `None` if it is shown.
    pub fn kind_of(&self, column: &ColumnRef) -> Option<Kind> {
        if self.exceptions.iter().any(|known| known.covers(column)) {
            return None;
        }
        let matching = self
            .rules
            .iter()
            .filter(|rule| rule.pattern.matches(&column.column));
        matching.map(|rule| rule.kind).max()
    }

    /// Whether the statement uses a masked column anywhere, or a name that could be one.
    pub fn touches_masked(&self, analysis: &Analysis) -> bool {
        analysis.has_unresolved
            || analysis
                .used
                .iter()
                .any(|column| self.kind_of(column).is_some())
    }
}

impl Pattern {
    pub fn matches(&self, column: &str) -> bool {
        let (pattern, column) = (self.0.to_lowercase(), column.to_lowercase());
        let Some((start, rest)) = pattern.split_once('*') else {
            return pattern == column;
        };
        let Some(mut left) = column.strip_prefix(start) else {
            return false;
        };
        let (middle, end) = rest.rsplit_once('*').unwrap_or(("", rest));
        for part in middle.split('*') {
            match left.find(part) {
                Some(position) => left = &left[position + part.len()..],
                None => return false,
            }
        }
        left.ends_with(end)
    }
}

impl FromStr for Pattern {
    type Err = RuleError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '-' | '*');
        if text.is_empty() || !text.chars().all(is_name) {
            return Err(RuleError::Pattern);
        }
        Ok(Self(text.to_owned()))
    }
}

impl Exception {
    fn covers(&self, column: &ColumnRef) -> bool {
        self.database
            .as_ref()
            .is_none_or(|database| *database == column.database)
            && self.table == column.table
            && self.column.eq_ignore_ascii_case(&column.column)
    }
}

impl FromStr for Exception {
    type Err = RuleError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let parts: Vec<_> = text.split('.').map(str::to_owned).collect();
        if parts.iter().any(|part| part.trim().is_empty()) {
            return Err(RuleError::Exception);
        }
        match <[String; 3]>::try_from(parts) {
            Ok([database, table, column]) => Ok(Self {
                database: Some(database),
                table,
                column,
            }),
            Err(parts) => match <[String; 2]>::try_from(parts) {
                Ok([table, column]) => Ok(Self {
                    database: None,
                    table,
                    column,
                }),
                Err(_) => Err(RuleError::Exception),
            },
        }
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for Exception {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(database) = &self.database {
            write!(f, "{database}.")?;
        }
        write!(f, "{}.{}", self.table, self.column)
    }
}

impl TryFrom<String> for Pattern {
    type Error = RuleError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl TryFrom<String> for Exception {
    type Error = RuleError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Pattern> for String {
    fn from(pattern: Pattern) -> Self {
        pattern.0
    }
}

impl From<Exception> for String {
    fn from(exception: Exception) -> Self {
        exception.to_string()
    }
}
