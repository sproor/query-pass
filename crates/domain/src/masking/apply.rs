use crate::result::{ResultColumn, Row, Value};

use super::{
    decide::{Masking, Treatment},
    format::{MASKED, hide_emails, partial},
};

impl Masking {
    /// Masks rows of the result that the decision was made for. An empty column stays `NULL`.
    pub fn apply(&self, rows: Vec<Row>) -> Vec<Row> {
        rows.into_iter().map(|row| self.row(row)).collect()
    }

    /// The names of the result columns. MySQL takes the name of a column without an alias from the
    /// text of the statement.
    pub fn names(columns: &[ResultColumn]) -> Vec<String> {
        columns
            .iter()
            .map(|column| hide_emails(&column.name))
            .collect()
    }

    fn row(&self, row: Row) -> Row {
        let treatments = if row.len() == self.0.len() {
            self.0.clone()
        } else {
            vec![Treatment::HideAll; row.len()]
        };
        row.into_iter()
            .zip(treatments)
            .map(|(value, treatment)| match (value, treatment) {
                (_, Treatment::HideAll) => Value::Text(MASKED.to_owned()),
                (Value::Null, _) => Value::Null,
                (Value::Text(text), Treatment::Show) => Value::Text(hide_emails(&text)),
                (Value::Text(text), Treatment::Partial(kind)) => Value::Text(partial(kind, &text)),
                (_, Treatment::Hide) => Value::Text(MASKED.to_owned()),
            })
            .collect()
    }
}
