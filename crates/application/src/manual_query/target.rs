//! Where a statement of the user runs.

use query_pass_domain::{
    profile::{
        Caller, Connection, Coverage, Decision, Environment, Profile, ProfileId, Request, coverage,
        select,
    },
    schema::{Catalog, Resolved, ServerInfo, TableNames, resolve},
    statement::{
        Need, Right, ShownDatabase, StatementError, StatementKind, TableRef, is_system_database,
    },
};

/// Shown to the user before a change and next to every result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub connection: Connection,
    /// The database that names without one belong to.
    pub database: Option<String>,
    pub server_is_read_only: bool,
    pub why: Why,
}

/// Why this connection was used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    PickedByHand,
    /// No other connection reaches these tables.
    OnlyOne,
    /// Others see only some of the columns.
    SeesMoreColumns,
    ReadOnlyServer,
    FirstInList,
}

/// Why there is no target yet, and what the user can do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoTarget {
    ChooseDatabase(Vec<String>),
    UnknownTables {
        tables: Vec<TableRef>,
        /// Names of connections that were never checked, so nothing is known about them.
        unchecked: Vec<String>,
    },
    /// Both lists are empty if there is no connection in this environment.
    NotCovered {
        missing: Vec<Missing>,
        unchecked: Vec<String>,
    },
    /// The statement does not show which tables it needs.
    PickProfile(Option<StatementError>),
    /// The connection picked by hand was deleted or belongs to the other environment.
    ProfileGone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub name: String,
    pub server_is_read_only: bool,
    pub needs: Vec<Need>,
}

/// The connections of one environment, in the order of the user's list.
pub(super) struct Candidates {
    pub profiles: Vec<Profile>,
    pub unchecked: Vec<Connection>,
}

/// What a statement needs, as far as it can be told.
struct Needs<'a> {
    known: Option<&'a [Need]>,
    is_change: bool,
    /// Why nothing is known.
    reason: Option<&'a StatementError>,
}

/// Whether it is the plan of a change, which the server makes only where the change could run.
pub(super) fn plans_change(kind: &StatementKind) -> bool {
    matches!(kind, StatementKind::Inspection { .. }) && needs(kind).is_change
}

fn needs(kind: &StatementKind) -> Needs<'_> {
    let (known, is_change, reason) = match kind {
        // A read-only server refuses even the plan of a change.
        StatementKind::Inspection { needs, .. } | StatementKind::UnprovenRead { needs, .. } => {
            let plans_change = needs.iter().any(|need| changes_rows(need.right));
            (Some(needs.as_slice()), plans_change, None)
        }
        StatementKind::Read { needs, .. } => (Some(needs.as_slice()), false, None),
        StatementKind::Change(change) => (change.needs.as_deref(), true, None),
        StatementKind::Unreadable { reason, .. } | StatementKind::Unsupported { reason } => {
            (None, true, Some(reason))
        }
    };
    Needs {
        known,
        is_change,
        reason,
    }
}

fn changes_rows(right: Right) -> bool {
    matches!(right, Right::Insert | Right::Update | Right::Delete)
}

/// The database that a statement such as `SHOW TABLES` is about. `None` if it is about none.
fn shown_database(
    kind: &StatementKind,
    chosen: Option<&str>,
    offered: Vec<String>,
) -> Result<Option<String>, NoTarget> {
    let StatementKind::Inspection { database, .. } = kind else {
        return Ok(None);
    };
    match (database, chosen) {
        (ShownDatabase::NotNeeded, _) => Ok(None),
        (ShownDatabase::Named(name), _) => Ok(Some(name.clone())),
        (ShownDatabase::Missing, Some(chosen)) => Ok(Some(chosen.to_owned())),
        // The server then says what is wrong.
        (ShownDatabase::Missing, None) if offered.is_empty() => Ok(None),
        (ShownDatabase::Missing, None) => Err(NoTarget::ChooseDatabase(offered)),
    }
}

impl Candidates {
    pub fn catalog(&self, id: &ProfileId) -> Option<&Catalog> {
        let mut profiles = self.profiles.iter();
        let found = profiles.find(|profile| profile.connection.id() == id);
        found.map(|profile| &profile.catalog)
    }

    /// Every database that some connection sees, except those of MySQL itself.
    pub fn databases(&self) -> Vec<String> {
        let mut names = Vec::new();
        for profile in &self.profiles {
            for name in databases(&profile.catalog) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }

    fn unchecked_names(&self) -> Vec<String> {
        let unchecked = self.unchecked.iter();
        unchecked.map(|c| c.settings().name.clone()).collect()
    }

    /// Finds the connection by the remembered rights.
    pub fn automatic(
        &self,
        environment: Environment,
        kind: &StatementKind,
        database: Option<&str>,
    ) -> Result<Target, NoTarget> {
        let needs = needs(kind);
        let Some(known) = needs.known else {
            return Err(NoTarget::PickProfile(needs.reason.cloned()));
        };
        let request = Request {
            caller: Caller::User,
            environment,
            needs: known,
            is_change: needs.is_change,
            database,
        };
        // A login that does not see the database would be refused.
        let shown = shown_database(kind, database, self.databases())?;
        let sees = |profile: &&Profile| {
            let shown = shown.as_deref();
            shown.is_none_or(|shown| profile.catalog.database(shown).is_some())
        };
        let seeing: Vec<_> = self.profiles.iter().filter(sees).cloned().collect();
        let offered = if seeing.is_empty() {
            &self.profiles
        } else {
            &seeing
        };
        let (id, database) = match select(&request, offered) {
            Decision::Chosen { profile, database } => (profile, database),
            Decision::ChooseDatabase(databases) => return Err(NoTarget::ChooseDatabase(databases)),
            Decision::UnknownTables(tables) => {
                return Err(NoTarget::UnknownTables {
                    tables,
                    unchecked: self.unchecked_names(),
                });
            }
            Decision::NotCovered(missing) => {
                let missing = missing.into_iter().map(|missing| Missing {
                    name: self.name(&missing.profile),
                    server_is_read_only: missing.server_is_read_only,
                    needs: missing.needs,
                });
                return Err(NoTarget::NotCovered {
                    missing: missing.collect(),
                    unchecked: self.unchecked_names(),
                });
            }
        };

        let mut profiles = self.profiles.iter();
        let chosen = profiles.find(|profile| *profile.connection.id() == id);
        let chosen = chosen.ok_or(NoTarget::ProfileGone)?;
        Ok(Target {
            connection: chosen.connection.clone(),
            server_is_read_only: chosen.catalog.read_only,
            why: self.why(chosen, &request, database.as_deref()),
            database,
        })
    }

    fn name(&self, id: &ProfileId) -> String {
        let mut profiles = self.profiles.iter();
        let found = profiles.find(|profile| profile.connection.id() == id);
        found.map_or_else(String::new, |profile| {
            profile.connection.settings().name.clone()
        })
    }

    /// Compares the chosen connection with the others that would have worked.
    fn why(&self, chosen: &Profile, request: &Request<'_>, database: Option<&str>) -> Why {
        let covers = |profile: &Profile| {
            let needs = request.needs.iter();
            let worst = needs.map(|need| coverage(&profile.catalog, need, database));
            worst.min().unwrap_or(Coverage::Full)
        };
        let others: Vec<_> = self
            .profiles
            .iter()
            .filter(|profile| profile.connection.id() != chosen.connection.id())
            .filter(|profile| !(request.is_change && profile.catalog.read_only))
            .filter(|profile| covers(profile) > Coverage::None)
            .collect();
        if others.is_empty() {
            return Why::OnlyOne;
        }
        let mut equal = others
            .iter()
            .filter(|other| covers(other) == covers(chosen))
            .peekable();
        if equal.peek().is_none() {
            return Why::SeesMoreColumns;
        }
        let is_special = chosen.catalog.read_only && !request.is_change;
        if is_special && equal.all(|other| !other.catalog.read_only) {
            return Why::ReadOnlyServer;
        }
        Why::FirstInList
    }

    /// Uses the connection that the user has picked. The server decides whether the rights are
    /// enough, but the database is never guessed.
    pub fn picked(
        &self,
        id: &ProfileId,
        kind: &StatementKind,
        database: Option<&str>,
    ) -> Result<Target, NoTarget> {
        let mut unchecked = self.unchecked.iter();
        let (connection, catalog) = match self.catalog(id) {
            Some(catalog) => {
                let mut profiles = self.profiles.iter();
                let found = profiles.find(|profile| profile.connection.id() == id);
                (found.map(|profile| &profile.connection), catalog.clone())
            }
            None => (unchecked.find(|c| c.id() == id), unknown_catalog()),
        };
        let connection = connection.ok_or(NoTarget::ProfileGone)?;
        let database = match database {
            Some(chosen) => Some(chosen.to_owned()),
            None => match shown_database(kind, None, databases(&catalog))? {
                Some(_) => None,
                None => database_in(&catalog, needs(kind).known)?,
            },
        };
        Ok(Target {
            connection: connection.clone(),
            database,
            server_is_read_only: catalog.read_only,
            why: Why::PickedByHand,
        })
    }
}

pub(super) fn unknown_catalog() -> Catalog {
    Catalog {
        table_names: TableNames::CaseSensitive,
        read_only: false,
        server: ServerInfo::default(),
        databases: Vec::new(),
    }
}

fn databases(catalog: &Catalog) -> Vec<String> {
    let names = catalog.databases.iter().map(|database| &database.name);
    let own = names.filter(|name| !is_system_database(name));
    own.cloned().collect()
}

/// The database for names without one. `None` if every name has its own, or if nothing is known
/// about the server.
fn database_in(catalog: &Catalog, needs: Option<&[Need]>) -> Result<Option<String>, NoTarget> {
    let all = databases(catalog);
    let Some(needs) = needs else {
        // The confirmation shows it, so the only database is not a guess behind the user's back.
        return match all.as_slice() {
            [] => Ok(None),
            [only] => Ok(Some(only.clone())),
            _ => Err(NoTarget::ChooseDatabase(all)),
        };
    };
    let is_created = |need: &Need| matches!(need.right, Right::Create | Right::CreateView);
    let is_known = |name: &str| {
        all.iter()
            .any(|database| catalog.table(database, name).is_some())
    };
    let is_new = |need: &&Need| {
        let mut needs = needs.iter();
        let same = needs.any(|other| is_created(other) && other.table == need.table);
        is_created(need) || (same && !is_known(&need.table.name))
    };
    let is_short = |need: &&Need| need.table.database.is_none();
    let existing: Vec<_> = needs
        .iter()
        .filter(|need| !is_new(need))
        .filter(is_short)
        .map(|need| &need.table)
        .collect();
    let found = match resolve(&existing, &[catalog], None) {
        Resolved::Database(found) => found,
        Resolved::Ambiguous(databases) => return Err(NoTarget::ChooseDatabase(databases)),
        Resolved::Unknown(_) if all.is_empty() => return Ok(None),
        // The table may be newer than the last check.
        Resolved::Unknown(_) => return Err(NoTarget::ChooseDatabase(all)),
    };
    let creates_somewhere = needs.iter().filter(is_new).any(|need| is_short(&need));
    match found {
        Some(found) if creates_somewhere => Err(NoTarget::ChooseDatabase(vec![found])),
        None if creates_somewhere && !all.is_empty() => Err(NoTarget::ChooseDatabase(all)),
        found => Ok(found),
    }
}
