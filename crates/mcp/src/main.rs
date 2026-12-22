//! `query-pass-mcp`: a stdio MCP server that forwards requests to the app.
//!
//! It holds no password, opens no database connection and decides nothing. Stdout belongs to the
//! protocol, so everything else goes to stderr.

use std::{error::Error, process::ExitCode};

use query_pass_mcp::{app::App, server::QueryPass};
use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::{
    Layer, filter::LevelFilter, filter::Targets, layer::SubscriberExt, util::SubscriberInitExt,
};

#[tokio::main]
async fn main() -> ExitCode {
    if std::env::args().any(|argument| argument == "--version") {
        println!("query-pass-mcp {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let level = std::env::var("LOG_LEVEL").ok();
    let level = level.and_then(|level| level.parse().ok());
    let level = level.unwrap_or(LevelFilter::INFO);
    // Libraries stay at warnings: at lower levels they print whole messages.
    let filter = Targets::new()
        .with_default(level.min(LevelFilter::WARN))
        .with_target("query_pass", level);
    let lines = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(std::io::stderr);
    tracing_subscriber::registry()
        .with(lines.with_filter(filter))
        .init();

    match serve().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "query-pass-mcp ends");
            ExitCode::FAILURE
        }
    }
}

async fn serve() -> Result<(), Box<dyn Error>> {
    let app = App::beside_this_program()?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "query-pass-mcp started"
    );
    let service = QueryPass::new(app).serve(stdio()).await?;
    service.waiting().await?;
    tracing::info!("the agent has closed the connection");
    Ok(())
}
