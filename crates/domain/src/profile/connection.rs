use std::{fmt, path::PathBuf};

use serde::{Deserialize, Serialize};

/// Stays the same when the connection is renamed or reordered.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProfileId(pub String);

impl fmt::Display for ProfileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    Prod,
    /// A server on this computer. Agents query it without approval.
    Local,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tls {
    #[default]
    Off,
    /// The certificate must be signed by a well-known authority.
    Required,
    /// The certificate must be signed by the authority in this file.
    RequiredWithCa(PathBuf),
}

/// What the user enters, except the password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionSettings {
    pub id: ProfileId,
    pub name: String,
    pub environment: Environment,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Where `ssh` connects to: a host or a name from `~/.ssh/config`.
    pub tunnel: Option<String>,
    #[serde(default)]
    pub tls: Tls,
    #[serde(default)]
    pub available_to_agents: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectionError {
    #[error("Local is only for a server on this computer: 127.0.0.1, ::1 or localhost")]
    NotThisComputer,
    #[error("Local is only for a server on this computer, and a tunnel leads to another one")]
    LocalThroughTunnel,
    #[error("the tunnel must be a host or a name from ~/.ssh/config, like user@gate.example.com")]
    InvalidTunnel,
}

/// Settings that passed the check. The field is private, so an unchecked `Local` cannot exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ConnectionSettings", into = "ConnectionSettings")]
pub struct Connection(ConnectionSettings);

impl Connection {
    pub fn new(settings: ConnectionSettings) -> Result<Self, ConnectionError> {
        if settings.environment == Environment::Local {
            if settings.tunnel.is_some() {
                return Err(ConnectionError::LocalThroughTunnel);
            }
            if !["127.0.0.1", "::1", "localhost"].contains(&settings.host.as_str()) {
                return Err(ConnectionError::NotThisComputer);
            }
        }
        // `ssh` would take a name with a dash at the start for an option, and options can run
        // programs.
        let is_name = |name: &String| {
            !name.is_empty()
                && !name.starts_with('-')
                && !name.contains(|c: char| c.is_whitespace() || c.is_control())
        };
        if !settings.tunnel.as_ref().is_none_or(is_name) {
            return Err(ConnectionError::InvalidTunnel);
        }
        Ok(Self(settings))
    }

    pub fn settings(&self) -> &ConnectionSettings {
        &self.0
    }

    pub fn id(&self) -> &ProfileId {
        &self.0.id
    }

    pub fn environment(&self) -> Environment {
        self.0.environment
    }
}

impl TryFrom<ConnectionSettings> for Connection {
    type Error = ConnectionError;

    fn try_from(settings: ConnectionSettings) -> Result<Self, Self::Error> {
        Self::new(settings)
    }
}

impl From<Connection> for ConnectionSettings {
    fn from(connection: Connection) -> Self {
        connection.0
    }
}
