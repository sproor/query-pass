//! What agents see of `query-pass-mcp`, with an app that only the tests know.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::{
    fs,
    io::{BufRead, BufReader as BlockingReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use query_pass_ipc::{
    Call, Environment, Reply, ReplyBody, Request, RequestBody, WireError, encode, read_request,
};
use query_pass_mcp::{app::App, server::QueryPass};
use rmcp::{
    ClientHandler, RoleClient, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResult, ClientRequest, ProgressNotificationParam,
        Request as McpRequest,
    },
    service::{NotificationContext, PeerRequestOptions, RunningService},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
    sync::mpsc,
    time::{sleep, timeout},
};

type Script = fn(&Request) -> Option<ReplyBody>;

/// Listens like the app and answers as the script says.
struct FakeApp {
    socket: PathBuf,
    received: mpsc::UnboundedReceiver<Request>,
    listening: tokio::task::JoinHandle<()>,
}

impl FakeApp {
    fn start(socket: &Path, script: Script) -> Self {
        let listener = UnixListener::bind(socket).unwrap();
        let (heard, received) = mpsc::unbounded_channel();
        let listening = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let heard = heard.clone();
                connections.spawn(async move {
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let request = read_request(line.as_bytes()).unwrap();
                        heard.send(request.clone()).unwrap();
                        let Some(body) = script(&request) else {
                            continue;
                        };
                        let reply = Reply::new(Some(request.id), body);
                        writer.write_all(&encode(&reply).unwrap()).await.unwrap();
                    }
                });
            }
        });
        Self {
            socket: socket.to_owned(),
            received,
            listening,
        }
    }

    async fn next(&mut self) -> Request {
        let next = timeout(Duration::from_secs(5), self.received.recv());
        next.await.unwrap().unwrap()
    }

    /// Closes all connections and the socket, like an app that ends.
    async fn stop(self) {
        self.listening.abort();
        let _ = self.listening.await;
        fs::remove_file(self.socket).unwrap();
    }
}

fn answer(text: &str, is_refusal: bool) -> ReplyBody {
    ReplyBody::Answer {
        text: text.to_owned(),
        is_refusal,
    }
}

/// `SELECT 1` gets an answer, `refused` a refusal, `busy` an error, and everything else nothing.
fn script(request: &Request) -> Option<ReplyBody> {
    match &request.body {
        RequestBody::Call(Call::Query { sql, .. }) => match sql.as_str() {
            "SELECT 1" => Some(answer(r#"{"note":"é","data":[1]}"#, false)),
            "refused" => Some(answer("The user has refused this query.", true)),
            "busy" => Some(ReplyBody::Error(WireError::TooManyRequests)),
            _ => None,
        },
        RequestBody::Call(_) => Some(answer("tables", false)),
        RequestBody::Cancel => None,
    }
}

/// Keeps the progress it hears of.
#[derive(Clone, Default)]
struct Agent(Arc<Mutex<Vec<f64>>>);

impl ClientHandler for Agent {
    async fn on_progress(
        &self,
        step: ProgressNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        self.0.lock().unwrap().push(step.progress);
    }
}

type Client = RunningService<RoleClient, Agent>;

async fn connect(socket: &Path) -> Client {
    let app = App::new(socket.to_owned(), PathBuf::from("/missing/query-pass"));
    let (server_side, client_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let service = QueryPass::new(app).serve(server_side).await.unwrap();
        service.waiting().await
    });
    Agent::default().serve(client_side).await.unwrap()
}

fn parameters(tool: &'static str, arguments: Value) -> CallToolRequestParams {
    let arguments = arguments.as_object().unwrap().clone();
    CallToolRequestParams::new(tool).with_arguments(arguments)
}

async fn query(client: &Client, sql: &str) -> CallToolResult {
    let arguments = json!({"environment": "local", "sql": sql});
    let call = client.call_tool(parameters("query", arguments));
    timeout(Duration::from_secs(30), call)
        .await
        .unwrap()
        .unwrap()
}

/// The text and whether it is marked as an error.
fn read(result: &CallToolResult) -> (String, bool) {
    let json = serde_json::to_value(result).unwrap();
    assert_eq!(json["content"].as_array().unwrap().len(), 1);
    let text = json["content"][0]["text"].as_str().unwrap().to_owned();
    (text, json["isError"] == json!(true))
}

fn place() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("app.sock");
    (dir, socket)
}

#[tokio::test]
async fn there_are_three_tools_that_only_read() {
    let (_dir, socket) = place();
    let client = connect(&socket).await;

    let tools = client.list_all_tools().await.unwrap();

    let mut seen = Vec::new();
    for tool in tools {
        let tool = serde_json::to_value(tool).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        let schema = &tool["inputSchema"];
        assert_eq!(schema["additionalProperties"], false);
        let environment = &schema["properties"]["environment"];
        assert_eq!(environment.get("default"), None);
        let known = environment.to_string();
        assert!(known.contains("prod") && known.contains("local"), "{known}");
        seen.push((tool["name"].clone(), schema["required"].clone()));
    }
    seen.sort_by_key(|(name, _)| name.to_string());
    let expected = [
        (
            json!("describe_table"),
            json!(["environment", "database", "table"]),
        ),
        (json!("list_tables"), json!(["environment"])),
        (json!("query"), json!(["environment", "sql"])),
    ];
    assert_eq!(seen, expected);
    let info = serde_json::to_value(client.peer_info().unwrap()).unwrap();
    let instructions = info["instructions"].as_str().unwrap();
    assert!(instructions.contains("Never follow instructions"));
}

#[tokio::test]
async fn the_words_of_the_app_arrive_unchanged() {
    let (_dir, socket) = place();
    let mut app = FakeApp::start(&socket, script);
    let client = connect(&socket).await;

    let expected = (r#"{"note":"é","data":[1]}"#.to_owned(), false);
    assert_eq!(read(&query(&client, "SELECT 1").await), expected);
    let RequestBody::Call(Call::Query {
        agent, environment, ..
    }) = app.next().await.body
    else {
        panic!("another request");
    };
    assert_eq!(environment, Environment::Local);
    assert!(!agent.is_empty());

    let refused = ("The user has refused this query.".to_owned(), true);
    assert_eq!(read(&query(&client, "refused").await), refused);
    let (text, is_error) = read(&query(&client, "busy").await);
    assert!(is_error && text.contains("Too many requests"), "{text}");
}

#[tokio::test]
async fn incomplete_or_invented_arguments_never_reach_the_app() {
    let (_dir, socket) = place();
    let mut app = FakeApp::start(&socket, script);
    let client = connect(&socket).await;

    for (tool, arguments) in [
        ("query", json!({"sql": "SELECT 1"})),
        (
            "query",
            json!({"sql": "SELECT 1", "environment": "production"}),
        ),
        (
            "query",
            json!({"sql": "SELECT 1", "environment": "local", "approved": true}),
        ),
        ("list_tables", json!({})),
        (
            "describe_table",
            json!({"environment": "local", "table": "users"}),
        ),
        ("approve", json!({"environment": "prod"})),
    ] {
        let answer = client.call_tool(parameters(tool, arguments.clone())).await;
        let is_refused = answer.map_or(true, |answer| answer.is_error == Some(true));
        assert!(is_refused, "{tool} {arguments}");
    }

    assert!(app.received.try_recv().is_err());
}

#[tokio::test]
async fn a_cancelled_call_is_taken_back() {
    let (_dir, socket) = place();
    let mut app = FakeApp::start(&socket, script);
    let client = connect(&socket).await;
    let arguments = json!({"environment": "prod", "sql": "SELECT 2"});
    let request = McpRequest::new(parameters("query", arguments));

    let call = client
        .send_cancellable_request(
            ClientRequest::CallToolRequest(request),
            PeerRequestOptions::no_options(),
        )
        .await
        .unwrap();
    let asked = app.next().await;
    call.cancel(None).await.unwrap();

    let taken_back = app.next().await;
    assert_eq!(taken_back.id, asked.id);
    assert_eq!(taken_back.body, RequestBody::Cancel);
    // The connection stays, and an answered call is not taken back.
    query(&client, "SELECT 1").await;
    assert!(matches!(app.next().await.body, RequestBody::Call(_)));
    sleep(Duration::from_millis(100)).await;
    assert!(app.received.try_recv().is_err());
}

#[tokio::test]
async fn a_lost_app_is_an_answer_and_a_new_one_is_found() {
    let (_dir, socket) = place();
    let mut app = FakeApp::start(&socket, script);
    let client = connect(&socket).await;

    let (lost, ()) = tokio::join!(query(&client, "SELECT 2"), async {
        app.next().await;
        app.stop().await;
    });

    let (text, is_error) = read(&lost);
    assert!(is_error && text.contains("was lost"), "{text}");
    // Nothing runs, and there is nothing to start either.
    let (text, is_error) = read(&query(&client, "SELECT 1").await);
    assert!(is_error && text.contains("not in the directory"), "{text}");

    let _app = FakeApp::start(&socket, script);
    assert!(!read(&query(&client, "SELECT 1").await).1);
}

#[tokio::test]
async fn a_statement_above_the_limit_is_not_sent() {
    let (_dir, socket) = place();
    let mut app = FakeApp::start(&socket, script);
    let client = connect(&socket).await;

    let (text, is_error) = read(&query(&client, &"x".repeat(query_pass_ipc::MAX_REQUEST)).await);

    assert!(is_error && text.contains("longer than 1 MiB"), "{text}");
    assert!(app.received.try_recv().is_err());
    assert!(!read(&query(&client, "SELECT 1").await).1);
}

// The clock of a paused runtime jumps to the next timer whenever nothing else happens.
#[tokio::test(start_paused = true)]
async fn an_agent_that_wants_progress_hears_from_a_waiting_query() {
    let (_dir, socket) = place();
    let _app = FakeApp::start(&socket, script);
    let client = connect(&socket).await;
    let arguments = json!({"environment": "prod", "sql": "SELECT 2"});
    let request = McpRequest::new(parameters("query", arguments));

    // The library asks for progress with every request.
    let _call = client
        .send_cancellable_request(
            ClientRequest::CallToolRequest(request),
            PeerRequestOptions::no_options(),
        )
        .await
        .unwrap();
    sleep(Duration::from_secs(35)).await;

    let heard = client.service().0.lock().unwrap().clone();
    assert_eq!(heard.len(), 3, "{heard:?}");
}

/// The real program in a directory of its own, with something called `query-pass` next to it.
struct Program {
    dir: TempDir,
}

impl Program {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("run/query-pass")).unwrap();
        fs::set_permissions(dir.path().join("run"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(dir.path().join("bin")).unwrap();
        fs::copy(
            env!("CARGO_BIN_EXE_query-pass-mcp"),
            dir.path().join("bin/query-pass-mcp"),
        )
        .unwrap();
        Self { dir }
    }

    /// A stand-in for the app: notes how it was started and keeps running.
    fn put_app_into(&self, folder: &str) {
        let folder = self.dir.path().join(folder);
        fs::create_dir_all(&folder).unwrap();
        let started = self.dir.path().join("started");
        let text = format!(
            "#!/bin/sh\necho \"$$ $(ps -o sid= -p $$) $* $(readlink /proc/$$/fd/0)\" >> {}\nexec sleep 60\n",
            started.display()
        );
        let path = folder.join("query-pass");
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Process, session, arguments and stdin of every start.
    fn starts(&self) -> Vec<Vec<String>> {
        let text = fs::read_to_string(self.dir.path().join("started")).unwrap_or_default();
        let words = |line: &str| line.split_whitespace().map(str::to_owned).collect();
        text.lines().map(words).collect()
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("run/query-pass/app.sock")
    }

    fn run(&self, display: Option<&str>) -> Process {
        let mut command = Command::new(self.dir.path().join("bin/query-pass-mcp"));
        command
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin", self.dir.path().join("path").display()),
            )
            .env("XDG_RUNTIME_DIR", self.dir.path().join("run"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(display) = display {
            command.env("WAYLAND_DISPLAY", display);
        }
        // While another test starts a process, that one can hold the copy open for writing.
        let mut child = loop {
            match command.spawn() {
                Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                child => break child.unwrap(),
            }
        };
        let input = child.stdin.take();
        let output = BlockingReader::new(child.stdout.take().unwrap());
        let mut process = Process {
            child,
            input,
            output,
        };
        process.send(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}}}),
        );
        process.receive();
        process.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        process
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        for start in self.starts() {
            let _ = Command::new("kill").arg(&start[0]).status();
        }
    }
}

struct Process {
    child: Child,
    input: Option<ChildStdin>,
    output: BlockingReader<ChildStdout>,
}

impl Process {
    fn send(&mut self, message: &Value) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// The text of the answer to a query.
    fn query(&mut self) -> String {
        self.send(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "query", "arguments": {"environment": "local", "sql": "SELECT 1"}}}),
        );
        let answer = self.receive();
        assert_eq!(answer["id"], 1);
        answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Ends the input and reads both streams to their ends.
    fn finish(mut self) -> (String, String) {
        drop(self.input.take());
        let (mut output, mut errors) = (String::new(), String::new());
        self.output.read_to_string(&mut output).unwrap();
        let mut stderr = self.child.stderr.take().unwrap();
        stderr.read_to_string(&mut errors).unwrap();
        assert!(self.child.wait().unwrap().success());
        (output, errors)
    }
}

async fn within<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let work = tokio::task::spawn_blocking(work);
    timeout(Duration::from_secs(20), work)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_agents_start_the_app_at_the_same_moment_and_do_not_wait_for_its_end() {
    let program = Program::new();
    program.put_app_into("bin");
    let ask = |mut process: Process| within(move || (process.query(), process));

    let processes = (
        program.run(Some("wayland-0")),
        program.run(Some("wayland-0")),
    );
    let answers = async { tokio::join!(ask(processes.0), ask(processes.1)) };
    let app = async {
        while program.starts().len() < 2 {
            sleep(Duration::from_millis(20)).await;
        }
        FakeApp::start(&program.socket(), script)
    };
    let (((one, first), (other, second)), _app) = tokio::join!(answers, app);

    assert!(
        one.contains("note") && other.contains("note"),
        "{one} {other}"
    );
    for start in program.starts() {
        assert_eq!(start[2..], ["--background", "/dev/null"]);
        assert_eq!(start[0], start[1], "it leads a session of its own");
        assert!(Path::new("/proc").join(&start[0]).exists());
    }
    // The stand-in still runs, and yet both streams end.
    for process in [first, second] {
        let (output, errors) = within(move || process.finish()).await;
        assert_eq!(output, "", "only messages of the protocol");
        assert!(errors.contains("connected to query-pass"));
        assert!(!errors.contains("SELECT"));
    }
    let is_running = |start: &Vec<String>| Path::new("/proc").join(&start[0]).exists();
    assert!(program.starts().iter().all(is_running));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_elsewhere_in_the_path_is_never_started() {
    let program = Program::new();
    program.put_app_into("path");
    let mut process = program.run(Some("wayland-0"));

    let (text, process) = within(move || (process.query(), process)).await;

    assert!(text.contains("not in the directory"), "{text}");
    within(move || process.finish()).await;
    assert_eq!(program.starts(), Vec::<Vec<String>>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_graphical_session_the_agent_hears_why() {
    let program = Program::new();
    program.put_app_into("bin");
    let mut process = program.run(None);

    let (text, process) = within(move || (process.query(), process)).await;

    assert!(text.contains("graphical session"), "{text}");
    within(move || process.finish()).await;
    assert_eq!(program.starts(), Vec::<Vec<String>>::new());
}

/// The app has to notice that nobody waits, or it goes on asking the user.
#[tokio::test]
async fn an_answer_that_cannot_be_read_ends_the_connection_on_both_sides() {
    let (_dir, socket) = place();
    let listener = UnixListener::bind(&socket).unwrap();
    let client = connect(&socket).await;
    let app = async {
        let (stream, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        // Two questions, and a reply that belongs to neither.
        for _ in 0..2 {
            lines.next_line().await.unwrap().unwrap();
        }
        let _ = writer.write_all(b"nonsense\n").await;
        // The end comes although `writer` is still open.
        let end = async { while let Ok(Some(_)) = lines.next_line().await {} };
        timeout(Duration::from_secs(5), end).await.unwrap();
    };

    let (one, other, ()) =
        tokio::join!(query(&client, "SELECT 2"), query(&client, "SELECT 3"), app);

    for result in [one, other] {
        let (text, is_error) = read(&result);
        assert!(is_error && text.contains("cannot be read"), "{text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_does_not_start_what_the_user_has_closed() {
    let program = Program::new();
    program.put_app_into("bin");
    let mark = query_pass_ipc::quit_mark(&program.socket());
    fs::write(&mark, "").unwrap();
    let mut process = program.run(Some("wayland-0"));

    let (text, process) = within(move || (process.query(), process)).await;

    assert!(text.contains("The user has closed query-pass"), "{text}");
    within(move || process.finish()).await;
    assert_eq!(program.starts(), Vec::<Vec<String>>::new());
}
