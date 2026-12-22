use query_pass_application::structure::{Structure, structure};
use query_pass_domain::{history::EditorTabs, ports::SettingsStore, profile::Environment};
use tauri::State;

use super::CommandError;
use crate::composition::Services;

#[tauri::command]
pub async fn load_tabs(services: State<'_, Services>) -> Result<EditorTabs, CommandError> {
    let tabs = services.store.editor_tabs().await;
    tabs.map_err(CommandError::other)
}

#[tauri::command]
pub async fn save_tabs(
    services: State<'_, Services>,
    tabs: EditorTabs,
) -> Result<(), CommandError> {
    let saved = services.store.save_editor_tabs(&tabs).await;
    saved.map_err(CommandError::other)
}

/// Names for the suggestions.
#[tauri::command]
pub async fn editor_structure(
    services: State<'_, Services>,
    environment: Environment,
) -> Result<Structure, CommandError> {
    let found = structure(&services.store, environment).await;
    found.map_err(CommandError::other)
}
