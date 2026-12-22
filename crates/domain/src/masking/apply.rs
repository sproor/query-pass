use crate::result::{Row, Value};

use super::{
    decide::{Masking, Treatment},
    format::{MASKED, partial},
};

impl Masking {
    /// Masks rows of the result that the decision was made for. `NULL` stays `NULL`.
    pub fn apply(&self, rows: Vec<Row>) -> Vec<Row> {
        rows.into_iter().map(|row| self.row(row)).collect()
    }

    fn row(&self, row: Row) -> Row {
        let treatments = if row.len() == self.0.len() {
            self.0.clone()
        } else {
            vec![Treatment::Hide; row.len()]
        };
        row.into_iter()
            .zip(treatments)
            .map(|(value, treatment)| match (value, treatment) {
                (Value::Null, _) => Value::Null,
                (value, Treatment::Show) => value,
                (Value::Text(text), Treatment::Partial(kind)) => Value::Text(partial(kind, &text)),
                (_, Treatment::Hide) => Value::Text(MASKED.to_owned()),
            })
            .collect()
    }
}
