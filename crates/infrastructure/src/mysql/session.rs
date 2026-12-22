use std::{
    future::poll_fn,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::pin,
    task::Poll,
    time::Duration,
};

use mysql_async::{
    Conn, DriverError, Error, IoError, OptsBuilder, QueryResult, Value,
    prelude::{FromRow, Protocol, Queryable},
};
use query_pass_domain::{
    ports::{Address, ConnectError, Tunnels},
    profile::{Connection, Environment, Secret},
};
use tokio::time::{Instant, timeout, timeout_at};

use super::{MySql, tls};

const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// A lost network is noticed this way while a long statement runs.
const KEEPALIVE: Duration = Duration::from_secs(30);
const CLOSE_LIMIT: Duration = Duration::from_secs(5);
const ACCESS_DENIED: u16 = 1045;
/// The structure of a server with thousands of tables needs a part of it. Only a broken or
/// hostile server sends more.
const MAX_ANSWER: usize = 128 * 1024 * 1024;
/// What a value needs in memory besides its bytes.
const CELL_COST: usize = 32;
/// With these modes the server reads quotes, names or operators differently than the parser that
/// has checked the statement.
const REFUSED_MODES: [&str; 6] = [
    "ANSI",
    "ANSI_QUOTES",
    "HIGH_NOT_PRECEDENCE",
    "IGNORE_SPACE",
    "NO_BACKSLASH_ESCAPES",
    "PIPES_AS_CONCAT",
];

/// A prepared connection. The tunnel stays open as long as it exists.
#[derive(Debug)]
pub struct Session {
    pub conn: Conn,
    _address: Address,
}

impl Session {
    pub async fn close(self) {
        // The work is done, and the server closes its side in any case.
        if !matches!(
            timeout(CLOSE_LIMIT, self.conn.disconnect()).await,
            Ok(Ok(()))
        ) {
            tracing::debug!("connection was not closed cleanly");
        }
    }

    /// Closes the socket at once. The usual way first downloads the rest of an open result.
    pub fn cut(self) {
        // The driver says goodbye from a task. On a thread without a runtime it cannot.
        let cut = std::thread::Builder::new().spawn(move || drop(self));
        if let Err(error) = cut {
            tracing::warn!(%error, "connection was not cut");
        }
    }
}

impl<T: Tunnels + Sync> MySql<T> {
    /// Connects, activates the roles and cleans the SQL mode. `database` is the one that names
    /// without a database belong to.
    pub async fn open(
        &self,
        connection: &Connection,
        password: &Secret,
        database: Option<&str>,
    ) -> Result<Session, ConnectError> {
        let address = self.tunnels.address_for(connection).await?;
        let end = Instant::now() + CONNECT_LIMIT;
        let connecting = async {
            let settings = connection.settings();
            let options = OptsBuilder::default()
                .ip_or_hostname(address.host.clone())
                .tcp_port(address.port)
                .user(Some(settings.user.clone()))
                .pass(Some(password.reveal()))
                .ssl_opts(tls::options(settings))
                .tcp_keepalive(Some(KEEPALIVE))
                // Otherwise the driver asks the server for its socket and moves to a server with
                // that socket on this computer. Through a tunnel that is another server.
                .prefer_socket(false);
            Conn::new(options).await.map_err(|e| connect_error(&e))
        };
        let conn = timeout_at(end, without_panic(connecting)).await;
        let mut session = Session {
            conn: conn.map_err(|_| ConnectError::TooSlow)??,
            _address: address,
        };
        let preparing = async {
            if connection.environment() == Environment::Local {
                self.refuse_other_computer(&mut session.conn).await?;
            }
            prepare(&mut session.conn, database).await
        };
        let prepared = timeout_at(end, without_panic(preparing)).await;
        match prepared.unwrap_or(Err(ConnectError::TooSlow)) {
            Ok(()) => Ok(session),
            Err(error) => {
                session.cut();
                Err(error)
            }
        }
    }

    async fn refuse_other_computer(&self, conn: &mut Conn) -> Result<(), ConnectError> {
        let server: Option<String> = query(conn, "SELECT @@hostname").await?.pop();
        let server = server.unwrap_or_default();
        if self.hostname.is_empty() || !server.eq_ignore_ascii_case(&self.hostname) {
            return Err(ConnectError::OtherComputer { server });
        }
        Ok(())
    }
}

/// The driver panics on some answers that no real server gives.
pub(super) async fn without_panic<T>(
    work: impl Future<Output = Result<T, ConnectError>>,
) -> Result<T, ConnectError> {
    let mut work = pin!(work);
    poll_fn(|context| {
        // Nothing of the work is used after a panic: its connection is closed.
        let polled = catch_unwind(AssertUnwindSafe(|| work.as_mut().poll(context)));
        polled.unwrap_or_else(|_| Poll::Ready(Err(unexpected())))
    })
    .await
}

fn unexpected() -> ConnectError {
    ConnectError::Lost("unexpected answer of the server".to_owned())
}

async fn prepare(conn: &mut Conn, database: Option<&str>) -> Result<(), ConnectError> {
    execute(conn, "SET ROLE ALL").await?;

    let read = "SELECT @@SESSION.sql_mode";
    let current: String = query(conn, read).await?.pop().unwrap_or_default();
    let is_refused = |mode: &&str| REFUSED_MODES.contains(mode);
    let kept: Vec<_> = current
        .split(',')
        .filter(|mode| !is_refused(mode))
        .collect();
    conn.exec_drop("SET SESSION sql_mode = ?", (kept.join(","),))
        .await
        .map_err(|error| connect_error(&error))?;
    let current: String = query(conn, read).await?.pop().unwrap_or_default();
    if let Some(mode) = current.split(',').find(is_refused) {
        return Err(ConnectError::SqlMode(mode.to_owned()));
    }

    // Not at connect time: rights from a role that is not active yet would be missing.
    if let Some(database) = database {
        let name = database.replace('`', "``");
        execute(conn, &format!("USE `{name}`")).await?;
    }
    Ok(())
}

pub(super) async fn execute(conn: &mut Conn, sql: &str) -> Result<(), ConnectError> {
    let done = conn.query_drop(sql).await;
    done.map_err(|error| connect_error(&error))
}

pub(super) async fn query<R>(conn: &mut Conn, sql: &str) -> Result<Vec<R>, ConnectError>
where
    R: FromRow,
{
    let result = conn.query_iter(sql).await;
    read_all(result.map_err(|error| connect_error(&error))?).await
}

pub(super) async fn query_with<R>(
    conn: &mut Conn,
    sql: &str,
    values: Vec<Value>,
) -> Result<Vec<R>, ConnectError>
where
    R: FromRow,
{
    if values.is_empty() {
        return query(conn, sql).await;
    }
    let result = conn.exec_iter(sql, values).await;
    read_all(result.map_err(|error| connect_error(&error))?).await
}

async fn read_all<R: FromRow, P: Protocol>(
    mut result: QueryResult<'_, '_, P>,
) -> Result<Vec<R>, ConnectError> {
    let mut rows = Vec::new();
    let mut size = 0;
    while let Some(row) = result.next().await.map_err(|e| connect_error(&e))? {
        let values = (0..row.len()).filter_map(|index| row.as_ref(index));
        size += values
            .map(|value| match value {
                Value::Bytes(bytes) => CELL_COST + bytes.len(),
                _ => CELL_COST,
            })
            .sum::<usize>();
        if size > MAX_ANSWER {
            return Err(ConnectError::Lost("the server sent too much".to_owned()));
        }
        rows.push(R::from_row_opt(row).map_err(|_| unexpected())?);
    }
    Ok(rows)
}

/// Keeps only texts that are known to be harmless. Some errors of the driver hold rows.
pub(super) fn connect_error(error: &Error) -> ConnectError {
    match error {
        Error::Server(error) if error.code == ACCESS_DENIED => ConnectError::AccessDenied,
        Error::Server(error) => ConnectError::Server {
            code: error.code,
            message: error.message.clone(),
        },
        Error::Driver(DriverError::NoClientSslFlagFromServer) => ConnectError::NoTls,
        Error::Driver(DriverError::ConnectionClosed) => {
            ConnectError::Lost("the server closed it".to_owned())
        }
        Error::Driver(_) => unexpected(),
        Error::Io(IoError::Tls(error)) => tls_error(error.to_string()),
        // A failed handshake arrives as an error of the connection too.
        Error::Io(IoError::Io(error)) => {
            let text = error.to_string();
            if text.contains("certificate") {
                tls_error(text)
            } else {
                ConnectError::Unreachable(text)
            }
        }
        Error::Other(_) | Error::Url(_) => ConnectError::Lost("unexpected error".to_owned()),
    }
}

fn tls_error(text: String) -> ConnectError {
    // The usual case: MySQL makes a certificate for itself, and nobody vouches for it.
    if text.contains("UnknownIssuer") {
        ConnectError::UnknownIssuer
    } else {
        ConnectError::Tls(text)
    }
}
