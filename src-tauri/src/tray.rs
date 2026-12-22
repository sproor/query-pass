//! The icon that shows that the app is there, and whether agents see real values.

use query_pass_application::masking_settings::MaskingState;
use query_pass_domain::ports::Clock;
use query_pass_infrastructure::clock::SystemClock;
use tauri::{
    AppHandle, Manager,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
};

use crate::{composition::Services, lifecycle, windows};

const TRAY: &str = "tray";
const OPEN: &str = "open";
const MASK: &str = "mask";
const QUIT: &str = "quit";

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

/// Shows the present state of masking.
pub fn refresh(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY) else {
        return;
    };
    let title = is_off(&app.state::<Services>().masking).then_some("Masking is off");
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

fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let is_off = is_off(&app.state::<Services>().masking);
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
            &item(QUIT, "Quit", true)?,
        ],
    )
}
