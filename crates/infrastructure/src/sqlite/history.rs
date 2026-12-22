use query_pass_domain::{
    history::{HistoryEntry, Outcome, SavedEntry},
    ports::{HistoryStore, StoreError},
    profile::ProfileId,
    statement::without_passwords,
};
use rusqlite::{Row, params};

use super::{
    Failure, Storage,
    activity::{from_word, word},
};

impl HistoryStore for Storage {
    async fn add_to_history(&self, entry: &HistoryEntry) -> Result<(), StoreError> {
        let mut entry = entry.clone();
        if let Some(sql) = without_passwords(&entry.sql) {
            entry.sql = sql;
            if let Outcome::Failed(error) = &mut entry.outcome {
                // The server quotes the statement.
                error.truncate(error.find(':').unwrap_or(0));
            }
        }
        self.run("save the query in the history", move |database| {
            let (outcome, error) = match &entry.outcome {
                Outcome::Succeeded => ("succeeded", None),
                Outcome::Failed(error) => ("failed", Some(error)),
                Outcome::Cancelled => ("cancelled", None),
                Outcome::Unknown => ("unknown", None),
            };
            database.execute(
                "INSERT INTO history (at, profile_id, profile_name, sql, outcome, error, environment)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    entry.at,
                    entry.profile.0,
                    entry.profile_name,
                    entry.sql,
                    outcome,
                    error,
                    entry.environment.map(|e| word(&e)).transpose()?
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
                "SELECT id, at, profile_id, profile_name, sql, outcome, error, environment
                 FROM history
                 WHERE id < ?1 AND instr(lower_text(sql), ?2) > 0
                 ORDER BY id DESC LIMIT ?3",
            )?;
            let before = before.unwrap_or(i64::MAX);
            let mut rows = statement.query(params![before, text, limit])?;
            let mut entries = Vec::new();
            while let Some(row) = rows.next()? {
                entries.push(saved_entry(row)?);
            }
            Ok(entries)
        })
        .await
    }
}

fn saved_entry(row: &Row<'_>) -> Result<SavedEntry, Failure> {
    let outcome: String = row.get(5)?;
    let error: Option<String> = row.get(6)?;
    let environment: Option<String> = row.get(7)?;
    Ok(SavedEntry {
        id: row.get(0)?,
        entry: HistoryEntry {
            at: row.get(1)?,
            profile: ProfileId(row.get(2)?),
            profile_name: row.get(3)?,
            environment: environment.map(|word| from_word(&word)).transpose()?,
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
