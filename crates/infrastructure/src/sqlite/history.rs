use query_pass_domain::{
    history::{HistoryEntry, Outcome, SavedEntry},
    ports::{HistoryStore, StoreError},
    profile::ProfileId,
};
use rusqlite::{Row, params};

use super::Storage;

impl HistoryStore for Storage {
    async fn add_to_history(&self, entry: &HistoryEntry) -> Result<(), StoreError> {
        let entry = entry.clone();
        self.run("save the query in the history", move |database| {
            let (outcome, error) = match &entry.outcome {
                Outcome::Succeeded => ("succeeded", None),
                Outcome::Failed(error) => ("failed", Some(error)),
                Outcome::Cancelled => ("cancelled", None),
                Outcome::Unknown => ("unknown", None),
            };
            database.execute(
                "INSERT INTO history (at, profile_id, profile_name, sql, outcome, error)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    entry.at,
                    entry.profile.0,
                    entry.profile_name,
                    entry.sql,
                    outcome,
                    error
                ],
            )?;
            Ok(())
        })
        .await
    }

    async fn history(
        &self,
        text: &str,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<SavedEntry>, StoreError> {
        let text = text.to_lowercase();
        self.run("read the history", move |database| {
            // `instr` and not `LIKE`: `%` and `_` are ordinary characters in SQL.
            let mut statement = database.prepare(
                "SELECT id, at, profile_id, profile_name, sql, outcome, error FROM history
                 WHERE id < ?1 AND instr(lower(sql), ?2) > 0
                 ORDER BY id DESC LIMIT ?3",
            )?;
            let before = before.unwrap_or(i64::MAX);
            let entries = statement.query_map(params![before, text, limit], saved_entry)?;
            Ok(entries.collect::<Result<_, _>>()?)
        })
        .await
    }
}

fn saved_entry(row: &Row<'_>) -> rusqlite::Result<SavedEntry> {
    let outcome: String = row.get(5)?;
    let error: Option<String> = row.get(6)?;
    Ok(SavedEntry {
        id: row.get(0)?,
        entry: HistoryEntry {
            at: row.get(1)?,
            profile: ProfileId(row.get(2)?),
            profile_name: row.get(3)?,
            sql: row.get(4)?,
            outcome: match outcome.as_str() {
                "succeeded" => Outcome::Succeeded,
                "failed" => Outcome::Failed(error.unwrap_or_default()),
                "cancelled" => Outcome::Cancelled,
                _ => Outcome::Unknown,
            },
        },
    })
}
