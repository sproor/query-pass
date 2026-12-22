//! Which columns are hidden from agents, and the switch that shows them for a while.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use query_pass_domain::masking::MaskingSwitch;

/// The switch, shared by everything that needs it. Only the user's own window can turn it off.
#[derive(Debug, Default)]
pub struct MaskingState(Mutex<MaskingSwitch>);

impl MaskingState {
    fn switch(&self) -> MutexGuard<'_, MaskingSwitch> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Agents see real values for the next 30 minutes.
    pub fn turn_off(&self, now: SystemTime) {
        self.switch().turn_off(now);
        tracing::info!("masking turned off");
    }

    pub fn turn_on(&self) {
        self.switch().turn_on();
        tracing::info!("masking turned on");
    }

    /// How long masking still stays off. `None` if it is on.
    pub fn off_for(&self, now: SystemTime) -> Option<Duration> {
        self.switch().off_for(now)
    }
}
