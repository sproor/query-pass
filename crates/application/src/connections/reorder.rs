use query_pass_domain::{
    ports::{ConnectionStore, StoreError},
    profile::ProfileId,
};

use super::Connections;

impl<S: ConnectionStore + Sync, K: Sync, R: Sync, T: Sync> Connections<S, K, R, T> {
    /// The order decides between connections that fit a query equally well.
    pub async fn reorder(&self, order: &[ProfileId]) -> Result<(), StoreError> {
        self.store.reorder_connections(order).await?;
        tracing::info!(connections = order.len(), "connections reordered");
        Ok(())
    }
}
