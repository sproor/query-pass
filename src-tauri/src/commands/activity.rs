use query_pass_domain::{
    activity::{
        ActivityFilter, AgentOutcome, Completion, EntryId, OutcomeFilter, Question, SavedActivity,
    },
    ports::ActivityLog,
    profile::Environment,
};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::CommandError;
use crate::composition::Services;

const PAGE: usize = 50;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterForm {
    environment: Option<Environment>,
    outcome: Option<OutcomeForm>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutcomeForm {
    Unfinished,
    Answered,
    Refused,
    RefusedByUser,
    Expired,
    Cancelled,
    Failed,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityView {
    id: i64,
    /// Milliseconds since 1970.
    at: i64,
    agent: String,
    environment: Environment,
    question: QuestionView,
    outcome: OutcomeForm,
    connection: Option<String>,
    took_ms: Option<i64>,
    rows: Option<usize>,
    /// The answer holds real values.
    is_unmasked: bool,
    note: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum QuestionView {
    Query {
        sql: String,
    },
    ListTables {
        database: Option<String>,
    },
    DescribeTable {
        database: Option<String>,
        table: String,
    },
}

/// The newest entries, older than `before`.
#[tauri::command]
pub async fn list_activity(
    services: State<'_, Services>,
    filter: FilterForm,
    before: Option<i64>,
) -> Result<Vec<ActivityView>, CommandError> {
    let filter = ActivityFilter {
        environment: filter.environment,
        outcome: filter.outcome.map(OutcomeFilter::from),
    };
    let entries = services
        .store
        .entries(filter, before.map(EntryId), PAGE)
        .await;
    let entries = entries.map_err(CommandError::other)?;
    tracing::debug!(entries = entries.len(), "page of the activity log");
    Ok(entries.into_iter().map(ActivityView::from).collect())
}

/// Exactly what the agent got. `None` if it got nothing.
#[tauri::command]
pub async fn activity_answer(
    services: State<'_, Services>,
    id: i64,
) -> Result<Option<String>, CommandError> {
    let answer = services.store.answer(EntryId(id)).await;
    answer.map_err(CommandError::other)
}

impl From<OutcomeForm> for OutcomeFilter {
    fn from(outcome: OutcomeForm) -> Self {
        Self::Ended(match outcome {
            OutcomeForm::Unfinished => return Self::Unfinished,
            OutcomeForm::Answered => AgentOutcome::Answered,
            OutcomeForm::Refused => AgentOutcome::Refused,
            OutcomeForm::RefusedByUser => AgentOutcome::RefusedByUser,
            OutcomeForm::Expired => AgentOutcome::Expired,
            OutcomeForm::Cancelled => AgentOutcome::Cancelled,
            OutcomeForm::Failed => AgentOutcome::Failed,
        })
    }
}

impl From<AgentOutcome> for OutcomeForm {
    fn from(outcome: AgentOutcome) -> Self {
        match outcome {
            AgentOutcome::Answered => Self::Answered,
            AgentOutcome::Refused => Self::Refused,
            AgentOutcome::RefusedByUser => Self::RefusedByUser,
            AgentOutcome::Expired => Self::Expired,
            AgentOutcome::Cancelled => Self::Cancelled,
            AgentOutcome::Failed => Self::Failed,
        }
    }
}

impl From<SavedActivity> for ActivityView {
    fn from(saved: SavedActivity) -> Self {
        let SavedActivity {
            id,
            entry,
            completion,
        } = saved;
        let outcome = completion.as_ref().map(|c| OutcomeForm::from(c.outcome));
        let (took_ms, rows, is_unmasked) = completion.as_ref().map_or((None, None, false), |c| {
            (Some(c.took_ms), c.rows, c.is_unmasked)
        });
        let (connection, note) = completion.map_or((None, None), |completion| {
            let Completion {
                connection, note, ..
            } = completion;
            (connection, note)
        });
        Self {
            id: id.0,
            at: entry.at,
            agent: entry.agent,
            environment: entry.environment,
            question: match entry.question {
                Question::Query { sql } => QuestionView::Query { sql },
                Question::ListTables { database } => QuestionView::ListTables { database },
                Question::DescribeTable { database, table } => {
                    QuestionView::DescribeTable { database, table }
                }
            },
            outcome: outcome.unwrap_or(OutcomeForm::Unfinished),
            connection,
            took_ms,
            rows,
            is_unmasked,
            note,
        }
    }
}
