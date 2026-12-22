use crate::{
    activity::AgentId,
    profile::Secret,
    result::{ResultColumn, Row},
    statement::ClearedRead,
};

use super::ConnectError;

/// Runs the reads of agents. It takes nothing but a [`ClearedRead`], so neither raw SQL nor an
/// unapproved statement can get to a server through it.
pub trait ReadExecutor {
    /// Answers within 30 seconds, whatever the server does. Dropping the future stops the read.
    /// `agent` counts for the number of reads that one agent may have at the same time.
    fn read(
        &self,
        agent: AgentId,
        read: &ClearedRead,
        password: &Secret,
    ) -> impl Future<Output = Result<ReadRows, ReadError>> + Send;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadRows {
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Row>,
    /// There was more than the limits allow.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error("several queries of agents are running already: try again in a minute")]
    Busy,
    #[error("another server answers at the address of this connection")]
    OtherServer,
    /// Nothing has run: the masks would sit on the wrong columns.
    #[error("the tables have changed since the last check")]
    Changed,
    #[error("MySQL error {code}: {message}")]
    Server { code: u16, message: String },
    #[error("the result has more than 4096 columns")]
    TooManyColumns,
    #[error("the query was stopped, because it took too long")]
    TooSlow {
        /// The server did not react, so its connection was cut.
        may_still_run: bool,
    },
    #[error("the connection was lost before all rows had arrived")]
    Lost,
}
