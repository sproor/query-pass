//! The desktop app: windows, commands and the place where adapters meet use cases.

use std::process::ExitCode;

pub mod logging;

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

    match tauri::Builder::default().run(tauri::generate_context!()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "query-pass could not start");
            ExitCode::FAILURE
        }
    }
}
