//! The app with invented data, to look at it without a real connection. Start it with
//! `scripts/try-app.sh`.
//!
//! It starts a disposable MySQL and the app with folders of their own, and sends requests like an
//! agent. The passwords stay in memory, the real keyring is not touched. At the end everything is
//! deleted.

use std::{
    env,
    error::Error,
    fs::{self, Permissions},
    io::{self, BufRead, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode},
    sync::mpsc,
    thread::{sleep, spawn},
    time::Duration,
};

use query_pass_application::connections::{Connections, SaveRequest};
use query_pass_domain::profile::{ConnectionSettings, Environment, ProfileId, Secret, Tls};
use query_pass_infrastructure::{
    keyring::Keyring,
    mysql::MySql as MySqlAdapter,
    sqlite::{Storage, data_dir},
    ssh::SshTunnels,
};
use query_pass_testkit::{MySql, fixtures::DIRECT};
use tokio::signal::unix::{SignalKind, signal};

/// Starts only the app, with the port of the server.
const APP: &str = "--app";
const START_LIMIT: Duration = Duration::from_secs(30);

fn main() -> ExitCode {
    let mut arguments = env::args().skip(1);
    let result = match (arguments.next().as_deref(), arguments.next()) {
        (Some(APP), Some(port)) => return app(&port),
        _ => try_it(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn app(port: &str) -> ExitCode {
    if let Err(error) = add_connections(port) {
        eprintln!("the sample connections could not be added: {error}");
        return ExitCode::FAILURE;
    }
    query_pass::run()
}

#[tokio::main]
async fn add_connections(port: &str) -> Result<(), Box<dyn Error>> {
    // The first use chooses the real keyring, so it has to happen before the other choice.
    let _ = keyring::Entry::store_status();
    keyring_core::set_default_store(keyring_core::mock::Store::new()?);

    let tunnels = SshTunnels::default();
    let connections = Connections {
        store: Storage::open(&data_dir()?)?,
        secrets: Keyring,
        rights: MySqlAdapter::new(tunnels.clone()),
        tunnels,
    };
    for (id, name, environment) in [
        ("main", "Main server", Environment::Prod),
        ("local", "My computer", Environment::Local),
    ] {
        let settings = ConnectionSettings {
            id: ProfileId(id.to_owned()),
            name: name.to_owned(),
            environment,
            host: "127.0.0.1".to_owned(),
            port: port.parse()?,
            user: DIRECT.user.to_owned(),
            tunnel: None,
            tls: Tls::Off,
            available_to_agents: true,
        };
        let request = SaveRequest {
            settings,
            password: Some(Secret::new(DIRECT.password.to_owned())),
            without_check: false,
        };
        connections.save(request).await?;
    }
    Ok(())
}

/// Folders of the app and the variables that lead to them.
struct Place {
    dir: tempfile::TempDir,
    variables: Vec<(&'static str, PathBuf)>,
}

impl Place {
    fn new() -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("query-pass-try-")
            .tempdir()?;
        let mut variables = Vec::new();
        for (name, folder) in [
            ("XDG_RUNTIME_DIR", "run"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
        ] {
            let folder = dir.path().join(folder);
            fs::create_dir(&folder)?;
            fs::set_permissions(&folder, Permissions::from_mode(0o700))?;
            variables.push((name, folder));
        }
        // Programs look for the display in the folder that has just been replaced.
        if let (Some(run), Some(display)) = (
            env::var_os("XDG_RUNTIME_DIR"),
            env::var_os("WAYLAND_DISPLAY"),
        ) {
            variables.push(("WAYLAND_DISPLAY", Path::new(&run).join(display)));
        }
        Ok(Self { dir, variables })
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command.envs(self.variables.iter().map(|(name, path)| (name, path)));
        command
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("run/query-pass/app.sock")
    }

    /// For `claude --mcp-config`. An agent has to find this app and not the real one.
    fn write_agent_config(&self, mcp: &Path) -> io::Result<PathBuf> {
        let mut variables = serde_json::Map::new();
        for (name, path) in &self.variables {
            variables.insert((*name).to_owned(), path.display().to_string().into());
        }
        let server = serde_json::json!({ "command": mcp, "env": variables });
        let config = serde_json::json!({ "mcpServers": { "query-pass": server } });
        let file = self.dir.path().join("mcp.json");
        fs::write(&file, config.to_string())?;
        Ok(file)
    }
}

/// Stops the app however this program ends.
struct App(Child);

impl App {
    fn has_ended(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // The same as "Quit" in the tray. `kill` would leave no time to clean up.
        let id = self.0.id().to_string();
        let _ = Command::new("/usr/bin/kill").args(["-TERM", &id]).status();
        let _ = self.0.wait();
    }
}

fn try_it() -> Result<(), Box<dyn Error>> {
    let own = env::current_exe()?;
    let examples = own.parent().ok_or("no directory")?;
    let sender = examples.join("agent_request");
    let mcp = examples.with_file_name("query-pass-mcp");
    if !sender.is_file() || !mcp.is_file() {
        return Err("start this with scripts/try-app.sh, it builds everything first".into());
    }

    println!("Starting a disposable MySQL and the app...");
    let server = MySql::start()?;
    let place = Place::new()?;
    let port = server.port().to_string();
    let mut command = place.command(&own);
    if env::var_os("LOG_LEVEL").is_none() {
        command.env("LOG_LEVEL", "warn");
    }
    let mut app = App(command.args([APP, &port]).spawn()?);
    let mut waited = Duration::ZERO;
    while !place.socket().exists() {
        if app.has_ended() || waited > START_LIMIT {
            return Err("the app did not start. If query-pass runs already, quit it first".into());
        }
        sleep(Duration::from_millis(100));
        waited += Duration::from_millis(100);
    }

    let config = place.write_agent_config(&mcp)?;
    println!("{HELP}");
    println!("To ask from Claude Code, run this in another terminal:");
    println!(
        "  claude --strict-mcp-config --mcp-config {}",
        config.display()
    );
    println!("To ask from Codex:");
    println!("  codex {}\n", codex_options(&mcp, &place));

    // Read elsewhere, so that "Quit" in the tray ends this program as well.
    let (lines, typed) = mpsc::channel();
    let ended = lines.clone();
    spawn(move || wait_for_signal().map(|()| ended.send("q".to_owned())));
    spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
        }
        let _ = lines.send("q".to_owned());
    });
    while !app.has_ended() {
        match typed.recv_timeout(Duration::from_millis(200)) {
            Ok(line) if line.trim() == "q" => break,
            Ok(line) => send(&place, &sender, line.trim())?,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    println!("Stopping the app and the server...");
    drop(app);
    server.stop()?;
    Ok(())
}

/// Ctrl-C or the end of the session. Without this the server and the folders would stay behind.
#[tokio::main(flavor = "current_thread")]
async fn wait_for_signal() -> io::Result<()> {
    let mut terminated = signal(SignalKind::terminate())?;
    let mut closed = signal(SignalKind::hangup())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminated.recv() => Ok(()),
        _ = closed.recv() => Ok(()),
    }
}

const HELP: &str = "
Type a number and Enter. The answers appear here.
  1  one question on Prod: approve it, refuse it, or wait 2 minutes
     (after a refusal the same query is not shown again for 10 minutes)
  2  three questions at the same time, from one agent: an hour without questions ends all three
  3  a long statement: it has to be scrolled to its end
  4  a statement and a name with letters that deceive the eye
  5  a question that the agent takes back after 5 seconds
  6  more questions than one agent may have waiting
  7  a query on Local: it needs no approval
  q  end everything and delete it
Anything else is sent to Prod as SQL.
";

fn send(place: &Place, sender: &Path, line: &str) -> io::Result<()> {
    let users = "SELECT id, name, email, phone FROM users";
    let mut command = place.command(sender);
    match line {
        "" => {
            println!("{HELP}");
            return Ok(());
        }
        "1" => command.args(["prod", users]),
        "2" => command.args([
            "prod",
            users,
            "SELECT COUNT(*) FROM orders",
            "SELECT u.name, o.total FROM users u JOIN orders o ON o.user_id = u.id",
        ]),
        "3" => command.args(["prod", &long_statement()]),
        "4" => command.args([
            "prod",
            "SELECT id FROM users WHERE name <> '\u{41e}scar\u{202e}elpmaxE'",
            "--name",
            "Cl\u{430}ude\u{200b}",
        ]),
        "5" => command.args(["prod", users, "--cancel-after", "5"]),
        "6" => command.args([
            "prod", "SELECT 1", "SELECT 2", "SELECT 3", "SELECT 4", "SELECT 5",
        ]),
        "7" => command.args(["local", users]),
        sql => command.args(["prod", sql]),
    };
    let mut asking = command.spawn()?;
    // The answer can take 2 minutes, and more questions can come meanwhile.
    spawn(move || {
        let _ = asking.wait();
        let _ = io::stdout().flush();
    });
    Ok(())
}

fn long_statement() -> String {
    let sums = (1..45).map(|step| {
        let limit = step * 10;
        format!("    SUM(CASE WHEN o.total > {limit} THEN 1 ELSE 0 END) AS over_{limit}")
    });
    let sums: Vec<_> = sums.collect();
    format!(
        "SELECT u.id, u.name,\n{}\nFROM users u\nJOIN orders o ON o.user_id = u.id\nGROUP BY u.id, u.name",
        sums.join(",\n")
    )
}

fn codex_options(mcp: &Path, place: &Place) -> String {
    let server = "mcp_servers.query_pass";
    let mut options = vec![
        format!("-c '{server}.command=\"{}\"'", mcp.display()),
        format!("-c '{server}.tool_timeout_sec=180'"),
    ];
    for (name, path) in &place.variables {
        options.push(format!("-c '{server}.env.{name}=\"{}\"'", path.display()));
    }
    options.join(" ")
}
