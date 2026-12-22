use serde::{Deserialize, Serialize};

use crate::{
    schema::{Catalog, Resolved, resolve},
    statement::{Need, Right, TableRef},
};

use super::{Connection, Coverage, Environment, ProfileId, coverage};

/// A connection with what is remembered about its server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub connection: Connection,
    pub catalog: Catalog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    User,
    /// Sees only connections that are switched on for agents.
    Agent,
}

#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub caller: Caller,
    pub environment: Environment,
    pub needs: &'a [Need],
    pub is_change: bool,
    /// The answer to an earlier [`Decision::ChooseDatabase`].
    pub database: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Chosen {
        profile: ProfileId,
        /// The database that names without one belong to.
        database: Option<String>,
    },
    ChooseDatabase(Vec<String>),
    UnknownTables(Vec<TableRef>),
    /// No single connection covers everything. Empty if there is no connection at all.
    NotCovered(Vec<Missing>),
}

/// Why one connection does not fit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub profile: ProfileId,
    /// The statement is a change and the server refuses changes.
    pub server_is_read_only: bool,
    pub needs: Vec<Need>,
}

/// Picks the connection for a statement. `profiles` are in the order of the user's list.
pub fn select(request: &Request<'_>, profiles: &[Profile]) -> Decision {
    let visible: Vec<_> = profiles
        .iter()
        .filter(|profile| {
            let settings = profile.connection.settings();
            settings.environment == request.environment
                && (request.caller == Caller::User || settings.available_to_agents)
        })
        .collect();
    let decision = decide(request, &visible);
    log(&decision, visible.len());
    decision
}

fn decide(request: &Request<'_>, profiles: &[&Profile]) -> Decision {
    if profiles.is_empty() {
        return Decision::NotCovered(Vec::new());
    }

    let catalogs: Vec<_> = profiles.iter().map(|profile| &profile.catalog).collect();
    let is_created = |need: &Need| matches!(need.right, Right::Create | Right::CreateView);
    let exists = |table: &TableRef| {
        catalogs.iter().any(|catalog| {
            let mut databases = catalog.databases.iter();
            databases.any(|database| {
                let name = table.database.as_deref().unwrap_or(&database.name);
                catalog.table(name, &table.name).is_some()
            })
        })
    };
    // Other rights on a new table, such as `INSERT`, belong to its database too.
    let is_new = |need: &&Need| {
        let mut needs = request.needs.iter();
        let same = needs.any(|other| is_created(other) && other.table == need.table);
        is_created(need) || (same && !exists(&need.table))
    };
    let (created, existing): (Vec<_>, Vec<_>) = request.needs.iter().partition(is_new);
    let existing: Vec<_> = existing.iter().map(|need| &need.table).collect();
    let mut database = match resolve(&existing, &catalogs, request.database) {
        Resolved::Database(database) => database,
        Resolved::Ambiguous(databases) => return Decision::ChooseDatabase(databases),
        Resolved::Unknown(tables) => return Decision::UnknownTables(tables),
    };

    // Nothing shows where a new table belongs, so its database is never guessed.
    let new_without_database = created.iter().any(|need| need.table.database.is_none());
    if new_without_database && request.database.is_none() {
        return Decision::ChooseDatabase(match database.take() {
            Some(database) => vec![database],
            None => databases_for(&created, &catalogs),
        });
    }

    // The user chose one of several spellings. A server that ignores case accepts it as well, but
    // there it is another database.
    let is_exact = |profile: &&&Profile| {
        let databases = profile.catalog.databases.iter();
        let mut names = databases.map(|database| database.name.as_str());
        request
            .database
            .is_none_or(|chosen| names.any(|name| name == chosen))
    };
    let some_are_exact = profiles.iter().any(|profile| is_exact(&profile));
    let fitting = profiles
        .iter()
        .filter(|profile| !some_are_exact || is_exact(profile))
        .filter(|profile| !(request.is_change && profile.catalog.read_only))
        .map(|profile| {
            let worst = request
                .needs
                .iter()
                .map(|need| coverage(&profile.catalog, need, database.as_deref()))
                .min();
            (profile, worst.unwrap_or(Coverage::Full))
        })
        .filter(|(_, coverage)| *coverage > Coverage::None);
    // Of equal ones the first wins, so the order of the list decides.
    let best = fitting.reduce(|best, next| {
        let rank = |(profile, coverage): &(&&Profile, Coverage)| {
            (*coverage, !request.is_change && profile.catalog.read_only)
        };
        if rank(&next) > rank(&best) {
            next
        } else {
            best
        }
    });

    match best {
        Some((profile, _)) => Decision::Chosen {
            profile: profile.connection.id().clone(),
            database,
        },
        None => Decision::NotCovered(
            profiles
                .iter()
                .map(|profile| missing(request, profile, database.as_deref()))
                .collect(),
        ),
    }
}

fn databases_for(created: &[&Need], catalogs: &[&Catalog]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for database in catalogs.iter().flat_map(|catalog| &catalog.databases) {
        let allowed = created
            .iter()
            .all(|need| database.rights.contains(&need.right));
        if allowed && !names.contains(&database.name) {
            names.push(database.name.clone());
        }
    }
    names
}

fn missing(request: &Request<'_>, profile: &Profile, database: Option<&str>) -> Missing {
    let uncovered = |need: &&Need| coverage(&profile.catalog, need, database) == Coverage::None;
    Missing {
        profile: profile.connection.id().clone(),
        server_is_read_only: request.is_change && profile.catalog.read_only,
        needs: request.needs.iter().filter(uncovered).cloned().collect(),
    }
}

fn log(decision: &Decision, candidates: usize) {
    let decision = match decision {
        Decision::Chosen { .. } => "chosen",
        Decision::ChooseDatabase(_) => "choose a database",
        Decision::UnknownTables(_) => "unknown tables",
        Decision::NotCovered(_) => "not covered",
    };
    tracing::debug!(candidates, decision, "profile selected");
}
