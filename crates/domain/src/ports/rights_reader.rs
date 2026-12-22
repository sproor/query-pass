use crate::{
    profile::{Connection, Secret},
    schema::Catalog,
};

use super::TunnelError;

pub trait RightsReader {
    /// Connects and reads which tables the login can see and what it may do with them.
    fn read_rights(
        &self,
        connection: &Connection,
        password: &Secret,
    ) -> impl Future<Output = Result<Catalog, ConnectError>> + Send;
}

/// Why a server cannot be used. No text here ever holds the password.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectError {
    #[error(transparent)]
    Tunnel(#[from] TunnelError),
    #[error("the server refused the login or the password")]
    AccessDenied,
    #[error("the server cannot be reached: {0}")]
    Unreachable(String),
    #[error("the server did not answer in time")]
    TooSlow,
    #[error("the encrypted connection failed: {0}")]
    Tls(String),
    #[error("the server offers no encrypted connection")]
    NoTls,
    #[error("the server keeps the SQL mode {0}, and with it queries would be read wrongly")]
    SqlMode(String),
    #[error(
        "Local is only for this computer, but the server says that it runs on {server}. A tunnel \
         or a container can look like a local server: use Prod for it"
    )]
    OtherComputer { server: String },
    #[error("MySQL error {code}: {message}")]
    Server { code: u16, message: String },
    #[error("the connection was lost: {0}")]
    Lost(String),
}
