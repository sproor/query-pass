/// Work that goes on when nobody waits for it any more.
pub trait Background {
    /// Starts the work at once.
    fn run(&self, work: impl Future<Output = ()> + Send + 'static);
}
