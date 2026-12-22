use query_pass_domain::{
    ports::{CatalogStore, StoreError},
    profile::ProfileId,
    schema::Catalog,
};
use rusqlite::{OptionalExtension, params};

use super::Storage;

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

    async fn save_catalog(&self, id: &ProfileId, catalog: &Catalog) -> Result<(), StoreError> {
        let (id, catalog) = (id.0.clone(), catalog.clone());
        self.run("save the structure", move |database| {
            database.execute(
                "INSERT INTO catalogs (connection_id, content) VALUES (?1, ?2)
                 ON CONFLICT (connection_id) DO UPDATE SET content = excluded.content",
                params![id, serde_json::to_string(&catalog)?],
            )?;
            Ok(())
        })
        .await
    }

    async fn forget_catalog(&self, id: &ProfileId) -> Result<(), StoreError> {
        let id = id.0.clone();
        self.run("forget the structure", move |database| {
            database.execute("DELETE FROM catalogs WHERE connection_id = ?1", [id])?;
            Ok(())
        })
        .await
    }
}
