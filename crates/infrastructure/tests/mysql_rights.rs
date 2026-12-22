//! Sessions and the rights check against a disposable server.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::{path::Path, process::Command};

use mysql_async::prelude::Queryable;
use query_pass_domain::{
    ports::{ConnectError, RightsReader},
    profile::{Connection, ConnectionSettings, Environment, ProfileId, Secret, Tls},
    schema::{Catalog, Table, TableNames},
    statement::Right,
};
use query_pass_infrastructure::{mysql::MySql, ssh::SshTunnels};
use query_pass_testkit::{
    MySql as Server,
    fixtures::{self, Login},
};

use Right::{Delete, Insert, Select, Update};

fn settings(server: &Server, login: Login) -> ConnectionSettings {
    ConnectionSettings {
        id: ProfileId("main".to_owned()),
        name: "Main".to_owned(),
        environment: Environment::Prod,
        host: server.host().to_owned(),
        port: server.port(),
        user: login.user.to_owned(),
        tunnel: None,
        tls: Tls::Off,
        available_to_agents: false,
    }
}

fn mysql() -> MySql<SshTunnels> {
    MySql::new(SshTunnels::default())
}

fn password(login: Login) -> Secret {
    Secret::new(login.password.to_owned())
}

async fn check(settings: ConnectionSettings, login: Login) -> Result<Catalog, ConnectError> {
    let connection = Connection::new(settings).unwrap();
    mysql().read_rights(&connection, &password(login)).await
}

async fn catalog(server: &Server, login: Login) -> Catalog {
    check(settings(server, login), login).await.unwrap()
}

/// Rights to a column, by its name.
fn rights<'a>(table: &'a Table, column: &str) -> Vec<&'a Right> {
    let column = table.columns.iter().find(|known| known.name == column);
    column.unwrap().rights.iter().collect()
}

#[tokio::test]
async fn direct_rights_are_read() {
    let server = Server::start().unwrap();
    server
        .run_as_root(
            "ALTER TABLE app_db.users ADD COLUMN note INT INVISIBLE;
             ALTER TABLE app_db.users
                 ADD COLUMN sort_key VARCHAR(200) GENERATED ALWAYS AS (CONCAT(LOWER(email), ' '))",
        )
        .unwrap();

    let catalog = catalog(&server, fixtures::DIRECT).await;

    assert_eq!(catalog.table_names, TableNames::CaseSensitive);
    assert!(!catalog.read_only);
    assert!(catalog.server.version.starts_with("8."));
    assert_eq!(catalog.server.uuid.len(), 36);
    assert!(catalog.database("other_db").is_none());
    assert!(catalog.database("information_schema").is_none());
    let users = catalog.table("app_db", "users").unwrap();
    assert_eq!(rights(users, "email"), [&Select, &Insert, &Update]);
    assert_eq!(users.rights, [Select, Insert, Update, Delete].into());
    assert!(!users.has_hidden_columns);
    let names: Vec<_> = users.columns.iter().map(|column| &column.name).collect();
    assert_eq!(
        names,
        [
            "id",
            "name",
            "email",
            "phone",
            "address",
            "api_token",
            "note",
            "sort_key"
        ]
    );
    let invisible: Vec<_> = users
        .columns
        .iter()
        .map(|column| column.invisible)
        .collect();
    assert_eq!(
        invisible,
        [false, false, false, false, false, false, true, false]
    );
    let view = catalog
        .table("app_db", "user_contacts")
        .unwrap()
        .view
        .as_ref();
    assert!(
        view.unwrap()
            .definition
            .as_ref()
            .unwrap()
            .contains("`contact`")
    );
}

#[tokio::test]
async fn rights_through_an_inactive_role_are_found() {
    let server = Server::start().unwrap();

    let catalog = catalog(&server, fixtures::THROUGH_ROLE).await;

    let users = catalog.table("app_db", "users").unwrap();
    assert_eq!(rights(users, "email"), [&Select]);
    let settings = catalog.table("other_db", "settings").unwrap();
    assert_eq!(rights(settings, "value"), [&Select, &Insert]);
    assert!(!settings.has_hidden_columns);
}

#[tokio::test]
async fn rights_to_some_columns_are_marked() {
    let server = Server::start().unwrap();

    let catalog = catalog(&server, fixtures::SOME_COLUMNS).await;

    let users = catalog.table("app_db", "users").unwrap();
    assert_eq!(users.columns.len(), 2);
    assert_eq!(rights(users, "name"), [&Select, &Update]);
    assert!(users.has_hidden_columns);
    assert!(catalog.table("app_db", "orders").is_none());
    let view = catalog.table("app_db", "user_contacts").unwrap();
    assert_eq!(view.view.as_ref().unwrap().definition, None);
    assert!(!view.has_hidden_columns);
}

#[tokio::test]
async fn a_read_only_server_is_recognised() {
    let server = Server::start_read_only().unwrap();

    assert!(catalog(&server, fixtures::DIRECT).await.read_only);
}

#[tokio::test]
async fn quote_modes_of_the_server_are_removed() {
    let server = Server::start().unwrap();
    let modes =
        "SET GLOBAL sql_mode = 'ANSI,NO_BACKSLASH_ESCAPES,HIGH_NOT_PRECEDENCE,STRICT_ALL_TABLES'";
    server.run_as_root(modes).unwrap();
    let connection = Connection::new(settings(&server, fixtures::DIRECT)).unwrap();

    let mut session = mysql()
        .open(&connection, &password(fixtures::DIRECT), None)
        .await
        .unwrap();
    let mode: Option<String> = session.conn.query_first("SELECT @@sql_mode").await.unwrap();
    let text: Option<String> = session.conn.query_first(r#"SELECT "a\"b""#).await.unwrap();
    session.close().await;

    assert_eq!(
        mode.unwrap(),
        "REAL_AS_FLOAT,ONLY_FULL_GROUP_BY,STRICT_ALL_TABLES"
    );
    assert_eq!(text.unwrap(), "a\"b");
}

#[tokio::test]
async fn a_wrong_password_is_explained_without_it() {
    let server = Server::start().unwrap();
    let connection = Connection::new(settings(&server, fixtures::DIRECT)).unwrap();
    let wrong = Secret::new("wrong-sample".to_owned());

    let error = mysql().read_rights(&connection, &wrong).await.unwrap_err();

    assert_eq!(error, ConnectError::AccessDenied);
    assert!(!format!("{error} {error:?}").contains("sample"));
}

#[tokio::test]
async fn a_server_that_is_not_there_is_explained() {
    let server = Server::start().unwrap();
    let gone = settings(&server, fixtures::DIRECT);
    server.stop().unwrap();

    let error = check(gone, fixtures::DIRECT).await.unwrap_err();

    assert!(matches!(error, ConnectError::Unreachable(_)), "{error:?}");
}

#[tokio::test]
async fn local_is_refused_when_the_server_is_on_another_computer() {
    let server = Server::start().unwrap();
    let local = ConnectionSettings {
        environment: Environment::Local,
        ..settings(&server, fixtures::DIRECT)
    };
    assert!(check(local.clone(), fixtures::DIRECT).await.is_ok());

    let password = password(fixtures::DIRECT);
    let elsewhere = MySql::on_computer(SshTunnels::default(), "other.example.com");
    let connection = Connection::new(local).unwrap();
    let refused = elsewhere.read_rights(&connection, &password);
    assert!(matches!(
        refused.await,
        Err(ConnectError::OtherComputer { .. })
    ));

    // An unknown name of this computer is no reason to trust the server.
    let nameless = MySql::on_computer(SshTunnels::default(), "");
    let refused = nameless.read_rights(&connection, &password);
    assert!(matches!(
        refused.await,
        Err(ConnectError::OtherComputer { .. })
    ));
}

/// The driver would move to the socket of the server by itself.
#[tokio::test]
async fn a_connection_by_address_stays_on_tcp() {
    let server = Server::start().unwrap();
    let connection = Connection::new(settings(&server, fixtures::DIRECT)).unwrap();

    let mut session = mysql()
        .open(&connection, &password(fixtures::DIRECT), None)
        .await
        .unwrap();
    let client = "SELECT HOST FROM information_schema.PROCESSLIST WHERE ID = CONNECTION_ID()";
    let host: Option<String> = session.conn.query_first(client).await.unwrap();
    session.close().await;

    assert!(host.unwrap().contains(':'));
}

#[tokio::test]
async fn a_short_name_works_when_the_database_comes_from_a_role() {
    let server = Server::start().unwrap();
    let login = fixtures::THROUGH_ROLE;
    let connection = Connection::new(settings(&server, login)).unwrap();
    let open = |database| {
        let connection = connection.clone();
        async move {
            mysql()
                .open(&connection, &password(login), Some(database))
                .await
        }
    };

    let mut session = open("app_db").await.unwrap();
    let users: Option<u32> = session
        .conn
        .query_first("SELECT COUNT(*) FROM users")
        .await
        .unwrap();
    session.close().await;
    assert_eq!(users, Some(2));

    let error = open("app_db`; DROP TABLE users; -- ").await.unwrap_err();
    assert!(matches!(error, ConnectError::Server { .. }), "{error:?}");
}

/// A certificate authority and a server certificate for `127.0.0.1`.
fn certificates(dir: &Path) {
    let script = "
        openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=sample-ca \
            -keyout ca-key.pem -out ca.pem
        openssl req -newkey rsa:2048 -nodes -subj /CN=db.example.com \
            -keyout key.pem -out request.pem
        printf 'subjectAltName=IP:127.0.0.1' > names
        openssl x509 -req -in request.pem -CA ca.pem -CAkey ca-key.pem -CAcreateserial \
            -days 2 -extfile names -out cert.pem";
    let made = Command::new("bash")
        .args(["-ec", script])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
}

#[tokio::test]
async fn tls_is_required_and_the_certificate_is_checked() {
    let server = Server::start().unwrap();
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    certificates(dir.path());
    let file = |name: &str| dir.path().join(name);
    let set = |name: &str, path: &str| format!("SET GLOBAL {name} = '{}';", file(path).display());
    let reload = [
        set("ssl_ca", "ca.pem"),
        set("ssl_cert", "cert.pem"),
        set("ssl_key", "key.pem"),
        "ALTER INSTANCE RELOAD TLS".to_owned(),
    ];
    server.run_as_root(&reload.concat()).unwrap();
    let with = |tls: Tls, host: &str| {
        let settings = ConnectionSettings {
            tls,
            host: host.to_owned(),
            ..settings(&server, fixtures::DIRECT)
        };
        Connection::new(settings).unwrap()
    };
    let password = password(fixtures::DIRECT);
    let trusted = Tls::RequiredWithCa(file("ca.pem"));

    let connection = with(trusted.clone(), "127.0.0.1");
    let mut session = mysql().open(&connection, &password, None).await.unwrap();
    let cipher: Option<(String, String)> = session
        .conn
        .query_first("SHOW SESSION STATUS LIKE 'Ssl_cipher'")
        .await
        .unwrap();
    session.close().await;
    assert!(!cipher.unwrap().1.is_empty());

    // Signed by nobody known, and valid for another name.
    for (tls, host) in [(Tls::Required, "127.0.0.1"), (trusted, "localhost")] {
        let error = mysql()
            .open(&with(tls, host), &password, None)
            .await
            .unwrap_err();
        let is_expected = match host {
            "127.0.0.1" => error == ConnectError::UnknownIssuer,
            _ => matches!(error, ConnectError::Tls(_)),
        };
        assert!(is_expected, "{host}: {error:?}");
    }
    let missing = with(Tls::RequiredWithCa(file("nothing.pem")), "127.0.0.1");
    assert!(mysql().open(&missing, &password, None).await.is_err());
}
