use query_pass_domain::ports::Background;

/// Runs the work as a task of Tokio, so it ends with the app at the latest.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tasks;

impl Background for Tasks {
    fn run(&self, work: impl Future<Output = ()> + Send + 'static) {
        tokio::spawn(work);
    }
}
