//! What an agent's statement goes through on its way to a real server.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::time::{Duration, Instant};

use query_pass_domain::{
    activity::AgentId,
    ports::{ReadError, ReadExecutor, RightsReader},
    profile::{Connection, ConnectionSettings, Environment, Profile, ProfileId, Secret, Tls},
    result::Value,
    statement::{
        Approval, ApprovalRequest, CheckedRead, ClearanceError, ClearedRead, ReadStatement,
    },
};
use query_pass_infrastructure::{
    mysql::{AgentReads, MySql},
    ssh::SshTunnels,
};
use query_pass_testkit::{MySql as Server, fixtures};

use Environment::{Local, Prod};

fn password() -> Secret {
    Secret::new(fixtures::DIRECT.password.to_owned())
}

async fn profile(server: &Server, environment: Environment) -> Profile {
    let settings = ConnectionSettings {
        id: ProfileId("main".to_owned()),
        name: "Main".to_owned(),
        environment,
        host: server.host().to_owned(),
        port: server.port(),
        user: fixtures::DIRECT.user.to_owned(),
        tunnel: None,
        tls: Tls::Off,
        available_to_agents: true,
    };
    let connection = Connection::new(settings).unwrap();
    let mysql = MySql::new(SshTunnels::default());
    let catalog = mysql.read_rights(&connection, &password()).await.unwrap();
    Profile {
        connection,
        catalog,
    }
}

fn checked(profile: &Profile, sql: &str) -> CheckedRead {
    let statement = ReadStatement::parse(sql).unwrap();
    CheckedRead::new(statement, &profile.catalog, Some("app_db")).unwrap()
}

fn reads() -> AgentReads<SshTunnels> {
    AgentReads::new(MySql::new(SshTunnels::default()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_production_read_needs_an_approval() {
    let server = Server::start().unwrap();
    let profile = profile(&server, Prod).await;
    let sql = "SELECT name FROM users ORDER BY id";

    let refused = ClearedRead::local(&profile, checked(&profile, sql)).map(|_| ());
    assert_eq!(refused, Err(ClearanceError::ApprovalRequired));
    for (approval, error) in [
        (Approval::Refused, ClearanceError::RefusedByUser),
        (Approval::Expired, ClearanceError::NoAnswer),
        (Approval::NotAsked, ClearanceError::NotAsked),
        (Approval::TooMany, ClearanceError::TooManyWaiting),
    ] {
        let request = ApprovalRequest::new(&profile, checked(&profile, sql));
        let refused = ClearedRead::after_approval(request, approval).map(|_| ());
        assert_eq!(refused, Err(error));
    }

    // The limit for reads that nobody has approved one by one depends on this.
    let request = ApprovalRequest::new(&profile, checked(&profile, sql));
    let allowed = ClearedRead::after_approval(request, Approval::AllowedBefore).unwrap();
    assert!(allowed.is_unasked());

    let request = ApprovalRequest::new(&profile, checked(&profile, sql));
    let cleared = ClearedRead::after_approval(request, Approval::Approved).unwrap();
    assert!(!cleared.is_unasked());
    let read = reads()
        .read(AgentId(1), &cleared, &password())
        .await
        .unwrap();

    assert_eq!(read.rows[0], [Value::Text("Ivy Example".to_owned())]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_read_runs_only_on_the_server_that_was_checked() {
    let (server, other) = (Server::start().unwrap(), Server::start().unwrap());
    let mut profile = profile(&server, Local).await;
    let read = checked(&profile, "SELECT COUNT(*) FROM users");
    let cleared = ClearedRead::local(&profile, read.clone()).unwrap();
    assert!(cleared.is_unasked());
    assert!(
        reads()
            .read(AgentId(1), &cleared, &password())
            .await
            .is_ok()
    );

    // Another server now answers at the same address, as with a tunnel that somebody has opened.
    let mut settings = profile.connection.settings().clone();
    settings.port = other.port();
    profile.connection = Connection::new(settings).unwrap();
    let cleared = ClearedRead::local(&profile, read.clone()).unwrap();
    let refused = reads().read(AgentId(1), &cleared, &password()).await;
    assert_eq!(refused, Err(ReadError::OtherServer));

    profile.catalog.server.uuid.clear();
    let cleared = ClearedRead::local(&profile, read).unwrap();
    let refused = reads().read(AgentId(1), &cleared, &password()).await;
    assert_eq!(refused, Err(ReadError::OtherServer));
}

/// The statement passes all rules, and neither `KILL QUERY` nor `max_execution_time` stops it.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_comes_within_30_seconds_from_a_server_that_does_not_react() {
    let server = Server::start().unwrap();
    server
        .run_as_root(
            "CREATE TABLE app_db.long_texts (hay LONGTEXT, needle LONGTEXT);
             INSERT INTO app_db.long_texts
             VALUES (REPEAT('a', 1009000), CONCAT(REPEAT('a', 1000000), 'b'))",
        )
        .unwrap();
    let profile = profile(&server, Local).await;
    let read = checked(&profile, "SELECT LOCATE(needle, hay) FROM long_texts");
    let cleared = ClearedRead::local(&profile, read).unwrap();
    let started = Instant::now();

    let stopped = reads().read(AgentId(1), &cleared, &password()).await;

    let took = started.elapsed();
    let error = ReadError::TooSlow {
        may_still_run: true,
    };
    assert_eq!(stopped, Err(error));
    assert!(took < Duration::from_secs(30), "{took:?}");
    assert!(took > Duration::from_secs(26), "{took:?}");
}
