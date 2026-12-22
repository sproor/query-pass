//! Diagnostic log: stderr, with the level taken from `LOG_LEVEL`.

use std::io::IsTerminal;

use tracing::{Subscriber, level_filters::LevelFilter};
use tracing_subscriber::{
    Layer, filter::Targets, fmt::MakeWriter, layer::SubscriberExt, util::SubscriberInitExt,
};

const LEVEL_VARIABLE: &str = "LOG_LEVEL";

/// Starts logging. A second call in the same process does nothing.
pub fn init() {
    let requested = std::env::var(LEVEL_VARIABLE).ok();
    let level = requested.as_deref().map(str::parse::<LevelFilter>);
    let level_or_default = match level {
        Some(Ok(level)) => level,
        Some(Err(_)) | None => LevelFilter::INFO,
    };

    let started = subscriber(
        level_or_default,
        std::io::stderr().is_terminal(),
        std::io::stderr,
    );
    let started = started.try_init();

    if started.is_ok() && matches!(level, Some(Err(_))) {
        tracing::warn!("{LEVEL_VARIABLE} is not a known level, using info");
    }
}

/// The same log written elsewhere, so a test can read it.
pub fn subscriber<W>(level: LevelFilter, colours: bool, output: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let lines = tracing_subscriber::fmt::layer()
        .with_ansi(colours)
        .with_writer(output);
    tracing_subscriber::registry().with(lines.with_filter(filter_for(level)))
}

/// Libraries stay at `WARN`: at lower levels some of them print what they send, passwords included.
fn filter_for(level: LevelFilter) -> Targets {
    Targets::new()
        .with_default(level.min(LevelFilter::WARN))
        .with_target("query_pass", level)
}

#[cfg(test)]
mod tests {
    use tracing::Level;

    use super::*;

    #[test]
    fn debug_level_covers_every_crate_of_the_app() {
        let filter = filter_for(LevelFilter::DEBUG);

        assert!(filter.would_enable("query_pass::logging", &Level::DEBUG));
        assert!(filter.would_enable("query_pass_domain::statement", &Level::DEBUG));
    }

    #[test]
    fn debug_level_keeps_libraries_at_warnings() {
        let filter = filter_for(LevelFilter::DEBUG);

        assert!(filter.would_enable("mysql_async", &Level::WARN));
        assert!(!filter.would_enable("mysql_async", &Level::INFO));
    }

    #[test]
    fn error_level_also_quiets_libraries() {
        assert!(!filter_for(LevelFilter::ERROR).would_enable("mysql_async", &Level::WARN));
    }
}
