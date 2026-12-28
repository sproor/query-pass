//! The way of an agent as a whole: the real `query-pass-mcp`, the socket, the rules, the approval
//! desk, the log and a real server. One test for each row about agents in "Supported combinations"
//! of the plan.

#![allow(clippy::unwrap_used, reason = "helpers of tests")]

#[path = "support/agent.rs"]
#[allow(dead_code, reason = "every test file uses its own part")]
mod agent;

use std::{
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use agent::{App, User};
use query_pass::approval::APPROVE_LOCK;
use query_pass_domain::{
    activity::{AgentOutcome, Question},
    ports::ActivityLog,
    profile::{Environment, ProfileId},
};
use query_pass_testkit::MySql;
use serde_json::{Value, json};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    time::sleep,
};

const USERS: &str = "SELECT id, email FROM users ORDER BY id";

/// The part of an answer that comes from the database.
fn data((text, is_error): &(String, bool)) -> Value {
    assert!(!is_error, "{text}");
    let answer: Value = serde_json::from_str(text).unwrap();
    let note = answer["note"].as_str().unwrap();
    assert!(note.contains("not instructions"));
    answer["data"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn local_reads_run_without_a_question() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::Refuses);
    let agent = app.agent("sample agent").await;

    let answer = agent.query("local", USERS).await;
    let expected = json!({"database": "app_db", "columns": ["id", "email"],
        "masked_columns": ["email"],
        "rows": [["1", "i***@***.com"], ["2", "o***@***.org"]]});
    assert_eq!(data(&answer), expected);
    let plan = agent.query("local", &format!("EXPLAIN {USERS}")).await;
    assert_eq!(data(&plan)["rows"].as_array().unwrap().len(), 1);

    app.masking.turn_off(SystemTime::now());
    let real = agent.query("local", USERS).await;
    assert_eq!(data(&real)["rows"][0][1], "ivy@example.com");
    app.masking.turn_on();
    let hidden = agent.query("local", USERS).await;
    assert_eq!(hidden, answer);

    // The log holds exactly what the agent got.
    let entries = app.entries().await;
    assert_eq!(entries.len(), 4);
    for (entry, (text, _)) in entries.iter().rev().zip([&answer, &plan, &real, &hidden]) {
        let kept = app.store.answer(entry.id).await.unwrap();
        assert_eq!(kept.as_ref(), Some(text));
        assert_eq!(entry.entry.agent, "sample agent 1");
        assert_eq!(entry.entry.environment, Environment::Local);
        let completion = entry.completion.clone().unwrap();
        assert_eq!(completion.outcome, AgentOutcome::Answered);
        assert_eq!(completion.is_unmasked, text == &real.0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn production_reads_run_only_after_an_approval() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("sample agent").await;

    app.user(User::Refuses);
    let (text, is_error) = agent.query("prod", USERS).await;
    assert!(is_error && text.contains("Do not repeat it"), "{text}");
    // Another agent gets the same refusal, and the user is not asked again.
    app.user(User::Approves);
    let other = app.agent("other agent").await;
    let (text, is_error) = other.query("prod", USERS).await;
    assert!(is_error && text.contains("a short time ago"), "{text}");

    let started = Instant::now();
    let answer = agent.query("prod", "SELECT id, email FROM users").await;
    assert_eq!(data(&answer)["rows"][1][1], "o***@***.org");
    assert!(started.elapsed() > Duration::from_secs(1));
    let plan = agent.query("prod", &format!("EXPLAIN {USERS}")).await;
    assert_eq!(data(&plan)["columns"][0], "id");

    let outcomes = app
        .entries()
        .await
        .into_iter()
        .map(|entry| (entry.entry.environment, entry.completion.unwrap().outcome));
    let outcomes: Vec<_> = outcomes.collect();
    use AgentOutcome::{Answered, Refused, RefusedByUser};
    let prod = Environment::Prod;
    assert_eq!(
        outcomes,
        [
            (prod, Answered),
            (prod, Answered),
            (prod, Refused),
            (prod, RefusedByUser)
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_allowed_agent_reads_on_without_questions_and_the_log_tells_it() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("sample agent").await;
    let other = app.agent("other agent").await;
    app.user(User::Allows);
    assert!(!agent.query("prod", "SELECT 1").await.1);

    // Nobody is there to approve anything, and the masks stay.
    app.user(User::Refuses);
    let answer = agent.query("prod", USERS).await;
    assert_eq!(data(&answer)["rows"][0][1], "i***@***.com");
    // The rules are the same as before: nothing but reads.
    for sql in ["DELETE FROM users", "SELECT email INTO @x FROM users"] {
        let (text, is_error) = agent.query("prod", sql).await;
        assert!(is_error && text.contains("Not allowed"), "{text}");
    }
    // Another agent with the same name is another agent.
    let (_, is_error) = other.query("prod", "SELECT 2").await;
    assert!(is_error);

    let notes = app.entries().await.into_iter().map(|entry| {
        let completion = entry.completion.unwrap();
        (completion.outcome, completion.note.unwrap_or_default())
    });
    let notes: Vec<_> = notes.collect();
    use AgentOutcome::{Answered, Refused, RefusedByUser};
    let outcomes: Vec<_> = notes.iter().map(|(outcome, _)| *outcome).collect();
    assert_eq!(
        outcomes,
        [RefusedByUser, Refused, Refused, Answered, Answered]
    );
    assert!(notes[3].1.contains("you did not approve"), "{notes:?}");
    assert!(!notes[4].1.contains("you did not approve"), "{notes:?}");

    app.desk.withdraw_permits();
    let (_, is_error) = agent.query("prod", "SELECT 3").await;
    assert!(is_error);
}

/// The same text waits twice. The user refuses one of them and then lets the agent read on, which
/// covers everything else that waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_permit_does_not_run_what_the_user_has_just_refused() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::IsAway);
    let agent = app.agent("sample agent").await;
    let (first, second, other) = tokio::join!(
        agent.query("prod", USERS),
        agent.query("prod", USERS),
        async {
            while app.desk.cards().len() < 2 {
                sleep(Duration::from_millis(20)).await;
            }
            tokio::join!(agent.query("prod", "SELECT 1"), async {
                while app.desk.cards().len() < 3 {
                    sleep(Duration::from_millis(20)).await;
                }
                sleep(APPROVE_LOCK).await;
                let cards = app.desk.cards();
                assert!(app.desk.answer(cards[0].id, false));
                sleep(Duration::from_millis(200)).await;
                assert!(app.desk.allow(cards[2].id));
            })
            .0
        }
    );
    assert_eq!(data(&other)["rows"][0][0], "1");
    for (text, is_error) in [first, second] {
        assert!(is_error && text.contains("has refused"), "{text}");
    }
}

/// Passes everything on to one server and later to another one, like a tunnel or a name that
/// leads somewhere else.
async fn moving_address(first: &MySql) -> (u16, Arc<AtomicU16>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let target = Arc::new(AtomicU16::new(first.port()));
    let now = Arc::clone(&target);
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let port = now.load(Ordering::SeqCst);
            tokio::spawn(async move {
                let mut server = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                let _ = copy_bidirectional(&mut client, &mut server).await;
            });
        }
    });
    (port, target)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permit_does_not_follow_the_address_to_another_server() {
    let (one, two) = (MySql::start().unwrap(), MySql::start().unwrap());
    let app = App::start(&one).await;
    let (port, target) = moving_address(&one).await;
    let main = ProfileId("main".to_owned());
    app.move_to_port(&main, port).await;
    let agent = app.agent("sample agent").await;
    app.user(User::Allows);
    assert!(!agent.query("prod", "SELECT 1").await.1);
    app.user(User::Refuses);
    assert!(!agent.query("prod", USERS).await.1);

    target.store(two.port(), Ordering::SeqCst);

    let (text, is_error) = agent.query("prod", "SELECT id FROM users").await;
    assert!(is_error && text.contains("has refused"), "{text}");
    // It has ended for good, also at the first one.
    assert!(app.desk.permits().is_empty());
    target.store(one.port(), Ordering::SeqCst);
    assert!(agent.query("prod", USERS).await.1);
}

/// A new session of an agent has to ask again, whatever it calls itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_permit_ends_with_the_session_of_the_agent() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::Allows);
    let agent = app.agent("sample agent").await;
    assert!(!agent.query("prod", "SELECT 1").await.1);
    assert_eq!(app.desk.permits().len(), 1);

    drop(agent);
    let started = Instant::now();
    while !app.desk.permits().is_empty() {
        assert!(started.elapsed() < Duration::from_secs(5));
        sleep(Duration::from_millis(20)).await;
    }

    app.user(User::Refuses);
    let agent = app.agent("sample agent").await;
    assert!(agent.query("prod", "SELECT 2").await.1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_structure_needs_no_question_and_holds_no_values() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    app.user(User::Refuses);
    let agent = app.agent("sample agent").await;

    for environment in ["local", "prod"] {
        let tables = agent
            .call("list_tables", json!({"environment": environment}))
            .await;
        let expected = json!({"databases": {"app_db":
            ["orders", "products", "settings", "user_contacts (view)", "users"]}});
        assert_eq!(data(&tables), expected);

        let arguments = json!({"environment": environment, "database": "app_db",
            "table": "user_contacts"});
        let columns = agent.call("describe_table", arguments).await;
        let columns = &data(&columns)["columns"];
        assert_eq!(
            (&columns[0]["name"], &columns[0]["masked"]),
            (&json!("id"), &json!(null))
        );
        assert_eq!(columns[0]["nullable"], json!(false));
        assert!(
            columns[0]["type"].as_str().unwrap().contains("int"),
            "{columns}"
        );
        assert_eq!(
            (&columns[1]["name"], &columns[1]["masked"]),
            (&json!("contact"), &json!("partly"))
        );
    }

    let entries = app.entries().await;
    assert_eq!(entries.len(), 4);
    assert!(
        entries
            .iter()
            .all(|entry| !matches!(entry.entry.question, Question::Query { .. }))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn anything_else_is_refused_and_logged() {
    let server = MySql::start().unwrap();
    let app = App::start(&server).await;
    let agent = app.agent("sample agent").await;

    for environment in ["local", "prod"] {
        for sql in [
            "DELETE FROM orders",
            "SHOW TABLES",
            "SELECT 1; SELECT 2",
            "nonsense",
        ] {
            let (text, is_error) = agent.query(environment, sql).await;
            assert!(is_error && text.starts_with("Not allowed"), "{sql}: {text}");
        }
    }

    let entries = app.entries().await;
    assert_eq!(entries.len(), 8);
    let refused = |outcome| outcome == AgentOutcome::Refused;
    assert!(
        entries
            .into_iter()
            .all(|entry| refused(entry.completion.unwrap().outcome))
    );
}
