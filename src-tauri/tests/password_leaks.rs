//! Saves a connection the way the app does it and looks for its password everywhere it must not
//! be: in the local storage, in the log, in the arguments and variables of processes, and in what
//! the window receives.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::{
    collections::HashMap,
    fs, io,
    os::unix::fs::symlink,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use query_pass::{
    commands::{CommandError, connections::ConnectionView},
    logging,
};
use query_pass_application::connections::{Connections, SaveRequest};
use query_pass_domain::{
    ports::{SecretError, SecretStore},
    profile::{ConnectionSettings, Environment, ProfileId, Secret, Tls},
};
use query_pass_infrastructure::{mysql::MySql, sqlite::Storage, ssh::SshTunnels};
use query_pass_testkit::{MySql as Server, fixtures};
use tracing_subscriber::util::SubscriberInitExt;

/// Instead of the user's keyring, the one place where the password belongs.
#[derive(Default)]
struct MemoryKeyring(Mutex<HashMap<String, Secret>>);

impl SecretStore for MemoryKeyring {
    async fn password(&self, id: &ProfileId) -> Result<Option<Secret>, SecretError> {
        Ok(self.0.lock().unwrap().get(&id.0).cloned())
    }

    async fn save_password(&self, id: &ProfileId, password: &Secret) -> Result<(), SecretError> {
        self.0
            .lock()
            .unwrap()
            .insert(id.0.clone(), password.clone());
        Ok(())
    }

    async fn delete_password(&self, id: &ProfileId) -> Result<(), SecretError> {
        self.0.lock().unwrap().remove(&id.0);
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn contains(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|part| part == text.as_bytes())
}

/// Arguments and variables of every process that this user can read.
fn processes_that_show(text: &str) -> Vec<String> {
    let processes = fs::read_dir("/proc").unwrap().flatten();
    let files = processes.flat_map(|p| ["cmdline", "environ"].map(|name| p.path().join(name)));
    files
        .filter(|file| fs::read(file).is_ok_and(|bytes| contains(&bytes, text)))
        .map(|file| file.display().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_password_stays_in_the_keyring() {
    let server = Server::start().unwrap();
    // Unlike the one in the fixtures, nobody else on this computer uses it at the same time.
    let password = &format!("sample-{}-only-here", std::process::id());
    let change = format!("ALTER USER app_user IDENTIFIED BY '{password}'");
    server.run_as_root(&change).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let log = Log::default();
    let writer = log.clone();
    logging::subscriber("trace".parse().unwrap(), false, move || writer.clone()).init();

    // Through a tunnel, because only then another process is started.
    let ssh = dir.path().join("ssh");
    let script = Path::new(env!("CARGO_MANIFEST_DIR"));
    symlink(
        script.join("../crates/infrastructure/tests/fake_ssh.sh"),
        &ssh,
    )
    .unwrap();
    let tunnels = SshTunnels::with_program(ssh.into(), Duration::from_secs(60));
    let data = dir.path().join("data");
    let use_cases = Connections {
        store: Storage::open(&data).unwrap(),
        secrets: MemoryKeyring::default(),
        rights: MySql::new(tunnels.clone()),
        tunnels: tunnels.clone(),
    };
    let settings = ConnectionSettings {
        id: ProfileId("main".to_owned()),
        name: "Main".to_owned(),
        environment: Environment::Prod,
        host: server.host().to_owned(),
        port: server.port(),
        user: fixtures::DIRECT.user.to_owned(),
        tunnel: Some("forwards.example.com".to_owned()),
        tls: Tls::Off,
        available_to_agents: true,
    };
    let request = SaveRequest {
        settings: settings.clone(),
        password: Some(Secret::new(password.to_owned())),
        without_check: false,
    };

    let printed = format!("{request:?}");
    assert!(use_cases.save(request.clone()).await.unwrap().is_some());
    let shown = processes_that_show(password);
    let seen_port = processes_that_show(&server.port().to_string());
    use_cases.check(&settings.id).await.unwrap();

    // And once with an error at every step that can fail.
    server
        .run_as_root("ALTER USER app_user IDENTIFIED BY 'another-sample'")
        .unwrap();
    let refused = CommandError::from(use_cases.save(request.clone()).await.unwrap_err());
    let failed = use_cases.check(&settings.id).await.unwrap_err();
    server.stop().unwrap();
    let lost = use_cases.save(request).await.unwrap_err();
    let views: Vec<_> = use_cases.list().await.unwrap();
    let views: Vec<_> = views.into_iter().map(ConnectionView::from).collect();
    tunnels.close_all();

    let answers = format!(
        "{} {} {failed} {failed:?} {lost} {lost:?} {printed}",
        serde_json::to_string(&views).unwrap(),
        serde_json::to_string(&refused).unwrap(),
    );
    assert!(answers.contains("app_db"), "the rights are shown");
    assert!(answers.contains("checkFailed"));
    assert!(!answers.contains(password), "{answers}");

    assert!(!seen_port.is_empty(), "the search finds what is there");
    assert_eq!(shown, Vec::<String>::new());

    let log = log.0.lock().unwrap();
    assert!(contains(&log, "tunnel opened") && contains(&log, "rights read"));
    assert!(
        !contains(&log, password),
        "{}",
        String::from_utf8_lossy(&log)
    );

    let files: Vec<_> = fs::read_dir(&data).unwrap().flatten().collect();
    assert!(!files.is_empty());
    for file in files {
        let bytes = fs::read(file.path()).unwrap();
        assert!(!contains(&bytes, password), "{:?}", file.path());
    }
    // Neither the log nor the arguments give away more than they should.
    assert!(!contains(&log, "forwards.example.com"));
}
