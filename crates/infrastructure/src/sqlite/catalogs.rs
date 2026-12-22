use query_pass_domain::{
    ports::{CatalogStore, StoreError},
    profile::{Connection, ProfileId},
    schema::Catalog,
};
use rusqlite::{OptionalExtension, params};

use super::{Failure, Storage};

impl CatalogStore for Storage {
    async fn catalog(&self, id: &ProfileId) -> Result<Option<Catalog>, StoreError> {
        let id = id.0.clone();
        self.run("read the remembered structure", move |database| {
            let sql = "SELECT content FROM catalogs WHERE connection_id = ?1";
            let content: Option<String> =
                database.query_row(sql, [id], |row| row.get(0)).optional()?;
            Ok(content
                .map(|text| serde_json::from_str(&text))
                .transpose()?)
        })
        .await
    }

    async fn save_catalog(
        &self,
        connection: &Connection,
        catalog: &Catalog,
    ) -> Result<bool, StoreError> {
        let (connection, catalog) = (connection.clone(), catalog.clone());
        self.run("save the structure", move |database| {
            let sql = "SELECT settings FROM connections WHERE id = ?1";
            let saved: Option<String> = database
                .query_row(sql, [&connection.id().0], |row| row.get(0))
                .optional()?;
            let saved = saved.map(|text| serde_json::from_str::<Connection>(&text));
            if saved.transpose()?.as_ref() != Some(&connection) {
                return Ok(false);
            }
            put(database, connection.id(), &catalog)?;
            Ok(true)
        })
        .await
    }
}

pub(super) fn put(
    database: &rusqlite::Connection,
    id: &ProfileId,
    catalog: &Catalog,
) -> Result<(), Failure> {
    database.execute(
        "INSERT INTO catalogs (connection_id, content) VALUES (?1, ?2)
         ON CONFLICT (connection_id) DO UPDATE SET content = excluded.content",
        params![id.0, serde_json::to_string(catalog)?],
    )?;
    Ok(())
}
