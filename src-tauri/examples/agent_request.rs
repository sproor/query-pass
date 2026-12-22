//! Sends requests to the running app, as `query-pass-mcp` does for an agent.
//!
//! ```text
//! cargo run -p query-pass --example agent_request -- prod "SELECT id, email FROM users"
//! cargo run -p query-pass --example agent_request -- prod "SELECT 1" "SELECT 2" --cancel-after 5
//! ```
//!
//! Every statement is a request of its own, and all of them are sent at once.

use std::{
    error::Error,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    process::ExitCode,
    thread,
    time::Duration,
};

use query_pass_ipc::{
    Call, Environment, ReplyBody, Request, RequestBody, VERSION, encode, read_reply, socket_path,
};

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
    let (mut statements, mut cancel_after, mut agent) =
        (Vec::new(), None, "sample agent".to_owned());
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--cancel-after" => {
                let seconds = arguments.next().and_then(|text| text.parse().ok());
                cancel_after = seconds.map(Duration::from_secs);
            }
            "--name" => agent = arguments.next().unwrap_or_default(),
            _ => statements.push(argument),
        }
    }
    match ask(environment, &agent, &statements, cancel_after) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("no answer from query-pass: {error}. Is it running?");
            ExitCode::FAILURE
        }
    }
}

fn ask(
    environment: Environment,
    agent: &str,
    statements: &[String],
    cancel_after: Option<Duration>,
) -> Result<(), Box<dyn Error>> {
    let mut stream = UnixStream::connect(socket_path()?)?;
    let reader = BufReader::new(stream.try_clone()?);
    let message = |id, body| {
        encode(&Request {
            version: VERSION,
            id,
            body,
        })
    };
    let mut cancels = Vec::new();
    for (id, sql) in (0..).zip(statements) {
        let call = Call::Query {
            agent: agent.to_owned(),
            environment,
            sql: sql.clone(),
        };
        stream.write_all(&message(id, RequestBody::Call(call))?)?;
        cancels.extend(message(id, RequestBody::Cancel)?);
    }
    if let Some(time) = cancel_after {
        thread::spawn(move || {
            thread::sleep(time);
            // The app may have ended.
            let _ = stream.write_all(&cancels);
        });
    }

    for line in reader.lines().take(statements.len()) {
        let reply = read_reply(line?.as_bytes()).map_err(|broken| broken.reason)?;
        let sql = reply
            .id
            .and_then(|id| statements.get(usize::try_from(id).ok()?));
        let text = match reply.body {
            ReplyBody::Answer { text, .. } => text,
            ReplyBody::Error(error) => error.to_string(),
        };
        println!("{}\n  {text}", sql.map_or("", String::as_str));
    }
    Ok(())
}
