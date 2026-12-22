//! Joins the adapters to the use cases.

use std::{
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

use query_pass_application::{
    agent::{AgentAnswer, AgentQueries, AgentRequest},
    connections::Connections,
    manual_query::ManualQueries,
    masking_settings::MaskingState,
};
use query_pass_infrastructure::{
    background::Tasks,
    clock::SystemClock,
    keyring::Keyring,
    mysql::{AgentReads, MySql, UserQueries},
    sqlite::{OpenError, Storage, data_dir},
    ssh::SshTunnels,
};
use tokio::sync::watch;

use crate::approval::Desk;

/// How long the app waits at its end for statements that are being stopped.
const STOP_LIMIT: Duration = Duration::from_secs(5);

type Server = MySql<SshTunnels>;
type Executor = UserQueries<SshTunnels>;
type Reads = AgentReads<SshTunnels>;

pub struct Services {
    pub store: Storage,
    pub connections: Connections<Storage, Keyring, Server, SshTunnels>,
    pub queries: ManualQueries<Storage, Keyring, Server, SshTunnels, Executor, SystemClock>,
    pub agents: AgentQueries<Storage, Keyring, Server, SshTunnels, Reads, Desk, SystemClock, Tasks>,
    pub masking: Arc<MaskingState>,
    pub desk: Desk,
    executor: Executor,
    reads: Reads,
    is_closing: watch::Sender<bool>,
}

impl Services {
    pub fn open() -> Result<Self, OpenError> {
        let store = Storage::open(&data_dir()?)?;
        let tunnels = SshTunnels::default();
        let mysql = MySql::new(tunnels.clone());
        let executor = UserQueries::new(mysql.clone());
        let reads = AgentReads::new(mysql.clone());
        let masking = Arc::new(MaskingState::default());
        let desk = Desk::default();
        let connections = Connections {
            store: store.clone(),
            secrets: Keyring,
            rights: mysql,
            tunnels,
        };
        Ok(Self {
            store,
            queries: ManualQueries::new(connections.clone(), executor.clone(), SystemClock),
            agents: AgentQueries::new(
                connections.clone(),
                reads.clone(),
                desk.clone(),
                SystemClock,
                Tasks,
                Arc::clone(&masking),
            ),
            connections,
            masking,
            desk,
            executor,
            reads,
            is_closing: watch::Sender::new(false),
        })
    }

    /// Answers an agent. The request ends early when `cancelled` does, or when the app ends.
    pub async fn ask(
        &self,
        request: AgentRequest,
        cancelled: impl Future<Output = ()> + Send,
    ) -> AgentAnswer {
        let mut is_closing = self.is_closing.subscribe();
        let ended = async move {
            tokio::select! {
                () = cancelled => {}
                _ = is_closing.wait_for(|is_closing| *is_closing) => {}
            }
        };
        self.agents.handle(request, ended).await
    }

    /// Nothing may keep running after the app, neither here nor on a server.
    pub fn close(&self) {
        self.desk.refuse_all();
        self.is_closing.send_replace(true);
        self.executor.stop_all();
        let started = Instant::now();
        let is_busy = || {
            self.agents.is_busy()
                || self.reads.is_busy()
                || self.executor.is_busy()
                || self.queries.is_busy()
        };
        while is_busy() {
            if started.elapsed() > STOP_LIMIT {
                tracing::warn!("a statement was still running when the app ended");
                break;
            }
            sleep(Duration::from_millis(20));
        }
        self.connections.tunnels.close_all();
    }
}
