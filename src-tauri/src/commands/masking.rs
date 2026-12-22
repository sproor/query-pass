use query_pass_application::masking_settings::{Coverage, coverage, save_rules};
use query_pass_domain::{
    masking::{ColumnRef, Exception, Kind, Rule, Rules},
    ports::{Clock, SettingsStore},
};
use query_pass_infrastructure::clock::SystemClock;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, async_runtime::spawn};
use tokio::time::sleep;

use super::CommandError;
use crate::{composition::Services, tray};

/// More names than anybody reads. The counts are always complete.
const MAX_COLUMNS: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RulesForm {
    rules: Vec<RuleForm>,
    /// Like `app_db.users.email`.
    exceptions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleForm {
    pattern: String,
    kind: Kind,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageView {
    hidden: Vec<HiddenView>,
    hidden_count: usize,
    excepted: Vec<String>,
    open_texts: Vec<String>,
    open_count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HiddenView {
    column: String,
    kind: Kind,
}

#[tauri::command]
pub async fn load_masking(services: State<'_, Services>) -> Result<RulesForm, CommandError> {
    let rules = services.store.masking_rules().await;
    let rules = rules.map_err(CommandError::other)?;
    Ok(RulesForm {
        rules: rules
            .rules
            .iter()
            .map(|rule| RuleForm {
                pattern: rule.pattern.to_string(),
                kind: rule.kind,
            })
            .collect(),
        exceptions: rules.exceptions.iter().map(ToString::to_string).collect(),
    })
}

/// What these rules would do, before they are saved.
#[tauri::command]
pub async fn preview_masking(
    services: State<'_, Services>,
    form: RulesForm,
) -> Result<CoverageView, CommandError> {
    let rules = Rules::try_from(form)?;
    let found = coverage(&services.store, &rules).await;
    Ok(found.map_err(CommandError::other)?.into())
}

#[tauri::command]
pub async fn save_masking(
    services: State<'_, Services>,
    form: RulesForm,
) -> Result<(), CommandError> {
    let rules = Rules::try_from(form)?;
    let saved = save_rules(&services.store, &rules).await;
    saved.map_err(CommandError::other)
}

/// Milliseconds until masking comes back. `None` if it is on.
#[tauri::command]
pub fn masking_off_for(services: State<'_, Services>) -> Option<u64> {
    let left = services.masking.off_for(SystemClock.now())?;
    u64::try_from(left.as_millis()).ok()
}

/// Only the main window has this command. The tray can only turn masking on.
#[tauri::command]
pub fn turn_masking_off(app: AppHandle, services: State<'_, Services>) {
    services.masking.turn_off(SystemClock.now());
    tray::refresh(&app);
    spawn(async move {
        let services = app.state::<Services>();
        // It can be turned off again meanwhile, and then it stays off for longer.
        while let Some(left) = services.masking.off_for(SystemClock.now()) {
            sleep(left).await;
        }
        tracing::info!("masking is on again");
        tray::refresh(&app);
    });
}

#[tauri::command]
pub fn turn_masking_on(app: AppHandle, services: State<'_, Services>) {
    services.masking.turn_on();
    tray::refresh(&app);
}

impl TryFrom<RulesForm> for Rules {
    type Error = CommandError;

    fn try_from(form: RulesForm) -> Result<Self, Self::Error> {
        let rules = form.rules.into_iter().map(|rule| {
            let pattern = rule.pattern.trim().parse();
            let pattern = pattern
                .map_err(|error| CommandError::other(format!("{}: {error}", rule.pattern)))?;
            Ok(Rule {
                pattern,
                kind: rule.kind,
            })
        });
        let exceptions = form.exceptions.into_iter().map(|text| {
            let exception: Result<Exception, _> = text.trim().parse();
            exception.map_err(|error| CommandError::other(format!("{text}: {error}")))
        });
        Ok(Self {
            rules: rules.collect::<Result<_, CommandError>>()?,
            exceptions: exceptions.collect::<Result<_, _>>()?,
        })
    }
}

impl From<Coverage> for CoverageView {
    fn from(coverage: Coverage) -> Self {
        let name =
            |column: &ColumnRef| format!("{}.{}.{}", column.database, column.table, column.column);
        let hidden = coverage.hidden.iter().take(MAX_COLUMNS);
        let hidden = hidden.map(|hidden| HiddenView {
            column: name(&hidden.column),
            kind: hidden.kind,
        });
        let open_texts = coverage.open_texts.iter().take(MAX_COLUMNS);
        Self {
            hidden: hidden.collect(),
            hidden_count: coverage.hidden.len(),
            excepted: coverage.excepted.iter().map(name).collect(),
            open_texts: open_texts.map(name).collect(),
            open_count: coverage.open_texts.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(pattern: &str, exception: &str) -> RulesForm {
        RulesForm {
            rules: vec![RuleForm {
                pattern: pattern.to_owned(),
                kind: Kind::Secret,
            }],
            exceptions: vec![exception.to_owned()],
        }
    }

    #[test]
    fn a_wrong_rule_is_refused_and_named() {
        let error = Rules::try_from(form("no spaces", "a.b")).unwrap_err();
        assert!(
            error.message.starts_with("no spaces: "),
            "{}",
            error.message
        );
        let error = Rules::try_from(form("*name*", "users")).unwrap_err();
        assert!(error.message.starts_with("users: "), "{}", error.message);

        let rules = Rules::try_from(form(" *name* ", " app_db.users.name ")).unwrap();
        assert_eq!(rules.rules[0].pattern.to_string(), "*name*");
        assert_eq!(rules.exceptions[0].to_string(), "app_db.users.name");
    }
}
