//! The user's own statements: what may run at once, what waits for a confirmation, and where.

mod results;
mod target;

pub use results::Loaded;
pub use target::{Missing, NoTarget, Target, Why};

use std::{
    collections::{HashMap, HashSet},
    fmt,
    ops::Range,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use query_pass_domain::{
    history::{HistoryEntry, Outcome},
    ports::{
        Answer, CatalogStore, Clock, ConnectionStore, ExecuteError, HistoryStore, Page,
        RightsReader, RunAs, RunId, SecretError, SecretStore, StoreError, Tunnels, UserExecutor,
        UserStatement,
    },
    profile::{Environment, Profile, ProfileId},
    statement::{
        StatementError, StatementKind, Warning, classify, has_left_out_password, single_statement,
        statement_at,
    },
};

use crate::connections::Connections;
use target::Candidates;

const CONFIRMATION_LIMIT: Duration = Duration::from_secs(5 * 60);
/// The login has no right to a database, a table, a column or a routine.
const ACCESS_ERRORS: [u16; 4] = [1044, 1142, 1143, 1370];

/// What the user wants to run.
#[derive(Debug, Clone)]
pub struct Request {
    /// A new id. With it the statement can be stopped.
    pub run: RunId,
    /// The whole text of the editor. Positions in it are counted in UTF-16 code units.
    pub text: String,
    pub cursor: usize,
    pub selection: Option<Range<usize>>,
    pub environment: Environment,
    /// `None` lets the app choose.
    pub profile: Option<ProfileId>,
    /// The answer to an earlier [`NoTarget::ChooseDatabase`].
    pub database: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prepared {
    /// A plain read. It has already run.
    Finished(Finished),
    /// Nothing has run yet.
    Confirm(Confirmation),
    NoTarget(NoTarget),
    /// It can never run here.
    Refused(StatementError),
}

/// Stands for one exact statement on one connection. Only the app makes these numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConfirmationId(pub u64);

/// Everything the user must see before the statement runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub id: ConfirmationId,
    pub target: Target,
    pub sql: String,
    pub reason: ConfirmationReason,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmationReason {
    Change,
    /// It looks like a read, but this part of it could do more.
    UnprovenRead(StatementError),
    Unreadable(StatementError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub target: Target,
    pub sql: String,
    pub took: Duration,
    pub result: Result<Answer, RunError>,
    /// The server refused the access, so the rights were read again.
    pub recheck: Option<Recheck>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recheck {
    /// The remembered rights were old. The next run can choose another connection.
    Changed,
    Same,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    #[error(transparent)]
    Execute(#[from] ExecuteError),
    #[error("there is no password for this connection: open it and enter the password")]
    NoPassword,
    #[error(transparent)]
    Secret(#[from] SecretError),
}

/// Nothing has run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfirmError {
    #[error("this confirmation was already used or is older than 5 minutes: run the query again")]
    Gone,
    #[error("the connection was changed in the meantime: run the query again")]
    ConnectionChanged,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The use case with everything it needs from outside.
pub struct ManualQueries<S, K, R, T, E, C> {
    connections: Connections<S, K, R, T>,
    executor: E,
    clock: C,
    state: Mutex<State>,
}

impl<S, K, R, T, E, C> fmt::Debug for ManualQueries<S, K, R, T, E, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManualQueries").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct State {
    last_id: u64,
    waiting: HashMap<ConfirmationId, Waiting>,
    /// From the start of a run until it is in the history.
    running: HashSet<RunId>,
    results: HashMap<RunId, Loaded>,
}

/// A statement that waits for its confirmation. The window only knows the id.
struct Waiting {
    since: SystemTime,
    order: Order,
}

/// One exact statement and the place where it runs.
struct Order {
    target: Target,
    sql: String,
    run_as: RunAs,
}

impl<S, K, R, T, E, C> ManualQueries<S, K, R, T, E, C>
where
    S: ConnectionStore + CatalogStore + HistoryStore + Sync,
    K: SecretStore + Sync,
    R: RightsReader + Sync,
    T: Tunnels + Sync,
    E: UserExecutor + Sync,
    C: Clock + Sync,
{
    pub fn new(connections: Connections<S, K, R, T>, executor: E, clock: C) -> Self {
        Self {
            connections,
            executor,
            clock,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs a plain read at once. For everything else it tells what is needed first.
    pub async fn prepare(&self, request: Request) -> Result<Prepared, StoreError> {
        let selection = request.selection.clone();
        let found = statement_at(&request.text, request.cursor, selection).unwrap_or_default();
        let mut sql = match single_statement(found) {
            Ok(sql) => sql.to_owned(),
            Err(reason) => return Ok(Prepared::Refused(reason)),
        };
        if has_left_out_password(&sql) {
            return Ok(Prepared::Refused(StatementError::PasswordLeftOut));
        }
        let kind = classify(&sql);
        if let StatementKind::Unsupported { reason } = kind {
            return Ok(Prepared::Refused(reason));
        }

        let candidates = self.candidates(request.environment).await?;
        let database = request.database.as_deref();
        let target = match &request.profile {
            Some(id) => candidates.picked(id, &kind, database),
            None => candidates.automatic(request.environment, &kind, database),
        };
        let mut target = match target {
            Ok(target) => target,
            Err(reason) => return Ok(Prepared::NoTarget(reason)),
        };
        // Only now it is known which views it reads.
        let catalog = candidates.catalog(target.connection.id());
        let unknown = target::unknown_catalog();
        let kind = kind.in_catalog(catalog.unwrap_or(&unknown), target.database.as_deref());

        let (reason, warnings) = match kind {
            StatementKind::Read { .. } | StatementKind::Inspection { .. } => {
                let run_as = if target::plans_change(&kind) {
                    RunAs::PlanOfChange
                } else {
                    RunAs::Read
                };
                let order = Order {
                    target,
                    sql,
                    run_as,
                };
                let finished = self.run(&request.run, order).await;
                if !is_change_in_a_read(&finished.result) {
                    self.remember(&request.run, &finished).await;
                    return Ok(Prepared::Finished(finished));
                }
                // Nothing has changed: its session is read-only. So it is no plain read, and the
                // user decides.
                self.state().running.remove(&request.run);
                target = finished.target;
                sql = finished.sql;
                (
                    ConfirmationReason::UnprovenRead(StatementError::ChangesData),
                    Vec::new(),
                )
            }
            StatementKind::UnprovenRead { reason, .. } => {
                (ConfirmationReason::UnprovenRead(reason), Vec::new())
            }
            StatementKind::Change(change) => (ConfirmationReason::Change, change.warnings),
            StatementKind::Unreadable { reason, warnings } => {
                (ConfirmationReason::Unreadable(reason), warnings)
            }
            StatementKind::Unsupported { reason } => return Ok(Prepared::Refused(reason)),
        };
        let run_as = match reason {
            ConfirmationReason::UnprovenRead(_) => RunAs::UnprovenRead,
            ConfirmationReason::Change | ConfirmationReason::Unreadable(_) => RunAs::Change,
        };
        let id = self.wait_for_confirmation(Order {
            target: target.clone(),
            sql: sql.clone(),
            run_as,
        });
        tracing::info!(id = id.0, connection = %target.connection.id(), "confirmation prepared");
        Ok(Prepared::Confirm(Confirmation {
            id,
            target,
            sql,
            reason,
            warnings,
        }))
    }

    fn wait_for_confirmation(&self, order: Order) -> ConfirmationId {
        let now = self.clock.now();
        let mut state = self.state();
        state.waiting.retain(|_, waiting| is_fresh(waiting, now));
        state.last_id += 1;
        let id = ConfirmationId(state.last_id);
        state.waiting.insert(id, Waiting { since: now, order });
        id
    }

    /// Runs the statement that was shown under this id, and nothing else. It works once.
    pub async fn confirm(&self, id: ConfirmationId, run: &RunId) -> Result<Finished, ConfirmError> {
        // Taken out first, so a second call finds nothing, whatever happens to this one.
        let waiting = self.state().waiting.remove(&id);
        let waiting = waiting.ok_or(ConfirmError::Gone)?;
        if !is_fresh(&waiting, self.clock.now()) {
            tracing::info!(id = id.0, "confirmation expired");
            return Err(ConfirmError::Gone);
        }
        let order = waiting.order;
        let shown = &order.target.connection;
        // It may lead to another server now, or be deleted.
        let current = self.connections.store.connections().await?;
        if !current.contains(shown) {
            return Err(ConfirmError::ConnectionChanged);
        }

        tracing::info!(id = id.0, connection = %shown.id(), "confirmed");
        let finished = self.run(run, order).await;
        self.remember(run, &finished).await;
        Ok(finished)
    }

    /// The user has said no.
    pub fn reject(&self, id: ConfirmationId) {
        if self.state().waiting.remove(&id).is_some() {
            tracing::info!(id = id.0, "confirmation rejected");
        }
    }

    async fn candidates(&self, environment: Environment) -> Result<Candidates, StoreError> {
        let mut candidates = Candidates {
            profiles: Vec::new(),
            unchecked: Vec::new(),
        };
        for listed in self.connections.list().await? {
            if listed.connection.environment() != environment {
                continue;
            }
            match listed.catalog {
                Some(catalog) => candidates.profiles.push(Profile {
                    connection: listed.connection,
                    catalog,
                }),
                None => candidates.unchecked.push(listed.connection),
            }
        }
        Ok(candidates)
    }

    async fn run(&self, run: &RunId, order: Order) -> Finished {
        self.state().running.insert(run.clone());
        let started = Instant::now();
        let id = order.target.connection.id().clone();
        let result = self.execute(run, &order).await;
        let recheck = match &result {
            Err(RunError::Execute(ExecuteError::Server { code, .. }))
                if ACCESS_ERRORS.contains(code) =>
            {
                Some(self.recheck(&id).await)
            }
            _ => None,
        };
        Finished {
            took: started.elapsed(),
            target: order.target,
            sql: order.sql,
            result,
            recheck,
        }
    }

    async fn execute(&self, run: &RunId, order: &Order) -> Result<Answer, RunError> {
        let connection = &order.target.connection;
        let password = self.connections.secrets.password(connection.id()).await?;
        let statement = UserStatement {
            connection: connection.clone(),
            password: password.ok_or(RunError::NoPassword)?,
            database: order.target.database.clone(),
            sql: order.sql.clone(),
            run_as: order.run_as,
        };
        Ok(self.executor.run(run, statement).await?)
    }

    async fn recheck(&self, id: &ProfileId) -> Recheck {
        let old = self.connections.store.catalog(id).await;
        match (old, self.connections.check(id).await) {
            (Ok(Some(old)), Ok(new)) if old == new => Recheck::Same,
            (_, Ok(_)) => Recheck::Changed,
            (_, Err(_)) => Recheck::Failed,
        }
    }

    /// Writes the run to the history and keeps its rows.
    async fn remember(&self, run: &RunId, finished: &Finished) {
        let settings = finished.target.connection.settings();
        let since = self.clock.now().duration_since(UNIX_EPOCH);
        let entry = HistoryEntry {
            at: i64::try_from(since.unwrap_or_default().as_millis()).unwrap_or(i64::MAX),
            profile: settings.id.clone(),
            profile_name: settings.name.clone(),
            environment: Some(settings.environment),
            sql: finished.sql.clone(),
            outcome: outcome(&finished.result),
        };
        // The statement has already run. An error here must not hide its result.
        if let Err(error) = self.connections.store.add_to_history(&entry).await {
            tracing::error!(%error, "the query is missing in the history");
        }

        let mut state = self.state();
        // The window may have closed the result before it came.
        let is_wanted = state.running.remove(run);
        let loaded = finished.result.as_ref().ok().and_then(Loaded::from_answer);
        match loaded {
            Some(loaded) if is_wanted => {
                state.results.insert(run.clone(), loaded);
            }
            Some(_) => self.executor.close(run),
            None => {}
        }
    }

    /// The next rows of an open result.
    pub async fn more(&self, run: &RunId) -> Result<Page, ExecuteError> {
        let page = self.executor.more(run).await?;
        if let Some(loaded) = self.state().results.get_mut(run) {
            loaded.add(&page);
        }
        Ok(page)
    }

    /// The rows loaded so far. `None` if the result was closed.
    pub fn loaded(&self, run: &RunId) -> Option<Loaded> {
        self.state().results.get(run).cloned()
    }

    pub fn stop(&self, run: &RunId) {
        self.executor.stop(run);
    }

    /// The window does not show this result any more, or does not wait for it.
    pub fn close(&self, run: &RunId) {
        let was_running = {
            let mut state = self.state();
            state.results.remove(run);
            state.running.remove(run)
        };
        if was_running {
            self.executor.stop(run);
        } else {
            self.executor.close(run);
        }
    }

    /// Whether a run is not in the history yet.
    pub fn is_busy(&self) -> bool {
        !self.state().running.is_empty()
    }
}

fn is_fresh(waiting: &Waiting, now: SystemTime) -> bool {
    // A clock that went back gives an error. Then the age is not known.
    let age = now.duration_since(waiting.since);
    age.is_ok_and(|age| age < CONFIRMATION_LIMIT)
}

/// `Cannot execute statement in a READ ONLY transaction`
const READ_ONLY_TRANSACTION: u16 = 1792;

/// A function behind a view can change data. The app knows it only from the server when the view
/// is new or its definition cannot be seen.
fn is_change_in_a_read(result: &Result<Answer, RunError>) -> bool {
    matches!(
        result,
        Err(RunError::Execute(ExecuteError::Server {
            code: READ_ONLY_TRANSACTION,
            ..
        }))
    )
}

fn outcome(result: &Result<Answer, RunError>) -> Outcome {
    match result {
        Ok(_) => Outcome::Succeeded,
        Err(RunError::Execute(ExecuteError::Stopped)) => Outcome::Cancelled,
        Err(RunError::Execute(ExecuteError::Unknown)) => Outcome::Unknown,
        Err(error) => Outcome::Failed(error.to_string()),
    }
}
