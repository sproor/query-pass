//! Which connection runs a statement.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

mod common;

use common::{catalog, database, profile, read_only, settings, table, writable};
use query_pass_domain::{
    profile::{
        Caller, Connection, ConnectionError, ConnectionSettings, Decision, Environment, Profile,
        ProfileId, Request, select,
    },
    statement::{Right, StatementKind, classify},
};

use Environment::{Local, Prod};

fn choose_as(caller: Caller, sql: &str, database: Option<&str>, profiles: &[Profile]) -> Decision {
    let (needs, is_change) = match classify(sql) {
        StatementKind::Read { needs, .. }
        | StatementKind::UnprovenRead { needs, .. }
        | StatementKind::Inspection { needs, .. } => (needs, false),
        StatementKind::Change(change) => (change.needs.unwrap(), true),
        other => panic!("{other:?}"),
    };
    let request = Request {
        caller,
        environment: Prod,
        needs: &needs,
        is_change,
        database,
    };
    select(&request, profiles)
}

fn choose(sql: &str, profiles: &[Profile]) -> Decision {
    choose_as(Caller::User, sql, None, profiles)
}

fn chosen(profile: &str, database: Option<&str>) -> Decision {
    Decision::Chosen {
        profile: ProfileId(profile.to_owned()),
        database: database.map(str::to_owned),
    }
}

/// Profile, whether its server is read-only, tables without the right.
fn not_covered(decision: Decision) -> Vec<(String, bool, Vec<String>)> {
    let Decision::NotCovered(missing) = decision else {
        panic!("{decision:?}");
    };
    missing
        .into_iter()
        .map(|missing| {
            let needs = missing.needs.iter();
            let needs = needs.map(|need| format!("{:?} {}", need.right, need.table));
            (
                missing.profile.0,
                missing.server_is_read_only,
                needs.collect(),
            )
        })
        .collect()
}

fn users_and_orders() -> Vec<Profile> {
    let one = |table| catalog(vec![database("app_db", vec![table])]);
    vec![
        profile("users", Prod, one(table("users", "id name"))),
        profile("orders", Prod, one(table("orders", "id total"))),
    ]
}

fn main_and_replica() -> Vec<Profile> {
    let all = catalog(vec![database(
        "app_db",
        vec![writable(table("users", "id name"))],
    )]);
    vec![
        profile("main", Prod, all.clone()),
        profile("second", Prod, all.clone()),
        read_only(profile("replica", Prod, all)),
    ]
}

#[test]
fn each_table_finds_its_profile() {
    let profiles = users_and_orders();

    assert_eq!(
        choose("SELECT * FROM users", &profiles),
        chosen("users", Some("app_db"))
    );
    assert_eq!(
        choose("SELECT * FROM app_db.orders", &profiles),
        chosen("orders", None)
    );
}

#[test]
fn tables_split_between_profiles_are_listed() {
    let decision = choose("SELECT * FROM users JOIN orders", &users_and_orders());

    assert_eq!(
        not_covered(decision),
        [
            ("users".to_owned(), false, vec!["Select orders".to_owned()]),
            ("orders".to_owned(), false, vec!["Select users".to_owned()]),
        ]
    );
}

#[test]
fn environments_never_mix() {
    let same = catalog(vec![database("app_db", vec![table("users", "id")])]);
    let only_local = catalog(vec![database("app_db", vec![table("drafts", "id")])]);

    let profiles = [
        profile("local", Local, same.clone()),
        profile("prod", Prod, same),
    ];
    assert_eq!(
        choose("SELECT * FROM users", &profiles),
        chosen("prod", Some("app_db"))
    );

    let profiles = [profile("local", Local, only_local)];
    assert_eq!(not_covered(choose("SELECT * FROM drafts", &profiles)), []);
}

#[test]
fn several_databases_are_a_question() {
    let profiles = [profile(
        "main",
        Prod,
        catalog(vec![
            database("app_db", vec![table("settings", "id")]),
            database("other_db", vec![table("settings", "id")]),
        ]),
    )];
    let sql = "SELECT * FROM settings";

    assert_eq!(
        choose(sql, &profiles),
        Decision::ChooseDatabase(vec!["app_db".to_owned(), "other_db".to_owned()])
    );
    assert_eq!(
        choose_as(Caller::User, sql, Some("other_db"), &profiles),
        chosen("main", Some("other_db"))
    );
}

#[test]
fn unknown_tables_are_named() {
    let Decision::UnknownTables(tables) = choose("SELECT * FROM nothing", &users_and_orders())
    else {
        panic!("found");
    };
    assert_eq!(tables[0].to_string(), "nothing");
}

#[test]
fn a_read_only_server_wins_for_reads_and_is_skipped_for_changes() {
    let profiles = main_and_replica();

    assert_eq!(
        choose("SELECT * FROM users", &profiles),
        chosen("replica", Some("app_db"))
    );
    assert_eq!(
        choose("UPDATE users SET id = 1 WHERE id = 2", &profiles),
        chosen("main", Some("app_db"))
    );
    assert_eq!(
        not_covered(choose("DELETE FROM users", &profiles[2..])),
        [("replica".to_owned(), true, vec![])]
    );
}

#[test]
fn the_order_of_the_list_decides_between_equal_profiles() {
    let mut profiles = main_and_replica();
    profiles.truncate(2);
    assert_eq!(
        choose("SELECT * FROM users", &profiles),
        chosen("main", Some("app_db"))
    );

    profiles.reverse();
    assert_eq!(
        choose("SELECT * FROM users", &profiles),
        chosen("second", Some("app_db"))
    );
    assert_eq!(
        choose("DELETE FROM users", &profiles),
        chosen("second", Some("app_db"))
    );
}

#[test]
fn an_unproven_read_finds_a_read_only_server() {
    let profiles = &main_and_replica()[2..];

    assert_eq!(
        choose("SELECT my_function(id) FROM users", profiles),
        chosen("replica", Some("app_db"))
    );
}

#[test]
fn partly_readable_tables_are_the_last_choice() {
    let mut partial = table("users", "id");
    partial.has_hidden_columns = true;
    let one = |table| catalog(vec![database("app_db", vec![table])]);
    let part = read_only(profile("part", Prod, one(partial)));
    let full = profile("full", Prod, one(table("users", "id email")));

    let both = [part.clone(), full];
    assert_eq!(
        choose("SELECT id FROM users", &both),
        chosen("full", Some("app_db"))
    );
    assert_eq!(
        choose("SELECT id FROM users", &[part]),
        chosen("part", Some("app_db"))
    );
}

#[test]
fn a_change_needs_the_right_to_change() {
    let mut profiles = users_and_orders();
    profiles.push(profile(
        "writer",
        Prod,
        catalog(vec![database(
            "app_db",
            vec![writable(table("users", "id name"))],
        )]),
    ));

    assert_eq!(
        choose("DELETE FROM users WHERE id = 1", &profiles),
        chosen("writer", Some("app_db"))
    );
    assert_eq!(
        not_covered(choose("DELETE FROM orders", &profiles)).len(),
        3
    );
}

#[test]
fn agents_do_not_see_switched_off_connections() {
    let hidden = Connection::new(ConnectionSettings {
        available_to_agents: false,
        ..settings("hidden", Prod)
    });
    let catalog = catalog(vec![database("app_db", vec![table("users", "id")])]);
    let profiles = [Profile {
        connection: hidden.unwrap(),
        catalog,
    }];
    let sql = "SELECT * FROM users";

    assert_eq!(choose(sql, &profiles), chosen("hidden", Some("app_db")));
    // The same answer as without any connection.
    assert_eq!(
        choose_as(Caller::Agent, sql, None, &profiles),
        choose_as(Caller::Agent, sql, None, &[])
    );
}

#[test]
fn a_new_table_needs_its_database() {
    let mut app_db = database("app_db", vec![table("users", "id")]);
    app_db.rights = [Right::Create].into();
    let other_db = database("other_db", vec![]);
    let profiles = [
        profile(
            "reader",
            Prod,
            catalog(vec![database("app_db", vec![table("users", "id")])]),
        ),
        profile("creator", Prod, catalog(vec![app_db, other_db])),
    ];

    assert_eq!(
        choose("CREATE TABLE app_db.new_table (id INT)", &profiles),
        chosen("creator", None)
    );
    assert_eq!(
        choose("CREATE TABLE new_table (id INT)", &profiles),
        Decision::ChooseDatabase(vec!["app_db".to_owned()])
    );
    assert_eq!(
        choose_as(
            Caller::User,
            "CREATE TABLE new_table (id INT)",
            Some("app_db"),
            &profiles
        ),
        chosen("creator", Some("app_db"))
    );
    assert_eq!(
        choose("CREATE TABLE new_table AS SELECT * FROM users", &profiles),
        Decision::ChooseDatabase(vec!["app_db".to_owned()])
    );
    assert_eq!(
        not_covered(choose(
            "CREATE TABLE other_db.new_table (id INT)",
            &profiles
        ))
        .len(),
        2
    );
}

#[test]
fn everybody_can_read_the_information_schema() {
    assert_eq!(
        choose(
            "SELECT * FROM information_schema.tables",
            &users_and_orders()
        ),
        chosen("users", None)
    );
}

#[test]
fn local_is_only_this_computer() {
    for host in ["127.0.0.1", "::1", "localhost"] {
        let settings = ConnectionSettings {
            host: host.to_owned(),
            ..settings("local", Local)
        };
        assert!(Connection::new(settings).is_ok(), "{host}");
    }
    for host in [
        "db.example.com",
        "192.0.2.1",
        "localhost.example.com",
        "127.0.0.2",
        "",
        "0.0.0.0",
    ] {
        let settings = ConnectionSettings {
            host: host.to_owned(),
            ..settings("local", Local)
        };
        assert_eq!(
            Connection::new(settings),
            Err(ConnectionError::NotThisComputer),
            "{host}"
        );
    }
}

#[test]
fn local_never_goes_through_a_tunnel() {
    let settings = |environment| ConnectionSettings {
        host: "127.0.0.1".to_owned(),
        tunnel: Some("db.example.com".to_owned()),
        ..settings("tunnel", environment)
    };

    assert_eq!(
        Connection::new(settings(Local)),
        Err(ConnectionError::LocalThroughTunnel)
    );
    assert!(Connection::new(settings(Prod)).is_ok());
}

#[test]
fn saved_settings_are_checked_again_when_they_are_read() {
    let mut saved = serde_json::to_value(settings("prod", Prod)).unwrap();
    assert!(serde_json::from_value::<Connection>(saved.clone()).is_ok());

    saved["environment"] = "local".into();
    assert!(serde_json::from_value::<Connection>(saved).is_err());
}

#[test]
fn a_tunnel_cannot_be_an_option_of_ssh() {
    let through = |tunnel: &str| {
        Connection::new(ConnectionSettings {
            tunnel: Some(tunnel.to_owned()),
            ..settings("tunnel", Prod)
        })
    };

    for tunnel in [
        "-oProxyCommand=touch /tmp/x",
        "-F/tmp/x",
        "",
        "gate.example.com ls",
        "a\nb",
    ] {
        assert_eq!(
            through(tunnel),
            Err(ConnectionError::InvalidTunnel),
            "{tunnel}"
        );
    }
    for tunnel in [
        "gate",
        "app_user@gate.example.com",
        "ssh://gate.example.com:2222",
    ] {
        assert!(through(tunnel).is_ok(), "{tunnel}");
    }
}

#[test]
fn the_same_question_is_not_asked_twice() {
    let mut lower = catalog(vec![database("app_db", vec![table("users", "id")])]);
    lower.table_names = query_pass_domain::schema::TableNames::CaseInsensitive;
    let upper = catalog(vec![database("App_db", vec![table("users", "id")])]);
    let profiles = [profile("lower", Prod, lower), profile("upper", Prod, upper)];
    let answer = |database| {
        choose_as(
            Caller::User,
            "SELECT * FROM users",
            Some(database),
            &profiles,
        )
    };

    assert_eq!(answer("App_db"), chosen("upper", Some("App_db")));
    assert_eq!(answer("app_db"), chosen("lower", Some("app_db")));
}

#[test]
fn new_names_ask_for_rights_on_their_database() {
    let with_rights = |rights: &[Right]| {
        let mut own = database(
            "app_db",
            vec![writable(table("a", "id")), writable(table("b", "id"))],
        );
        own.rights = rights.iter().copied().collect();
        profile("main", Prod, catalog(vec![own]))
    };
    let all = with_rights(&[
        Right::Create,
        Right::CreateView,
        Right::Drop,
        Right::Insert,
        Right::Alter,
    ]);
    let fewer = with_rights(&[Right::Create, Right::CreateView]);

    for sql in [
        "CREATE OR REPLACE VIEW app_db.v9 AS SELECT id FROM app_db.b",
        "RENAME TABLE app_db.a TO app_db.tmp, app_db.b TO app_db.a, app_db.tmp TO app_db.b",
        "CREATE TABLE app_db.copy_of_a AS SELECT * FROM app_db.a",
    ] {
        let decision = choose(sql, std::slice::from_ref(&all));
        assert_eq!(decision, chosen("main", None), "{sql}");
        let decision = choose(sql, std::slice::from_ref(&fewer));
        assert!(
            matches!(decision, Decision::NotCovered(_)),
            "{sql}\n{decision:?}"
        );
    }
    let asked = choose(
        "RENAME TABLE a TO tmp, b TO a, tmp TO b",
        std::slice::from_ref(&all),
    );
    assert_eq!(asked, Decision::ChooseDatabase(vec!["app_db".to_owned()]));
}

#[test]
fn the_plan_of_a_view_needs_its_definition() {
    let seen = |definition| {
        let view = common::view("v", "id", definition);
        catalog(vec![database("app_db", vec![view])])
    };
    let profiles = [
        profile("first", Prod, seen(None)),
        profile("second", Prod, seen(Some("select 1 AS `id`"))),
    ];

    assert_eq!(
        choose("SELECT * FROM v", &profiles),
        chosen("first", Some("app_db"))
    );
    for sql in ["EXPLAIN SELECT * FROM v", "SHOW CREATE VIEW v"] {
        assert_eq!(
            choose(sql, &profiles),
            chosen("second", Some("app_db")),
            "{sql}"
        );
    }
}
