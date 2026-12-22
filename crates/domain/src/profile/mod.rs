//! Connections, their rights and the choice between them.

mod connection;
mod rights;
mod select;

pub use connection::{Connection, ConnectionError, ConnectionSettings, Environment, ProfileId};
pub use rights::{Coverage, coverage};
pub use select::{Caller, Decision, Missing, Profile, Request, select};
