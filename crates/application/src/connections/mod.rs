//! Adding, changing, checking and ordering connections.

mod check;
mod reorder;
mod save;

pub use check::{Access, CheckError, Overview, TableAccess, overview};
pub use save::{SaveError, SaveRequest, Saved};

use query_pass_domain::{
    ports::{CatalogStore, ConnectionStore, SecretError, SecretStore, StoreError, Tunnels},
    profile::{Connection, ProfileId},
    schema::Catalog,
};

/// The use cases with everything they need from outside.
#[derive(Debug, Clone)]
pub struct Connections<S, K, R, T> {
    pub store: S,
    pub secrets: K,
    pub rights: R,
    pub tunnels: T,
}

/// A connection as the user sees it in the list. There is no password in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub connection: Connection,
    /// `None` if the server was never reached.
    pub catalog: Option<Catalog>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeleteError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secret(#[from] SecretError),
}

impl<S, K, R, T> Connections<S, K, R, T>
where
    S: ConnectionStore + CatalogStore + Sync,
    K: SecretStore + Sync,
    R: Sync,
    T: Tunnels + Sync,
{
    pub async fn list(&self) -> Result<Vec<Listed>, StoreError> {
        let mut listed = Vec::new();
        for connection in self.store.connections().await? {
            let catalog = self.store.catalog(connection.id()).await?;
            listed.push(Listed {
                connection,
                catalog,
            });
        }
        Ok(listed)
    }

    /// The password goes first: if the keyring refuses, the connection stays in the list, and no
    /// password is left behind without one.
    pub async fn delete(&self, id: &ProfileId) -> Result<(), DeleteError> {
        self.secrets.delete_password(id).await?;
        self.store.delete_connection(id).await?;
        self.tunnels.close(id).await;
        tracing::info!(connection = %id, "connection deleted");
        Ok(())
    }
}
