use std::{
    fs,
    io::{self, Write},
    net::{Ipv4Addr, TcpListener},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        net::UnixStream,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Once,
    thread::sleep,
    time::{Duration, Instant, UNIX_EPOCH},
};

const MYSQLD: &str = "/usr/sbin/mysqld";
/// Followed by the id and the start time of the owner process, then a random part.
const DIR_PREFIX: &str = "/tmp/query-pass-test-";
/// Where the machine's own server listens.
const DEFAULT_PORT: u16 = 3306;
const START_LIMIT: Duration = Duration::from_secs(60);
const STOP_LIMIT: Duration = Duration::from_secs(180);
/// Servers of other runs only get a chance to stop. One that hangs must not hold up this run.
const ABANDONED_STOP_LIMIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(50);

#[derive(Debug, thiserror::Error)]
pub enum TestkitError {
    #[error("{context}: {source}")]
    Io { context: String, source: io::Error },
    #[error("a test server must not use port {DEFAULT_PORT}")]
    DefaultPort,
    #[error("a test server must keep its data in {DIR_PREFIX}*, not in {0}")]
    ForeignDirectory(PathBuf),
    #[error("mysqld did not start:\n{0}")]
    NotStarted(String),
    #[error("{command} failed: {message}")]
    Command {
        command: &'static str,
        message: String,
    },
    #[error("mysqld is still running, its directory was kept: {0}")]
    NotStopped(PathBuf),
}

trait IoContext<T> {
    fn context(self, context: impl Into<String>) -> Result<T, TestkitError>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn context(self, context: impl Into<String>) -> Result<T, TestkitError> {
        self.map_err(|source| TestkitError::Io {
            context: context.into(),
            source,
        })
    }
}

/// A MySQL server with the sample databases. Dropping it stops the server and deletes its data.
#[derive(Debug)]
pub struct MySql {
    port: u16,
    /// `None` once the server has been stopped.
    running: Option<Running>,
}

#[derive(Debug)]
struct Running {
    dir: PathBuf,
    process: Child,
}

impl MySql {
    /// Starts a server that accepts changes.
    pub fn start() -> Result<Self, TestkitError> {
        stop_abandoned_servers_once();

        let dir = create_dir()?;
        let started = copy_template(&dir).and_then(|()| Self::start_in(&dir, free_port()?));
        let server = match started {
            Ok(server) => server,
            Err(error) => {
                stop_and_delete(&dir, STOP_LIMIT)?;
                return Err(error);
            }
        };

        server.run_as_root(crate::fixtures::SCHEMA_SQL)?;
        server.run_as_root(crate::fixtures::USERS_SQL)?;
        Ok(server)
    }

    /// Starts a server that refuses changes from everybody, like a replica.
    pub fn start_read_only() -> Result<Self, TestkitError> {
        let server = Self::start()?;
        server.run_as_root("SET GLOBAL super_read_only = ON")?;
        Ok(server)
    }

    fn start_in(dir: &Path, port: u16) -> Result<Self, TestkitError> {
        refuse_foreign_place(dir, port)?;

        let mut process = mysqld(dir)
            .arg(format!("--port={port}"))
            .arg("--bind-address=127.0.0.1")
            .arg(format!("--socket={}", socket(dir).display()))
            .arg(format!("--pid-file={}", dir.join("mysqld.pid").display()))
            .arg("--mysqlx=OFF")
            .arg("--skip-log-bin")
            .spawn()
            .context("cannot run mysqld")?;
        tracing::debug!(port, dir = %dir.display(), "starting mysqld");

        let deadline = Instant::now() + START_LIMIT;
        while UnixStream::connect(socket(dir)).is_err() {
            let ended = process.try_wait().context("cannot watch mysqld")?.is_some();
            if ended || Instant::now() > deadline {
                let log = log_tail(dir);
                tracing::error!(port, dir = %dir.display(), "mysqld did not start:\n{log}");
                return Err(TestkitError::NotStarted(log));
            }
            sleep(POLL);
        }

        Ok(Self {
            port,
            running: Some(Running {
                dir: dir.to_owned(),
                process,
            }),
        })
    }

    pub fn host(&self) -> &'static str {
        "127.0.0.1"
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Runs statements as the server's administrator and returns the rows as tab-separated text.
    pub fn run_as_root(&self, sql: &str) -> Result<String, TestkitError> {
        let Some(running) = &self.running else {
            return Err(TestkitError::NotStarted("already stopped".to_owned()));
        };
        let mut client = client("mysql", &running.dir)
            .args(["--batch", "--skip-column-names"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("cannot run mysql")?;

        // The handle is dropped here, so the client sees the end of its input.
        let written = client
            .stdin
            .take()
            .map_or(Ok(()), |mut stdin| stdin.write_all(sql.as_bytes()));
        let output = client.wait_with_output().context("cannot run mysql")?;
        if !output.status.success() {
            return Err(TestkitError::Command {
                command: "mysql",
                message: String::from_utf8_lossy(&output.stderr).into_owned(),
            });
        }
        written.context("cannot write to mysql")?;

        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Stops the server and deletes its directory. Dropping does the same, but panics on failure.
    pub fn stop(mut self) -> Result<(), TestkitError> {
        self.shut_down()
    }

    fn shut_down(&mut self) -> Result<(), TestkitError> {
        let Some(mut running) = self.running.take() else {
            return Ok(());
        };
        stop_and_delete(&running.dir, STOP_LIMIT)?;
        running.process.wait().context("cannot wait for mysqld")?;
        Ok(())
    }
}

impl Drop for MySql {
    fn drop(&mut self) {
        let Err(error) = self.shut_down() else {
            return;
        };
        tracing::error!(%error, "test server was not stopped");
        if !std::thread::panicking() {
            panic!("{error}");
        }
    }
}

fn refuse_foreign_place(dir: &Path, port: u16) -> Result<(), TestkitError> {
    if port == DEFAULT_PORT {
        return Err(TestkitError::DefaultPort);
    }
    // Resolved first, so neither `..` nor a symbolic link leads out of the allowed place.
    let resolved = fs::canonicalize(dir).context(format!("cannot open {}", dir.display()))?;
    let allowed = resolved.parent() == Some(Path::new("/tmp"))
        && resolved.to_string_lossy().starts_with(DIR_PREFIX);
    if !allowed {
        return Err(TestkitError::ForeignDirectory(dir.to_owned()));
    }
    Ok(())
}

/// A command with the options shared by preparing a data directory and running a server on it.
fn mysqld(dir: &Path) -> Command {
    let log = dir.join("error.log");
    let mut command = Command::new(MYSQLD);
    command
        // The first option, otherwise MySQL refuses it.
        .arg("--no-defaults")
        .arg(format!("--datadir={}", data(dir).display()))
        .arg(format!("--tmpdir={}", dir.display()))
        .arg(format!("--secure-file-priv={}", dir.display()))
        .arg(format!("--log-error={}", log.display()))
        .arg("--innodb-redo-log-capacity=8M")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Ctrl-C in a terminal must reach the owner only, which then stops the server properly.
        .process_group(0);
    command
}

/// A MySQL command-line client that can only reach the server in `dir`.
fn client(program: &str, dir: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .arg("--no-defaults")
        .arg("--protocol=SOCKET")
        .arg(format!("--socket={}", socket(dir).display()))
        .arg("--user=root");
    command
}

fn data(dir: &Path) -> PathBuf {
    dir.join("data")
}

fn socket(dir: &Path) -> PathBuf {
    dir.join("mysqld.sock")
}

fn log_tail(dir: &Path) -> String {
    let log = fs::read(dir.join("error.log")).unwrap_or_default();
    let log = String::from_utf8_lossy(&log);
    let lines: Vec<_> = log.lines().collect();
    lines[lines.len().saturating_sub(20)..].join("\n")
}

fn free_port() -> Result<u16, TestkitError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("no free port")?;
    Ok(listener.local_addr().context("no free port")?.port())
}

/// The owner is part of the name, so there is no moment when a directory has no known owner.
fn create_dir() -> Result<PathBuf, TestkitError> {
    let owner = std::process::id();
    let started = start_time(owner).unwrap_or_default();
    let name = format!("query-pass-test-{owner}-{started}-");
    let dir = tempfile::Builder::new()
        .prefix(&name)
        .tempdir_in("/tmp")
        .context("cannot create a directory in /tmp")?;
    Ok(dir.keep())
}

/// Preparing a data directory takes seconds, so it is done once and copied for each server.
fn copy_template(dir: &Path) -> Result<(), TestkitError> {
    let template = template_dir()?;
    if !template.exists() {
        prepare_template(dir, &template)?;
    }

    let copied = Command::new("cp")
        .arg("--recursive")
        .arg(&template)
        .arg(data(dir))
        .output()
        .context("cannot run cp")?;
    if !copied.status.success() {
        return Err(TestkitError::Command {
            command: "cp",
            message: String::from_utf8_lossy(&copied.stderr).into_owned(),
        });
    }
    Ok(())
}

/// Belongs to the current user and changes with the installed MySQL.
fn template_dir() -> Result<PathBuf, TestkitError> {
    let installed = fs::metadata(MYSQLD)
        .and_then(|file| file.modified())
        .context(format!("cannot read {MYSQLD}"))?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let user = fs::metadata("/proc/self")
        .context("cannot read /proc/self")?
        .uid();

    let parent = PathBuf::from(format!("/tmp/query-pass-template-{user}"));
    match fs::DirBuilder::new().mode(0o700).create(&parent) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
            return Err(error).context(format!("cannot create {}", parent.display()));
        }
        _ => {}
    }
    let found = fs::symlink_metadata(&parent).context("cannot read the template directory")?;
    if !found.is_dir() || found.uid() != user {
        return Err(TestkitError::ForeignDirectory(parent));
    }

    Ok(parent.join(format!("mysql-{installed}")))
}

fn prepare_template(dir: &Path, template: &Path) -> Result<(), TestkitError> {
    tracing::debug!(template = %template.display(), "preparing a data directory");
    let status = mysqld(dir)
        .arg("--initialize-insecure")
        .status()
        .context("cannot run mysqld")?;
    if !status.success() {
        return Err(TestkitError::NotStarted(log_tail(dir)));
    }

    // Without this file every copy gets a `server_uuid` of its own.
    let identity = data(dir).join("auto.cnf");
    if identity.exists() {
        fs::remove_file(&identity).context("cannot remove auto.cnf")?;
    }
    match fs::rename(data(dir), template) {
        // Another process was faster. Its result is the same.
        Err(_) if template.exists() => {
            fs::remove_dir_all(data(dir)).context("cannot remove a spare data directory")
        }
        result => result.context("cannot keep the prepared data directory"),
    }
}

/// Stops the server in `dir` and deletes the directory once the process is gone.
///
/// The order matters: `mysqld` without its directory writes errors to its log without end.
/// Signals are not used, because AppArmor may refuse them.
fn stop_and_delete(dir: &Path, limit: Duration) -> Result<(), TestkitError> {
    let deadline = Instant::now() + limit;
    while server_is_running(dir)? {
        if Instant::now() > deadline {
            return Err(TestkitError::NotStopped(dir.to_owned()));
        }
        // Fails while the server is still starting or already stopping. The loop tries again.
        // By itself it would wait for the end of the server for an hour.
        client("mysqladmin", dir)
            .args(["--connect-timeout=1", "--shutdown-timeout=1", "shutdown"])
            .output()
            .context("cannot run mysqladmin")?;
        sleep(POLL);
    }

    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).context(format!("cannot delete {}", dir.display()))
        }
        _ => {
            tracing::debug!(dir = %dir.display(), "test server is gone");
            Ok(())
        }
    }
}

fn server_is_running(dir: &Path) -> Result<bool, TestkitError> {
    let argument = format!("--datadir={}", data(dir).display());
    let processes = fs::read_dir("/proc").context("cannot read /proc")?;
    Ok(processes.flatten().any(|process| {
        // Empty for a process that has ended but was not waited for yet.
        let command = fs::read(process.path().join("cmdline")).unwrap_or_default();
        command
            .split(|byte| *byte == 0)
            .any(|part| part == argument.as_bytes())
    }))
}

fn stop_abandoned_servers_once() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if let Err(error) = stop_abandoned_servers() {
            tracing::warn!(%error, "servers of an earlier run were not stopped");
        }
    });
}

/// Stops servers whose owner process ended without doing it.
fn stop_abandoned_servers() -> Result<(), TestkitError> {
    for entry in fs::read_dir("/tmp").context("cannot read /tmp")?.flatten() {
        let dir = entry.path();
        let Some(owner) = owner_of(&dir) else {
            continue;
        };
        if start_time(owner.process) == Some(owner.started) {
            continue;
        }
        tracing::debug!(dir = %dir.display(), "stopping a server of an earlier run");
        if let Err(error) = stop_and_delete(&dir, ABANDONED_STOP_LIMIT) {
            tracing::warn!(%error, "a server of an earlier run was not stopped");
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
struct Owner {
    process: u32,
    started: u64,
}

fn owner_of(dir: &Path) -> Option<Owner> {
    let name = dir.to_str()?.strip_prefix(DIR_PREFIX)?;
    let mut parts = name.split('-');
    Some(Owner {
        process: parts.next()?.parse().ok()?,
        started: parts.next()?.parse().ok()?,
    })
}

/// Tells apart two processes that got the same id one after the other. `None` if there is none.
fn start_time(process: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
    // The second field is the program's name in parentheses and may hold spaces.
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_the_default_port() {
        let dir = tempfile::Builder::new()
            .prefix("query-pass-test-")
            .tempdir_in("/tmp")
            .unwrap();

        let refused = MySql::start_in(dir.path(), 3306);

        assert!(matches!(refused, Err(TestkitError::DefaultPort)));
    }

    #[test]
    fn refuses_a_directory_outside_its_own_place() {
        let dir = tempfile::Builder::new()
            .prefix("query-pass-test-")
            .tempdir_in("/tmp")
            .unwrap();
        let outside = dir.path().join("../../var/lib");
        let nested = dir.path().join("nested");
        fs::create_dir(&nested).unwrap();

        for place in [Path::new("/tmp"), &outside, &nested] {
            let refused = refuse_foreign_place(place, 40000);
            assert!(matches!(refused, Err(TestkitError::ForeignDirectory(_))));
        }
        assert!(refuse_foreign_place(dir.path(), 40000).is_ok());
    }

    #[test]
    fn two_servers_run_at_once_with_their_own_identity() {
        let (first, second) = (MySql::start().unwrap(), MySql::start().unwrap());
        let uuid = |server: &MySql| server.run_as_root("SELECT @@server_uuid").unwrap();

        assert_ne!(first.port(), second.port());
        assert_ne!(uuid(&first), uuid(&second));
    }

    #[test]
    fn nothing_is_left_after_drop() {
        let server = MySql::start().unwrap();
        let dir = server.running.as_ref().unwrap().dir.clone();
        assert!(server_is_running(&dir).unwrap());

        drop(server);

        assert!(!server_is_running(&dir).unwrap());
        assert!(!dir.exists());
    }

    #[test]
    fn a_read_only_server_refuses_changes_from_the_administrator() {
        let server = MySql::start_read_only().unwrap();

        let refused = server.run_as_root("DELETE FROM app_db.orders").unwrap_err();

        assert!(refused.to_string().contains("super-read-only"), "{refused}");
        assert_eq!(
            server
                .run_as_root("SELECT COUNT(*) FROM app_db.orders")
                .unwrap(),
            "2\n"
        );
    }

    #[test]
    fn a_process_that_is_gone_has_no_start_time() {
        assert!(start_time(std::process::id()).is_some());
        // Larger than any process id on Linux.
        assert_eq!(start_time(u32::MAX), None);
    }
}
