//! The desktop app: windows, commands and the place where adapters meet use cases.

use std::process::ExitCode;

pub mod approval;
pub mod commands;
pub mod composition;
pub mod lifecycle;
pub mod logging;
mod notification;
pub mod socket;
mod tray;
mod windows;

use composition::Services;

/// Starts the app and returns when it quits.
pub fn run() -> ExitCode {
    if std::env::args().any(|argument| argument == "--version") {
        println!("query-pass {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let is_background = lifecycle::is_background(std::env::args());
    logging::init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        mode = if tauri::is_dev() {
            "development"
        } else {
            "release"
        },
        is_background,
        "query-pass started"
    );

    if !lifecycle::may_start(is_background) {
        tracing::info!("the user has closed the app, so an agent cannot start it");
        return ExitCode::FAILURE;
    }

    match start(is_background) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(error) => {
            tracing::error!(%error, "query-pass could not start");
            ExitCode::FAILURE
        }
    }
}

fn start(is_background: bool) -> Result<i32, Box<dyn std::error::Error>> {
    let services = Services::open()?;
    let app = tauri::Builder::default()
        // Must be the first one. A second start ends here and shows the window of the first.
        .plugin(tauri_plugin_single_instance::init(|app, arguments, _| {
            if !lifecycle::is_background(arguments) {
                windows::show_main(app);
            }
        }))
        // Used from Rust only: the window has no permission for its commands.
        .plugin(tauri_plugin_dialog::init())
        .manage(services)
        .setup(move |app| {
            lifecycle::started(app.handle(), is_background)?;
            Ok(())
        })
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
            commands::masking::load_masking,
            commands::masking::preview_masking,
            commands::masking::save_masking,
            commands::masking::masking_off_for,
            commands::masking::turn_masking_off,
            commands::masking::turn_masking_on,
            commands::activity::list_activity,
            commands::activity::activity_answer,
            commands::approval::waiting_approvals,
            commands::approval::answer_approval,
            commands::approval::unasked_agents,
            commands::approval::ask_again,
        ])
        .build(tauri::generate_context!())?;
    Ok(app.run_return(lifecycle::on_event))
}
