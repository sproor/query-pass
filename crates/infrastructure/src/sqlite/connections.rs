use query_pass_domain::{
    ports::{ConnectionStore, StoreError},
    profile::{Connection, ProfileId},
    schema::Catalog,
};
use rusqlite::params;

use super::{Storage, catalogs};

impl ConnectionStore for Storage {
    async fn connections(&self) -> Result<Vec<Connection>, StoreError> {
        self.run("read the connections", |database| {
            let sql = "SELECT settings FROM connections ORDER BY position";
            let mut statement = database.prepare(sql)?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.map(|settings| Ok(serde_json::from_str(&settings?)?))
                .collect()
        })
        .await
    }

    async fn save_connection(
        &self,
        connection: &Connection,
        structure: Option<&Catalog>,
    ) -> Result<(), StoreError> {
        let (connection, structure) = (connection.clone(), structure.cloned());
        self.run("save the connection", move |database| {
            database.execute(
                "INSERT INTO connections (id, position, settings)
                 VALUES (?1, (SELECT COALESCE(MAX(position), 0) + 1 FROM connections), ?2)
                 ON CONFLICT (id) DO UPDATE SET settings = excluded.settings",
                params![connection.id().0, serde_json::to_string(&connection)?],
            )?;
            let sql = "DELETE FROM catalogs WHERE connection_id = ?1";
            database.execute(sql, [&connection.id().0])?;
            if let Some(structure) = &structure {
                catalogs::put(database, connection.id(), structure)?;
            }
            Ok(())
        })
        .await
    }

    async fn delete_connection(&self, id: &ProfileId) -> Result<(), StoreError> {
        let id = id.0.clone();
        self.run("delete the connection", move |database| {
            database.execute("DELETE FROM connections WHERE id = ?1", [id])?;
            Ok(())
        })
        .await
    }

    async fn reorder_connections(&self, order: &[ProfileId]) -> Result<(), StoreError> {
        let order: Vec<_> = order.iter().map(|id| id.0.clone()).collect();
        self.run("reorder the connections", move |database| {
            // First behind all others, then each to its place.
            database.execute(
                "UPDATE connections SET position = position + ?1",
                [order.len()],
            )?;
            for (position, id) in order.iter().enumerate() {
                database.execute(
                    "UPDATE connections SET position = ?1 WHERE id = ?2",
                    params![position, id],
                )?;
            }
            Ok(())
        })
        .await
    }
}
