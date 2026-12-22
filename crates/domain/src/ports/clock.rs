use std::time::SystemTime;

/// Goes on while the computer sleeps, so an old confirmation is old after it as well.
pub trait Clock {
    fn now(&self) -> SystemTime;
}
