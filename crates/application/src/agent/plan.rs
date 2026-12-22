//! Which connection a statement of an agent goes to, and what is known about it there.

use query_pass_domain::{
    activity::AgentOutcome,
    masking::{Analysis, analyse},
    ports::{CatalogStore, ConnectionStore, StoreError},
    profile::{Caller, Decision, Environment, Profile, Request, select},
    schema::Catalog,
    statement::{CheckedRead, Need, ReadStatement, Right, TableRef},
};

use super::reply::Reply;

/// Everything the app has decided about a statement before it runs.
#[derive(Debug, Clone)]
pub(super) struct Plan {
    pub(super) profile: Profile,
    pub(super) read: CheckedRead,
    pub(super) analysis: Analysis,
}

impl Plan {
    /// Whether a newer check has come to the same result: the same connection, the same database
    /// and the same columns behind every name.
    pub(super) fn is_same(&self, newer: &Self) -> bool {
        let server = |catalog: &Catalog| catalog.server.uuid.clone();
        self.profile.connection == newer.profile.connection
            && server(&self.profile.catalog) == server(&newer.profile.catalog)
            && self.read.database() == newer.read.database()
            && self.analysis == newer.analysis
    }
}

pub(super) enum NoPlan {
    /// The remembered structure may be old.
    UnknownTables(Vec<TableRef>),
    Refused(Reply),
}

/// The connections that agents may use, in the order of the user's list. For an agent there are
/// no others.
pub(super) async fn available<S>(
    store: &S,
    environment: Environment,
) -> Result<Vec<Profile>, StoreError>
where
    S: ConnectionStore + CatalogStore + Sync,
{
    let mut profiles = Vec::new();
    for connection in store.connections().await? {
        let settings = connection.settings();
        if settings.environment != environment || !settings.available_to_agents {
            continue;
        }
        if let Some(catalog) = store.catalog(connection.id()).await? {
            profiles.push(Profile {
                connection,
                catalog,
            });
        }
    }
    Ok(profiles)
}

pub(super) fn plan(
    statement: &ReadStatement,
    environment: Environment,
    profiles: &[Profile],
) -> Result<Plan, NoPlan> {
    let rights: &[_] = if statement.is_explain() {
        // The plan of a view shows its definition.
        &[Right::Select, Right::ShowView]
    } else {
        &[Right::Select]
    };
    let needs = statement.tables().iter().flat_map(|table| {
        let table = table.clone();
        rights.iter().map(move |right| Need {
            right: *right,
            table: table.clone(),
        })
    });
    let needs: Vec<_> = needs.collect();
    let request = Request {
        caller: Caller::Agent,
        environment,
        needs: &needs,
        is_change: false,
        database: None,
    };
    let refused = |text: String| NoPlan::Refused(Reply::refused(AgentOutcome::Refused, text));

    let (id, database) = match select(&request, profiles) {
        Decision::Chosen { profile, database } => (profile, database),
        Decision::ChooseDatabase(databases) => {
            return Err(refused(format!(
                "Several databases have these tables: {}. Write database.table.",
                databases.join(", ")
            )));
        }
        Decision::UnknownTables(tables) => return Err(NoPlan::UnknownTables(tables)),
        Decision::NotCovered(missing) if missing.is_empty() => {
            return Err(refused(no_connection(environment)));
        }
        Decision::NotCovered(_) => {
            return Err(refused(format!(
                "No single connection can read all of these: {}.",
                names(statement.tables())
            )));
        }
    };
    let mut profiles = profiles.iter();
    let profile = profiles.find(|profile| *profile.connection.id() == id);
    let profile = profile.ok_or_else(|| refused(no_connection(environment)))?;

    let read = CheckedRead::new(statement.clone(), &profile.catalog, database.as_deref());
    let read = read.map_err(|error| refused(format!("Not allowed: {error}.")))?;
    let analysis = analyse(&read, &profile.catalog);
    Ok(Plan {
        profile: profile.clone(),
        read,
        analysis,
    })
}

/// The same words whether there is no connection or it is switched off for agents.
pub(super) fn no_connection(environment: Environment) -> String {
    format!(
        "No {} connection is available to agents. The user can switch one on in query-pass.",
        super::name(environment)
    )
}

pub(super) fn names(tables: &[TableRef]) -> String {
    let names: Vec<_> = tables.iter().map(ToString::to_string).collect();
    names.join(", ")
}
