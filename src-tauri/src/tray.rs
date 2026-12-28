//! The icon that shows that the app is there, whether agents see real values, and whether some of
//! them may read without a question.

use std::time::Duration;

use query_pass_application::masking_settings::MaskingState;
use query_pass_domain::ports::Clock;
use query_pass_infrastructure::clock::SystemClock;
use tauri::{
    AppHandle, Manager,
    async_runtime::spawn,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
};
use tokio::time::sleep;

use crate::{composition::Services, lifecycle, windows};

const TRAY: &str = "tray";
const OPEN: &str = "open";
const MASK: &str = "mask";
const ASK: &str = "ask";
const QUIT: &str = "quit";
const LOOK_AGAIN: Duration = Duration::from_secs(20);

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .menu(&menu(app)?)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN => windows::show_main(app),
            // The other way round only the window can do it.
            MASK => {
                app.state::<Services>().masking.turn_on();
                refresh(app);
            }
            ASK => {
                app.state::<Services>().desk.withdraw_permits();
                refresh(app);
            }
            QUIT => lifecycle::quit(app),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    refresh(app);
    Ok(())
}

/// Shows the present state of masking and of the permits.
///
/// All of it happens at once on the main thread. From other threads every step would wait there
/// by itself, and an older state could overwrite a newer one.
pub fn refresh(app: &AppHandle) {
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || show(&handle)) {
        tracing::warn!(%error, "the tray icon was not updated");
    }
}

/// Shows the state now and once more when it is over. `left` can grow meanwhile. `over` goes to
/// the messages of the app then.
pub fn refresh_until(
    app: &AppHandle,
    over: &'static str,
    left: impl Fn(&Services) -> Option<Duration> + Send + Sync + 'static,
) {
    refresh(app);
    let app = app.clone();
    spawn(async move {
        while let Some(left) = left(&app.state::<Services>()) {
            // In short steps: this clock stands still while the computer sleeps.
            sleep(left.min(LOOK_AGAIN)).await;
        }
        tracing::info!("{over}");
        refresh(&app);
    });
}

fn show(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY) else {
        return;
    };
    let services = app.state::<Services>();
    let title = match (is_off(&services.masking), is_somebody_unasked(&services)) {
        (true, true) => Some("Masking is off, not asking"),
        (true, false) => Some("Masking is off"),
        (false, true) => Some("Not asking"),
        (false, false) => None,
    };
    let shown = menu(app)
        .and_then(|menu| tray.set_menu(Some(menu)))
        .and_then(|()| tray.set_title(title));
    if let Err(error) = shown {
        tracing::warn!(%error, "the tray icon was not updated");
    }
}

fn is_off(masking: &MaskingState) -> bool {
    masking.off_for(SystemClock.now()).is_some()
}

fn is_somebody_unasked(services: &Services) -> bool {
    !services.desk.permits().is_empty()
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let services = app.state::<Services>();
    let is_off = is_off(&services.masking);
    let state = if is_off {
        "Agents see REAL personal data"
    } else {
        "Personal data is hidden from agents"
    };
    let item = |id, text, is_active| MenuItem::with_id(app, id, text, is_active, None::<&str>);
    Menu::with_items(
        app,
        &[
            &item("state", state, false)?,
            &PredefinedMenuItem::separator(app)?,
            &item(OPEN, "Open", true)?,
            &item(MASK, "Turn masking on", is_off)?,
            &item(
                ASK,
                "Ask me about every query again",
                is_somebody_unasked(&services),
            )?,
            &item(QUIT, "Quit", true)?,
        ],
    )
}
