use query_pass_domain::activity::EntryId;
use serde::Serialize;
use tauri::State;

use crate::{
    approval::{Card, CardState},
    composition::Services,
};

/// A question of an agent, with everything the user needs to decide.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardView {
    id: i64,
    agent: String,
    connection: String,
    /// Like `app_user@db.example.com:3306`.
    server: String,
    tunnel: Option<String>,
    database: Option<String>,
    /// With their databases.
    tables: Vec<String>,
    sql: String,
    /// The agent would see real values.
    is_unmasked: bool,
    /// The query uses a column that masking hides.
    touches_masked: bool,
    state: &'static str,
    left_ms: u64,
}

/// One of the two commands of the approval window.
#[tauri::command]
pub fn waiting_approvals(services: State<'_, Services>) -> Vec<CardView> {
    let cards = services.desk.cards();
    cards.into_iter().map(CardView::from).collect()
}

/// Returns `false` if the answer does not count, for example because it came too late.
#[tauri::command]
pub fn answer_approval(services: State<'_, Services>, id: i64, approve: bool) -> bool {
    services.desk.answer(EntryId(id), approve)
}

impl From<Card> for CardView {
    fn from(card: Card) -> Self {
        let left = card.left();
        let question = card.question;
        let read = question.request.statement();
        let database = read.database().map(str::to_owned);
        let tables = read.statement().tables().iter().map(|table| {
            let place = table.database.as_ref().or(database.as_ref());
            place.map_or_else(
                || table.name.clone(),
                |database| format!("{database}.{}", table.name),
            )
        });
        let settings = question.request.connection().settings();
        Self {
            id: card.id.0,
            agent: question.agent.clone(),
            connection: settings.name.clone(),
            server: format!("{}@{}:{}", settings.user, settings.host, settings.port),
            tunnel: settings.tunnel.clone(),
            tables: tables.collect(),
            database,
            sql: read.statement().sql().to_owned(),
            is_unmasked: question.is_unmasked,
            touches_masked: question.touches_masked,
            state: match card.state {
                CardState::Waiting => "waiting",
                CardState::Approved => "approved",
                CardState::Refused => "refused",
                CardState::Expired => "expired",
                CardState::Cancelled | CardState::NotAsked => "cancelled",
            },
            left_ms: u64::try_from(left.as_millis()).unwrap_or_default(),
        }
    }
}
