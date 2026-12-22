use crate::{
    profile::{Connection, ProfileId},
    schema::Catalog,
};

use super::StoreError;

/// Connections in the order of the user's list. Passwords are never here.
pub trait ConnectionStore {
    fn connections(&self) -> impl Future<Output = Result<Vec<Connection>, StoreError>> + Send;

    /// Replaces the connection with the same id and what is remembered about its server, both at
    /// once: an old structure must never stand behind a changed connection. A new connection goes
    /// to the end of the list.
    fn save_connection(
        &self,
        connection: &Connection,
        structure: Option<&Catalog>,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Also forgets the structure of its server.
    fn delete_connection(
        &self,
        id: &ProfileId,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Connections that are not in `order` keep their places after the others.
    fn reorder_connections(
        &self,
        order: &[ProfileId],
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
}
