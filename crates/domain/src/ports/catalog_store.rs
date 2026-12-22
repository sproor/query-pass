use crate::{profile::ProfileId, schema::Catalog};

use super::StoreError;

/// The remembered structure of each server.
pub trait CatalogStore {
    /// `None` if the connection has never been checked.
    fn catalog(
        &self,
        id: &ProfileId,
    ) -> impl Future<Output = Result<Option<Catalog>, StoreError>> + Send;

    fn save_catalog(
        &self,
        id: &ProfileId,
        catalog: &Catalog,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// The connection now leads to another server or login.
    fn forget_catalog(&self, id: &ProfileId)
    -> impl Future<Output = Result<(), StoreError>> + Send;
}
