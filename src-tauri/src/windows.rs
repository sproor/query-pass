//! The two windows of the app.

use query_pass_domain::activity::EntryId;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::{approval::Screen, notification::Notifications};

pub const MAIN: &str = "main";
pub const APPROVAL: &str = "approval";

/// Opens the main window, or brings the hidden one back.
pub fn show_main(app: &AppHandle) {
    let shown = match app.get_webview_window(MAIN) {
        Some(window) => window
            .show()
            .and_then(|()| window.unminimize())
            .and_then(|()| window.set_focus()),
        None => WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
            .title("query-pass")
            .inner_size(1200.0, 800.0)
            .build()
            .map(|_| ()),
    };
    if let Err(error) = shown {
        tracing::error!(%error, "the main window was not opened");
    }
}

/// Shows the questions of agents in a small window of their own.
pub struct ApprovalScreen {
    app: AppHandle,
    notifications: Notifications,
}

impl ApprovalScreen {
    /// Call it on the main thread.
    pub fn new(app: &AppHandle) -> Self {
        let handle = app.clone();
        Self {
            app: app.clone(),
            notifications: Notifications::new(move || {
                if let Some(window) = handle.get_webview_window(APPROVAL) {
                    let _ = window.set_focus();
                }
            }),
        }
    }
}

impl Screen for ApprovalScreen {
    fn open(&self) -> bool {
        let page = WebviewUrl::App("approval.html".into());
        let opened = WebviewWindowBuilder::new(&self.app, APPROVAL, page)
            .title("query-pass: an agent asks")
            .inner_size(760.0, 620.0)
            .min_inner_size(480.0, 360.0)
            // Works on X11 only. On Wayland a new window comes to the front by itself.
            .always_on_top(true)
            .build();
        match opened {
            Ok(_) => {
                tracing::info!("approval window opened");
                true
            }
            Err(error) => {
                tracing::error!(%error, "the approval window was not opened");
                false
            }
        }
    }

    fn notify(&self, id: EntryId) {
        self.notifications.show(id);
    }

    fn settled(&self, id: EntryId) {
        self.notifications.close(id);
    }

    fn close(&self) {
        if let Some(window) = self.app.get_webview_window(APPROVAL) {
            // Not `close`: that is what the user does, and it refuses everything.
            let _ = window.destroy();
        }
    }
}
