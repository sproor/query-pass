//! Connections, their rights and the choice between them.

mod connection;
mod rights;
mod secret;
mod select;

pub use connection::{
    Connection, ConnectionError, ConnectionSettings, Environment, ProfileId, Tls,
};
pub use rights::{Coverage, coverage};
pub use secret::Secret;
pub use select::{Caller, Decision, Missing, Profile, Request, select};
