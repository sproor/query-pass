use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use mysql_async::{Error, QueryResult, prelude::Queryable};
use query_pass_domain::{
    activity::AgentId,
    ports::{ReadError, ReadExecutor, ReadRows, Standing, Tunnels},
    profile::{Connection, Secret},
    result::{Row, Value},
    statement::{ClearedRead, Shape},
};
use tokio::{
    sync::{AcquireError, OwnedSemaphorePermit, Semaphore, oneshot},
    time::{Instant, sleep, sleep_until, timeout_at},
};

use super::{MySql, Session, cancel::Target, rights::compare, session::execute, values};

const MAX_ROWS: usize = 500;
const MAX_BYTES: usize = 1024 * 1024;
/// What every value costs besides its text. Without it millions of empty values would fit.
const CELL_COST: usize = 16;
const MAX_COLUMNS: usize = 4096;
/// Queries of agents that may be on servers at the same time. One that does not stop keeps its
/// place, so stuck queries cannot pile up.
const MAX_AT_ONCE: usize = 4;
/// `Local`, or allowed by a permit. The rest is kept for reads that the user has just approved.
const MAX_UNASKED: usize = 3;
const MAX_PER_AGENT: usize = 2;
const INTERRUPTED: u16 = 1317;
const TIME_LIMIT_REACHED: u16 = 3024;

/// All of them are counted from the start, so an answer comes within 30 seconds.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// How long a read waits for a free place.
    place: Duration,
    /// Then the server is told to stop.
    stop: Duration,
    /// Then the connection is cut.
    cut: Duration,
    /// How long a statement that does not stop keeps its place at most.
    stuck: Duration,
}

const LIMITS: Limits = Limits {
    place: Duration::from_secs(5),
    stop: Duration::from_secs(27),
    cut: Duration::from_secs(29),
    stuck: Duration::from_secs(10 * 60),
};
const STUCK_CHECK: Duration = Duration::from_secs(2);

/// Runs the reads of agents in read-only sessions, each with a connection of its own.
#[derive(Debug, Clone)]
pub struct AgentReads<T> {
    mysql: MySql<T>,
    places: Places,
    limits: Limits,
}

/// Who may have how many reads on servers at the same time.
#[derive(Debug, Clone)]
struct Places {
    all: Arc<Semaphore>,
    unasked: Arc<Semaphore>,
    agents: Arc<Mutex<HashMap<AgentId, Arc<Semaphore>>>>,
}

type Place = Vec<OwnedSemaphorePermit>;

impl Places {
    fn new() -> Self {
        Self {
            all: Arc::new(Semaphore::new(MAX_AT_ONCE)),
            unasked: Arc::new(Semaphore::new(MAX_UNASKED)),
            agents: Arc::default(),
        }
    }

    fn of_agent(&self, agent: AgentId) -> Arc<Semaphore> {
        let mut agents = self.agents.lock().unwrap_or_else(PoisonError::into_inner);
        // A place that is taken holds on to it.
        agents.retain(|_, places| Arc::strong_count(places) > 1);
        let new = || Arc::new(Semaphore::new(MAX_PER_AGENT));
        Arc::clone(agents.entry(agent).or_insert_with(new))
    }

    /// Always in the same order, so two reads cannot wait for each other.
    async fn take(&self, agent: AgentId, is_unasked: bool) -> Result<Place, AcquireError> {
        let mut place = vec![self.of_agent(agent).acquire_owned().await?];
        if is_unasked {
            place.push(Arc::clone(&self.unasked).acquire_owned().await?);
        }
        place.push(Arc::clone(&self.all).acquire_owned().await?);
        Ok(place)
    }
}

impl<T> AgentReads<T> {
    pub fn new(mysql: MySql<T>) -> Self {
        Self {
            mysql,
            places: Places::new(),
            limits: LIMITS,
        }
    }

    /// Whether a query of an agent is on a server.
    pub fn is_busy(&self) -> bool {
        self.places.all.available_permits() < MAX_AT_ONCE
    }
}

/// Everything needed to run one statement. Only this module makes it, from a [`ClearedRead`].
#[derive(Debug, Clone)]
struct Order {
    connection: Connection,
    password: Secret,
    database: Option<String>,
    sql: String,
    /// What the tables must still look like, and on which server.
    shape: Shape,
    is_unasked: bool,
}

impl<T: Tunnels + Clone + Send + Sync + 'static> ReadExecutor for AgentReads<T> {
    async fn read(
        &self,
        agent: AgentId,
        read: &ClearedRead,
        password: &Secret,
    ) -> Result<ReadRows, ReadError> {
        let order = Order {
            connection: read.connection().clone(),
            password: password.clone(),
            database: read.database().map(str::to_owned),
            sql: read.sql().to_owned(),
            shape: read.shape().clone(),
            is_unasked: read.is_unasked(),
        };
        self.run(agent, order).await
    }
}

impl<T: Tunnels + Clone + Send + Sync + 'static> AgentReads<T> {
    async fn run(&self, agent: AgentId, order: Order) -> Result<ReadRows, ReadError> {
        let started = Instant::now();
        let place = self.places.take(agent, order.is_unasked);
        let place = timeout_at(started + self.limits.place, place).await;
        let Ok(Ok(place)) = place else {
            tracing::warn!("too many queries of agents at once");
            return Err(ReadError::Busy);
        };

        // In a task of its own, so it is cleaned up also when nobody waits any more.
        let (answer, answered) = oneshot::channel();
        let task = Task {
            mysql: self.mysql.clone(),
            limits: self.limits,
            order,
            started,
        };
        tokio::spawn(task.run(answer, place));
        answered.await.unwrap_or(Err(ReadError::Lost))
    }
}

struct Task<T> {
    mysql: MySql<T>,
    limits: Limits,
    order: Order,
    started: Instant,
}

type Answer = oneshot::Sender<Result<ReadRows, ReadError>>;

/// How the work with a server ended.
enum End {
    /// The connection is in order.
    Clean(Result<ReadRows, ReadError>),
    /// The connection must be cut.
    Broken(ReadError),
    /// The rows are there, but the server does not stop sending the rest.
    Stuck(Result<ReadRows, ReadError>),
}

impl<T: Tunnels + Clone + Send + Sync + 'static> Task<T> {
    async fn run(self, mut answer: Answer, place: Place) {
        let stop_at = self.started + self.limits.stop;
        let opened = tokio::select! {
            opened = timeout_at(stop_at, self.open()) => opened,
            () = answer.closed() => return,
        };
        let mut session = match opened {
            Ok(Ok(session)) => session,
            Ok(Err(error)) => return self.answer(answer, Err(error)),
            // Nothing was sent yet.
            Err(_) => {
                let error = ReadError::TooSlow {
                    may_still_run: false,
                };
                return self.answer(answer, Err(error));
            }
        };
        let target = Target {
            connection: self.order.connection.clone(),
            password: self.order.password.clone(),
            thread: session.conn.id(),
        };

        match self.work(&mut session, &target, &mut answer).await {
            End::Clean(result) => {
                self.answer(answer, result);
                // The read-only transaction ends with the connection.
                session.close().await;
            }
            End::Broken(error) => {
                self.answer(answer, Err(error));
                session.cut();
            }
            End::Stuck(result) => {
                self.answer(answer, result);
                session.cut();
                self.wait_until_gone(&target).await;
            }
        }
        drop(place);
    }

    async fn open(&self) -> Result<Session, ReadError> {
        let Order {
            connection,
            password,
            database,
            shape,
            ..
        } = &self.order;
        let mut session = self
            .mysql
            .open(connection, password, database.as_deref())
            .await?;
        let conn = &mut session.conn;

        let limit = self.limits.stop.as_millis();
        execute(conn, &format!("SET SESSION max_execution_time = {limit}")).await?;
        // By itself the server cuts at 1024 bytes. A mail address that is cut there would not be
        // recognised as one any more.
        let limit = format!("SET SESSION group_concat_max_len = {}", 2 * MAX_BYTES);
        execute(conn, &limit).await?;
        // The second statement alone does not stop `TRUNCATE`, `DROP` and others that commit by
        // themselves.
        execute(conn, "SET SESSION TRANSACTION READ ONLY").await?;
        // The snapshot is from before the comparison. A table that is rebuilt after it gives an
        // error instead of rows.
        let start = "START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY";
        execute(conn, start).await?;
        match compare(conn, shape).await? {
            Standing::Same => Ok(session),
            Standing::Changed => Err(ReadError::Changed),
            Standing::OtherServer => Err(ReadError::OtherServer),
        }
    }

    /// Runs the statement until it is done, the time is over or nobody waits for it.
    async fn work(&self, session: &mut Session, target: &Target, answer: &mut Answer) -> End {
        let stop_at = self.started + self.limits.stop;
        let cut_at = self.started + self.limits.cut;
        let sql = self.order.sql.as_str();

        let mut reading = Box::pin(async {
            // Prepared, so the server refuses a second statement.
            let mut result = session.conn.exec_iter(sql, ()).await?;
            let columns: Vec<_> = result.columns_ref().iter().map(values::column).collect();
            if columns.len() > MAX_COLUMNS {
                // Nothing of it is read. The caller stops the server.
                return Ok((None, result));
            }
            let (rows, truncated) = first_rows(&mut result).await?;
            let read = ReadRows {
                columns,
                rows,
                truncated,
            };
            Ok::<_, Error>((Some(read), result))
        });
        let ended = tokio::select! {
            ended = &mut reading => Some(ended),
            () = sleep_until(stop_at) => None,
            () = answer.closed() => None,
        };

        let Some(ended) = ended else {
            let ended = self.stop(target, reading, cut_at).await;
            return match ended {
                // Done in the last moment. The rows would come too late for the limits.
                Some(_) => End::Broken(ReadError::TooSlow {
                    may_still_run: false,
                }),
                None => End::Stuck(Err(ReadError::TooSlow {
                    may_still_run: true,
                })),
            };
        };
        match ended {
            Ok((None, result)) => {
                let ended = self.stop(target, result.drop_result(), cut_at).await;
                match ended {
                    Some(_) => End::Clean(Err(ReadError::TooManyColumns)),
                    None => End::Stuck(Err(ReadError::TooManyColumns)),
                }
            }
            Ok((Some(read), result)) if read.truncated => {
                // Otherwise the driver downloads the whole rest.
                let ended = self.stop(target, result.drop_result(), cut_at).await;
                match ended {
                    Some(_) => End::Clean(Ok(read)),
                    None => End::Stuck(Ok(read)),
                }
            }
            Ok((Some(read), _)) => End::Clean(Ok(read)),
            Err(Error::Server(error))
                if [INTERRUPTED, TIME_LIMIT_REACHED].contains(&error.code) =>
            {
                End::Clean(Err(ReadError::TooSlow {
                    may_still_run: false,
                }))
            }
            Err(Error::Server(error)) => End::Clean(Err(ReadError::Server {
                code: error.code,
                message: error.message,
            })),
            Err(_) => End::Broken(ReadError::Lost),
        }
    }

    /// Tells the server to stop and waits for the end of `work`. `None` if it does not come in
    /// time.
    async fn stop<R>(
        &self,
        target: &Target,
        work: impl Future<Output = R>,
        cut_at: Instant,
    ) -> Option<R> {
        // A read that is stopped early gets a moment, but not all of the time.
        let limit = self.limits.cut.saturating_sub(self.limits.stop);
        let cut_at = cut_at.min(Instant::now() + limit);
        let ended = timeout_at(cut_at, async {
            tokio::select! {
                ended = work => ended,
                () = self.mysql.keep_killing(target) => std::future::pending().await,
            }
        });
        ended.await.ok()
    }

    /// MySQL does not stop in the middle of a function. Until it is through, the statement keeps
    /// its place, so an agent cannot start one after the other.
    async fn wait_until_gone(&self, target: &Target) {
        let id = self.order.connection.id();
        tracing::warn!(connection = %id, "a query of an agent does not stop on the server");
        let given_up_at = Instant::now() + self.limits.stuck;
        self.mysql.kill_connection(target).await;
        while Instant::now() < given_up_at {
            if self.mysql.is_gone(target).await {
                tracing::info!(connection = %id, "the query of the agent has stopped");
                return;
            }
            sleep(STUCK_CHECK).await;
        }
    }

    fn answer(&self, to: Answer, answer: Result<ReadRows, ReadError>) {
        let id = self.order.connection.id();
        let took = self.started.elapsed();
        match &answer {
            Ok(read) => {
                let bytes: usize = read.rows.iter().map(size).sum();
                let (rows, truncated) = (read.rows.len(), read.truncated);
                tracing::info!(connection = %id, rows, bytes, truncated, ?took, "agent read done");
            }
            Err(error) => {
                // The text of the server can hold values from the table.
                let reason = match error {
                    ReadError::Server { code, .. } => format!("MySQL error {code}"),
                    ReadError::Connect(_) => "not connected".to_owned(),
                    other => format!("{other:?}"),
                };
                tracing::warn!(connection = %id, reason, ?took, "agent read failed");
            }
        }
        // The agent may have given up.
        let _ = to.send(answer);
    }
}

/// The rows within the limits, and whether there was more.
async fn first_rows<P: mysql_async::prelude::Protocol>(
    result: &mut QueryResult<'_, '_, P>,
) -> Result<(Vec<Row>, bool), Error> {
    let mut rows = Vec::new();
    let mut left = MAX_BYTES;
    while let Some(row) = result.next().await? {
        if rows.len() == MAX_ROWS {
            return Ok((rows, true));
        }
        let mut row = values::row(row);
        if size(&row) > left {
            // A cut value could end in the middle of an address and hide it from the masking, so
            // a value is there as a whole or not at all.
            if rows.is_empty() {
                leave_out_the_largest(&mut row);
                rows.push(row);
            }
            return Ok((rows, true));
        }
        left -= size(&row);
        rows.push(row);
    }
    Ok((rows, false))
}

fn leave_out_the_largest(row: &mut Row) {
    while size(row) > MAX_BYTES {
        let largest = row.iter_mut().max_by_key(|value| length(value));
        let Some(value) = largest else { return };
        *value = Value::Text(format!("<too long: {} bytes>", length(value)));
    }
}

fn length(value: &Value) -> usize {
    match value {
        Value::Null => 0,
        Value::Text(text) => text.len(),
    }
}

fn size(row: &Row) -> usize {
    row.iter().map(|value| CELL_COST + length(value)).sum()
}

#[cfg(test)]
#[path = "read_executor_tests.rs"]
mod tests;
