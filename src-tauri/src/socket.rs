//! The entrance for agents: a Unix socket that only programs of the same user can reach.
//!
//! An agent can ask, and it can take its own question back. Nothing that comes in here approves
//! a query or changes a setting.

use std::{
    collections::HashMap,
    fs::{self, DirBuilder, Permissions},
    io,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
        net::UnixStream as BlockingStream,
    },
    path::Path,
    sync::Arc,
    time::Duration,
};

use query_pass_application::agent::{AgentAnswer, AgentRequest};
use query_pass_domain::{
    activity::{AgentId, Question},
    profile::Environment,
};
use query_pass_ipc::{
    Call, Environment as WireEnvironment, Lines, MAX_REQUEST, Reply, ReplyBody, RequestBody,
    TooLong, WireError, encode, read_request,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream, unix::OwnedWriteHalf},
    sync::{Mutex, Notify, Semaphore, watch},
    task::JoinSet,
    time::{sleep, timeout},
};

pub const MAX_CONNECTIONS: usize = 32;
/// Requests of one agent that have no answer yet.
pub const MAX_REQUESTS: usize = 8;
/// An agent that does not read its answers is as good as gone.
const WRITE_LIMIT: Duration = Duration::from_secs(10);
const PAUSE_AFTER_ERROR: Duration = Duration::from_millis(200);
const MAX_LOGGED_NAME: usize = 100;

/// What stands behind the socket.
pub trait Answers: Send + Sync + 'static {
    /// Ends early when `cancelled` does.
    fn ask(
        &self,
        request: AgentRequest,
        cancelled: impl Future<Output = ()> + Send,
    ) -> impl Future<Output = AgentAnswer> + Send;

    /// The agent has disconnected, and all its requests have ended.
    fn gone(&self, agent: AgentId);
}

/// The user that this process belongs to.
pub fn own_user() -> io::Result<u32> {
    Ok(fs::metadata("/proc/self")?.uid())
}

/// Takes the socket. Fails if another app answers there.
pub fn listen(path: &Path) -> io::Result<UnixListener> {
    let refused = |reason: &str| io::Error::new(io::ErrorKind::PermissionDenied, reason);
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    match DirBuilder::new().mode(0o700).create(dir) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    // Not `metadata`: a link could lead anywhere.
    let found = fs::symlink_metadata(dir)?;
    if !found.is_dir() || found.uid() != own_user()? {
        return Err(refused(
            "the directory of the socket belongs to somebody else",
        ));
    }
    fs::set_permissions(dir, Permissions::from_mode(0o700))?;

    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
        Ok(found) if !found.file_type().is_socket() => {
            return Err(refused("something else is in the place of the socket"));
        }
        Ok(_) => match BlockingStream::connect(path) {
            Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
            // Left behind by an app that has ended.
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                fs::remove_file(path)?;
            }
            Err(error) => return Err(error),
        },
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Serves agents of `user` until it is dropped.
pub async fn serve(listener: UnixListener, user: u32, answers: impl Answers) {
    let answers = Arc::new(answers);
    let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut count = 0;
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                tracing::warn!(%error, "an agent could not connect");
                sleep(PAUSE_AFTER_ERROR).await;
                continue;
            }
        };
        // The permissions of the directory keep others out already.
        if !stream.peer_cred().is_ok_and(|peer| peer.uid() == user) {
            tracing::warn!("a program of another user was turned away");
            continue;
        }
        let Ok(place) = Arc::clone(&places).try_acquire_owned() else {
            tracing::warn!("too many agents are connected");
            if let Ok(line) = encode(&error_reply(None, WireError::TooManyConnections)) {
                // It fits into the empty buffer of a new connection.
                let _ = stream.try_write(&line);
            }
            continue;
        };
        count += 1;
        let agent = AgentId(count);
        let answers = Arc::clone(&answers);
        tokio::spawn(async move {
            let _place = place;
            tracing::debug!(connection = agent.0, "a program has connected");
            Connection::new(agent, Arc::clone(&answers))
                .run(stream)
                .await;
            answers.gone(agent);
            tracing::info!(connection = agent.0, "agent disconnected");
        });
    }
}

struct Connection<A> {
    agent: AgentId,
    answers: Arc<A>,
    is_named: bool,
    /// Requests without an answer, by the id that the agent gave them. Its receiver lives as
    /// long as the request.
    waiting: HashMap<u64, watch::Sender<bool>>,
    tasks: JoinSet<()>,
}

impl<A: Answers> Connection<A> {
    fn new(agent: AgentId, answers: Arc<A>) -> Self {
        Self {
            agent,
            answers,
            is_named: false,
            waiting: HashMap::new(),
            tasks: JoinSet::new(),
        }
    }

    async fn run(mut self, stream: UnixStream) {
        let (mut reader, writer) = stream.into_split();
        let writer = Writer::new(writer);
        let mut lines = Lines::new(MAX_REQUEST);
        let mut buffer = vec![0; 16 * 1024];

        'connected: loop {
            let count = tokio::select! {
                count = reader.read(&mut buffer) => count,
                Some(_) = self.tasks.join_next() => continue,
                () = writer.is_lost() => break,
            };
            let bytes = match count {
                Ok(count) if count > 0 => &buffer[..count],
                _ => break,
            };
            for line in lines.push(bytes) {
                let Err(error) = self.take(line, &writer) else {
                    continue;
                };
                if !writer.send(&error).await {
                    break 'connected;
                }
            }
        }

        // Nobody waits for these any more. Each still completes its entry in the log.
        for cancel in self.waiting.values() {
            cancel.send_replace(true);
        }
        while self.tasks.join_next().await.is_some() {}
    }

    /// Starts what the line asks for. The error side is the reply to a line that starts nothing.
    fn take(&mut self, line: Result<Vec<u8>, TooLong>, writer: &Writer) -> Result<(), Reply> {
        let refuse = |id, reason: WireError| {
            tracing::warn!(
                connection = self.agent.0,
                ?reason,
                "a message was not accepted"
            );
            Err(error_reply(id, reason))
        };
        let Ok(line) = line else {
            return refuse(None, WireError::TooLong);
        };
        let request = match read_request(&line) {
            Ok(request) => request,
            Err(broken) => return refuse(broken.id, broken.reason),
        };

        self.waiting.retain(|_, cancel| !cancel.is_closed());
        let id = request.id;
        let call = match request.body {
            RequestBody::Cancel => {
                // Another connection has ids of its own, so nobody can cancel for others.
                if let Some(cancel) = self.waiting.get(&id) {
                    cancel.send_replace(true);
                }
                return Ok(());
            }
            RequestBody::Call(call) => call,
        };
        if self.waiting.contains_key(&id) {
            return refuse(Some(id), WireError::IdInUse);
        }
        if self.waiting.len() >= MAX_REQUESTS {
            return refuse(Some(id), WireError::TooManyRequests);
        }

        let request = request_of(call, self.agent);
        if !std::mem::replace(&mut self.is_named, true) {
            let name: String = request.agent.chars().take(MAX_LOGGED_NAME).collect();
            tracing::info!(connection = self.agent.0, name, "agent connected");
        }
        let cancel = watch::Sender::new(false);
        let cancelled = cancel.subscribe();
        self.waiting.insert(id, cancel);
        let (answers, writer) = (Arc::clone(&self.answers), writer.clone());
        self.tasks.spawn(async move {
            let mut is_cancelled = cancelled.clone();
            let nobody_waits = async move {
                let _ = is_cancelled.wait_for(|is_cancelled| *is_cancelled).await;
            };
            let answer = answers.ask(request, nobody_waits).await;
            let body = ReplyBody::Answer {
                text: answer.text,
                is_refusal: answer.is_refusal,
            };
            let reply = Reply::new(Some(id), body);
            writer.send_and_release(&reply, cancelled).await;
        });
        Ok(())
    }
}

#[derive(Clone)]
struct Writer {
    /// `None` once a part of a line may have been lost.
    half: Arc<Mutex<Option<OwnedWriteHalf>>>,
    lost: Arc<Notify>,
}

impl Writer {
    fn new(half: OwnedWriteHalf) -> Self {
        Self {
            half: Arc::new(Mutex::new(Some(half))),
            lost: Arc::default(),
        }
    }

    /// Ends when an answer could not be sent. Nobody reads the others either.
    async fn is_lost(&self) {
        self.lost.notified().await;
    }

    async fn send(&self, reply: &Reply) -> bool {
        self.send_and_release(reply, ()).await
    }

    /// Drops `place` right before the reply goes out, so that the agent can use it at once. A
    /// request whose reply waits for its turn still counts.
    async fn send_and_release<T: Send>(&self, reply: &Reply, place: T) -> bool {
        let Ok(line) = encode(reply) else {
            return false;
        };
        let mut writer = self.half.lock().await;
        drop(place);
        let Some(open) = writer.as_mut() else {
            return false;
        };
        let is_sent = matches!(
            timeout(WRITE_LIMIT, open.write_all(&line)).await,
            Ok(Ok(()))
        );
        if !is_sent {
            *writer = None;
            self.lost.notify_one();
        }
        is_sent
    }
}

fn error_reply(id: Option<u64>, error: WireError) -> Reply {
    Reply::new(id, ReplyBody::Error(error))
}

fn request_of(call: Call, id: AgentId) -> AgentRequest {
    let (agent, environment, question) = match call {
        Call::Query {
            agent,
            environment,
            sql,
        } => (agent, environment, Question::Query { sql }),
        Call::ListTables {
            agent,
            environment,
            database,
        } => (agent, environment, Question::ListTables { database }),
        Call::DescribeTable {
            agent,
            environment,
            database,
            table,
        } => {
            let database = Some(database);
            (
                agent,
                environment,
                Question::DescribeTable { database, table },
            )
        }
    };
    AgentRequest {
        agent,
        id,
        environment: match environment {
            WireEnvironment::Prod => Environment::Prod,
            WireEnvironment::Local => Environment::Local,
        },
        question,
    }
}

#[cfg(test)]
#[path = "socket_tests.rs"]
mod tests;
