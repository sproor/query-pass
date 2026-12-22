use std::{
    collections::HashMap,
    ffi::OsString,
    sync::{Arc, PoisonError},
    time::Duration,
};

use query_pass_domain::{
    ports::{Address, TunnelError, Tunnels},
    profile::{Connection, ConnectionSettings, ProfileId},
};
use tokio::sync::Mutex;

use super::{processes::Processes, tunnel::Tunnel};

const IDLE_LIMIT: Duration = Duration::from_secs(10 * 60);

/// One tunnel for each connection, opened on first use.
#[derive(Debug, Clone)]
pub struct SshTunnels {
    program: OsString,
    idle_limit: Duration,
    processes: Processes,
    /// The outer lock is held only to find a place. The inner one is held while a tunnel opens,
    /// so a second query waits for it instead of opening another.
    places: Arc<std::sync::Mutex<HashMap<ProfileId, Place>>>,
}

type Place = Arc<Mutex<Option<Open>>>;

#[derive(Debug)]
struct Open {
    settings: ConnectionSettings,
    tunnel: Tunnel,
}

impl Default for SshTunnels {
    fn default() -> Self {
        Self::with_program("ssh".into(), IDLE_LIMIT)
    }
}

impl SshTunnels {
    /// For tests, which need a program that stands in for `ssh`.
    pub fn with_program(program: OsString, idle_limit: Duration) -> Self {
        Self {
            program,
            idle_limit,
            processes: Processes::default(),
            places: Arc::default(),
        }
    }

    fn place(&self, id: &ProfileId) -> Place {
        let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(places.entry(id.clone()).or_default())
    }

    /// Closes every tunnel, also one that still opens, and opens no other. For the end of the app.
    pub fn close_all(&self) {
        self.processes.end_all();
        let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        places.clear();
    }
}

impl Tunnels for SshTunnels {
    async fn address_for(&self, connection: &Connection) -> Result<Address, TunnelError> {
        let settings = connection.settings();
        let Some(destination) = &settings.tunnel else {
            return Ok(Address {
                host: settings.host.clone(),
                port: settings.port,
                lease: None,
            });
        };

        let place = self.place(connection.id());
        let mut open = place.lock().await;
        if let Some(found) = open
            .as_ref()
            .filter(|open| same_target(&open.settings, settings))
            && let Some(address) = through(&found.tunnel)
        {
            return Ok(address);
        }

        // Closes the old one first.
        *open = None;
        let id = connection.id();
        let opening = Tunnel::open(
            &self.program,
            &self.processes,
            settings,
            destination,
            self.idle_limit,
        );
        let tunnel = opening.await.inspect_err(|error| {
            // The text can hold the address, so only the kind of the error is logged.
            let reason = format!("{error:?}");
            let reason = reason.split(['(', ' ']).next();
            tracing::warn!(connection = %id, reason, "tunnel was not opened");
        })?;
        tracing::info!(connection = %id, "tunnel opened");
        let address = through(&tunnel);
        *open = Some(Open {
            settings: settings.clone(),
            tunnel,
        });
        address.ok_or_else(|| TunnelError::Ended("right after the start".to_owned()))
    }

    async fn close(&self, id: &ProfileId) {
        let place = {
            let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
            places.remove(id)
        };
        if let Some(place) = place
            && place.lock().await.take().is_some()
        {
            tracing::info!(connection = %id, "tunnel closed");
        }
    }
}

fn same_target(open: &ConnectionSettings, wanted: &ConnectionSettings) -> bool {
    (&open.tunnel, &open.host, open.port) == (&wanted.tunnel, &wanted.host, wanted.port)
}

fn through(tunnel: &Tunnel) -> Option<Address> {
    let lease = tunnel.lease()?;
    Some(Address {
        host: "127.0.0.1".to_owned(),
        port: tunnel.port,
        lease: Some(Arc::new(lease)),
    })
}
