use query_pass_domain::{
    activity::{ActivityFilter, Completion, EntryId, NewEntry, OutcomeFilter, SavedActivity},
    ports::{ActivityLog, StoreError},
};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Serialize, de::DeserializeOwned};

use super::{Failure, Storage};

impl ActivityLog for Storage {
    async fn open_entry(&self, entry: &NewEntry) -> Result<EntryId, StoreError> {
        let entry = entry.clone();
        let size_limit = self.size_limit;
        self.run("open an entry in the activity log", move |database| {
            make_room(database, size_limit)?;
            database.execute(
                "INSERT INTO activity (at, agent, environment, question) VALUES (?1, ?2, ?3, ?4)",
                params![
                    entry.at,
                    entry.agent,
                    word(&entry.environment)?,
                    serde_json::to_string(&entry.question)?
                ],
            )?;
            Ok(EntryId(database.last_insert_rowid()))
        })
        .await
    }

    async fn complete_entry(
        &self,
        id: EntryId,
        completion: &Completion,
        answer: &str,
    ) -> Result<(), StoreError> {
        let (completion, answer) = (completion.clone(), answer.to_owned());
        self.run("complete an entry in the activity log", move |database| {
            let changed = database.execute(
                "UPDATE activity SET took_ms = ?2, outcome = ?3, connection = ?4, rows = ?5,
                 is_unmasked = ?6, note = ?7, answer = ?8 WHERE id = ?1 AND outcome IS NULL",
                params![
                    id.0,
                    completion.took_ms,
                    word(&completion.outcome)?,
                    completion.connection,
                    completion.rows,
                    completion.is_unmasked,
                    completion.note,
                    answer
                ],
            )?;
            if changed == 1 {
                Ok(())
            } else {
                Err(rusqlite::Error::QueryReturnedNoRows.into())
            }
        })
        .await
    }

    async fn entries(
        &self,
        filter: ActivityFilter,
        before: Option<EntryId>,
        limit: usize,
    ) -> Result<Vec<SavedActivity>, StoreError> {
        self.run("read the activity log", move |database| {
            let environment = filter.environment.map(|e| word(&e)).transpose()?;
            let outcome = match filter.outcome {
                None => None,
                Some(OutcomeFilter::Unfinished) => Some(String::new()),
                Some(OutcomeFilter::Ended(outcome)) => Some(word(&outcome)?),
            };
            let mut statement = database.prepare(
                "SELECT id, at, agent, environment, question, took_ms, outcome, connection, rows,
                 is_unmasked, note FROM activity
                 WHERE id < ?1 AND (?2 IS NULL OR environment = ?2)
                   AND (?3 IS NULL OR COALESCE(outcome, '') = ?3)
                 ORDER BY id DESC LIMIT ?4",
            )?;
            let before = before.map_or(i64::MAX, |before| before.0);
            let mut rows = statement.query(params![before, environment, outcome, limit])?;
            let mut entries = Vec::new();
            while let Some(row) = rows.next()? {
                entries.push(saved(row)?);
            }
            Ok(entries)
        })
        .await
    }

    async fn answer(&self, id: EntryId) -> Result<Option<String>, StoreError> {
        self.run("read an answer from the activity log", move |database| {
            let sql = "SELECT answer FROM activity WHERE id = ?1";
            let answer: Option<Option<String>> = database
                .query_row(sql, [id.0], |row| row.get(0))
                .optional()?;
            Ok(answer.flatten())
        })
        .await
    }

    async fn delete_entries_before(&self, at: i64) -> Result<usize, StoreError> {
        self.run("delete old entries of the activity log", move |database| {
            Ok(database.execute("DELETE FROM activity WHERE at < ?1", [at])?)
        })
        .await
    }
}

/// Deletes the oldest entries while the file is too large. Their place is used again, so it stops
/// growing there. An entry without an answer stays, because its agent still waits.
fn make_room(database: &rusqlite::Connection, size_limit: i64) -> Result<(), Failure> {
    let number = |name| database.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
    let page_size = number("page_size")?;
    loop {
        let used = (number("page_count")? - number("freelist_count")?) * page_size;
        if used <= size_limit {
            return Ok(());
        }
        let deleted = database.execute(
            "DELETE FROM activity WHERE id IN (
                 SELECT id FROM activity WHERE outcome IS NOT NULL ORDER BY id LIMIT 20)",
            [],
        )?;
        if deleted == 0 {
            return Ok(());
        }
        tracing::warn!(
            deleted,
            "the activity log is too large, its oldest entries are gone"
        );
    }
}

fn saved(row: &Row<'_>) -> Result<SavedActivity, Failure> {
    let outcome: Option<String> = row.get(6)?;
    let completion = match outcome {
        None => None,
        Some(outcome) => Some(Completion {
            took_ms: row.get(5)?,
            outcome: from_word(&outcome)?,
            connection: row.get(7)?,
            rows: row.get(8)?,
            is_unmasked: row.get(9)?,
            note: row.get(10)?,
        }),
    };
    Ok(SavedActivity {
        id: EntryId(row.get(0)?),
        entry: NewEntry {
            at: row.get(1)?,
            agent: row.get(2)?,
            environment: from_word(&row.get::<_, String>(3)?)?,
            question: serde_json::from_str(&row.get::<_, String>(4)?)?,
        },
        completion,
    })
}

/// The name of a simple enum value, as `serde` writes it.
pub(super) fn word(value: &impl Serialize) -> Result<String, Failure> {
    let text = serde_json::to_string(value)?;
    Ok(text.trim_matches('"').to_owned())
}

pub(super) fn from_word<T: DeserializeOwned>(word: &str) -> Result<T, Failure> {
    Ok(serde_json::from_value(word.into())?)
}
