//! Stopping a statement on the server.

use std::time::Duration;

use query_pass_domain::{
    ports::{ConnectError, Tunnels},
    profile::{Connection, Secret},
};
use tokio::time::{sleep, timeout};

use super::{
    MySql,
    session::{execute, query},
};

/// A request that comes just before the statement does nothing, so it is repeated.
const REPEAT: Duration = Duration::from_millis(500);
const LAST_TRY_LIMIT: Duration = Duration::from_secs(3);
const UNKNOWN_THREAD: u16 = 1094;

/// Who runs the statement. MySQL lets every login stop its own statements.
#[derive(Debug, Clone)]
pub(super) struct Target {
    pub connection: Connection,
    pub password: Secret,
    /// The server's number of the connection.
    pub thread: u32,
}

impl<T: Tunnels + Sync> MySql<T> {
    /// Asks the server from a second connection to stop the statement, until this future is
    /// dropped. It never ends by itself: only the first connection can tell what happened.
    pub(super) async fn keep_killing(&self, target: &Target) {
        if let Err(error) = self.kill_repeatedly(target).await {
            let gone = matches!(error, ConnectError::Server { code, .. } if code == UNKNOWN_THREAD);
            if !gone {
                tracing::warn!(connection = %target.connection.id(), "statement was not stopped");
            }
        }
        std::future::pending().await
    }

    async fn kill_repeatedly(&self, target: &Target) -> Result<(), ConnectError> {
        let mut second = self
            .open(&target.connection, &target.password, None)
            .await?;
        loop {
            execute(&mut second.conn, &format!("KILL QUERY {}", target.thread)).await?;
            sleep(REPEAT).await;
        }
    }

    /// The last resort: ends the whole connection of a statement that does not react.
    pub(super) async fn kill_connection(&self, target: &Target) {
        let killing = async {
            let mut second = self
                .open(&target.connection, &target.password, None)
                .await?;
            execute(
                &mut second.conn,
                &format!("KILL CONNECTION {}", target.thread),
            )
            .await?;
            second.close().await;
            Ok::<_, ConnectError>(())
        };
        let killed = matches!(timeout(LAST_TRY_LIMIT, killing).await, Ok(Ok(())));
        tracing::warn!(
            connection = %target.connection.id(),
            killed,
            "the statement did not stop in time, its connection was ended"
        );
    }

    /// Whether the server has nothing left of the connection. `false` if it cannot be asked.
    pub(super) async fn is_gone(&self, target: &Target) -> bool {
        let asking = async {
            let opened = self.open(&target.connection, &target.password, None);
            let mut second = opened.await?;
            let sql = format!(
                "SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE ID = {}",
                target.thread
            );
            let found: Option<u64> = query(&mut second.conn, &sql).await?.pop();
            second.close().await;
            Ok::<_, ConnectError>(found == Some(0))
        };
        matches!(timeout(LAST_TRY_LIMIT, asking).await, Ok(Ok(true)))
    }
}
