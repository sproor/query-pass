use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use query_pass_domain::ports::TunnelError;
use tokio::process::{Child, Command};

/// Dropping the last one ends the process.
pub(super) type Process = Arc<Mutex<Child>>;

/// Every `ssh` that this app has started, also while its tunnel still opens.
#[derive(Debug, Clone, Default)]
pub(super) struct Processes(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    is_closing: bool,
    running: Vec<Weak<Mutex<Child>>>,
}

impl Processes {
    pub(super) fn start(&self, command: &mut Command) -> Result<Process, TunnelError> {
        // Held until the process is in the list, so `end_all` cannot miss it.
        let mut state = lock(&self.0);
        if state.is_closing {
            return Err(TunnelError::Ended("the app is closing".to_owned()));
        }
        let child = command.kill_on_drop(true).spawn();
        let child = child.map_err(|error| TunnelError::NotStarted(error.to_string()))?;
        let process = Arc::new(Mutex::new(child));
        state.running.retain(|known| known.strong_count() > 0);
        state.running.push(Arc::downgrade(&process));
        Ok(process)
    }

    /// Ends every process before it returns, and lets no other start.
    pub(super) fn end_all(&self) {
        let mut state = lock(&self.0);
        state.is_closing = true;
        for process in state.running.drain(..).filter_map(|known| known.upgrade()) {
            end(&process);
        }
    }
}

pub(super) fn end(process: &Process) {
    // An error means that it has ended already.
    let _ = lock(process).start_kill();
}

pub(super) fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}
