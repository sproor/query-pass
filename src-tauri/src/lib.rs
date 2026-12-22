//! The desktop app: windows, commands and the place where adapters meet use cases.

use std::process::ExitCode;

use tauri::{Manager, RunEvent};

pub mod commands;
pub mod composition;
pub mod logging;

use composition::Services;

/// Starts the app and returns when it quits.
pub fn run() -> ExitCode {
    logging::init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        mode = if tauri::is_dev() {
            "development"
        } else {
            "release"
        },
        "query-pass started"
    );

    match start() {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(error) => {
            tracing::error!(%error, "query-pass could not start");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<i32, Box<dyn std::error::Error>> {
    let services = Services::open()?;
    let app = tauri::Builder::default()
        // Used from Rust only: the window has no permission for its commands.
        .plugin(tauri_plugin_dialog::init())
        .manage(services)
        .invoke_handler(tauri::generate_handler![
            commands::connections::list_connections,
            commands::connections::save_connection,
            commands::connections::check_connection,
            commands::connections::delete_connection,
            commands::connections::reorder_connections,
            commands::query::prepare_query,
            commands::query::confirm_query,
            commands::query::reject_query,
            commands::query::stop_query,
            commands::query::close_result,
            commands::query::more_rows,
            commands::query::cell_text,
            commands::editor::load_tabs,
            commands::editor::save_tabs,
            commands::editor::editor_structure,
            commands::export::copy_cells,
            commands::export::save_csv,
            commands::history::list_history,
        ])
        .build(tauri::generate_context!())?;
    Ok(app.run_return(|app, event| {
        if let RunEvent::Exit = event {
            app.state::<Services>().close();
        }
    }))
}
