//! Prints what the rules make of an agent's statement: `inspect "SELECT ..."`.
//!
//! The connections and the remembered structure come from `profiles.json` next to this file.

use std::error::Error;

use query_pass_domain::{
    profile::{Caller, Decision, Environment, Profile, Request, select},
    statement::{Need, ReadStatement, Right},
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
    match select(&request, &profiles) {
        Decision::Chosen { profile, database } => {
            println!("profile: {profile}, database: {database:?}");
        }
        other => println!("no profile: {other:?}"),
    }
    Ok(())
}
