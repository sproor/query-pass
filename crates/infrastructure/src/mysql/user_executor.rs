use std::{
    collections::{HashMap, HashSet},
    pin::pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use mysql_async::{
    Error, LocalInfileError, QueryResult, Statement,
    prelude::{Protocol, Queryable},
};
use query_pass_domain::{
    ports::{
        Answer, ConnectError, ExecuteError, Page, RunAs, RunId, TunnelError, Tunnels, UserExecutor,
        UserStatement,
    },
    result::{Row, Value},
    statement::may_be_sent_as_text,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{sleep, timeout},
};

use super::{MySql, Session, cancel::Target, session::execute, values};

const PAGE_ROWS: usize = 1000;
/// Rows can be large. A page then ends earlier.
const PAGE_BYTES: usize = 32 * 1024 * 1024;
const OPEN_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long a statement may take to stop before its connection is cut.
const STOP_LIMIT: Duration = Duration::from_secs(10);
/// Longer than [`OPEN_LIMIT`]: by default the server leaves after a minute without a reader.
const WRITE_LIMIT_SECONDS: u32 = 400;
const INTERRUPTED: u16 = 1317;
/// `This command is not supported in the prepared statement protocol yet`.
const NOT_PREPARABLE: u16 = 1295;

/// Runs the user's statements, each in a task and with a connection of its own.
#[derive(Debug, Clone)]
pub struct UserQueries<T> {
    mysql: MySql<T>,
    runs: Arc<Mutex<Runs>>,
}

#[derive(Debug, Default)]
struct Runs {
    open: HashMap<RunId, Handle>,
    /// Stopped by the user before they came here, for example while the keyring was locked.
    stopped_early: HashSet<RunId>,
}

type MoreRequest = oneshot::Sender<Result<Page, ExecuteError>>;

#[derive(Debug, Clone)]
struct Handle {
    stop: watch::Sender<bool>,
    more: mpsc::Sender<MoreRequest>,
}

impl<T> UserQueries<T> {
    pub fn new(mysql: MySql<T>) -> Self {
        Self {
            mysql,
            runs: Arc::default(),
        }
    }

    /// Stops everything. For the end of the app.
    pub fn stop_all(&self) {
        for handle in lock(&self.runs).open.values() {
            handle.stop.send_replace(true);
        }
    }

    /// Whether a statement is running or a result is open.
    pub fn is_busy(&self) -> bool {
        !lock(&self.runs).open.is_empty()
    }
}

fn lock(runs: &Mutex<Runs>) -> MutexGuard<'_, Runs> {
    runs.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<T: Tunnels + Clone + Send + Sync + 'static> UserExecutor for UserQueries<T> {
    async fn run(&self, run: &RunId, statement: UserStatement) -> Result<Answer, ExecuteError> {
        let (stop, stopped) = watch::channel(false);
        let (more, more_requests) = mpsc::channel(1);
        {
            let mut runs = lock(&self.runs);
            if runs.stopped_early.remove(run) {
                return Err(ExecuteError::Stopped);
            }
            runs.open.insert(run.clone(), Handle { stop, more });
        }
        let (answer, answered) = oneshot::channel();
        let task = Task {
            mysql: self.mysql.clone(),
            statement,
            stopped,
            more_requests,
            started: Instant::now(),
        };
        let place = Place {
            runs: Arc::clone(&self.runs),
            run: run.clone(),
        };
        tokio::spawn(async move {
            // Dropped at the very end, also when something panics.
            let _place = place;
            task.run(answer).await;
        });
        answered.await.unwrap_or(Err(ExecuteError::Unknown))
    }

    async fn more(&self, run: &RunId) -> Result<Page, ExecuteError> {
        let handle = lock(&self.runs).open.get(run).cloned();
        let more = handle.ok_or(ExecuteError::Closed)?.more;
        let (page, answered) = oneshot::channel();
        let sent = more.send(page).await;
        sent.map_err(|_| ExecuteError::Closed)?;
        answered.await.unwrap_or(Err(ExecuteError::Closed))
    }

    fn stop(&self, run: &RunId) {
        let mut runs = lock(&self.runs);
        match runs.open.get(run) {
            Some(handle) => {
                handle.stop.send_replace(true);
            }
            None => {
                runs.stopped_early.insert(run.clone());
            }
        }
    }

    fn close(&self, run: &RunId) {
        if let Some(handle) = lock(&self.runs).open.get(run) {
            handle.stop.send_replace(true);
        }
    }
}

/// Removes a finished run from the list.
struct Place {
    runs: Arc<Mutex<Runs>>,
    run: RunId,
}

impl Drop for Place {
    fn drop(&mut self) {
        lock(&self.runs).open.remove(&self.run);
    }
}

struct Task<T> {
    mysql: MySql<T>,
    statement: UserStatement,
    stopped: watch::Receiver<bool>,
    more_requests: mpsc::Receiver<MoreRequest>,
    started: Instant,
}

impl<T: Tunnels + Clone + Send + Sync + 'static> Task<T> {
    async fn run(mut self, answer: oneshot::Sender<Result<Answer, ExecuteError>>) {
        let mut session = tokio::select! {
            opened = self.open() => match opened {
                Ok(session) => session,
                Err(error) => return self.answer(answer, Err(error.into())),
            },
            // Nothing was sent yet.
            () = stopped(self.stopped.clone()) => {
                return self.answer(answer, Err(ExecuteError::Stopped));
            }
        };
        let target = Target {
            connection: self.statement.connection.clone(),
            password: self.statement.password.clone(),
            thread: session.conn.id(),
        };

        let prepared = self.prepare(&mut session).await;
        let is_clean = match (prepared, self.statement.run_as) {
            (Err(error), _) => {
                let is_clean = !matches!(error, ExecuteError::Stopped | ExecuteError::Connect(_));
                self.answer(answer, Err(error));
                is_clean
            }
            (Ok(Some(prepared)), RunAs::Read | RunAs::PlanOfChange | RunAs::UnprovenRead) => {
                self.read(&mut session, &target, &prepared, answer).await
            }
            (Ok(prepared), _) => self.change(&mut session, &target, prepared, answer).await,
        };
        if is_clean {
            session.close().await;
        } else {
            session.cut();
        }
    }

    async fn open(&self) -> Result<Session, ConnectError> {
        let opened = self.open_once().await;
        let error = match opened {
            Ok(session) => return Ok(session),
            Err(error) => error,
        };
        let is_lost = matches!(
            error,
            ConnectError::Lost(_)
                | ConnectError::Unreachable(_)
                | ConnectError::Tunnel(TunnelError::Ended(_))
        );
        if !self.statement.run_as.is_harmless() || !is_lost {
            return Err(error);
        }
        tracing::info!(connection = %self.statement.connection.id(), "connecting once more");
        self.open_once().await
    }

    async fn open_once(&self) -> Result<Session, ConnectError> {
        let UserStatement {
            connection,
            password,
            database,
            ..
        } = &self.statement;
        let opened = self.mysql.open(connection, password, database.as_deref());
        let mut session = opened.await?;
        let limit = format!("SET SESSION net_write_timeout = {WRITE_LIMIT_SECONDS}");
        execute(&mut session.conn, &limit).await?;
        // A view can call a function that changes data, and the app may not know it.
        match self.statement.run_as {
            RunAs::Read => {
                execute(&mut session.conn, "SET SESSION TRANSACTION READ ONLY").await?;
                execute(&mut session.conn, "START TRANSACTION READ ONLY").await?;
            }
            RunAs::PlanOfChange => execute(&mut session.conn, "START TRANSACTION").await?,
            RunAs::UnprovenRead | RunAs::Change => {}
        }
        Ok(session)
    }

    /// Lets the server read the statement without running it. It refuses a text with a second
    /// statement here, whatever the app makes of the text.
    ///
    /// `None` if the statement must be sent as text, where the server would run several. It says
    /// so only when it has read the whole text as one statement.
    async fn prepare(&self, session: &mut Session) -> Result<Option<Statement>, ExecuteError> {
        let sql = self.statement.sql.as_str();
        let prepared = tokio::select! {
            prepared = session.conn.prep(sql) => prepared,
            () = stopped(self.stopped.clone()) => return Err(ExecuteError::Stopped),
        };
        match prepared {
            Ok(statement) if statement.num_params() > 0 => Err(ExecuteError::Placeholder),
            Ok(statement) => Ok(Some(statement)),
            Err(Error::Server(error)) if error.code == NOT_PREPARABLE => {
                may_be_sent_as_text(sql)?;
                Ok(None)
            }
            Err(Error::Server(error)) => Err(ExecuteError::Server {
                code: error.code,
                message: error.message,
            }),
            Err(_) => Err(ConnectError::Lost("before the statement ran".to_owned()).into()),
        }
    }

    /// Runs the statement to its end before it answers: a procedure that waits for the reader of
    /// its rows would leave its work half done.
    async fn change(
        &self,
        session: &mut Session,
        target: &Target,
        prepared: Option<Statement>,
        answer: oneshot::Sender<Result<Answer, ExecuteError>>,
    ) -> bool {
        let working = async {
            match &prepared {
                Some(prepared) => {
                    let mut result = session.conn.exec_iter(prepared, ()).await?;
                    read_to_the_end(&mut result).await
                }
                None => {
                    let sql = self.statement.sql.as_str();
                    let mut result = session.conn.query_iter(sql).await?;
                    read_to_the_end(&mut result).await
                }
            }
        };
        let ended = self.unless_stopped(target, working).await;
        let is_clean = !matches!(ended, Err(ExecuteError::Unknown));
        self.answer(answer, ended);
        is_clean
    }

    /// Returns `false` if the connection must be cut.
    async fn read(
        &mut self,
        session: &mut Session,
        target: &Target,
        prepared: &Statement,
        answer: oneshot::Sender<Result<Answer, ExecuteError>>,
    ) -> bool {
        let starting = async {
            let mut result = session.conn.exec_iter(prepared, ()).await?;
            let columns: Vec<_> = result.columns_ref().iter().map(values::column).collect();
            let mut rows = Rows::default();
            let page = rows.page(&mut result).await?;
            Ok((result, columns, rows, page))
        };
        let (mut result, columns, mut rows, page) =
            match self.unless_stopped(target, starting).await {
                Ok(started) => started,
                Err(error) => {
                    let is_clean = matches!(error, ExecuteError::Server { .. });
                    self.answer(answer, Err(error));
                    return is_clean;
                }
            };

        let mut has_more = page.has_more;
        let first = if columns.is_empty() {
            Answer::Done {
                affected: result.affected_rows(),
                info: result.info().into_owned(),
            }
        } else {
            Answer::Rows {
                columns,
                page,
                left_out: false,
            }
        };
        self.answer(answer, Ok(first));

        while has_more {
            let request = tokio::select! {
                request = self.more_requests.recv() => request,
                () = stopped(self.stopped.clone()) => None,
                () = sleep(OPEN_LIMIT) => None,
            };
            let Some(request) = request else {
                break;
            };
            let page = self.unless_stopped(target, rows.page(&mut result)).await;
            has_more = page.as_ref().is_ok_and(|page| page.has_more);
            let is_broken = page.is_err();
            // The window may be gone.
            let _ = request.send(page);
            if is_broken {
                return false;
            }
        }
        if !has_more {
            return result.drop_result().await.is_ok();
        }

        tracing::debug!(connection = %target.connection.id(), "open result closed");
        self.end(target, result.drop_result()).await.is_some()
    }

    /// Does the work. When the user stops it, the server is asked to stop as well, and what the
    /// server then says is the answer: a change may be done just before.
    async fn unless_stopped<R>(
        &self,
        target: &Target,
        work: impl Future<Output = Result<R, Error>>,
    ) -> Result<R, ExecuteError> {
        if *self.stopped.borrow() {
            return Err(ExecuteError::Stopped);
        }
        let mut work = pin!(work);
        let ended = tokio::select! {
            ended = &mut work => return ended.map_err(|error| self.explain(&error)),
            () = stopped(self.stopped.clone()) => self.end(target, work).await,
        };
        let is_change = !self.statement.run_as.is_harmless();
        match ended {
            Some(Ok(done)) => Ok(done),
            Some(Err(Error::Server(error))) if error.code == INTERRUPTED => {
                Err(ExecuteError::Stopped)
            }
            Some(Err(error)) if is_change => Err(self.explain(&error)),
            None if is_change => Err(ExecuteError::Unknown),
            Some(Err(_)) | None => Err(ExecuteError::Stopped),
        }
    }

    /// Waits for the end of the work while the server is told to stop it. `None` if it does not
    /// stop in time.
    async fn end<R>(&self, target: &Target, work: impl Future<Output = R>) -> Option<R> {
        let ended = timeout(STOP_LIMIT, async {
            tokio::select! {
                ended = work => ended,
                () = self.mysql.keep_killing(target) => std::future::pending().await,
            }
        });
        match ended.await {
            Ok(ended) => Some(ended),
            Err(_) => {
                self.mysql.kill_connection(target).await;
                None
            }
        }
    }

    fn explain(&self, error: &Error) -> ExecuteError {
        match error {
            Error::Server(error) => ExecuteError::Server {
                code: error.code,
                message: error.message.clone(),
            },
            Error::Other(other) if other.is::<LocalInfileError>() => ExecuteError::LocalFile,
            _ if self.statement.run_as.is_harmless() => ExecuteError::Lost,
            _ => ExecuteError::Unknown,
        }
    }

    fn answer(
        &self,
        to: oneshot::Sender<Result<Answer, ExecuteError>>,
        answer: Result<Answer, ExecuteError>,
    ) {
        let took = self.started.elapsed();
        let id = self.statement.connection.id();
        let kind = self.statement.run_as;
        match &answer {
            Ok(Answer::Rows { page, .. }) => {
                tracing::info!(connection = %id, ?kind, rows = page.rows.len(), ?took, "statement done");
            }
            Ok(Answer::Done { affected, .. }) => {
                tracing::info!(connection = %id, ?kind, affected, ?took, "statement done");
            }
            Err(error) => {
                // The text of the server can hold values from the table.
                let reason = match error {
                    ExecuteError::Server { code, .. } => format!("MySQL error {code}"),
                    ExecuteError::Connect(_) => "not connected".to_owned(),
                    other => format!("{other:?}"),
                };
                tracing::warn!(connection = %id, ?kind, reason, ?took, "statement failed");
            }
        }
        // The window may be gone.
        let _ = to.send(answer);
    }
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    // An error means that nobody can stop it any more.
    if stop.wait_for(|stopped| *stopped).await.is_err() {
        std::future::pending().await
    }
}

/// Reads one row ahead, so it is known whether there are more.
#[derive(Default)]
struct Rows {
    next: Option<Row>,
}

impl Rows {
    async fn page<P: Protocol>(
        &mut self,
        result: &mut QueryResult<'_, '_, P>,
    ) -> Result<Page, Error> {
        let mut rows = Vec::new();
        let mut bytes = 0;
        if let Some(row) = self.next.take() {
            bytes += size(&row);
            rows.push(row);
        }
        while let Some(row) = result.next().await? {
            let row = values::row(row);
            if rows.len() == PAGE_ROWS || bytes >= PAGE_BYTES {
                self.next = Some(row);
                break;
            }
            bytes += size(&row);
            rows.push(row);
        }
        Ok(Page {
            has_more: self.next.is_some(),
            rows,
        })
    }
}

fn size(row: &Row) -> usize {
    let texts = row.iter().map(|value| match value {
        Value::Null => 0,
        Value::Text(text) => text.len(),
    });
    texts.sum()
}

/// Keeps the first page of the first result that has rows.
async fn read_to_the_end<P: Protocol>(
    result: &mut QueryResult<'_, '_, P>,
) -> Result<Answer, Error> {
    let mut first = None;
    let mut left_out = false;
    // A procedure can send several results. Each of them has its own columns.
    while !result.is_empty() {
        let columns = result.columns_ref();
        if columns.is_empty() || first.is_some() {
            left_out |= !columns.is_empty();
            while result.next().await?.is_some() {}
            continue;
        }
        let columns = columns.iter().map(values::column).collect();
        let mut page = Rows::default().page(result).await?;
        if page.has_more {
            left_out = true;
            page.has_more = false;
            while result.next().await?.is_some() {}
        }
        first = Some((columns, page));
    }
    // An error of a later result does not come by itself: the driver keeps it for the next call.
    while result.next().await?.is_some() {}
    Ok(match first {
        Some((columns, page)) => Answer::Rows {
            columns,
            page,
            left_out,
        },
        None => Answer::Done {
            affected: result.affected_rows(),
            info: result.info().into_owned(),
        },
    })
}
