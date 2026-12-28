//! How the app starts, stays in the background and ends.

use std::time::Duration;

use query_pass_application::{
    activity_log::expire,
    agent::{AgentAnswer, AgentRequest},
};
use query_pass_domain::activity::AgentId;
use query_pass_infrastructure::clock::SystemClock;
use query_pass_ipc::{quit_mark, socket_path};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent, async_runtime::spawn};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::sleep,
};

use crate::{
    composition::Services,
    socket::{self, Answers},
    tray,
    windows::{self, ApprovalScreen},
};

/// Starts without a window, for agents.
pub const BACKGROUND: &str = "--background";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub fn is_background(arguments: impl IntoIterator<Item = String>) -> bool {
    arguments.into_iter().any(|argument| argument == BACKGROUND)
}

/// The user has chosen "Quit": agents must not bring the app back.
pub(crate) fn quit(app: &AppHandle) {
    let marked = socket_path()
        .map_err(std::io::Error::other)
        .and_then(|socket| std::fs::write(quit_mark(&socket), ""));
    if let Err(error) = marked {
        tracing::warn!(%error, "agents can start the app again");
    }
    app.exit(0);
}

/// Whether the app may start. Only the user can lift the mark, by opening it.
pub fn may_start(is_background: bool) -> bool {
    let Ok(socket) = socket_path() else {
        return true;
    };
    let mark = quit_mark(&socket);
    if is_background {
        return !mark.exists();
    }
    // Usually there is none.
    let _ = std::fs::remove_file(mark);
    true
}

pub(crate) fn started(app: &AppHandle, is_background: bool) -> tauri::Result<()> {
    let services = app.state::<Services>();
    services.desk.use_screen(ApprovalScreen::new(app));
    tray::build(app)?;
    if !is_background {
        windows::show_main(app);
    }

    let handle = app.clone();
    spawn(async move {
        if let Err(error) = asked_to_end().await {
            tracing::warn!(%error, "the app will not notice when the session ends");
            return;
        }
        handle.exit(0);
    });

    let handle = app.clone();
    spawn(async move {
        // The user can still work without agents.
        if let Err(error) = serve_agents(handle).await {
            tracing::error!(%error, "agents cannot reach the app");
        }
    });

    let store = services.store.clone();
    spawn(async move {
        loop {
            // The storage has logged the reason.
            let _ = expire(&store, &SystemClock).await;
            sleep(DAY).await;
        }
    });
    Ok(())
}

async fn serve_agents(app: AppHandle) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let listener = socket::listen(&socket_path()?)?;
    socket::serve(listener, socket::own_user()?, app).await;
    Ok(())
}

impl Answers for AppHandle {
    async fn ask(
        &self,
        request: AgentRequest,
        cancelled: impl Future<Output = ()> + Send,
    ) -> AgentAnswer {
        self.state::<Services>().ask(request, cancelled).await
    }

    fn gone(&self, agent: AgentId) {
        if self.state::<Services>().desk.forget_agent(agent) {
            tray::refresh(self);
        }
    }
}

/// The end of the session or Ctrl-C. Without this the tunnels would stay behind.
async fn asked_to_end() -> std::io::Result<()> {
    let mut signals = [
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
        signal(SignalKind::hangup())?,
    ];
    let [terminate, interrupt, hang_up] = &mut signals;
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
        _ = hang_up.recv() => {}
    }
    Ok(())
}

pub(crate) fn on_event(app: &AppHandle, event: RunEvent) {
    match event {
        // No code means that the last window was closed. The tray icon stays.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        RunEvent::WindowEvent { label, event, .. } => on_window_event(app, &label, &event),
        RunEvent::Exit => app.state::<Services>().close(),
        _ => {}
    }
}

fn on_window_event(app: &AppHandle, label: &str, event: &WindowEvent) {
    match (label, event) {
        // Running statements and their results stay.
        (windows::MAIN, WindowEvent::CloseRequested { api, .. }) => {
            api.prevent_close();
            if let Some(window) = app.get_webview_window(windows::MAIN) {
                let _ = window.hide();
            }
        }
        (windows::APPROVAL, WindowEvent::CloseRequested { .. }) => {
            app.state::<Services>().desk.refuse_all();
        }
        (windows::APPROVAL, WindowEvent::Destroyed) => {
            app.state::<Services>().desk.window_gone();
        }
        _ => {}
    }
}
