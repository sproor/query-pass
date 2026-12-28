/// Commands of the app. Listed here, each of them needs a permission in `capabilities/` for every
/// window that may call it.
const COMMANDS: &[&str] = &[
    "list_connections",
    "save_connection",
    "check_connection",
    "delete_connection",
    "reorder_connections",
    "prepare_query",
    "confirm_query",
    "reject_query",
    "stop_query",
    "close_result",
    "more_rows",
    "cell_text",
    "load_tabs",
    "save_tabs",
    "editor_structure",
    "copy_cells",
    "save_csv",
    "list_history",
    "load_masking",
    "preview_masking",
    "save_masking",
    "masking_off_for",
    "turn_masking_off",
    "turn_masking_on",
    "list_activity",
    "activity_answer",
    "waiting_approvals",
    "answer_approval",
    "unasked_agents",
    "ask_again",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = tauri_build::AppManifest::new().commands(COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))?;
    Ok(())
}
