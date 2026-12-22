use query_pass_application::manual_query::{
    Confirmation, ConfirmationId, ConfirmationReason, Finished, NoTarget, Prepared, Recheck,
    Request, RunError, Target, Why,
};
use query_pass_domain::{
    ports::{Answer, ExecuteError, Page, RunId},
    profile::{Environment, ProfileId},
    result::{Row, Value},
    statement::{Need, Right, StatementError, Warning},
};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::CommandError;
use crate::composition::Services;

/// Longer texts are cut for the table. The whole text stays in Rust.
const CELL_LIMIT: usize = 300;
/// More than anybody reads, and less than what makes the window slow.
const WHOLE_CELL_LIMIT: usize = 100_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryRequest {
    run: String,
    text: String,
    cursor: usize,
    selection: Option<(usize, usize)>,
    environment: Environment,
    profile: Option<String>,
    database: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum PreparedView {
    Finished {
        result: FinishedView,
    },
    Confirm {
        confirmation: ConfirmationView,
    },
    ChooseDatabase {
        databases: Vec<String>,
    },
    UnknownTables {
        tables: Vec<String>,
        unchecked: Vec<String>,
    },
    NotCovered {
        missing: Vec<MissingView>,
        unchecked: Vec<String>,
    },
    PickProfile {
        reason: Option<String>,
    },
    Refused {
        reason: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingView {
    name: String,
    server_is_read_only: bool,
    /// Like `UPDATE on app_db.users`.
    needs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetView {
    name: String,
    /// Like `app_user@db.example.com:3306`.
    server: String,
    tunnel: Option<String>,
    environment: Environment,
    database: Option<String>,
    server_is_read_only: bool,
    why: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmationView {
    id: u64,
    target: TargetView,
    sql: String,
    /// `change`, `unprovenRead` or `unreadable`.
    reason: &'static str,
    /// What made the app doubt.
    doubt: Option<String>,
    warnings: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishedView {
    target: TargetView,
    sql: String,
    took_ms: u64,
    outcome: OutcomeView,
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum OutcomeView {
    Rows {
        columns: Vec<String>,
        rows: Vec<Vec<CellView>>,
        has_more: bool,
        left_out: bool,
    },
    Done {
        affected: u64,
        info: String,
    },
    Stopped,
    /// Nobody knows whether the change was made.
    Unknown {
        message: String,
    },
    Failed {
        message: String,
        /// `changed`, `same` or `failed` after the rights were read again.
        recheck: Option<&'static str>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum CellView {
    Null,
    Text(String),
    Cut {
        /// The beginning of a longer text.
        start: String,
        /// Characters in the whole text.
        length: usize,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageView {
    rows: Vec<Vec<CellView>>,
    has_more: bool,
}

/// Runs a plain read. Everything else comes back with a question.
#[tauri::command]
pub async fn prepare_query(
    services: State<'_, Services>,
    request: QueryRequest,
) -> Result<PreparedView, CommandError> {
    let prepared = services.queries.prepare(request.into()).await;
    Ok(prepared.map_err(CommandError::other)?.into())
}

/// Takes no SQL, connection or database: what runs is what was shown under this id.
#[tauri::command]
pub async fn confirm_query(
    services: State<'_, Services>,
    id: u64,
    run: String,
) -> Result<FinishedView, CommandError> {
    let run = RunId(run);
    let done = services.queries.confirm(ConfirmationId(id), &run).await;
    Ok(done.map_err(CommandError::other)?.into())
}

#[tauri::command]
pub fn reject_query(services: State<'_, Services>, id: u64) {
    services.queries.reject(ConfirmationId(id));
}

#[tauri::command]
pub fn stop_query(services: State<'_, Services>, run: String) {
    services.queries.stop(&RunId(run));
}

#[tauri::command]
pub fn close_result(services: State<'_, Services>, run: String) {
    services.queries.close(&RunId(run));
}

#[tauri::command]
pub async fn more_rows(
    services: State<'_, Services>,
    run: String,
) -> Result<PageView, CommandError> {
    let page = services.queries.more(&RunId(run)).await;
    let Page { rows, has_more } = page.map_err(CommandError::other)?;
    Ok(PageView {
        rows: cells(&rows),
        has_more,
    })
}

/// The text of one cell, long enough to be read.
#[tauri::command]
pub async fn cell_text(
    services: State<'_, Services>,
    run: String,
    row: usize,
    column: usize,
) -> Result<CellView, CommandError> {
    let loaded = services.queries.loaded(&RunId(run));
    let loaded = loaded.ok_or_else(|| CommandError::other(ExecuteError::Closed))?;
    let value = loaded.rows().nth(row).and_then(|row| row.get(column));
    Ok(value.map_or(CellView::Null, |value| cell(value, WHOLE_CELL_LIMIT)))
}

fn cells(rows: &[Row]) -> Vec<Vec<CellView>> {
    let row = |row: &Row| row.iter().map(|value| cell(value, CELL_LIMIT)).collect();
    rows.iter().map(row).collect()
}

fn cell(value: &Value, limit: usize) -> CellView {
    let Value::Text(text) = value else {
        return CellView::Null;
    };
    match text.char_indices().nth(limit) {
        None => CellView::Text(text.clone()),
        Some((end, _)) => CellView::Cut {
            start: text[..end].to_owned(),
            length: text.chars().count(),
        },
    }
}

impl From<QueryRequest> for Request {
    fn from(request: QueryRequest) -> Self {
        Self {
            run: RunId(request.run),
            text: request.text,
            cursor: request.cursor,
            selection: request.selection.map(|(start, end)| start..end),
            environment: request.environment,
            profile: request.profile.map(ProfileId),
            database: request.database,
        }
    }
}

impl From<Prepared> for PreparedView {
    fn from(prepared: Prepared) -> Self {
        match prepared {
            Prepared::Finished(finished) => Self::Finished {
                result: finished.into(),
            },
            Prepared::Confirm(confirmation) => Self::Confirm {
                confirmation: confirmation.into(),
            },
            Prepared::Refused(reason) => Self::Refused {
                reason: explain(&reason),
            },
            Prepared::NoTarget(reason) => match reason {
                NoTarget::ChooseDatabase(databases) => Self::ChooseDatabase { databases },
                NoTarget::UnknownTables { tables, unchecked } => Self::UnknownTables {
                    tables: tables.iter().map(ToString::to_string).collect(),
                    unchecked,
                },
                NoTarget::NotCovered { missing, unchecked } => {
                    let missing = missing.into_iter().map(|missing| MissingView {
                        name: missing.name,
                        server_is_read_only: missing.server_is_read_only,
                        needs: missing.needs.iter().map(need).collect(),
                    });
                    Self::NotCovered {
                        missing: missing.collect(),
                        unchecked,
                    }
                }
                NoTarget::PickProfile(reason) => Self::PickProfile {
                    reason: reason.as_ref().map(explain),
                },
                NoTarget::ProfileGone => Self::Refused {
                    reason: "the picked connection is not there any more, pick another one"
                        .to_owned(),
                },
            },
        }
    }
}

/// The name of the parser tells the user nothing.
fn explain(reason: &StatementError) -> String {
    reason.to_string().replace("sql parser error: ", "")
}

fn need(need: &Need) -> String {
    let right = match need.right {
        Right::Select => "SELECT",
        Right::Insert => "INSERT",
        Right::Update => "UPDATE",
        Right::Delete => "DELETE",
        Right::Create => "CREATE",
        Right::Drop => "DROP",
        Right::Alter => "ALTER",
        Right::Index => "INDEX",
        Right::CreateView => "CREATE VIEW",
        Right::References => "REFERENCES",
        Right::ShowView => "SHOW VIEW",
    };
    format!("{right} on {}", need.table)
}

impl From<Target> for TargetView {
    fn from(target: Target) -> Self {
        let settings = target.connection.settings();
        Self {
            name: settings.name.clone(),
            server: format!("{}@{}:{}", settings.user, settings.host, settings.port),
            tunnel: settings.tunnel.clone(),
            environment: settings.environment,
            database: target.database,
            server_is_read_only: target.server_is_read_only,
            why: match target.why {
                Why::PickedByHand => "pickedByHand",
                Why::OnlyOne => "onlyOne",
                Why::SeesMoreColumns => "seesMoreColumns",
                Why::ReadOnlyServer => "readOnlyServer",
                Why::FirstInList => "firstInList",
            },
        }
    }
}

impl From<Confirmation> for ConfirmationView {
    fn from(confirmation: Confirmation) -> Self {
        let (reason, doubt) = match confirmation.reason {
            ConfirmationReason::Change => ("change", None),
            ConfirmationReason::UnprovenRead(doubt) => ("unprovenRead", Some(doubt)),
            ConfirmationReason::Unreadable(doubt) => ("unreadable", Some(doubt)),
        };
        let warnings = confirmation.warnings.iter().map(|warning| match warning {
            Warning::NoWhere => "noWhere",
            Warning::Drop => "drop",
            Warning::Truncate => "truncate",
            Warning::HiddenCode => "hiddenCode",
            Warning::Routine => "routine",
        });
        Self {
            id: confirmation.id.0,
            target: confirmation.target.into(),
            sql: confirmation.sql,
            reason,
            doubt: doubt.as_ref().map(explain),
            warnings: warnings.collect(),
        }
    }
}

impl From<Finished> for FinishedView {
    fn from(finished: Finished) -> Self {
        let recheck = finished.recheck.map(|recheck| match recheck {
            Recheck::Changed => "changed",
            Recheck::Same => "same",
            Recheck::Failed => "failed",
        });
        let outcome = match finished.result {
            Ok(Answer::Rows {
                columns,
                page,
                left_out,
            }) => OutcomeView::Rows {
                columns: columns.into_iter().map(|column| column.name).collect(),
                rows: cells(&page.rows),
                has_more: page.has_more,
                left_out,
            },
            Ok(Answer::Done { affected, info }) => OutcomeView::Done { affected, info },
            Err(RunError::Execute(ExecuteError::Stopped)) => OutcomeView::Stopped,
            Err(error @ RunError::Execute(ExecuteError::Unknown)) => OutcomeView::Unknown {
                message: error.to_string(),
            },
            Err(error) => OutcomeView::Failed {
                message: error.to_string(),
                recheck,
            },
        };
        Self {
            target: finished.target.into(),
            sql: finished.sql,
            took_ms: u64::try_from(finished.took.as_millis()).unwrap_or(u64::MAX),
            outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_for_the_table_between_characters() {
        let text = "é".repeat(CELL_LIMIT);
        assert_eq!(
            cell(&Value::Text(text.clone()), CELL_LIMIT),
            CellView::Text(text.clone())
        );

        let longer = Value::Text(format!("{text}ab"));

        let cut = CellView::Cut {
            start: text,
            length: CELL_LIMIT + 2,
        };
        assert_eq!(cell(&longer, CELL_LIMIT), cut);
        assert_eq!(cell(&Value::Null, CELL_LIMIT), CellView::Null);
    }

    #[test]
    fn a_missing_value_and_the_word_null_look_different() {
        let row = [CellView::Null, CellView::Text("null".to_owned())];

        assert_eq!(serde_json::to_string(&row).unwrap(), r#"[null,"null"]"#);
    }
}
