use std::time::{Duration, SystemTime};

/// How long masking stays off.
pub const OFF_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Whether agents see real values. It lives in memory only, so masking is on after a restart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MaskingSwitch {
    off_since: Option<SystemTime>,
}

impl MaskingSwitch {
    pub fn turn_off(&mut self, now: SystemTime) {
        self.off_since = Some(now);
    }

    pub fn turn_on(&mut self) {
        self.off_since = None;
    }

    /// How long masking still stays off. `None` if it is on, also when the clock was set back.
    pub fn off_for(&self, now: SystemTime) -> Option<Duration> {
        let passed = now.duration_since(self.off_since?).ok()?;
        OFF_LIMIT.checked_sub(passed).filter(|left| !left.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masking_comes_back_by_itself() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        let mut switch = MaskingSwitch::default();
        assert_eq!(switch.off_for(start), None);

        switch.turn_off(start);
        assert_eq!(switch.off_for(start), Some(minutes(30)));
        assert_eq!(switch.off_for(start + minutes(29)), Some(minutes(1)));
        assert_eq!(switch.off_for(start + minutes(30)), None);
        assert_eq!(switch.off_for(start - minutes(1)), None);

        switch.turn_on();
        assert_eq!(switch.off_for(start), None);
    }
}
