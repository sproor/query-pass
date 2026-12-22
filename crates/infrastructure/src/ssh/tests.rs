use std::{fs, os::unix::fs::symlink, path::Path, time::Duration};

use query_pass_domain::{
    ports::{Address, TunnelError, Tunnels},
    profile::{Connection, ConnectionSettings, Environment, ProfileId, Tls},
};
use tempfile::TempDir;
use tokio::{
    net::TcpStream,
    time::{sleep, timeout},
};

use super::{SshTunnels, command::arguments};

fn through(tunnel: Option<&str>) -> Connection {
    let settings = ConnectionSettings {
        id: ProfileId("main".to_owned()),
        name: "Main".to_owned(),
        environment: Environment::Prod,
        host: "db.example.com".to_owned(),
        port: 3306,
        user: "app_user".to_owned(),
        tunnel: tunnel.map(str::to_owned),
        tls: Tls::Off,
        available_to_agents: false,
    };
    Connection::new(settings).unwrap()
}

/// Tunnels through the script instead of the real `ssh`.
struct Fake {
    dir: TempDir,
    tunnels: SshTunnels,
}

impl Fake {
    fn new(idle_limit: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_ssh.sh");
        let program = dir.path().join("ssh");
        symlink(script, &program).unwrap();
        Self {
            dir,
            tunnels: SshTunnels::with_program(program.into(), idle_limit),
        }
    }

    async fn address(&self, tunnel: &str) -> Result<Address, TunnelError> {
        self.tunnels.address_for(&through(Some(tunnel))).await
    }

    /// Process ids of every start.
    fn starts(&self) -> Vec<String> {
        let starts = fs::read_to_string(self.dir.path().join("starts")).unwrap_or_default();
        starts.lines().map(str::to_owned).collect()
    }

    fn is_running(&self) -> bool {
        let last = self.starts().pop().unwrap();
        // Empty for a process that has ended but was not waited for yet.
        fs::read(format!("/proc/{last}/cmdline")).is_ok_and(|command| !command.is_empty())
    }
}

fn fake() -> Fake {
    Fake::new(Duration::from_secs(60))
}

#[test]
fn arguments_are_exact() {
    let settings = through(Some("app_user@gate.example.com"))
        .settings()
        .clone();

    let written = arguments(&settings, "app_user@gate.example.com", 40000).join(" ");

    assert_eq!(
        written,
        "-N -L 127.0.0.1:40000:db.example.com:3306 -o BatchMode=yes -o ExitOnForwardFailure=no \
         -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=3 \
         -o ControlMaster=no -o ControlPath=none -- app_user@gate.example.com"
    );
    // Whoever changes this must think about it: the user decides which hosts are trusted.
    assert!(!written.contains("HostKey"));
}

#[test]
fn an_ipv6_address_is_put_in_brackets() {
    let mut settings = through(Some("gate")).settings().clone();
    settings.host = "2001:db8::1".to_owned();

    assert_eq!(
        arguments(&settings, "gate", 40000)[2],
        "127.0.0.1:40000:[2001:db8::1]:3306"
    );
}

#[tokio::test]
async fn without_a_tunnel_the_address_stays_the_same() {
    let fake = fake();

    let address = fake.tunnels.address_for(&through(None)).await.unwrap();

    assert_eq!(format!("{address:?}"), "db.example.com:3306");
    assert!(fake.starts().is_empty());
}

#[tokio::test]
async fn queries_at_the_same_time_share_one_tunnel() {
    let fake = fake();

    let (first, second) = tokio::join!(fake.address("slow"), fake.address("slow"));
    let (first, second) = (first.unwrap(), second.unwrap());
    let third = fake.address("slow").await.unwrap();

    assert_eq!((first.port, second.port), (third.port, third.port));
    assert!(TcpStream::connect(("127.0.0.1", first.port)).await.is_ok());
    assert_eq!(fake.starts().len(), 1);
}

#[tokio::test]
async fn a_taken_port_is_replaced() {
    let fake = fake();

    assert!(fake.address("taken-once").await.is_ok());

    assert_eq!(fake.starts().len(), 2);
}

#[tokio::test]
async fn ports_are_not_tried_forever() {
    let fake = fake();

    assert_eq!(
        fake.address("taken").await.unwrap_err(),
        TunnelError::NoFreePort
    );

    assert_eq!(fake.starts().len(), 5);
}

/// Otherwise the password of the database would go to whoever took the port.
#[tokio::test]
async fn a_port_of_another_program_is_not_used() {
    assert_eq!(
        fake().address("stolen").await.unwrap_err(),
        TunnelError::NoFreePort
    );
}

#[tokio::test]
async fn a_failure_is_explained() {
    let unknown = TunnelError::UnknownHost {
        command: "ssh unknown.example.com".to_owned(),
    };
    assert_eq!(
        fake().address("unknown.example.com").await.unwrap_err(),
        unknown
    );
    assert_eq!(
        fake().address("changed").await.unwrap_err(),
        TunnelError::HostKeyChanged
    );
    assert_eq!(
        fake().address("denied").await.unwrap_err(),
        TunnelError::AccessDenied
    );
    let ended = fake().address("nowhere").await.unwrap_err().to_string();
    assert!(ended.contains("Could not resolve hostname"), "{ended}");

    let missing = SshTunnels::with_program("/nowhere/ssh".into(), Duration::from_secs(1));
    let error = missing
        .address_for(&through(Some("works")))
        .await
        .unwrap_err();
    assert!(matches!(error, TunnelError::NotStarted(_)));
}

#[tokio::test]
async fn a_lost_tunnel_is_opened_again() {
    let fake = fake();
    let _first = fake.address("dies").await.unwrap();
    while fake.is_running() {
        sleep(Duration::from_millis(20)).await;
    }
    sleep(Duration::from_millis(100)).await;

    fake.address("dies").await.unwrap();

    assert_eq!(fake.starts().len(), 2);
}

#[tokio::test]
async fn an_idle_tunnel_is_closed_but_a_used_one_is_not() {
    let fake = Fake::new(Duration::from_millis(200));
    let address = fake.address("works").await.unwrap();

    sleep(Duration::from_millis(700)).await;
    assert!(fake.is_running());

    drop(address);
    sleep(Duration::from_millis(700)).await;
    assert!(!fake.is_running());
    assert!(fake.address("works").await.is_ok());
    assert_eq!(fake.starts().len(), 2);
}

#[tokio::test]
async fn a_changed_connection_gets_a_new_tunnel() {
    let fake = fake();
    fake.address("works-1").await.unwrap();

    fake.address("works-2").await.unwrap();

    assert_eq!(fake.starts().len(), 2);
}

#[tokio::test]
async fn closing_ends_the_process() {
    let fake = fake();
    let connection = through(Some("works"));
    let _address = fake.tunnels.address_for(&connection).await.unwrap();
    fake.tunnels.close(connection.id()).await;
    sleep(Duration::from_millis(200)).await;
    assert!(!fake.is_running());

    let _address = fake.tunnels.address_for(&connection).await.unwrap();
    fake.tunnels.close_all();
    // The runtime does nothing here, as when the app ends at once.
    std::thread::sleep(Duration::from_millis(100));
    assert!(!fake.is_running());
}

#[tokio::test]
async fn the_end_of_the_app_ends_a_tunnel_that_still_opens() {
    let fake = fake();
    let connection = through(Some("slow"));
    let tunnels = fake.tunnels.clone();
    let opening = tokio::spawn(async move { tunnels.address_for(&connection).await });
    while fake.starts().is_empty() {
        sleep(Duration::from_millis(10)).await;
    }

    fake.tunnels.close_all();
    std::thread::sleep(Duration::from_millis(100));

    assert!(!fake.is_running());
    assert!(opening.await.unwrap().is_err());
    assert!(fake.address("works").await.is_err());
    assert_eq!(fake.starts().len(), 1);
}

/// Otherwise nobody with a `LocalForward` for this host could have two connections through it.
#[tokio::test]
async fn a_taken_port_of_the_users_own_forward_does_not_matter() {
    let fake = fake();

    let address = fake.address("forward-of-user").await.unwrap();

    assert!(
        TcpStream::connect(("127.0.0.1", address.port))
            .await
            .is_ok()
    );
    assert_eq!(fake.starts().len(), 1);
}

#[tokio::test]
async fn an_ssh_that_goes_on_without_our_port_is_replaced() {
    let fake = fake();

    let opened = timeout(Duration::from_secs(10), fake.address("held-once")).await;

    assert!(opened.unwrap().is_ok());
    assert_eq!(fake.starts().len(), 2);
}
