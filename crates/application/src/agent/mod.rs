//! Everything an agent can ask for, and every decision about it.
//!
//! The order never changes: open an entry in the log, read the statement, choose a connection,
//! check the views behind it, ask the user, check once more that nothing has changed, run, mask,
//! complete the entry, answer. Each step takes what only the step before it can make.

mod plan;
mod race;
mod recheck;
mod reply;
mod schema;

pub use reply::AgentAnswer;

use std::{
    fmt,
    pin::pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use query_pass_domain::{
    activity::{AgentId, AgentOutcome, Completion, EntryId, NewEntry, Question},
    masking::{Rules, decide, error_text},
    ports::{
        ActivityLog, ApprovalDesk, ApprovalQuestion, Background, CatalogStore, Clock, ConnectError,
        ConnectionStore, ReadError, ReadExecutor, ReadRows, RightsReader, SecretStore,
        SettingsStore, Standing, StoreError, Tunnels,
    },
    profile::{Environment, ProfileId, Secret},
    statement::{Approval, ApprovalRequest, ClearanceError, ClearedRead, ReadStatement},
};

use crate::{connections::Connections, masking_settings::MaskingState};
use plan::{NoPlan, Plan};
use race::{First, race};
use recheck::{Recheck, Rechecks};
use reply::Reply;

/// Until the user is asked, whatever a server or the keyring does. An agent waits 3 minutes: for
/// the start of the app, this, the answer of the user and [`ANSWER_LIMIT`].
pub const PREPARE_LIMIT: Duration = Duration::from_secs(12);
/// From the approval to the answer.
pub const ANSWER_LIMIT: Duration = Duration::from_secs(30);
/// Written as JSON once more on its way to the agent, it stays below what the MCP server reads.
/// The log has to hold the same text that the agent gets.
const MAX_ANSWER: usize = 7 * 1024 * 1024;
/// What the log keeps of a question that is too long to be answered.
const KEPT_OF_TOO_LONG: usize = 1000;
/// An unknown table can be a new one, but an agent must not keep the servers busy with guesses.
const RECHECK_PAUSE: Duration = Duration::from_secs(5 * 60);
/// How long the user is not asked about a query again after refusing it.
const REFUSAL_LASTS: Duration = Duration::from_secs(10 * 60);
/// Agents choose their names themselves.
const MAX_AGENT_NAME: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRequest {
    /// What the agent calls itself.
    pub agent: String,
    pub id: AgentId,
    pub environment: Environment,
    pub question: Question,
}

/// The use case with everything it needs from outside.
pub struct AgentQueries<S, K, R, T, E, A, C, B> {
    connections: Connections<S, K, R, T>,
    executor: E,
    approvals: A,
    clock: C,
    background: B,
    masking: Arc<MaskingState>,
    rechecks: Rechecks,
    /// When the rights were read again because of an unknown table.
    last_recheck: Mutex<Option<SystemTime>>,
    /// Statements that the user has refused lately. Only `Prod` asks, so all belong to it.
    refusals: Mutex<Vec<(SystemTime, String)>>,
    /// Requests without an answer.
    running: AtomicUsize,
}

impl<S, K, R, T, E, A, C, B> fmt::Debug for AgentQueries<S, K, R, T, E, A, C, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentQueries").finish_non_exhaustive()
    }
}

/// How far a query has got. It outlives a query that the agent gives up.
#[derive(Default)]
struct Reached(Mutex<Option<OnServer>>);

struct OnServer {
    connection: String,
    is_unasked: bool,
}

/// The log has to tell what the user may not have seen. The question can have been open when the
/// user allowed the agent to read on.
const NOT_APPROVED: &str = "you did not approve this query itself, because you allowed the agent \
                            to read here without asking";

impl Reached {
    /// From now on the query can be on the server of this connection.
    fn server(&self, connection: &str, is_unasked: bool) {
        let mut reached = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *reached = Some(OnServer {
            connection: connection.to_owned(),
            is_unasked,
        });
    }

    fn into_inner(self) -> Option<OnServer> {
        self.0.into_inner().unwrap_or_else(PoisonError::into_inner)
    }

    /// Without this the log would look as if nothing had ever run.
    fn add_to_cancelled(self, reply: Reply, environment: Environment) -> Reply {
        let Some(reached) = self.into_inner() else {
            return reply;
        };
        let running = "it was running when the agent gave up";
        let note = match environment {
            Environment::Prod if reached.is_unasked => format!("{running}; {NOT_APPROVED}"),
            Environment::Prod => format!("you had approved it, and {running}"),
            Environment::Local => running.to_owned(),
        };
        reply.on(&reached.connection).with_note(note)
    }

    fn add_to(self, mut reply: Reply, environment: Environment) -> Reply {
        let is_unasked = self.into_inner().is_some_and(|reached| reached.is_unasked);
        if environment == Environment::Local || !is_unasked {
            return reply;
        }
        let note = match reply.note.take() {
            Some(note) => format!("{note}; {NOT_APPROVED}"),
            None => NOT_APPROVED.to_owned(),
        };
        reply.with_note(note)
    }
}

/// Counts a request until its answer is in the log, also when it is dropped.
struct Running<'a>(&'a AtomicUsize);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl<S, K, R, T, E, A, C, B> AgentQueries<S, K, R, T, E, A, C, B>
where
    S: ConnectionStore + CatalogStore + SettingsStore + ActivityLog + Clone + Send + Sync + 'static,
    K: SecretStore + Clone + Send + Sync + 'static,
    R: RightsReader + Clone + Send + Sync + 'static,
    T: Tunnels + Clone + Send + Sync + 'static,
    E: ReadExecutor + Sync,
    A: ApprovalDesk + Sync,
    C: Clock + Sync,
    B: Background + Sync,
{
    pub fn new(
        connections: Connections<S, K, R, T>,
        executor: E,
        approvals: A,
        clock: C,
        background: B,
        masking: Arc<MaskingState>,
    ) -> Self {
        Self {
            connections,
            executor,
            approvals,
            clock,
            background,
            masking,
            rechecks: Rechecks::default(),
            last_recheck: Mutex::default(),
            refusals: Mutex::default(),
            running: AtomicUsize::new(0),
        }
    }

    /// Whether some request has no answer yet.
    pub fn is_busy(&self) -> bool {
        self.running.load(Ordering::SeqCst) > 0
    }

    /// Answers a request. `cancelled` ends when nobody waits for the answer any more.
    ///
    /// Nothing happens without an entry in the log, and nothing is answered that is not in it.
    pub async fn handle(
        &self,
        request: AgentRequest,
        cancelled: impl Future<Output = ()> + Send,
    ) -> AgentAnswer {
        self.running.fetch_add(1, Ordering::SeqCst);
        let _running = Running(&self.running);
        let started = Instant::now();
        let since = self.clock.now().duration_since(UNIX_EPOCH);
        let too_long = beginning_of_too_long(&request.question);
        let entry = NewEntry {
            at: millis(since.unwrap_or_default()),
            agent: request.agent.chars().take(MAX_AGENT_NAME).collect(),
            environment: request.environment,
            question: match &too_long {
                Some(beginning) => beginning.clone(),
                None => request.question.clone(),
            },
        };
        let store = &self.connections.store;
        let id = match store.open_entry(&entry).await {
            Ok(id) => id,
            Err(error) => return no_log(&error),
        };
        tracing::info!(entry = id.0, environment = ?entry.environment, "request of an agent");

        let reached = Reached::default();
        let answered = async {
            if too_long.is_some() {
                let text = "Not allowed: the statement or name is too long. A statement may have \
                            32 KB.";
                return Reply::refused(AgentOutcome::Refused, text);
            }
            self.reply(request.id, &entry, id, &reached).await
        };
        // Asked first: nothing may start for an agent that has already given up.
        let reply = match race(cancelled, answered).await {
            First::Left(()) => {
                let reply = Reply::refused(AgentOutcome::Cancelled, "The request was cancelled.");
                reached.add_to_cancelled(reply, entry.environment)
            }
            First::Right(reply) => reached.add_to(reply, entry.environment),
        };
        let completion = Completion {
            took_ms: millis(started.elapsed()),
            outcome: reply.outcome,
            connection: reply.connection,
            rows: reply.rows,
            is_unmasked: reply.is_unmasked,
            note: reply.note,
        };
        if let Err(error) = store.complete_entry(id, &completion, &reply.text).await {
            return no_log(&error);
        }
        tracing::info!(entry = id.0, outcome = ?reply.outcome, took = ?started.elapsed(), "agent answered");
        AgentAnswer {
            text: reply.text,
            is_refusal: reply.outcome != AgentOutcome::Answered,
        }
    }

    async fn reply(
        &self,
        agent: AgentId,
        entry: &NewEntry,
        id: EntryId,
        reached: &Reached,
    ) -> Reply {
        let environment = entry.environment;
        match &entry.question {
            Question::Query { sql } => {
                let reply = self.query(agent, entry, id, sql, reached).await;
                reply.unwrap_or_else(|refusal| refusal)
            }
            Question::ListTables { database } => {
                match plan::available(&self.connections.store, environment).await {
                    Ok(profiles) => {
                        schema::list_tables(&profiles, environment, database.as_deref())
                    }
                    Err(error) => storage_failed(&error),
                }
            }
            Question::DescribeTable { database, table } => {
                let store = &self.connections.store;
                let profiles = plan::available(store, environment).await;
                match (profiles, store.masking_rules().await) {
                    (Ok(profiles), Ok(rules)) => schema::describe_table(
                        &profiles,
                        environment,
                        database.as_deref(),
                        table,
                        &rules,
                    ),
                    (Err(error), _) | (_, Err(error)) => storage_failed(&error),
                }
            }
        }
    }

    /// The error side holds a refusal, so `?` ends the request at any step.
    async fn query(
        &self,
        agent: AgentId,
        entry: &NewEntry,
        id: EntryId,
        sql: &str,
        reached: &Reached,
    ) -> Result<Reply, Reply> {
        let statement = ReadStatement::parse(sql).map_err(|error| {
            Reply::refused(AgentOutcome::Refused, format!("Not allowed: {error}."))
        })?;
        let plan = self.current_plan(&statement, entry.environment).await?;
        let name = plan.profile.connection.settings().name.clone();
        let cleared = self.clear(agent, entry, id, &statement, &plan).await;
        let (cleared, was_unmasked) = cleared.map_err(|reply| reply.on(&name))?;

        reached.server(&name, cleared.is_unasked());
        let read = self.run(agent, &cleared).await;
        let read = read.map_err(|reply| reply.on(&name))?;
        let rules = self.rules().await.map_err(|reply| reply.on(&name))?;
        // Real values go out only if masking was off when the question was asked and still is.
        let is_unmasked = was_unmasked && self.masking.off_for(self.clock.now()).is_some();
        if !is_unmasked && rules.are_evaded_by(&plan.analysis) {
            return Err(evaded().on(&name));
        }
        let masking = decide(
            &plan.analysis,
            &read.columns,
            &rules,
            statement.is_explain(),
        );
        let rows = read.rows.len();
        let masking = (!is_unmasked).then_some(&masking);
        let text = reply::table(read, masking, cleared.database()).map_err(|_| {
            Reply::refused(AgentOutcome::Failed, "The answer could not be written.").on(&name)
        })?;
        if text.len() > MAX_ANSWER {
            let text = "The answer is too long. Ask for fewer rows or columns.";
            return Err(Reply::refused(AgentOutcome::Failed, text).on(&name));
        }
        let mut reply = Reply::answered(text, Some(rows)).on(&name);
        reply.is_unmasked = is_unmasked;
        Ok(reply)
    }

    /// A plan that fits the server as it is now. After a change of its tables the masks would sit
    /// on the wrong columns, so the rights are read again and everything is planned anew.
    async fn current_plan(
        &self,
        statement: &ReadStatement,
        environment: Environment,
    ) -> Result<Plan, Reply> {
        let mut limit = pin!(self.clock.sleep(PREPARE_LIMIT));
        let plan = self.plan(statement, environment, limit.as_mut()).await?;
        let on = |reply: Reply| reply.on(&plan.profile.connection.settings().name);
        let connection = &plan.profile.connection;
        // The keyring can wait until somebody unlocks it.
        let comparing = async {
            let password = self.password(connection.id()).await?;
            let rights = &self.connections.rights;
            let standing = rights
                .compare(connection, &password, plan.read.shape())
                .await;
            standing.map_err(|error| not_read(error.into()))
        };
        let standing = match race(comparing, limit.as_mut()).await {
            First::Left(standing) => standing.map_err(on)?,
            First::Right(()) => return Err(on(not_prepared())),
        };
        match standing {
            Standing::Same => return Ok(plan),
            // `Local` runs without a question, so only the user can say that this server is it.
            Standing::OtherServer if environment == Environment::Local => {
                return Err(on(not_read(ReadError::OtherServer)));
            }
            Standing::OtherServer | Standing::Changed => {}
        }

        tracing::info!(connection = %connection.id(), "the tables have changed, reading the rights again");
        let recheck = self.read_rights_again(connection.id());
        match race(recheck.wait(), limit.as_mut()).await {
            First::Left(Ok(())) => self.plan(statement, environment, limit).await,
            First::Left(Err(reason)) => Err(on(changed_but_not_read(&reason))),
            First::Right(()) => Err(on(still_reading())),
        }
    }

    fn read_rights_again(&self, id: &ProfileId) -> Arc<Recheck> {
        let (clock, background) = (&self.clock, &self.background);
        self.rechecks
            .start(&self.connections, id, clock, background, RECHECK_PAUSE)
    }

    async fn password(&self, id: &ProfileId) -> Result<Secret, Reply> {
        let password = self.connections.secrets.password(id).await;
        let password = password.map_err(|error| cannot_connect().with_note(error.to_string()))?;
        password
            .ok_or_else(|| cannot_connect().with_note("there is no password for this connection"))
    }

    /// Chooses the connection and checks the statement against its structure. An unknown table can
    /// be newer than the last check.
    async fn plan(
        &self,
        statement: &ReadStatement,
        environment: Environment,
        mut limit: impl Future<Output = ()> + Unpin,
    ) -> Result<Plan, Reply> {
        let store = &self.connections.store;
        let mut is_first = true;
        loop {
            let profiles = plan::available(store, environment).await;
            let profiles = profiles.map_err(|error| storage_failed(&error))?;
            match plan::plan(statement, environment, &profiles) {
                Ok(plan) => return Ok(plan),
                Err(NoPlan::Refused(reply)) => return Err(reply),
                Err(NoPlan::UnknownTables(tables)) => {
                    let ids: Vec<_> = profiles.iter().map(|p| p.connection.id().clone()).collect();
                    if is_first && self.recheck(&ids, &mut limit).await {
                        is_first = false;
                        continue;
                    }
                    let mut text = format!(
                        "No available connection knows these tables: {}. List the tables to see \
                         which there are.",
                        plan::names(&tables)
                    );
                    if self.rechecks.are_running(&ids) {
                        text += " query-pass is still reading the structure again, so a new \
                                 table can take a minute to appear.";
                    }
                    return Err(Reply::refused(AgentOutcome::Refused, text));
                }
            }
        }
    }

    /// Reads the rights again, but not after every wrong name. Returns whether it was done in time.
    async fn recheck(&self, ids: &[ProfileId], limit: impl Future<Output = ()>) -> bool {
        {
            let now = self.clock.now();
            let mut last = self
                .last_recheck
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let is_recent = last.is_some_and(|last| {
                let passed = now.duration_since(last);
                passed.is_ok_and(|passed| passed < RECHECK_PAUSE)
            });
            if is_recent {
                return false;
            }
            *last = Some(now);
        }
        tracing::info!("an agent named an unknown table, reading the rights again");
        let started: Vec<_> = ids.iter().map(|id| self.read_rights_again(id)).collect();
        let ended = async {
            for recheck in started {
                // One that failed changes nothing about the others.
                let _ = recheck.wait().await;
            }
        };
        matches!(race(ended, limit).await, First::Left(()))
    }

    /// Clears the statement for its server. On `Prod` the user decides, now or with a permit
    /// that still holds. Also returns whether masking was off at that moment.
    async fn clear(
        &self,
        agent: AgentId,
        entry: &NewEntry,
        id: EntryId,
        statement: &ReadStatement,
        plan: &Plan,
    ) -> Result<(ClearedRead, bool), Reply> {
        let is_unmasked = self.masking.off_for(self.clock.now()).is_some();
        let rules = self.rules().await?;
        if !is_unmasked && rules.are_evaded_by(&plan.analysis) {
            return Err(evaded());
        }
        if entry.environment == Environment::Local {
            let cleared = ClearedRead::local(&plan.profile, plan.read.clone());
            let cleared = cleared.map_err(not_cleared)?;
            return Ok((cleared, is_unmasked));
        }
        self.refuse_refused(id, statement.sql())?;

        let question = ApprovalQuestion {
            agent: entry.agent.clone(),
            agent_id: agent,
            request: ApprovalRequest::new(&plan.profile, plan.read.clone()),
            is_unmasked,
            touches_masked: rules.touches_masked(&plan.analysis),
        };
        let approval = self.approvals.ask(id, &question).await;
        tracing::info!(entry = id.0, ?approval, "approval answered");
        match approval {
            Approval::Refused => self.remember_refusal(statement.sql()),
            // The same text can have waited next to the one that the user refused.
            Approval::AllowedBefore => self.refuse_refused(id, statement.sql())?,
            _ => {}
        }
        let cleared = ClearedRead::after_approval(question.request, approval);
        let cleared = cleared.map_err(not_cleared)?;

        // Two minutes are long enough to change a connection, a rule or the known structure. What
        // runs must be what was shown.
        let profiles = plan::available(&self.connections.store, entry.environment).await;
        let profiles = profiles.map_err(|error| storage_failed(&error))?;
        let newer = plan::plan(statement, entry.environment, &profiles);
        match newer {
            Ok(newer) if plan.is_same(&newer) => Ok((cleared, is_unmasked)),
            _ => Err(Reply::refused(
                AgentOutcome::Refused,
                "The connection or the known structure has changed while the user was asked. Ask \
                 again.",
            )),
        }
    }

    fn refuse_refused(&self, id: EntryId, sql: &str) -> Result<(), Reply> {
        if !self.was_refused(sql) {
            return Ok(());
        }
        tracing::info!(entry = id.0, "the user has refused this query already");
        let text = "The user has refused this query a short time ago. Do not repeat it, also not in \
                    other words. Ask the user how to go on.";
        Err(Reply::refused(AgentOutcome::Refused, text)
            .with_note("you refused the same query less than 10 minutes ago"))
    }

    /// The name of an agent proves nothing, so a refusal counts for all of them.
    fn was_refused(&self, sql: &str) -> bool {
        let now = self.clock.now();
        let mut refusals = self.refusals.lock().unwrap_or_else(PoisonError::into_inner);
        refusals.retain(|(at, _)| {
            let passed = now.duration_since(*at);
            passed.is_ok_and(|passed| passed < REFUSAL_LASTS)
        });
        refusals.iter().any(|(_, refused)| refused == sql.trim())
    }

    fn remember_refusal(&self, sql: &str) {
        let mut refusals = self.refusals.lock().unwrap_or_else(PoisonError::into_inner);
        refusals.push((self.clock.now(), sql.trim().to_owned()));
    }

    async fn run(&self, agent: AgentId, cleared: &ClearedRead) -> Result<ReadRows, Reply> {
        let id = cleared.connection().id();
        let working = async {
            let password = self.password(id).await?;
            let read = self.executor.read(agent, cleared, &password).await;
            read.map_err(not_read)
        };
        match race(working, self.clock.sleep(ANSWER_LIMIT)).await {
            First::Left(read) => read,
            First::Right(()) => Err(not_read(ReadError::TooSlow {
                may_still_run: true,
            })),
        }
    }

    async fn rules(&self) -> Result<Rules, Reply> {
        let rules = self.connections.store.masking_rules().await;
        rules.map_err(|error| storage_failed(&error))
    }
}

/// The beginning of a question that is too long, with its length. `None` for all others.
fn beginning_of_too_long(question: &Question) -> Option<Question> {
    let cut = |text: &String| {
        let start: String = text.chars().take(KEPT_OF_TOO_LONG).collect();
        if start.len() == text.len() {
            return start;
        }
        format!("{start}… ({} bytes in all)", text.len())
    };
    // Names of MySQL have 64 characters.
    let is_name_too_long = |name: &String| name.len() > KEPT_OF_TOO_LONG;
    match question {
        Question::Query { sql } => {
            (sql.len() > ReadStatement::MAX_TEXT).then(|| Question::Query { sql: cut(sql) })
        }
        Question::ListTables { database } => {
            let is_too_long = database.as_ref().is_some_and(is_name_too_long);
            is_too_long.then(|| Question::ListTables {
                database: database.as_ref().map(cut),
            })
        }
        Question::DescribeTable { database, table } => {
            let is_too_long =
                is_name_too_long(table) || database.as_ref().is_some_and(is_name_too_long);
            is_too_long.then(|| Question::DescribeTable {
                database: database.as_ref().map(cut),
                table: cut(table),
            })
        }
    }
}

/// How the environments are called in texts.
fn name(environment: Environment) -> &'static str {
    match environment {
        Environment::Prod => "Prod",
        Environment::Local => "Local",
    }
}

fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

fn no_log(error: &StoreError) -> AgentAnswer {
    tracing::error!(%error, "the activity log is unavailable");
    AgentAnswer {
        text: "The activity log is unavailable, so nothing is answered.".to_owned(),
        is_refusal: true,
    }
}

fn storage_failed(error: &StoreError) -> Reply {
    let text = "The app cannot read its own settings.";
    Reply::refused(AgentOutcome::Failed, text).with_note(error.to_string())
}

fn not_cleared(error: ClearanceError) -> Reply {
    let outcome = match error {
        ClearanceError::RefusedByUser => AgentOutcome::RefusedByUser,
        ClearanceError::NoAnswer => AgentOutcome::Expired,
        ClearanceError::ApprovalRequired
        | ClearanceError::NotAsked
        | ClearanceError::TooManyWaiting => AgentOutcome::Refused,
    };
    let text = match error {
        ClearanceError::ApprovalRequired => "This server needs the user's approval.",
        ClearanceError::RefusedByUser => {
            "The user has refused this query. Do not repeat it, also not in other words. Ask the \
             user how to go on."
        }
        ClearanceError::NoAnswer => {
            "The user did not answer within 2 minutes. Ask the user before you try again."
        }
        ClearanceError::NotAsked => "The user could not be asked, so nothing has run.",
        ClearanceError::TooManyWaiting => {
            "Too many queries wait for the user already, so this one was not shown and has not \
             run. Wait for the answers to the others first."
        }
    };
    Reply::refused(outcome, text)
}

fn evaded() -> Reply {
    let text = "Not allowed: the query uses a masked column in a way that could reveal its values. \
                In conditions, groups, counts and the order of rows, compare a masked column only \
                with a value written in the query, or with = or <> to a column that is masked in \
                the same way. Of all functions only LOWER, UPPER, TRIM, COALESCE and IFNULL may \
                change it there. describe_table shows which columns are masked.";
    Reply::refused(AgentOutcome::Refused, text)
}

/// Reading the structure takes longer than an agent can wait. It goes on without it.
fn still_reading() -> Reply {
    let text = "The tables or views behind this query have changed on the server, so nothing has \
                run. query-pass is reading them again, and this server needs longer. Ask again in \
                a minute.";
    Reply::refused(AgentOutcome::Refused, text)
        .with_note("the tables have changed, and the app was still reading them again")
}

fn changed_but_not_read(reason: &str) -> Reply {
    let text = "The tables or views behind this query have changed on the server, and query-pass \
                could not read them again, so nothing has run. Do not repeat the query. Ask the \
                user to check this connection in query-pass.";
    Reply::refused(AgentOutcome::Failed, text).with_note(format!(
        "the tables have changed and could not be read again: {reason}. Check the connection"
    ))
}

fn changed() -> Reply {
    let text = "The tables or views behind this query have changed on the server, so nothing has \
                run. Ask again.";
    Reply::refused(AgentOutcome::Refused, text)
}

fn not_prepared() -> Reply {
    cannot_connect().with_note(
        "neither the keyring nor the server answered in time. Is the keyring of the desktop \
         locked?",
    )
}

/// The reason can name hosts and logins, so only the user gets it.
fn cannot_connect() -> Reply {
    let text = "The app cannot connect to the server. The user can see the reason in query-pass.";
    Reply::refused(AgentOutcome::Failed, text)
}

fn not_read(error: ReadError) -> Reply {
    let failed = |text: String| Reply::refused(AgentOutcome::Failed, text);
    match error {
        ReadError::Connect(ConnectError::Server { code, message }) => {
            cannot_connect().with_note(format!("MySQL error {code}: {message}"))
        }
        ReadError::Connect(error) => cannot_connect().with_note(error.to_string()),
        ReadError::OtherServer => cannot_connect()
            .with_note("another server answers at the address of this connection: check it again"),
        ReadError::Changed => changed(),
        ReadError::Server { code, message } => failed(error_text(code, &message)),
        ReadError::Busy => failed(
            "Too many queries of agents are running already: at most 2 of one agent and 4 of all. \
             Try again when one of them has ended."
                .to_owned(),
        ),
        ReadError::TooManyColumns => failed(
            "The result has more than 4096 columns. Name only the columns that you need."
                .to_owned(),
        ),
        ReadError::Lost => failed("The connection to the server was lost.".to_owned()),
        ReadError::TooSlow { may_still_run } => {
            let reply =
                failed("The query was stopped, because it took longer than 30 seconds.".to_owned());
            if may_still_run {
                reply.with_note("the server did not react, so the query may still run there")
            } else {
                reply
            }
        }
    }
}
