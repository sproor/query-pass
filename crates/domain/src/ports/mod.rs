//! What the use cases need from the outside world.

mod activity_log;
mod approval;
mod background;
mod catalog_store;
mod clock;
mod connection_store;
mod history_store;
mod read_executor;
mod rights_reader;
mod secret_store;
mod settings_store;
mod tunnel;
mod user_executor;

pub use activity_log::ActivityLog;
pub use approval::{ApprovalDesk, ApprovalQuestion};
pub use background::Background;
pub use catalog_store::CatalogStore;
pub use clock::Clock;
pub use connection_store::ConnectionStore;
pub use history_store::HistoryStore;
pub use read_executor::{ReadError, ReadExecutor, ReadRows};
pub use rights_reader::{ConnectError, RightsReader, Standing};
pub use secret_store::{SecretError, SecretStore};
pub use settings_store::SettingsStore;
pub use tunnel::{Address, TunnelError, Tunnels};
pub use user_executor::{Answer, ExecuteError, Page, RunAs, RunId, UserExecutor, UserStatement};

/// The local storage did not do its work. `reason` never holds data of the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cannot {operation}: {reason}")]
pub struct StoreError {
    pub operation: &'static str,
    pub reason: String,
}
