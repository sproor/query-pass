//! Starts a normal and a read-only server with sample data and keeps them until Ctrl-C.

use std::error::Error;

use query_pass_testkit::{MySql, fixtures};
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut terminated = signal(SignalKind::terminate())?;
    let servers = [
        ("normal", MySql::start()?),
        ("read-only", MySql::start_read_only()?),
    ];

    for (kind, server) in &servers {
        println!("{kind} server: {}:{}", server.host(), server.port());
    }
    for login in [
        fixtures::DIRECT,
        fixtures::THROUGH_ROLE,
        fixtures::SOME_COLUMNS,
    ] {
        println!("login: {} / {}", login.user, login.password);
    }
    println!("Press Ctrl-C to stop both servers.");

    tokio::select! {
        result = tokio::signal::ctrl_c() => result?,
        _ = terminated.recv() => {}
    }

    for (kind, server) in servers {
        server.stop()?;
        println!("{kind} server stopped");
    }
    Ok(())
}
