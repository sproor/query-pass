//! The way to the app: starts it if it does not run, sends requests and finds their answers.

use std::{
    collections::HashMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex as BlockingMutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use query_pass_ipc::{
    Call, Lines, MAX_REPLY, MAX_REQUEST, ReplyBody, Request, RequestBody, WireError, encode,
    quit_mark, read_reply, socket_path,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::{Mutex, mpsc, oneshot},
    time::{Instant, sleep},
};

const PROGRAM: &str = "query-pass";
const START_LIMIT: Duration = Duration::from_secs(15);
const PAUSE: Duration = Duration::from_millis(100);
/// Gives the app a session of its own, so it outlives the agent.
const SETSID: &str = "/usr/bin/setsid";
const SYSTEMD_CAT: &str = "/usr/bin/systemd-cat";
const JOURNAL: &str = "/run/systemd/journal/stdout";

/// In words for the agent.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    Refused(WireError),
    #[error("query-pass sent an answer that cannot be read. Ask for fewer rows or columns.")]
    BrokenAnswer,
    #[error(
        "The connection to query-pass was lost before the answer. The user may have closed the \
         app. Ask the user before you try again."
    )]
    Lost,
    #[error(
        "The user has closed query-pass, so agents may not start it. Ask the user to open it if \
         you still need it."
    )]
    ClosedByUser,
    #[error(
        "query-pass is not running, and its program is not in the directory of query-pass-mcp. \
         Ask the user to open query-pass."
    )]
    NoProgram,
    #[error(
        "query-pass is not running, and this agent does not know the graphical session: neither \
         WAYLAND_DISPLAY nor DISPLAY is set. Ask the user to open query-pass."
    )]
    NoDisplay,
    #[error("query-pass could not be started. Ask the user to open it.")]
    NotStarted,
    #[error(
        "query-pass did not answer within 15 seconds after its start. Ask the user to open it."
    )]
    Silent,
    #[error("query-pass cannot be reached. Ask the user to look at it.")]
    Unreachable,
}

pub struct Answer {
    pub text: String,
    /// The agent did not get what it wanted.
    pub is_refusal: bool,
}

/// The app, whether it runs or not.
pub struct App {
    socket: PathBuf,
    program: PathBuf,
    /// Kept locked while the app is being started, so that one agent starts it once.
    link: Mutex<Option<Link>>,
}

impl App {
    /// The app is only ever looked for next to this program. A search in `PATH` could find a
    /// program that somebody else has put there.
    pub fn beside_this_program() -> io::Result<Self> {
        let own = env::current_exe()?;
        let dir = own.parent().ok_or(io::ErrorKind::NotFound)?;
        let socket = socket_path().map_err(io::Error::other)?;
        Ok(Self::new(socket, dir.join(PROGRAM)))
    }

    pub fn new(socket: PathBuf, program: PathBuf) -> Self {
        Self {
            socket,
            program,
            link: Mutex::default(),
        }
    }

    /// Dropping the future tells the app that nobody waits any more.
    pub async fn call(&self, call: Call) -> Result<Answer, AppError> {
        let link = self.link().await?;
        let id = link.next_id.fetch_add(1, Ordering::Relaxed);
        let line = |body| {
            let line = encode(&Request::new(id, body));
            line.map_err(|_| AppError::Refused(WireError::Unreadable))
        };
        let (request, cancel) = (line(RequestBody::Call(call))?, line(RequestBody::Cancel)?);
        if request.len() > MAX_REQUEST {
            return Err(AppError::Refused(WireError::TooLong));
        }

        let answered = link.waiting.expect(id)?;
        let _asked = Asked {
            link: link.clone(),
            id,
            cancel,
        };
        link.lines.send(request).map_err(|_| AppError::Lost)?;
        match answered.await {
            Ok(ReplyBody::Answer { text, is_refusal }) => Ok(Answer { text, is_refusal }),
            Ok(ReplyBody::Error(error)) => Err(AppError::Refused(error)),
            Err(_) => Err(link.waiting.end()),
        }
    }

    async fn link(&self) -> Result<Link, AppError> {
        let mut link = self.link.lock().await;
        if let Some(open) = link.as_ref().filter(|link| link.waiting.is_open()) {
            return Ok(open.clone());
        }
        let stream = match UnixStream::connect(&self.socket).await {
            Ok(stream) => stream,
            Err(error) if is_absent(&error) => self.start().await?,
            Err(error) => {
                tracing::warn!(%error, "query-pass cannot be reached");
                return Err(AppError::Unreachable);
            }
        };
        tracing::info!("connected to query-pass");
        Ok(link.insert(Link::new(stream)).clone())
    }

    async fn start(&self) -> Result<UnixStream, AppError> {
        let is_set = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
        if quit_mark(&self.socket).exists() {
            return Err(AppError::ClosedByUser);
        }
        if !self.program.is_file() {
            return Err(AppError::NoProgram);
        }
        if !is_set("WAYLAND_DISPLAY") && !is_set("DISPLAY") {
            return Err(AppError::NoDisplay);
        }
        tracing::info!("query-pass does not run, starting it");
        // Ends at once: the app itself runs on in another process.
        let started = start_command(&self.program).status();
        if !started.is_ok_and(|status| status.success()) {
            tracing::warn!("query-pass could not be started");
            return Err(AppError::NotStarted);
        }

        let started = Instant::now();
        while started.elapsed() < START_LIMIT {
            sleep(PAUSE).await;
            if let Ok(stream) = UnixStream::connect(&self.socket).await {
                return Ok(stream);
            }
        }
        tracing::warn!("query-pass does not answer after its start");
        Err(AppError::Silent)
    }
}

/// No app runs, or one has ended and left its socket behind.
fn is_absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// The app gets none of the agent's streams. If it held one, the agent would wait for its end.
fn start_command(program: &Path) -> Command {
    let mut command = Command::new(SETSID);
    command.arg("--fork");
    if Path::new(SYSTEMD_CAT).is_file() && fs::exists(JOURNAL).unwrap_or(false) {
        command.args([SYSTEMD_CAT, "--identifier=query-pass"]);
    }
    command
        .arg(program)
        .arg("--background")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// An open connection to the app. Clones share it.
#[derive(Clone)]
struct Link {
    lines: mpsc::UnboundedSender<Vec<u8>>,
    waiting: Waiting,
    next_id: Arc<AtomicU64>,
}

impl Link {
    fn new(stream: UnixStream) -> Self {
        let (reader, writer) = stream.into_split();
        let (lines, queue) = mpsc::unbounded_channel();
        let waiting = Waiting::default();
        let (reading, end) = oneshot::channel();
        tokio::spawn(write(writer, queue, end));
        tokio::spawn(read(reader, waiting.clone(), reading));
        Self {
            lines,
            waiting,
            next_id: Arc::default(),
        }
    }
}

/// Ends with the reader. Without that the app would keep the questions of this agent open, and
/// an approval would run a query that nobody waits for.
async fn write(
    mut writer: OwnedWriteHalf,
    mut queue: mpsc::UnboundedReceiver<Vec<u8>>,
    mut end: oneshot::Receiver<()>,
) {
    loop {
        let line = tokio::select! {
            line = queue.recv() => line,
            _ = &mut end => break,
        };
        let Some(line) = line else { break };
        // The reader notices the end as well and tells everybody who waits.
        if writer.write_all(&line).await.is_err() {
            break;
        }
    }
}

/// Dropping `_reading` at the end closes the other direction.
async fn read(mut reader: OwnedReadHalf, waiting: Waiting, _reading: oneshot::Sender<()>) {
    let mut lines = Lines::new(MAX_REPLY);
    let mut buffer = vec![0; 64 * 1024];
    let mut end = End::Lost;
    'open: while let Ok(count) = reader.read(&mut buffer).await {
        if count == 0 {
            break;
        }
        for line in lines.push(&buffer[..count]) {
            // Nobody can tell whose answer a broken line was, so nobody may wait any longer.
            let Ok(line) = line else {
                end = End::Broken;
                break 'open;
            };
            match read_reply(&line) {
                Ok(reply) => match (reply.id, reply.body) {
                    (Some(id), body) => waiting.answer(id, body),
                    (None, ReplyBody::Error(error)) => {
                        end = End::Refused(error);
                        break 'open;
                    }
                    (None, ReplyBody::Answer { .. }) => {}
                },
                Err(broken) => {
                    end = match broken.reason {
                        WireError::Version => End::Refused(broken.reason),
                        _ => End::Broken,
                    };
                    break 'open;
                }
            }
        }
    }
    tracing::warn!(?end, "the connection to query-pass has ended");
    waiting.close(end);
}

/// Why a connection has ended.
#[derive(Debug, Clone, Copy, Default)]
enum End {
    #[default]
    Lost,
    Refused(WireError),
    Broken,
}

#[derive(Default)]
struct Requests {
    answers: HashMap<u64, oneshot::Sender<ReplyBody>>,
    /// `None` while the connection is open.
    end: Option<End>,
}

/// The requests that have no answer yet.
#[derive(Clone, Default)]
struct Waiting(Arc<BlockingMutex<Requests>>);

impl Waiting {
    fn lock(&self) -> MutexGuard<'_, Requests> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_open(&self) -> bool {
        self.lock().end.is_none()
    }

    fn expect(&self, id: u64) -> Result<oneshot::Receiver<ReplyBody>, AppError> {
        let (answer, answered) = oneshot::channel();
        {
            let mut requests = self.lock();
            if requests.end.is_none() {
                requests.answers.insert(id, answer);
                return Ok(answered);
            }
        }
        Err(self.end())
    }

    fn answer(&self, id: u64, body: ReplyBody) {
        // It may have been cancelled in this moment.
        if let Some(answer) = self.lock().answers.remove(&id) {
            let _ = answer.send(body);
        }
    }

    fn close(&self, end: End) {
        let mut requests = self.lock();
        requests.end = Some(end);
        requests.answers.clear();
    }

    /// Why the connection has ended.
    fn end(&self) -> AppError {
        match self.lock().end.unwrap_or_default() {
            End::Lost => AppError::Lost,
            End::Refused(error) => AppError::Refused(error),
            End::Broken => AppError::BrokenAnswer,
        }
    }
}

/// Takes the request back if it is dropped without an answer.
struct Asked {
    link: Link,
    id: u64,
    cancel: Vec<u8>,
}

impl Drop for Asked {
    fn drop(&mut self) {
        let was_waiting = self.link.waiting.lock().answers.remove(&self.id).is_some();
        if was_waiting {
            let _ = self.link.lines.send(std::mem::take(&mut self.cancel));
        }
    }
}
