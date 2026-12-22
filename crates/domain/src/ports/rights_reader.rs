use crate::{
    profile::{Connection, Secret},
    schema::Catalog,
    statement::Shape,
};

use super::TunnelError;

pub trait RightsReader {
    /// Connects and reads which tables the login can see and what it may do with them.
    fn read_rights(
        &self,
        connection: &Connection,
        password: &Secret,
    ) -> impl Future<Output = Result<Catalog, ConnectError>> + Send;

    /// Connects and compares the tables behind a statement with what is remembered about them.
    fn compare(
        &self,
        connection: &Connection,
        password: &Secret,
        known: &Shape,
    ) -> impl Future<Output = Result<Standing, ConnectError>> + Send;
}

/// How a remembered structure stands to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Same,
    /// The masks would sit on the wrong columns.
    Changed,
    /// Another server answers at this address.
    OtherServer,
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
    #[error(
        "the server's certificate comes from an authority that this computer does not know. If it \
         is your own authority, choose its file. If MySQL has made the certificate for itself, use \
         an SSH tunnel, or give the server a certificate that names the host"
    )]
    UnknownIssuer,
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
