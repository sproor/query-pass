use query_pass_domain::{
    history::{Outcome, SavedEntry},
    ports::HistoryStore,
    profile::Environment,
};
use serde::Serialize;
use tauri::State;

use super::CommandError;
use crate::composition::Services;

const PAGE: usize = 100;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryView {
    id: i64,
    /// Milliseconds since 1970.
    at: i64,
    connection: String,
    /// `None` for entries of the first versions.
    environment: Option<Environment>,
    sql: String,
    outcome: &'static str,
    error: Option<String>,
}

/// The newest entries with this text, older than `before`.
#[tauri::command]
pub async fn list_history(
    services: State<'_, Services>,
    text: String,
    before: Option<i64>,
) -> Result<Vec<HistoryView>, CommandError> {
    let found = services.store.history(&text, before, PAGE).await;
    let found = found.map_err(CommandError::other)?;
    Ok(found.into_iter().map(HistoryView::from).collect())
}

impl From<SavedEntry> for HistoryView {
    fn from(SavedEntry { id, entry }: SavedEntry) -> Self {
        let (outcome, error) = match entry.outcome {
            Outcome::Succeeded => ("succeeded", None),
            Outcome::Failed(error) => ("failed", Some(error)),
            Outcome::Cancelled => ("stopped", None),
            Outcome::Unknown => ("unknown", None),
        };
        Self {
            id,
            at: entry.at,
            connection: entry.profile_name,
            environment: entry.environment,
            sql: entry.sql,
            outcome,
            error,
        }
    }
}
