//! What the use cases need from the outside world.

mod catalog_store;
mod connection_store;
mod history_store;
mod rights_reader;
mod secret_store;
mod settings_store;
mod tunnel;

pub use catalog_store::CatalogStore;
pub use connection_store::ConnectionStore;
pub use history_store::HistoryStore;
pub use rights_reader::{ConnectError, RightsReader};
pub use secret_store::{SecretError, SecretStore};
pub use settings_store::SettingsStore;
pub use tunnel::{Address, TunnelError, Tunnels};

/// The local storage did not do its work. `reason` never holds data of the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cannot {operation}: {reason}")]
pub struct StoreError {
    pub operation: &'static str,
    pub reason: String,
}
