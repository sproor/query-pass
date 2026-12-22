//! Shows how this desktop treats a window that opens from a process without windows.
//!
//! The process starts with a tray icon only. After 10 seconds it opens a small window and sends a
//! critical notification, and after a minute it ends. Try both kinds of tray icon:
//!
//! ```text
//! cargo run -p query-pass --example approval_probe
//! cargo run -p query-pass --example approval_probe --features tauri/linux-ksni
//! ```
//!
//! Work in another application meanwhile, a full-screen one too, and look at four things: does the
//! window open in front, does it get the focus, does a click on the notification bring it back
//! when it is covered, and is the tray icon there.

use std::{
    error::Error,
    thread,
    time::{Duration, Instant},
};

use notify_rust::{Notification, Urgency};
use tauri::{
    AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};

const WINDOW: &str = "approval";
const WINDOW_AFTER: Duration = Duration::from_secs(10);
const END_AFTER: Duration = Duration::from_secs(60);
const PAGE: &str = "addEventListener('DOMContentLoaded', () => {
    document.title = 'approval probe';
    document.body.textContent = 'An agent would wait for your answer here.';
});";

macro_rules! report {
    ($($message:tt)*) => {
        tracing::info!(target: "query_pass::approval_probe", $($message)*)
    };
}

fn main() -> Result<(), Box<dyn Error>> {
    query_pass::logging::init();
    let started = Instant::now();

    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();

    let app = tauri::Builder::default()
        .setup(|app| {
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let mut tray = TrayIconBuilder::new()
                .menu(&Menu::with_items(app, &[&quit])?)
                .on_menu_event(|app, _| app.exit(0));
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            report!("tray icon created");

            let handle = app.handle().clone();
            thread::spawn(move || {
                if let Err(error) = show_window_and_notification(&handle) {
                    tracing::error!(target: "query_pass::approval_probe", %error, "probe failed");
                    handle.exit(1);
                }
            });
            let handle = app.handle().clone();
            thread::spawn(move || {
                thread::sleep(END_AFTER);
                handle.exit(0);
            });
            Ok(())
        })
        .build(context)?;

    let code = app.run_return(move |app, event| {
        let at = started.elapsed().as_secs_f32();
        match event {
            RunEvent::Ready => report!(at, windows = app.webview_windows().len(), "running"),
            // No code means that the last window was closed. `AppHandle::exit` always gives one.
            RunEvent::ExitRequested {
                code: None, api, ..
            } => {
                api.prevent_exit();
                report!(at, "last window closed, still running");
            }
            RunEvent::WindowEvent { label, event, .. } => report!(at, label, ?event, "window"),
            RunEvent::TrayIconEvent(event) => report!(at, ?event, "tray"),
            RunEvent::MenuEvent(event) => report!(at, ?event, "menu"),
            RunEvent::Exit => report!(at, "exit"),
            _ => {}
        }
    });
    std::process::exit(code)
}

/// Runs on its own thread: it waits for the click on the notification.
fn show_window_and_notification(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    thread::sleep(WINDOW_AFTER);

    let window =
        WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::External("about:blank".parse()?))
            .title("query-pass: approval probe")
            .initialization_script(PAGE)
            .inner_size(480.0, 240.0)
            .build()?;
    report!(focused = window.is_focused()?, "window created");

    let notification = Notification::new()
        .appname("query-pass")
        .summary("query-pass")
        .body("An agent is waiting for your answer")
        .urgency(Urgency::Critical)
        .action("default", "Open")
        .show()?;
    report!(id = notification.id(), "notification accepted");

    notification.wait_for_action(|action| {
        report!(action, "notification answered");
        if action == "default" {
            let focused = window.set_focus();
            report!(?focused, "window asked for focus");
        }
    });
    Ok(())
}
