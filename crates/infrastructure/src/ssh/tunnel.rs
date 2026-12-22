use std::{
    ffi::OsStr,
    fs,
    net::Ipv4Addr,
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use query_pass_domain::{
    ports::TunnelError,
    profile::{ConnectionSettings, ProfileId},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    net::TcpListener,
    process::{Child, Command},
    task::JoinHandle,
    time::{Instant, sleep, sleep_until, timeout},
};

use super::command::arguments;

/// How often another port is tried when the first one was taken in the meantime.
const ATTEMPTS: usize = 5;
const OPEN_LIMIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(50);
/// Enough for the explanation of `ssh`, which comes last.
const KEPT_OUTPUT: usize = 8 * 1024;

/// A running `ssh`. It ends when this value is dropped.
#[derive(Debug)]
pub(super) struct Tunnel {
    pub(super) port: u16,
    usage: Arc<Mutex<Usage>>,
    watcher: JoinHandle<()>,
}

#[derive(Debug)]
struct Usage {
    leases: usize,
    last_used: Instant,
    closed: bool,
}

/// One user of the tunnel.
#[derive(Debug)]
pub(super) struct Lease(Arc<Mutex<Usage>>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut usage = lock(&self.0);
        usage.leases -= 1;
        usage.last_used = Instant::now();
    }
}

fn lock(usage: &Mutex<Usage>) -> MutexGuard<'_, Usage> {
    usage.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        // The watcher owns the process, which is killed together with it.
        self.watcher.abort();
    }
}

impl Tunnel {
    pub(super) async fn open(
        program: &OsStr,
        settings: &ConnectionSettings,
        destination: &str,
        idle_limit: Duration,
    ) -> Result<Self, TunnelError> {
        for _ in 0..ATTEMPTS {
            let port = free_port().await?;
            let arguments = arguments(settings, destination, port);
            let opening = start(program, &arguments, destination, port);
            match timeout(OPEN_LIMIT, opening).await {
                Err(_) => return Err(TunnelError::TooSlow),
                Ok(Err(TunnelError::NoFreePort)) => {}
                Ok(Err(error)) => return Err(error),
                Ok(Ok(process)) => {
                    return Ok(Self::watch(process, port, &settings.id, idle_limit));
                }
            }
        }
        Err(TunnelError::NoFreePort)
    }

    fn watch(process: Child, port: u16, id: &ProfileId, idle_limit: Duration) -> Self {
        let usage = Arc::new(Mutex::new(Usage {
            leases: 0,
            last_used: Instant::now(),
            closed: false,
        }));
        let watcher = tokio::spawn(watch(process, Arc::clone(&usage), id.clone(), idle_limit));
        Self {
            port,
            usage,
            watcher,
        }
    }

    /// `None` if the tunnel is closed.
    pub(super) fn lease(&self) -> Option<Lease> {
        let mut usage = lock(&self.usage);
        if usage.closed {
            return None;
        }
        usage.leases += 1;
        Some(Lease(Arc::clone(&self.usage)))
    }
}

/// Waits until the process ends or nobody has used the tunnel for a while.
async fn watch(mut process: Child, usage: Arc<Mutex<Usage>>, id: ProfileId, idle_limit: Duration) {
    loop {
        let deadline = lock(&usage).last_used + idle_limit;
        tokio::select! {
            _ = process.wait() => {
                lock(&usage).closed = true;
                tracing::warn!(connection = %id, "tunnel lost");
                return;
            }
            () = sleep_until(deadline) => {
                let mut usage = lock(&usage);
                if usage.leases > 0 {
                    usage.last_used = Instant::now();
                } else if usage.last_used + idle_limit <= Instant::now() {
                    usage.closed = true;
                    tracing::info!(connection = %id, "idle tunnel closed");
                    return;
                }
            }
        }
    }
}

async fn free_port() -> Result<u16, TunnelError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
    let address = listener.and_then(|listener| listener.local_addr());
    address
        .map(|address| address.port())
        .map_err(|_| TunnelError::NoFreePort)
}

/// Starts `ssh` and waits until it listens on the port.
async fn start(
    program: &OsStr,
    arguments: &[String],
    destination: &str,
    port: u16,
) -> Result<Child, TunnelError> {
    let mut process = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| TunnelError::NotStarted(error.to_string()))?;
    // Read to the end of the process, otherwise it would stop once the pipe is full.
    let output = process
        .stderr
        .take()
        .map(|stderr| tokio::spawn(last_output(stderr)));

    loop {
        let ended = process
            .try_wait()
            .map_err(|error| TunnelError::Ended(error.to_string()))?;
        if ended.is_some() {
            let output = match output {
                Some(output) => output.await.unwrap_or_default(),
                None => String::new(),
            };
            return Err(explain(&output, destination));
        }
        if process.id().is_some_and(|process| listens(process, port)) {
            return Ok(process);
        }
        sleep(POLL).await;
    }
}

/// Whether this very process listens on the port. A successful connection would not prove it:
/// another program could have taken the port, and it would get the password of the database.
fn listens(process: u32, port: u16) -> bool {
    const LISTEN: &str = "0A";
    let address = format!("0100007F:{port:04X}");
    let sockets = fs::read_to_string(format!("/proc/{process}/net/tcp")).unwrap_or_default();
    let inode = sockets.lines().find_map(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        let ours = fields.get(1) == Some(&address.as_str()) && fields.get(3) == Some(&LISTEN);
        ours.then(|| fields.get(9).copied()).flatten()
    });
    let Some(inode) = inode else {
        return false;
    };
    let socket = format!("socket:[{inode}]");
    let files = fs::read_dir(format!("/proc/{process}/fd"));
    files.into_iter().flatten().flatten().any(|file| {
        fs::read_link(file.path()).is_ok_and(|target| target.as_os_str() == OsStr::new(&socket))
    })
}

async fn last_output(mut stderr: impl AsyncRead + Unpin) -> String {
    let mut kept = Vec::new();
    let mut buffer = [0; 1024];
    while let Ok(count @ 1..) = stderr.read(&mut buffer).await {
        kept.extend_from_slice(&buffer[..count]);
        let extra = kept.len().saturating_sub(KEPT_OUTPUT);
        kept.drain(..extra);
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// `ssh` has one exit code for everything, so the reason is only in its text.
fn explain(output: &str, destination: &str) -> TunnelError {
    let says = |text: &str| output.contains(text);
    if says("Address already in use") || says("cannot listen to port") {
        TunnelError::NoFreePort
    } else if says("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        TunnelError::HostKeyChanged
    } else if says("Host key verification failed") {
        TunnelError::UnknownHost {
            command: format!("ssh {destination}"),
        }
    } else if says("Permission denied") {
        TunnelError::AccessDenied
    } else {
        let last = output.lines().map(str::trim).rfind(|line| !line.is_empty());
        TunnelError::Ended(last.unwrap_or("it gave no reason").to_owned())
    }
}
