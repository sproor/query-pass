//! Joins the adapters to the use cases.

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use query_pass_application::{connections::Connections, manual_query::ManualQueries};
use query_pass_infrastructure::{
    clock::SystemClock,
    keyring::Keyring,
    mysql::{MySql, UserQueries},
    sqlite::{OpenError, Storage, data_dir},
    ssh::SshTunnels,
};

/// How long the app waits at its end for statements that are being stopped.
const STOP_LIMIT: Duration = Duration::from_secs(5);

type Server = MySql<SshTunnels>;
type Executor = UserQueries<SshTunnels>;

pub struct Services {
    pub store: Storage,
    pub connections: Connections<Storage, Keyring, Server, SshTunnels>,
    pub queries: ManualQueries<Storage, Keyring, Server, SshTunnels, Executor, SystemClock>,
    executor: Executor,
}

impl Services {
    pub fn open() -> Result<Self, OpenError> {
        let store = Storage::open(&data_dir()?)?;
        let tunnels = SshTunnels::default();
        let mysql = MySql::new(tunnels.clone());
        let executor = UserQueries::new(mysql.clone());
        let connections = Connections {
            store: store.clone(),
            secrets: Keyring,
            rights: mysql,
            tunnels,
        };
        Ok(Self {
            store,
            queries: ManualQueries::new(connections.clone(), executor.clone(), SystemClock),
            connections,
            executor,
        })
    }

    /// Nothing may keep running after the app, neither here nor on a server.
    pub fn close(&self) {
        self.executor.stop_all();
        let started = Instant::now();
        while self.executor.is_busy() || self.queries.is_busy() {
            if started.elapsed() > STOP_LIMIT {
                tracing::warn!("a statement was still running when the app ended");
                break;
            }
            sleep(Duration::from_millis(20));
        }
        self.connections.tunnels.close_all();
    }
}
