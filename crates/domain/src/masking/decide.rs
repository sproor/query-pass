use crate::result::ResultColumn;

use super::{
    origin::{Analysis, ColumnRef, Origin},
    rules::{Kind, Rules},
};

/// The columns of an `EXPLAIN` in the traditional format, which shows no values. Other formats do.
const EXPLAIN_COLUMNS: [&str; 12] = [
    "id",
    "select_type",
    "table",
    "partitions",
    "type",
    "possible_keys",
    "key",
    "key_len",
    "ref",
    "rows",
    "filtered",
    "Extra",
];

/// What happens to the values of one result column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Treatment {
    Show,
    /// A small part of the value stays readable.
    Partial(Kind),
    /// `NULL` stays readable.
    Hide,
    /// Also `NULL`: for a value that was worked out, it can be the answer to a question.
    HideAll,
}

/// The decision for each result column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Masking(pub(super) Vec<Treatment>);

impl Masking {
    pub fn treatments(&self) -> &[Treatment] {
        &self.0
    }
}

/// Decides from the analysis of the SQL. What the server says about the columns can only add a
/// mask: it names the wrong column for a subquery, and none for a `UNION`.
pub fn decide(
    analysis: &Analysis,
    columns: &[ResultColumn],
    rules: &Rules,
    is_explain: bool,
) -> Masking {
    let origins = analysis.columns.as_deref().unwrap_or_default();
    let is_literal = |index: usize| analysis.literals.get(index) == Some(&true);
    let treatments = if is_explain {
        let names = columns.iter().map(|column| column.name.as_str());
        let treatment = if names.eq(EXPLAIN_COLUMNS) {
            Treatment::Show
        } else {
            Treatment::HideAll
        };
        vec![treatment; columns.len()]
    } else if rules.are_evaded_by(analysis) {
        vec![Treatment::HideAll; columns.len()]
    } else if analysis.has_rare_form && rules.touches_masked(analysis) {
        // The analysis is exact for ordinary queries only. Here it can take one column for another.
        let same_count = analysis.literals.len() == columns.len();
        (0..columns.len())
            .map(|index| {
                if same_count && is_literal(index) {
                    Treatment::Show
                } else {
                    Treatment::HideAll
                }
            })
            .collect()
    } else if origins.len() == columns.len() {
        origins
            .iter()
            .zip(columns)
            .map(|(origin, column)| {
                let treatment = by_origin(origin, rules);
                with_metadata(treatment, column, rules)
            })
            .collect()
    } else {
        // The structure has changed or the query was misread.
        vec![Treatment::HideAll; columns.len()]
    };

    let masked = treatments.iter().filter(|t| **t != Treatment::Show);
    tracing::debug!(columns = columns.len(), masked = masked.count(), "masking");
    Masking(treatments)
}

fn by_origin(origin: &Origin, rules: &Rules) -> Treatment {
    match origin {
        Origin::Safe => Treatment::Show,
        Origin::Unknown => Treatment::HideAll,
        Origin::Direct { column, through } => {
            let names = std::iter::once(column).chain(through);
            let kind = names.filter_map(|column| rules.kind_of(column)).max();
            match kind {
                None => Treatment::Show,
                Some(Kind::Address | Kind::Secret) => Treatment::Hide,
                Some(kind) => Treatment::Partial(kind),
            }
        }
        // A part would be too much here: `SUBSTRING(email, 2)` shows another part each time.
        Origin::Computed(columns) => {
            if columns.iter().any(|column| rules.kind_of(column).is_some()) {
                Treatment::HideAll
            } else {
                Treatment::Show
            }
        }
    }
}

fn with_metadata(treatment: Treatment, column: &ResultColumn, rules: &Rules) -> Treatment {
    if column.table.is_empty() {
        return treatment;
    }
    let named = ColumnRef {
        database: column.database.clone(),
        table: column.table.clone(),
        column: column.column.clone(),
        holds: column.holds,
    };
    match (treatment, rules.kind_of(&named)) {
        (Treatment::Show, Some(_)) => Treatment::Hide,
        (Treatment::Partial(kind), Some(stricter)) if stricter > kind => Treatment::Hide,
        _ => treatment,
    }
}
