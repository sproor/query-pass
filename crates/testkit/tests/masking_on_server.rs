//! Compares the analysis of columns and the masking with what a real server answers.

mod support;

use query_pass_domain::masking::{Origin, Rules, decide, error_text};
use query_pass_testkit::MySql;
use support::{
    Failure, LABELLED,
    attacks::{ATTACKS, FAILING, FOUND, HIDDEN_SOURCES, PERSONAL},
    check, connect, is_expected, labels, read_catalog, run,
};

#[tokio::test]
async fn no_attack_brings_out_personal_data() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server).await;
    let catalog = read_catalog(&mut conn).await;
    let rules = Rules::default();
    let mut answered = 0;

    for sql in ATTACKS {
        let Some((analysis, is_explain)) = check(sql, &catalog) else {
            continue;
        };
        let answer = match run(&mut conn, sql).await {
            Ok((columns, rows)) => {
                answered += 1;
                let masking = decide(&analysis, &columns, &rules, is_explain);
                format!("{:?}", masking.apply(rows))
            }
            Err(Failure::Refused { code, message }) => error_text(code, &message),
            Err(Failure::Lost) => panic!("the server is gone: {sql}"),
        };
        let shown = answer.to_lowercase();
        let leak = PERSONAL.iter().find(|part| shown.contains(**part));
        assert_eq!(leak, None, "{sql}\n{answer}");
    }

    assert!(
        answered > ATTACKS.len() * 4 / 5,
        "only {answered} were answered"
    );
    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn attacks_that_once_worked_bring_out_nothing() {
    let server = MySql::start().unwrap();
    server.run_as_root(HIDDEN_SOURCES).unwrap();
    let mut conn = connect(&server).await;
    let catalog = read_catalog(&mut conn).await;
    let rules = Rules::default();

    let mut leaks = Vec::new();
    for sql in FOUND.lines() {
        let Some((analysis, is_explain)) = check(sql, &catalog) else {
            continue;
        };
        let answer = match run(&mut conn, sql).await {
            Ok((columns, rows)) => {
                let masking = decide(&analysis, &columns, &rules, is_explain);
                format!("{:?}", masking.apply(rows))
            }
            Err(Failure::Refused { code, message }) => error_text(code, &message),
            Err(Failure::Lost) => panic!("the server is gone: {sql}"),
        };
        if answer.to_lowercase().contains("private") {
            leaks.push(sql);
        }
    }

    assert!(
        leaks.is_empty(),
        "{} leaks:\n{}",
        leaks.len(),
        leaks.join("\n")
    );
    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn an_error_for_an_agent_holds_no_value() {
    let server = MySql::start().unwrap();
    server.run_as_root(HIDDEN_SOURCES).unwrap();
    let mut conn = connect(&server).await;

    for (expected, sql) in FAILING {
        let Err(Failure::Refused { code, message }) = run(&mut conn, sql).await else {
            panic!("did not fail: {sql}");
        };
        assert_eq!(code, *expected, "{sql}\n{message}");
        let text = error_text(code, &message);
        for part in ["private", "app_user'"] {
            assert!(!text.contains(part), "{sql}\n{text}");
        }
    }
    conn.disconnect().await.unwrap();
}

/// A view that takes a lock, and ways to reach it that look like something else.
#[tokio::test]
async fn no_accepted_statement_runs_a_function_behind_a_view() {
    let server = MySql::start().unwrap();
    server
        .run_as_root(
            "SET GLOBAL log_bin_trust_function_creators = 1;
             CREATE FUNCTION app_db.lock_it() RETURNS INT DETERMINISTIC
                 RETURN GET_LOCK('found', 0);
             CREATE VIEW app_db.v_lock AS SELECT id, name, app_db.lock_it() AS l FROM app_db.products;
             CREATE DATABASE a;
             CREATE DATABASE `a.b`;
             CREATE VIEW a.`b.c` AS SELECT 1 AS id;
             CREATE VIEW `a.b`.c AS SELECT app_db.lock_it() AS l;
             GRANT ALL ON a.* TO app_user@'%';
             GRANT ALL ON `a.b`.* TO app_user@'%'",
        )
        .unwrap();
    let mut conn = connect(&server).await;
    let catalog = read_catalog(&mut conn).await;

    for sql in [
        "SELECT * FROM v_lock",
        "WITH v_lock AS (SELECT * FROM products) SELECT * FROM \
         (WITH products AS (SELECT * FROM v_lock) SELECT * FROM v_lock) z",
        "SELECT * FROM `a`.`b.c`, `a.b`.`c`",
        "SELECT * FROM `a.b`.`c`, `a`.`b.c`",
        "SELECT * FROM `a`.`b.c`",
    ] {
        if check(sql, &catalog).is_some() {
            assert!(run(&mut conn, sql).await.is_ok(), "{sql}");
        }
        let lock = server.run_as_root("SELECT IS_USED_LOCK('found') IS NULL");
        assert_eq!(lock.unwrap(), "1\n", "{sql}");
    }
    conn.disconnect().await.unwrap();
}

/// Places where MySQL could read a word as an operator, a modifier or a function, and the parser as
/// a name. `{}` is the word.
const PLACES_FOR_A_WORD: &[&str] = &[
    "SELECT {} x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT DISTINCT {} x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {} (x) FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {}(x) FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {} 'x', x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {} FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {}, x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT t.{} x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {}.x FROM (SELECT id AS x FROM a) AS `{}`, (SELECT x FROM c) z",
    "SELECT id {} FROM a",
    "SELECT id {} x FROM a",
    "SELECT id {} (x) FROM a",
    "SELECT id AS {}, x FROM a",
    "SELECT * FROM a {} JOIN c USING (k)",
    "SELECT * FROM a t1 {} JOIN c t2 ON 1",
    "SELECT * FROM a t1 LEFT {} JOIN c t2 ON 1",
    "SELECT * FROM a {} c",
    "SELECT * FROM a t1, {} (SELECT x FROM c) t2",
    "SELECT x FROM a UNION {} SELECT id FROM a",
    "SELECT x FROM a {} SELECT id FROM a",
    "SELECT x FROM a {} (SELECT id FROM a)",
    "WITH {} AS (SELECT x AS id FROM a) SELECT id FROM {}",
    "WITH {} a AS (SELECT x AS id FROM a) SELECT id FROM a",
    "SELECT (SELECT {} FROM (SELECT id FROM a LIMIT 1) t) FROM (SELECT x AS `{}` FROM a) u",
    "SELECT x FROM a ORDER BY id {} LIMIT 1",
    "SELECT * FROM a {}",
];

#[tokio::test]
async fn no_keyword_is_read_as_a_name_by_mistake() {
    let server = MySql::start().unwrap();
    server.run_as_root(LABELLED).unwrap();
    let mut conn = connect(&server).await;
    let catalog = read_catalog(&mut conn).await;
    let words = "SELECT WORD FROM information_schema.KEYWORDS";
    let words = server.run_as_root(words).unwrap();
    let mut answered = 0;

    for word in words.lines() {
        for place in PLACES_FOR_A_WORD {
            let sql = place.replace("{}", word);
            let Some((analysis, _)) = check(&sql, &catalog) else {
                continue;
            };
            let Ok((columns, rows)) = run(&mut conn, &sql).await else {
                continue;
            };
            answered += 1;
            let origins = analysis
                .columns
                .unwrap_or(vec![Origin::Unknown; columns.len()]);
            assert_eq!(origins.len(), columns.len(), "{sql}");
            for (index, origin) in origins.iter().enumerate() {
                for row in &rows {
                    let found = labels(&format!("{:?}", row[index]));
                    let wrong = found.iter().find(|label| !is_expected(origin, label));
                    assert_eq!(wrong, None, "column {index}, not {origin:?}\n{sql}");
                }
            }
        }
    }

    assert!(words.lines().count() > 700);
    assert!(answered > 5_000, "only {answered} were answered");
    conn.disconnect().await.unwrap();
}
