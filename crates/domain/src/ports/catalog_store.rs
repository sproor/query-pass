use crate::{
    profile::{Connection, ProfileId},
    schema::Catalog,
};

use super::StoreError;

/// The remembered structure of each server.
pub trait CatalogStore {
    /// `None` if the connection has never been checked.
    fn catalog(
        &self,
        id: &ProfileId,
    ) -> impl Future<Output = Result<Option<Catalog>, StoreError>> + Send;

    /// Remembers what was read from the server of `connection`. Returns `false` and changes
    /// nothing if the saved connection is not the same any more: it can lead to another server.
    fn save_catalog(
        &self,
        connection: &Connection,
        catalog: &Catalog,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;
}
