//! The remembered structure, as agents may see it.

use std::collections::BTreeMap;

use query_pass_domain::{
    activity::AgentOutcome,
    masking::{Masking, Rules, Treatment, decide},
    profile::{Environment, Profile},
    result::ResultColumn,
    schema::Table,
    statement::{ReadStatement, Right, is_system_database},
};
use serde::Serialize;

use super::{
    plan::{self, NoPlan, no_connection},
    reply::{Answer, Reply},
};

/// More names than an agent can use. With a database in the question there are fewer.
const MAX_TABLES: usize = 2000;
const MAX_TYPE: usize = 2000;

#[derive(Serialize)]
struct Tables {
    /// Tables by database. A view has `(view)` behind its name.
    databases: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize)]
struct Description<'a> {
    database: &'a str,
    table: &'a str,
    kind: &'static str,
    columns: Vec<Column>,
}

#[derive(Serialize)]
struct Column {
    name: String,
    #[serde(rename = "type")]
    data_type: String,
    nullable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<&'static str>,
    /// `partly` or `completely`, when agents do not see the values.
    #[serde(skip_serializing_if = "Option::is_none")]
    masked: Option<&'static str>,
}

fn is_readable(table: &Table) -> bool {
    let mut columns = table.columns.iter();
    columns.any(|column| column.rights.contains(&Right::Select))
}

pub(super) fn list_tables(
    profiles: &[Profile],
    environment: Environment,
    database: Option<&str>,
) -> Reply {
    if profiles.is_empty() {
        return Reply::refused(AgentOutcome::Refused, no_connection(environment));
    }
    let mut databases: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for profile in profiles {
        for found in &profile.catalog.databases {
            let is_wanted = database.is_none_or(|wanted| {
                let names = profile.catalog.table_names;
                names.same(wanted, &found.name)
            });
            if !is_wanted || is_system_database(&found.name) {
                continue;
            }
            let tables = found.tables.iter().filter(|table| is_readable(table));
            for table in tables {
                let name = match table.view {
                    Some(_) => format!("{} (view)", table.name),
                    None => table.name.clone(),
                };
                let known = databases.entry(found.name.clone()).or_default();
                if !known.contains(&name) {
                    known.push(name);
                }
            }
        }
    }
    if let (Some(database), true) = (database, databases.is_empty()) {
        let text = format!("No available connection knows the database {database}.");
        return Reply::refused(AgentOutcome::Refused, text);
    }

    let mut left = MAX_TABLES;
    let count: usize = databases.values().map(Vec::len).sum();
    for tables in databases.values_mut() {
        tables.sort();
        tables.truncate(left);
        left -= tables.len();
    }
    let truncated = (count > MAX_TABLES)
        .then_some("There are more tables. Ask for one database to see all of its tables.");
    answer(Tables { databases }, truncated)
}

/// Masking is shown as it is for `SELECT *`, so a view tells what is behind its names.
pub(super) fn describe_table(
    profiles: &[Profile],
    environment: Environment,
    database: Option<&str>,
    table: &str,
    rules: &Rules,
) -> Reply {
    let quoted = |name: &str| format!("`{}`", name.replace('`', "``"));
    let place = database.map(|database| quoted(database) + ".");
    let sql = format!(
        "SELECT * FROM {}{}",
        place.unwrap_or_default(),
        quoted(table)
    );
    let refused = |text: String| Reply::refused(AgentOutcome::Refused, text);
    let statement = match ReadStatement::parse(&sql) {
        Ok(statement) => statement,
        Err(error) => return refused(format!("Not allowed: {error}.")),
    };
    let plan = match plan::plan(&statement, environment, profiles) {
        Ok(plan) => plan,
        Err(NoPlan::Refused(reply)) => return reply,
        Err(NoPlan::UnknownTables(tables)) => {
            return refused(format!(
                "No available connection knows the table {}.",
                plan::names(&tables)
            ));
        }
    };

    let catalog = &plan.profile.catalog;
    let found = database.or(plan.read.database()).and_then(|database| {
        let table = catalog.table(database, table)?;
        Some((&catalog.database(database)?.name, table))
    });
    let Some((database, found)) = found else {
        return refused("The table cannot be described.".to_owned());
    };
    let columns = found.columns.iter().filter(|column| !column.invisible);
    let columns: Vec<_> = columns.collect();
    let silent = columns.iter().map(|column| ResultColumn {
        name: column.name.clone(),
        database: String::new(),
        table: String::new(),
        column: String::new(),
        ..ResultColumn::default()
    });
    let masking = decide(&plan.analysis, &silent.collect::<Vec<_>>(), rules, false);
    let columns = columns.into_iter().zip(Masking::treatments(&masking));
    let columns = columns.map(|(column, treatment)| Column {
        name: column.name.clone(),
        data_type: shown_type(&column.data_type, treatment),
        nullable: column.nullable,
        key: match column.key.as_str() {
            "PRI" => Some("primary"),
            "UNI" => Some("unique"),
            "MUL" => Some("index"),
            _ => None,
        },
        masked: match treatment {
            Treatment::Show => None,
            Treatment::Partial(_) => Some("partly"),
            Treatment::Hide | Treatment::HideAll => Some("completely"),
        },
    });
    let description = Description {
        database,
        table: &found.name,
        kind: if found.view.is_some() {
            "view"
        } else {
            "table"
        },
        columns: columns.collect(),
    };
    answer(description, None)
}

/// The type of an `ENUM` or `SET` holds its values, so a masked one shows only the word. A very
/// long list says nothing more to an agent.
fn shown_type(data_type: &str, treatment: &Treatment) -> String {
    let word = data_type.split('(').next().unwrap_or_default();
    let is_list = ["enum", "set"].contains(&word);
    if is_list && (*treatment != Treatment::Show || data_type.len() > MAX_TYPE) {
        return word.to_owned();
    }
    data_type.to_owned()
}

fn answer(data: impl Serialize, truncated: Option<&'static str>) -> Reply {
    match Answer::json(data, truncated) {
        Ok(text) => Reply::answered(text, None),
        Err(_) => Reply::refused(AgentOutcome::Failed, "The answer could not be written."),
    }
}
