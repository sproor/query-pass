//! The way of an agent as a whole: the real `query-pass-mcp`, the socket, the rules, the approval
//! desk, the log and a real server. One test for each row about agents in "Supported combinations"
//! of the plan.

#![allow(clippy::unwrap_used, reason = "helpers of tests")]

#[path = "support/agent.rs"]
#[allow(dead_code, reason = "every test file uses its own part")]
mod agent;

use std::time::{Duration, Instant, SystemTime};

use agent::{App, User};
use query_pass_domain::{
    activity::{AgentOutcome, Question},
    ports::ActivityLog,
    profile::Environment,
};
use query_pass_testkit::MySql;
use serde_json::{Value, json};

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
