use std::{any::Any, fmt, sync::Arc};

use crate::profile::{Connection, ProfileId};

/// Finds the address where the server of a connection can be reached from this computer.
pub trait Tunnels {
    /// Without a tunnel it is the address from the settings. Otherwise the tunnel is opened, or
    /// the one that is already open is shared.
    fn address_for(
        &self,
        connection: &Connection,
    ) -> impl Future<Output = Result<Address, TunnelError>> + Send;

    /// Closes the tunnel of a connection that was changed or deleted.
    fn close(&self, id: &ProfileId) -> impl Future<Output = ()> + Send;
}

/// The tunnel stays open as long as this value exists.
#[derive(Clone)]
pub struct Address {
    pub host: String,
    pub port: u16,
    pub lease: Option<Arc<dyn Any + Send + Sync>>,
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TunnelError {
    #[error(
        "ssh does not know this host yet. Run `{command}` once in a terminal, compare the key and accept it"
    )]
    UnknownHost { command: String },
    #[error(
        "the host key has changed since the last time. Somebody may be in the middle: ask the \
         administrator before you go on"
    )]
    HostKeyChanged,
    #[error("ssh was not let in: check the key and that the key agent is running")]
    AccessDenied,
    #[error("no free port was found for the tunnel")]
    NoFreePort,
    #[error("the tunnel did not open in time")]
    TooSlow,
    #[error("ssh cannot be started: {0}")]
    NotStarted(String),
    #[error("ssh ended: {0}")]
    Ended(String),
}
