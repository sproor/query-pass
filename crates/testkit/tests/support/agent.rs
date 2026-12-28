//! An agent, the real `query-pass-mcp`, the core of the app and a real server. Only the keyring
//! and the user are replaced.

use std::{
    collections::HashMap,
    env, fs, io,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use query_pass::{
    approval::{APPROVE_LOCK, Desk, Screen},
    logging,
    socket::{self, Answers},
};
use query_pass_application::{
    agent::{AgentAnswer, AgentQueries, AgentRequest},
    connections::{Connections, SaveRequest},
    masking_settings::MaskingState,
};
use query_pass_domain::{
    activity::{ActivityFilter, AgentId, EntryId, SavedActivity},
    ports::{ActivityLog, SecretError, SecretStore},
    profile::{ConnectionSettings, Environment, ProfileId, Secret, Tls},
};
use query_pass_infrastructure::{
    background::Tasks,
    clock::SystemClock,
    mysql::{AgentReads, MySql},
    sqlite::Storage,
    ssh::SshTunnels,
};
use query_pass_testkit::{MySql as Server, fixtures::DIRECT};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin},
    sync::{Mutex as AsyncMutex, oneshot},
    time::{sleep, timeout},
};
use tracing_subscriber::{filter::LevelFilter, util::SubscriberInitExt};

/// Longer than any answer may take.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default)]
pub struct MemoryKeyring(Arc<Mutex<HashMap<String, Secret>>>);

impl SecretStore for MemoryKeyring {
    async fn password(&self, id: &ProfileId) -> Result<Option<Secret>, SecretError> {
        Ok(self.0.lock().unwrap().get(&id.0).cloned())
    }

    async fn save_password(&self, id: &ProfileId, password: &Secret) -> Result<(), SecretError> {
        let mut passwords = self.0.lock().unwrap();
        passwords.insert(id.0.clone(), password.clone());
        Ok(())
    }

    async fn delete_password(&self, id: &ProfileId) -> Result<(), SecretError> {
        self.0.lock().unwrap().remove(&id.0);
        Ok(())
    }
}

/// Everything the app and the MCP server have written at the `debug` level.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// One for the whole test program.
    fn start() -> Self {
        static LOG: OnceLock<Log> = OnceLock::new();
        let start = || {
            let log = Self::default();
            let writer = log.clone();
            logging::subscriber(LevelFilter::DEBUG, false, move || writer.clone()).init();
            log
        };
        LOG.get_or_init(start).clone()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// What the user does with every question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum User {
    Approves,
    /// And does not want to be asked about this agent for an hour.
    Allows,
    Refuses,
    IsAway,
}

#[derive(Clone)]
struct Window {
    desk: Desk,
    user: Arc<Mutex<User>>,
    runtime: tokio::runtime::Handle,
}

impl Screen for Window {
    fn open(&self) -> bool {
        true
    }

    fn notify(&self, id: EntryId) {
        let (desk, user) = (self.desk.clone(), *self.user.lock().unwrap());
        self.runtime.spawn(async move {
            match user {
                User::Approves => {
                    sleep(APPROVE_LOCK + Duration::from_millis(20)).await;
                    desk.answer(id, true);
                }
                User::Allows => {
                    sleep(APPROVE_LOCK + Duration::from_millis(20)).await;
                    desk.allow(id);
                }
                User::Refuses => {
                    desk.answer(id, false);
                }
                User::IsAway => {}
            }
        });
    }

    fn settled(&self, _id: EntryId) {}

    fn close(&self) {
        self.desk.window_gone();
    }
}

type Tunnels = SshTunnels;
type Queries = AgentQueries<
    Storage,
    MemoryKeyring,
    MySql<Tunnels>,
    Tunnels,
    AgentReads<Tunnels>,
    Desk,
    SystemClock,
    Tasks,
>;

#[derive(Clone)]
struct Core(Arc<Queries>, Desk);

impl Answers for Core {
    async fn ask(
        &self,
        request: AgentRequest,
        cancelled: impl Future<Output = ()> + Send,
    ) -> AgentAnswer {
        self.0.handle(request, cancelled).await
    }

    fn gone(&self, agent: AgentId) {
        self.1.forget_agent(agent);
    }
}

pub struct App {
    pub desk: Desk,
    pub store: Storage,
    pub masking: Arc<MaskingState>,
    pub connections: Connections<Storage, MemoryKeyring, MySql<Tunnels>, Tunnels>,
    pub log: Log,
    user: Arc<Mutex<User>>,
    dir: TempDir,
}

impl App {
    /// The server is there twice: as "main" in `Prod` and as "local" in `Local`.
    pub async fn start(server: &Server) -> Self {
        let log = Log::start();
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        fs::create_dir(&run).unwrap();
        fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).unwrap();

        let store = Storage::open(&dir.path().join("data")).unwrap();
        let mysql = MySql::new(SshTunnels::default());
        let connections = Connections {
            store: store.clone(),
            secrets: MemoryKeyring::default(),
            rights: mysql.clone(),
            tunnels: SshTunnels::default(),
        };
        let (desk, masking) = (Desk::default(), Arc::new(MaskingState::default()));
        let user = Arc::new(Mutex::new(User::Approves));
        desk.use_screen(Window {
            desk: desk.clone(),
            user: Arc::clone(&user),
            runtime: tokio::runtime::Handle::current(),
        });
        let queries = AgentQueries::new(
            connections.clone(),
            AgentReads::new(mysql),
            desk.clone(),
            SystemClock,
            Tasks,
            Arc::clone(&masking),
        );
        let listener = socket::listen(&run.join("query-pass/app.sock")).unwrap();
        let core = Core(Arc::new(queries), desk.clone());
        tokio::spawn(socket::serve(listener, socket::own_user().unwrap(), core));

        let app = Self {
            desk,
            store,
            masking,
            connections,
            log,
            user,
            dir,
        };
        app.add(server, "main", Environment::Prod, true).await;
        app.add(server, "local", Environment::Local, true).await;
        app
    }

    pub async fn add(
        &self,
        server: &Server,
        id: &str,
        environment: Environment,
        available_to_agents: bool,
    ) {
        let settings = ConnectionSettings {
            id: ProfileId(id.to_owned()),
            name: format!("Connection {id}"),
            environment,
            host: server.host().to_owned(),
            port: server.port(),
            user: DIRECT.user.to_owned(),
            tunnel: None,
            tls: Tls::Off,
            available_to_agents,
        };
        let request = SaveRequest {
            settings,
            password: Some(Secret::new(DIRECT.password.to_owned())),
            without_check: false,
        };
        self.connections.save(request).await.unwrap();
    }

    /// Changes nothing but the port of a connection.
    pub async fn move_to_port(&self, id: &ProfileId, port: u16) {
        let listed = self.connections.list().await.unwrap();
        let found = listed.into_iter().find(|it| it.connection.id() == id);
        let mut settings = found.unwrap().connection.settings().clone();
        settings.port = port;
        let request = SaveRequest {
            settings,
            password: None,
            without_check: false,
        };
        self.connections.save(request).await.unwrap();
    }

    pub fn user(&self, user: User) {
        *self.user.lock().unwrap() = user;
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.path().join("run/query-pass/app.sock")
    }

    /// Starts the real program and introduces an agent to it.
    pub async fn agent(&self, name: &str) -> Agent {
        let mut child = tokio::process::Command::new(mcp_program())
            .env("XDG_RUNTIME_DIR", self.dir.path().join("run"))
            .env("LOG_LEVEL", "debug")
            // Nothing may be started when the test has a mistake.
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut errors = BufReader::new(child.stderr.take().unwrap()).lines();
        let mut log = self.log.clone();
        tokio::spawn(async move {
            while let Ok(Some(line)) = errors.next_line().await {
                let _ = io::Write::write(&mut log, format!("{line}\n").as_bytes());
            }
        });

        let waiting: Waiting = Arc::default();
        let answered = Arc::clone(&waiting);
        tokio::spawn(async move {
            while let Ok(Some(line)) = output.next_line().await {
                // Everything on stdout is a message of the protocol.
                let message: Value = serde_json::from_str(&line).unwrap();
                let id = message["id"].as_u64();
                let answer = id.and_then(|id| answered.lock().unwrap().remove(&id));
                if let Some(answer) = answer {
                    let _ = answer.send(message);
                }
            }
            answered.lock().unwrap().clear();
        });

        let agent = Agent {
            input: AsyncMutex::new(input),
            waiting,
            next_id: AtomicU64::new(1),
            _child: child,
        };
        let introduction = json!({"protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": name, "version": "1"}});
        let started = agent.request("initialize", introduction).await;
        assert!(started.await_it().await["result"].is_object());
        agent
            .send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        agent
    }

    /// The newest entries first.
    pub async fn entries(&self) -> Vec<SavedActivity> {
        let filter = ActivityFilter::default();
        self.store.entries(filter, None, 10_000).await.unwrap()
    }
}

/// Built here, because Cargo does not build the program of another package for a test.
fn mcp_program() -> PathBuf {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    let build = || {
        let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let output = Command::new(cargo)
            .args([
                "build",
                "--locked",
                "-p",
                "query-pass-mcp",
                "--bin",
                "query-pass-mcp",
            ])
            .arg("--message-format=json")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let messages = text.lines().map(|line| serde_json::from_str(line).unwrap());
        let programs: Vec<_> = messages
            .filter_map(|message: Value| message["executable"].as_str().map(PathBuf::from))
            .collect();
        programs.last().unwrap().clone()
    };
    PROGRAM.get_or_init(build).clone()
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

/// Speaks MCP to a `query-pass-mcp` of its own.
pub struct Agent {
    input: AsyncMutex<ChildStdin>,
    waiting: Waiting,
    next_id: AtomicU64,
    _child: Child,
}

/// A request that was sent.
pub struct Sent {
    pub id: u64,
    answer: oneshot::Receiver<Value>,
}

impl Sent {
    pub async fn await_it(self) -> Value {
        let answer = timeout(PATIENCE, self.answer).await;
        // The first one: no answer in time. The second one: query-pass-mcp has ended.
        answer.unwrap().unwrap()
    }

    /// The text and whether it is marked as an error.
    pub async fn text(self) -> (String, bool) {
        let message = self.await_it().await;
        if let Some(error) = message["error"]["message"].as_str() {
            return (error.to_owned(), true);
        }
        let result = &message["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        (text, result["isError"] == json!(true))
    }
}

impl Agent {
    pub async fn write(&self, bytes: &[u8]) {
        let mut input = self.input.lock().await;
        input.write_all(bytes).await.unwrap();
        input.write_all(b"\n").await.unwrap();
        input.flush().await.unwrap();
    }

    pub async fn send(&self, message: &Value) {
        self.write(message.to_string().as_bytes()).await;
    }

    pub async fn request(&self, method: &str, parameters: Value) -> Sent {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, answer) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, sender);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": parameters});
        self.send(&message).await;
        Sent { id, answer }
    }

    pub async fn start(&self, tool: &str, arguments: Value) -> Sent {
        let parameters = json!({"name": tool, "arguments": arguments});
        self.request("tools/call", parameters).await
    }

    pub async fn call(&self, tool: &str, arguments: Value) -> (String, bool) {
        self.start(tool, arguments).await.text().await
    }

    pub async fn query(&self, environment: &str, sql: &str) -> (String, bool) {
        let arguments = json!({"environment": environment, "sql": sql});
        self.call("query", arguments).await
    }

    pub async fn cancel(&self, id: u64) {
        self.send(
            &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": id}}),
        )
        .await;
    }
}
