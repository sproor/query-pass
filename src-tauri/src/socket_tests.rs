use std::sync::{Mutex as BlockingMutex, atomic::AtomicUsize, atomic::Ordering::SeqCst};

use query_pass_ipc::VERSION;
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::unix::OwnedReadHalf,
    task::JoinHandle,
};

use super::*;

/// Puts the current version into a line that is written with `1` to keep it short.
fn versioned(line: &str) -> String {
    line.replacen(r#""version":1"#, &format!(r#""version":"{VERSION}""#), 1)
}

/// Repeats the statement. `wait` is answered only by its end, `large` with a long text.
#[derive(Clone, Default)]
struct Echo {
    ended: Arc<AtomicUsize>,
    asked: Arc<BlockingMutex<Vec<AgentRequest>>>,
    gone: Arc<BlockingMutex<Vec<AgentId>>>,
}

impl Answers for Echo {
    async fn ask(
        &self,
        request: AgentRequest,
        cancelled: impl Future<Output = ()> + Send,
    ) -> AgentAnswer {
        self.asked.lock().unwrap().push(request.clone());
        let answer = |text: String| AgentAnswer {
            text,
            is_refusal: false,
        };
        match request.question {
            Question::Query { sql } if sql == "wait" => {
                cancelled.await;
                self.ended.fetch_add(1, SeqCst);
                answer("cancelled".to_owned())
            }
            Question::Query { sql } if sql == "large" => answer("x".repeat(3_000_000)),
            Question::Query { sql } => answer(sql),
            other => answer(format!("{other:?}")),
        }
    }

    fn gone(&self, agent: AgentId) {
        self.gone.lock().unwrap().push(agent);
    }
}

struct App {
    dir: TempDir,
    echo: Echo,
    serving: JoinHandle<()>,
}

impl App {
    fn start() -> Self {
        Self::start_for(own_user().unwrap())
    }

    fn start_for(user: u32) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listener = listen(&dir.path().join("query-pass/app.sock")).unwrap();
        let echo = Echo::default();
        Self {
            dir,
            echo: echo.clone(),
            serving: tokio::spawn(serve(listener, user, echo)),
        }
    }

    async fn connect(&self) -> Agent {
        let path = self.dir.path().join("query-pass/app.sock");
        let (reader, writer) = UnixStream::connect(path).await.unwrap().into_split();
        Agent {
            reader: BufReader::new(reader),
            writer,
        }
    }

    async fn wait_for_ended(&self, count: usize) {
        let waiting = async {
            while self.echo.ended.load(SeqCst) != count {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(5), waiting).await.unwrap();
    }
}

struct Agent {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}

impl Agent {
    async fn send(&mut self, line: &str) {
        let line = versioned(line);
        self.writer.write_all(line.as_bytes()).await.unwrap();
        self.writer.write_all(b"\n").await.unwrap();
    }

    async fn ask(&mut self, id: u64, sql: &str) {
        self.send(&format!(
            r#"{{"version":1,"id":{id},"body":{{"call":{{"tool":"query","agent":"sample","environment":"prod","sql":"{sql}"}}}}}}"#
        ))
        .await;
    }

    async fn cancel(&mut self, id: u64) {
        self.send(&format!(r#"{{"version":1,"id":{id},"body":"cancel"}}"#))
            .await;
    }

    /// `None` at the end of the connection.
    async fn reply(&mut self) -> Option<(Option<u64>, ReplyBody)> {
        let mut line = String::new();
        let read = self.reader.read_line(&mut line);
        let count = timeout(Duration::from_secs(5), read).await.unwrap();
        if count.unwrap_or(0) == 0 {
            return None;
        }
        let reply = query_pass_ipc::read_reply(line.trim_end().as_bytes()).unwrap();
        Some((reply.id, reply.body))
    }
}

fn answer(id: u64, text: &str) -> Option<(Option<u64>, ReplyBody)> {
    let body = ReplyBody::Answer {
        text: text.to_owned(),
        is_refusal: false,
    };
    Some((Some(id), body))
}

fn error(id: Option<u64>, error: WireError) -> Option<(Option<u64>, ReplyBody)> {
    Some((id, ReplyBody::Error(error)))
}

#[tokio::test]
async fn only_the_user_can_reach_the_socket() {
    let app = App::start();
    let dir = app.dir.path().join("query-pass");
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;

    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join("app.sock")), 0o600);
}

#[tokio::test]
async fn a_program_of_another_user_is_turned_away_without_a_word() {
    let app = App::start_for(own_user().unwrap() + 1);
    let mut agent = app.connect().await;

    // Writing can fail already.
    let line = r#"{"version":1,"id":1,"body":{"call":{"tool":"query","agent":"a","environment":"local","sql":"x"}}}"#;
    let _ = agent.writer.write_all(versioned(line).as_bytes()).await;
    let _ = agent.writer.write_all(b"\n").await;

    assert_eq!(agent.reply().await, None);
    assert!(app.echo.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_leftover_socket_is_replaced_and_a_living_one_is_not() {
    let app = App::start();
    let path = app.dir.path().join("query-pass/app.sock");

    assert_eq!(listen(&path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    assert_eq!(app.connect().await.reply_to_echo().await, answer(1, "x"));

    app.serving.abort();
    let _ = app.serving.await;
    assert!(path.exists());
    listen(&path).unwrap();
}

impl Agent {
    async fn reply_to_echo(&mut self) -> Option<(Option<u64>, ReplyBody)> {
        self.ask(1, "x").await;
        self.reply().await
    }
}

#[tokio::test]
async fn a_strange_place_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join("query-pass");
    std::os::unix::fs::symlink("/tmp", &place).unwrap();
    assert!(listen(&place.join("app.sock")).is_err(), "a link");

    fs::remove_file(&place).unwrap();
    fs::create_dir(&place).unwrap();
    fs::write(place.join("app.sock"), "notes").unwrap();
    assert!(listen(&place.join("app.sock")).is_err());
    let kept = fs::read_to_string(place.join("app.sock")).unwrap();
    assert_eq!(kept, "notes", "a file is not deleted");
}

#[tokio::test]
async fn broken_messages_get_an_answer_and_change_nothing() {
    let app = App::start();
    let mut agent = app.connect().await;
    use WireError::{TooLong, Unreadable, Version};

    for (line, expected) in [
        ("SELECT 1".to_owned(), error(None, Unreadable)),
        (
            r#"{"version":1,"id":3,"body":{"approve":3}}"#.to_owned(),
            error(Some(3), Unreadable),
        ),
        (
            r#"{"version":9,"id":4,"body":"cancel"}"#.to_owned(),
            error(Some(4), Version),
        ),
        ("x".repeat(MAX_REQUEST + 1), error(None, TooLong)),
    ] {
        agent.send(&line).await;
        assert_eq!(agent.reply().await, expected);
    }
    assert!(app.echo.asked.lock().unwrap().is_empty());

    agent.ask(5, "still here").await;
    assert_eq!(agent.reply().await, answer(5, "still here"));
}

#[tokio::test]
async fn two_agents_have_ids_of_their_own() {
    let app = App::start();
    let (mut one, mut other) = (app.connect().await, app.connect().await);

    one.ask(1, "wait").await;
    other.ask(1, "x").await;
    assert_eq!(other.reply().await, answer(1, "x"));
    // Cancels nothing: the first agent's request is not its own.
    other.cancel(1).await;
    other.ask(2, "y").await;
    assert_eq!(other.reply().await, answer(2, "y"));
    assert_eq!(app.echo.ended.load(SeqCst), 0);

    one.cancel(1).await;
    assert_eq!(one.reply().await, answer(1, "cancelled"));
    let asked = app.echo.asked.lock().unwrap();
    assert_ne!(asked[0].id, asked[1].id);
    assert_eq!(asked[1].id, asked[2].id);
}

#[tokio::test]
async fn a_lost_connection_cancels_its_requests() {
    let app = App::start();
    let mut agent = app.connect().await;
    agent.ask(1, "wait").await;
    agent.ask(2, "wait").await;
    agent.ask(3, "x").await;
    assert_eq!(agent.reply().await, answer(3, "x"));

    drop(agent);

    app.wait_for_ended(2).await;
}

#[tokio::test]
async fn one_agent_has_a_limited_number_of_requests() {
    let app = App::start();
    let mut agent = app.connect().await;
    let limit = u64::try_from(MAX_REQUESTS).unwrap();
    for id in 0..limit {
        agent.ask(id, "wait").await;
    }

    agent.ask(0, "x").await;
    assert_eq!(agent.reply().await, error(Some(0), WireError::IdInUse));
    agent.ask(100, "x").await;
    assert_eq!(
        agent.reply().await,
        error(Some(100), WireError::TooManyRequests)
    );

    agent.cancel(0).await;
    assert_eq!(agent.reply().await, answer(0, "cancelled"));
    agent.ask(0, "x").await;
    assert_eq!(
        agent.reply().await,
        answer(0, "x"),
        "its place is free at once"
    );
}

#[tokio::test]
async fn the_number_of_agents_is_limited() {
    let app = App::start();
    let mut agents = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let mut agent = app.connect().await;
        assert_eq!(agent.reply_to_echo().await, answer(1, "x"));
        agents.push(agent);
    }

    let mut last = app.connect().await;
    assert_eq!(
        last.reply().await,
        error(None, WireError::TooManyConnections)
    );
    assert_eq!(last.reply().await, None);

    agents.pop();
    let connected = async {
        loop {
            let mut agent = app.connect().await;
            let line = r#"{"version":1,"id":1,"body":{"call":{"tool":"list_tables","agent":"a","environment":"local","database":null}}}"#;
            let _ = agent
                .writer
                .write_all(format!("{}\n", versioned(line)).as_bytes())
                .await;
            if matches!(agent.reply().await, Some((Some(1), _))) {
                break;
            }
        }
    };
    timeout(Duration::from_secs(5), connected).await.unwrap();
}

#[tokio::test]
async fn an_agent_that_reads_nothing_holds_up_nobody() {
    let app = App::start();
    let mut silent = app.connect().await;
    for id in 0..5 {
        silent.ask(id, "large").await;
    }

    let mut other = app.connect().await;
    assert_eq!(other.reply_to_echo().await, answer(1, "x"));
    // It gets everything once it reads.
    let mut ids = Vec::new();
    for _ in 0..5 {
        ids.push(silent.reply().await.unwrap().0.unwrap());
    }
    ids.sort_unstable();
    assert_eq!(ids, [0, 1, 2, 3, 4]);
}

#[tokio::test]
async fn every_question_arrives_as_it_was_asked() {
    let app = App::start();
    let mut agent = app.connect().await;
    for call in [
        r#"{"tool":"list_tables","agent":"a","environment":"local","database":"app_db"}"#,
        r#"{"tool":"describe_table","agent":"b","environment":"prod","database":"app_db","table":"users"}"#,
    ] {
        agent
            .send(&format!(
                r#"{{"version":1,"id":1,"body":{{"call":{call}}}}}"#
            ))
            .await;
        agent.reply().await.unwrap();
    }

    let asked = app.echo.asked.lock().unwrap().clone();
    let database = Some("app_db".to_owned());
    let request = |agent: &str, environment, question| AgentRequest {
        agent: agent.to_owned(),
        id: asked[0].id,
        environment,
        question,
    };
    let list = Question::ListTables {
        database: database.clone(),
    };
    let table = "users".to_owned();
    let describe = Question::DescribeTable { database, table };
    let expected = [
        request("a", Environment::Local, list),
        request("b", Environment::Prod, describe),
    ];
    assert_eq!(asked, expected);
}

/// Its questions would stay open, and an approval would run them for nobody.
#[tokio::test(start_paused = true)]
async fn an_agent_that_never_reads_loses_everything_that_waits() {
    let app = App::start();
    let mut silent = app.connect().await;
    silent.ask(1, "wait").await;
    silent.ask(2, "large").await;
    while app.echo.asked.lock().unwrap().len() < 2 {
        sleep(Duration::from_millis(1)).await;
    }

    sleep(WRITE_LIMIT + Duration::from_secs(1)).await;

    app.wait_for_ended(1).await;
}

/// Permits end with the agent, so the app has to hear of it once, after its last request.
#[tokio::test]
async fn the_end_of_an_agent_is_told_once() {
    let app = App::start();
    let mut first = app.connect().await;
    let mut second = app.connect().await;
    first.ask(1, "wait").await;
    second.ask(1, "SELECT 1").await;
    while app.echo.asked.lock().unwrap().len() < 2 {
        sleep(Duration::from_millis(1)).await;
    }
    let number = {
        let asked = app.echo.asked.lock().unwrap();
        let waits = Question::Query {
            sql: "wait".to_owned(),
        };
        asked.iter().find(|it| it.question == waits).unwrap().id
    };
    assert!(app.echo.gone.lock().unwrap().is_empty());

    drop(first);

    while app.echo.gone.lock().unwrap().is_empty() {
        sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(app.echo.ended.load(SeqCst), 1);
    assert_eq!(*app.echo.gone.lock().unwrap(), [number]);
}
