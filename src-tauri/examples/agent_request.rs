//! Starts the app and passes it requests, as agents will do.
//!
//! ```text
//! cargo run -p query-pass --example agent_request -- prod "SELECT id, email FROM users"
//! cargo run -p query-pass --example agent_request -- prod "SELECT 1" "SELECT 2" --cancel-after 5
//! ```
//!
//! Every statement is a request of its own, and all of them are sent at once. The statements
//! behind `--after 30` are sent 30 seconds after the start, for example to turn masking off
//! first. The app keeps running until the last answer, or with `--stay` until it is quit from the
//! tray.

use std::{process::ExitCode, time::Duration};

use query_pass::composition::Services;
use query_pass_application::agent::AgentRequest;
use query_pass_domain::{activity::Question, profile::Environment};
use tauri::{Manager, async_runtime::spawn};
use tokio::time::sleep;

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let environment = match arguments.next().as_deref() {
        Some("prod") => Environment::Prod,
        Some("local") => Environment::Local,
        _ => {
            eprintln!("write prod or local, and then one or more statements");
            return ExitCode::FAILURE;
        }
    };
    let (mut statements, mut stays) = (Vec::new(), false);
    let (mut after, mut cancel_after) = (Duration::ZERO, None);
    let seconds = |text: Option<String>| {
        let seconds = text.and_then(|text| text.parse().ok());
        seconds.map(Duration::from_secs)
    };
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--stay" => stays = true,
            "--after" => after = seconds(arguments.next()).unwrap_or_default(),
            "--cancel-after" => cancel_after = seconds(arguments.next()),
            _ => statements.push((after, argument)),
        }
    }

    query_pass::run_with(!stays, move |app| {
        let app = app.clone();
        spawn(async move {
            let requests = statements
                .into_iter()
                .enumerate()
                .map(|(index, (after, sql))| {
                    let app = app.clone();
                    spawn(async move {
                        sleep(after).await;
                        let request = AgentRequest {
                            agent: format!("sample agent {}", index + 1),
                            environment,
                            question: Question::Query { sql: sql.clone() },
                        };
                        let cancelled = async move {
                            match cancel_after {
                                Some(time) => sleep(time).await,
                                None => std::future::pending().await,
                            }
                        };
                        let answer = app.state::<Services>().ask(request, cancelled).await;
                        println!("{sql}\n  {}", answer.text);
                    })
                });
            for request in requests.collect::<Vec<_>>() {
                let _ = request.await;
            }
            if !stays {
                app.exit(0);
            }
        });
    })
}
