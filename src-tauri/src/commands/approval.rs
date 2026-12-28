use query_pass_domain::activity::EntryId;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::{
    approval::{Card, CardState},
    composition::Services,
    tray,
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

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    Refuse,
    Approve,
    /// This one, and everything else of the same agent on the same connection for an hour.
    ApproveForAnHour,
}

/// Returns `false` if the answer does not count, for example because it came too late.
#[tauri::command]
pub fn answer_approval(
    app: AppHandle,
    services: State<'_, Services>,
    id: i64,
    answer: Answer,
) -> bool {
    let id = EntryId(id);
    match answer {
        Answer::Refuse => services.desk.answer(id, false),
        Answer::Approve => services.desk.answer(id, true),
        Answer::ApproveForAnHour => {
            let counts = services.desk.allow(id);
            if counts {
                tray::refresh_until(&app, "every agent has to ask again", |services| {
                    services.desk.permits().iter().map(|(_, left)| *left).max()
                });
            }
            counts
        }
    }
}

/// An agent that may read without a question.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnaskedAgent {
    agent: String,
    connection: String,
    left_ms: u64,
}

#[tauri::command]
pub fn unasked_agents(services: State<'_, Services>) -> Vec<UnaskedAgent> {
    let permits = services.desk.permits().into_iter();
    let agents = permits.map(|(permit, left)| UnaskedAgent {
        connection: permit.connection().to_owned(),
        agent: permit.agent,
        left_ms: u64::try_from(left.as_millis()).unwrap_or_default(),
    });
    agents.collect()
}

/// Every agent has to ask again.
#[tauri::command]
pub fn ask_again(app: AppHandle, services: State<'_, Services>) {
    services.desk.withdraw_permits();
    tray::refresh(&app);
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
                CardState::Allowed | CardState::Covered => "allowed",
                CardState::Refused => "refused",
                CardState::Expired => "expired",
                CardState::Cancelled | CardState::NotAsked => "cancelled",
            },
            left_ms: u64::try_from(left.as_millis()).unwrap_or_default(),
        }
    }
}
