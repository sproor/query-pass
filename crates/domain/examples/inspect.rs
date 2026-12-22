//! Prints what the rules make of an agent's statement: `inspect "SELECT ..."`.
//!
//! The connections and the remembered structure come from `profiles.json` next to this file.

use std::error::Error;

use query_pass_domain::{
    masking::{Rules, analyse, decide},
    profile::{Caller, Decision, Environment, Profile, Request, select},
    result::ResultColumn,
    statement::{CheckedRead, Need, ReadStatement, Right},
};

fn main() -> Result<(), Box<dyn Error>> {
    let sql = std::env::args().nth(1).unwrap_or_default();
    let profiles: Vec<Profile> = serde_json::from_str(include_str!("profiles.json"))?;

    let read = match ReadStatement::parse(&sql) {
        Ok(read) => read,
        Err(reason) => {
            println!("refused for an agent: {reason}");
            return Ok(());
        }
    };
    println!("allowed for an agent");
    for table in read.tables() {
        println!("table: {table}");
    }

    let needs: Vec<_> = read
        .tables()
        .iter()
        .map(|table| Need {
            right: Right::Select,
            table: table.clone(),
        })
        .collect();
    let request = Request {
        caller: Caller::Agent,
        environment: Environment::Prod,
        needs: &needs,
        is_change: false,
        database: None,
    };
    let (profile, database) = match select(&request, &profiles) {
        Decision::Chosen { profile, database } => (profile, database),
        other => {
            println!("no profile: {other:?}");
            return Ok(());
        }
    };
    println!("profile: {profile}, database: {database:?}");

    let chosen = profiles
        .iter()
        .find(|known| *known.connection.id() == profile);
    let Some(chosen) = chosen else {
        return Ok(());
    };
    let rules = Rules::default();
    let read = match CheckedRead::new(read, &chosen.catalog, database.as_deref()) {
        Ok(read) => read,
        Err(reason) => {
            println!("refused for an agent: {reason}");
            return Ok(());
        }
    };
    let analysis = analyse(&read, &chosen.catalog);
    if analysis.has_rare_form && rules.touches_masked(&analysis) {
        println!("a rare form next to a masked column: only literals and COUNT are shown");
    }
    if rules.touches_masked(&analysis) {
        println!("error texts of the server are hidden");
    }
    let Some(origins) = &analysis.columns else {
        println!("the result columns are not certain: everything is masked");
        return Ok(());
    };
    // There is no server here, so nothing is known from it.
    let columns: Vec<_> = (1..=origins.len())
        .map(|number| ResultColumn {
            name: number.to_string(),
            database: String::new(),
            table: String::new(),
            column: String::new(),
            ..ResultColumn::default()
        })
        .collect();
    let masking = decide(&analysis, &columns, &rules, read.statement().is_explain());
    for (index, (origin, treatment)) in origins.iter().zip(masking.treatments()).enumerate() {
        println!("column {}: {treatment:?}, {origin:?}", index + 1);
    }
    Ok(())
}
