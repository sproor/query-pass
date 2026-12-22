use std::fmt;

use crate::{
    profile::{Connection, Secret},
    result::{ResultColumn, Row},
    statement::StatementError,
};

use super::ConnectError;

/// Runs the user's own statements.
pub trait UserExecutor {
    /// Runs the statement and returns the first rows. If there are more, the result stays open
    /// for a while under the same id.
    fn run(
        &self,
        run: &RunId,
        statement: UserStatement,
    ) -> impl Future<Output = Result<Answer, ExecuteError>> + Send;

    /// The next rows of an open result.
    fn more(&self, run: &RunId) -> impl Future<Output = Result<Page, ExecuteError>> + Send;

    /// Stops a statement, also on the server. Its answer still comes from [`run`](Self::run). One
    /// that has not reached `run` yet will not be sent.
    fn stop(&self, run: &RunId);

    /// Closes an open result, also on the server. An unknown id is ignored.
    fn close(&self, run: &RunId);
}

/// Names one run of a statement, so that it can be stopped.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RunId(pub String);

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone)]
pub struct UserStatement {
    pub connection: Connection,
    pub password: Secret,
    /// The one that names without a database belong to.
    pub database: Option<String>,
    pub sql: String,
    pub run_as: RunAs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunAs {
    /// May be sent again if the connection was lost before it.
    Read,
    /// `EXPLAIN` of a change. The server refuses it in a read-only session, so it runs in a
    /// transaction that is never committed.
    PlanOfChange,
    /// Probably a read, but it could have changed something.
    UnprovenRead,
    Change,
}

impl RunAs {
    /// Whether it is proven to change nothing, so it may be sent again.
    pub fn is_harmless(self) -> bool {
        matches!(self, Self::Read | Self::PlanOfChange)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Rows {
        columns: Vec<ResultColumn>,
        page: Page,
        /// The server sent more than is shown, and it cannot be loaded. A change must run to its
        /// end, so its result never stays open.
        left_out: bool,
    },
    Done {
        affected: u64,
        /// What the server adds, like `Rows matched: 3  Changed: 2  Warnings: 0`.
        info: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub rows: Vec<Row>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExecuteError {
    /// The statement was not sent.
    #[error(transparent)]
    Connect(#[from] ConnectError),
    /// The statement was not sent.
    #[error(transparent)]
    Refused(#[from] StatementError),
    #[error("MySQL error {code}: {message}")]
    Server { code: u16, message: String },
    #[error("the connection was lost before all rows had arrived")]
    Lost,
    /// The statement was sent and could have changed something.
    #[error(
        "the connection was lost before the server answered. The change may have been made or \
         not. Look at the data before you run it again"
    )]
    Unknown,
    #[error("a `?` outside quotes stands for a value that is missing: write the value itself")]
    Placeholder,
    #[error("LOAD DATA LOCAL is not supported: the app sends no files from this computer")]
    LocalFile,
    #[error("stopped")]
    Stopped,
    #[error("this result is closed: run the query again to see more rows")]
    Closed,
}
