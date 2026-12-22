use crate::{
    schema::{Catalog, View},
    statement::{Need, Right},
};

/// How well a login covers one need. Ordered from worst to best.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Coverage {
    None,
    /// The right covers only some of the columns.
    SomeColumns,
    Full,
}

/// `database` is used when the need names none.
pub fn coverage(catalog: &Catalog, need: &Need, database: Option<&str>) -> Coverage {
    let Some(database) = need.table.database.as_deref().or(database) else {
        return Coverage::None;
    };
    if database.eq_ignore_ascii_case("information_schema") {
        return full_or_none(need.right == Right::Select);
    }

    match need.right {
        Right::Create | Right::CreateView => in_database(catalog, need, database),
        Right::Delete | Right::Drop | Right::Alter | Right::Index | Right::References => {
            match catalog.table(database, &need.table.name) {
                Some(table) => full_or_none(table.rights.contains(&need.right)),
                None => in_database(catalog, need, database),
            }
        }
        // Only with this right the server shows the definition.
        Right::ShowView => {
            let table = catalog.table(database, &need.table.name);
            let is_open = |view: &View| view.definition.is_some();
            full_or_none(table.is_some_and(|table| table.view.as_ref().is_none_or(is_open)))
        }
        Right::Select | Right::Insert | Right::Update => {
            let Some(table) = catalog.table(database, &need.table.name) else {
                return in_database(catalog, need, database);
            };
            let covered = table
                .columns
                .iter()
                .filter(|column| column.rights.contains(&need.right))
                .count();
            match covered {
                0 => Coverage::None,
                _ if covered == table.columns.len() && !table.has_hidden_columns => Coverage::Full,
                _ => Coverage::SomeColumns,
            }
        }
    }
}

/// For a table that does not exist yet, or that this login cannot see.
fn in_database(catalog: &Catalog, need: &Need, database: &str) -> Coverage {
    let database = catalog.database(database);
    full_or_none(database.is_some_and(|database| database.rights.contains(&need.right)))
}

fn full_or_none(full: bool) -> Coverage {
    if full { Coverage::Full } else { Coverage::None }
}
