use crate::statement::{TableRef, is_system_database};

use super::Catalog;

/// The database meant by table names that are written without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// `None` if every name has its database.
    Database(Option<String>),
    /// Several databases have all these tables.
    Ambiguous(Vec<String>),
    Unknown(Vec<TableRef>),
}

/// Finds one database that has every table named without a database. Several catalogs describe
/// different logins of the same environment, so what any of them sees exists.
///
/// `chosen` is the user's answer to an earlier [`Resolved::Ambiguous`].
pub fn resolve(tables: &[&TableRef], catalogs: &[&Catalog], chosen: Option<&str>) -> Resolved {
    let exists = |database: &str, table: &str| {
        catalogs
            .iter()
            .any(|catalog| catalog.table(database, table).is_some())
    };

    let unknown: Vec<_> = tables
        .iter()
        .filter(|table| match &table.database {
            // Every login can read it, whatever the remembered structure says.
            Some(database) if database.eq_ignore_ascii_case("information_schema") => false,
            Some(database) => !exists(database, &table.name),
            None => false,
        })
        .map(|table| (*table).clone())
        .collect();
    if !unknown.is_empty() {
        return Resolved::Unknown(unknown);
    }

    let short: Vec<_> = tables
        .iter()
        .filter(|table| table.database.is_none())
        .collect();
    if short.is_empty() {
        return Resolved::Database(chosen.map(str::to_owned));
    }

    let mut candidates: Vec<&str> = Vec::new();
    for catalog in catalogs {
        for database in &catalog.databases {
            let name = database.name.as_str();
            let wanted = match chosen {
                Some(chosen) => catalog.table_names.same(chosen, name),
                None => !is_system_database(name),
            };
            if wanted
                && !candidates.contains(&name)
                && short.iter().all(|table| exists(name, &table.name))
            {
                candidates.push(name);
            }
        }
    }

    // Servers with different rules can both accept the chosen name. The exact one is meant.
    if let Some(exact) = candidates.iter().find(|name| Some(**name) == chosen) {
        candidates = vec![*exact];
    }

    match candidates.as_slice() {
        [] => Resolved::Unknown(missing(&short, catalogs, chosen)),
        [one] => Resolved::Database(Some((*one).to_owned())),
        several => Resolved::Ambiguous(several.iter().map(|name| (*name).to_owned()).collect()),
    }
}

/// The tables that no database has, or all of them if they are only never found together.
fn missing(short: &[&&TableRef], catalogs: &[&Catalog], chosen: Option<&str>) -> Vec<TableRef> {
    let is_missing = |table: &TableRef| {
        !catalogs.iter().any(|catalog| {
            catalog.databases.iter().any(|database| {
                let wanted = match chosen {
                    Some(chosen) => catalog.table_names.same(chosen, &database.name),
                    None => !is_system_database(&database.name),
                };
                wanted && catalog.table(&database.name, &table.name).is_some()
            })
        })
    };
    let all: Vec<_> = short.iter().map(|table| (**table).clone()).collect();
    let missing: Vec<_> = all
        .iter()
        .filter(|table| is_missing(table))
        .cloned()
        .collect();
    if missing.is_empty() { all } else { missing }
}
