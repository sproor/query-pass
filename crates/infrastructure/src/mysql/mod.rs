//! Access to MySQL servers.

mod cancel;
mod grants;
mod read_executor;
mod rights;
mod session;
mod tls;
mod user_executor;
mod values;

use std::fs;

pub use read_executor::AgentReads;
pub use session::Session;
pub use user_executor::UserQueries;

/// Opens a new connection for every use: a variable, a temporary table or a role of one query
/// cannot reach the next.
#[derive(Debug, Clone)]
pub struct MySql<T> {
    tunnels: T,
    /// The name of this computer, which a `Local` server must have too.
    hostname: String,
}

impl<T> MySql<T> {
    pub fn new(tunnels: T) -> Self {
        let hostname = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
        Self::on_computer(tunnels, hostname.trim())
    }

    /// For tests, which need a computer with another name.
    pub fn on_computer(tunnels: T, hostname: &str) -> Self {
        Self {
            tunnels,
            hostname: hostname.to_owned(),
        }
    }
}
