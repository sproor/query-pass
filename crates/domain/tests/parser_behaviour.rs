//! What `sqlparser` does with MySQL statements. The safety rules rely on this behaviour, so an
//! update of the library that changes it must fail here first.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use sqlparser::{
    ast::{AnalyzeFormat, AnalyzeFormatKind, Query, Select, SetExpr, Statement, TableFactor},
    derive_dialect,
    dialect::{Dialect, MySqlDialect},
    parser::{Parser, ParserError},
    tokenizer::{Token, Tokenizer, Whitespace},
};

derive_dialect!(
    MySqlWithComments,
    MySqlDialect,
    preserve_type_id = true,
    overrides = { supports_multiline_comment_hints = false }
);

fn parse(sql: &str) -> Result<Vec<Statement>, ParserError> {
    Parser::parse_sql(&MySqlWithComments::new(), sql)
}

fn query(sql: &str) -> Query {
    match parse(sql).unwrap().remove(0) {
        Statement::Query(query) => *query,
        other => panic!("not a query: {other}"),
    }
}

fn select(sql: &str) -> Select {
    match *query(sql).body {
        SetExpr::Select(select) => *select,
        other => panic!("not a SELECT: {other}"),
    }
}

fn comments(dialect: &dyn Dialect, sql: &str) -> Vec<String> {
    let tokens = Tokenizer::new(dialect, sql).tokenize().unwrap();
    tokens
        .into_iter()
        .filter_map(|token| match token {
            Token::Whitespace(
                Whitespace::MultiLineComment(comment)
                | Whitespace::SingleLineComment { comment, .. },
            ) => Some(comment),
            _ => None,
        })
        .collect()
}

/// The parser reads the statement completely: it can print the same text again.
fn assert_read_completely(sql: &str) {
    assert_eq!(parse(sql).unwrap()[0].to_string(), sql);
}

fn assert_unreadable(sql: &str) {
    assert!(parse(sql).is_err(), "now readable: {sql}");
}

#[test]
fn stock_dialect_runs_executable_comments_and_hides_them() {
    let sql = "SELECT 1 /*!99999 , 2 */";

    let statements = Parser::parse_sql(&MySqlDialect {}, sql).unwrap();

    // MySQL 8 skips this text, because the version in it is higher.
    assert_eq!(statements[0].to_string(), "SELECT 1, 2");
}

#[test]
fn executable_comments_are_visible_with_the_expansion_off() {
    let dialect = MySqlWithComments::new();

    assert_eq!(
        comments(&dialect, "SELECT 1 /*!99999 , 2 */"),
        ["!99999 , 2 "]
    );
    assert_eq!(comments(&dialect, "SELECT 1 /*! , 2 */"), ["! , 2 "]);
}

#[test]
fn derived_dialect_is_still_mysql_for_the_parser() {
    let dialect: &dyn Dialect = &MySqlWithComments::new();

    assert!(dialect.is::<MySqlDialect>());
}

#[test]
fn hints_are_kept_only_right_after_select() {
    let kept = |sql: &str| select(sql).optimizer_hints.len();

    assert_eq!(kept("SELECT /*+ NO_MERGE(t) */ 1 FROM t"), 1);
    assert_eq!(kept("SELECT DISTINCT /*+ NO_MERGE(t) */ 1 FROM t"), 0);
    assert_eq!(kept("SELECT 1 /*+ NO_MERGE(t) */ FROM t"), 0);
    assert_eq!(kept("SELECT 1 FROM t /*+ NO_MERGE(t) */"), 0);
}

#[test]
fn hints_are_visible_as_tokens_in_every_position() {
    let dialect = MySqlWithComments::new();

    for sql in [
        "SELECT /*+ X */ 1 FROM t",
        "SELECT DISTINCT /*+ X */ 1 FROM t",
        "SELECT 1 /*+ X */ FROM t",
        "WITH a AS (SELECT 1 /*+ X */) SELECT 1 FROM a",
    ] {
        assert_eq!(comments(&dialect, sql), ["+ X "], "{sql}");
    }
}

#[test]
fn comment_marker_ends_differently_than_in_mysql() {
    let dialect = MySqlWithComments::new();

    // A comment for the parser only: for MySQL this is `1 - (-<unknown>)`.
    assert_eq!(comments(&dialect, "SELECT 1 --\u{a0}x").len(), 1);
    // A comment for MySQL only.
    assert!(comments(&dialect, "SELECT 1 --\u{1}x").is_empty());
    // For both of them this is not a comment.
    assert!(comments(&dialect, "SELECT 1--1").is_empty());
}

#[test]
fn several_statements_are_counted() {
    assert_eq!(parse("SELECT 1; DELETE FROM t").unwrap().len(), 2);
    assert_eq!(parse("SELECT 1;").unwrap().len(), 1);
}

/// `parse_sql` gives no sign that a part of the text was left out.
#[test]
fn text_after_the_word_end_is_silently_ignored() {
    let statements = parse("SELECT 1 END INTO OUTFILE '/tmp/x'").unwrap();

    assert_eq!(statements.len(), 1);
    assert_eq!(statements[0].to_string(), "SELECT 1");
}

#[test]
fn into_a_variable_is_kept_when_it_comes_before_from() {
    assert!(select("SELECT id INTO @x FROM t").into.is_some());
    assert!(select("SELECT 1 INTO @x").into.is_some());

    let SetExpr::SetOperation { right, .. } = *query("SELECT 1 UNION SELECT 2 INTO @x").body else {
        panic!("not a UNION");
    };
    assert!(matches!(*right, SetExpr::Select(select) if select.into.is_some()));
}

#[test]
fn into_a_file_and_into_at_the_end_are_unreadable() {
    assert_unreadable("SELECT 1 INTO OUTFILE '/tmp/x'");
    assert_unreadable("SELECT 1 INTO DUMPFILE '/tmp/x'");
    assert_unreadable("SELECT id FROM t INTO OUTFILE '/tmp/x'");
    assert_unreadable("SELECT id FROM t INTO @x");
}

#[test]
fn locks_are_kept_at_every_level() {
    for sql in [
        "SELECT 1 FROM t FOR UPDATE",
        "SELECT 1 FROM t FOR SHARE",
        "SELECT 1 FROM t FOR UPDATE SKIP LOCKED",
    ] {
        assert_eq!(query(sql).locks.len(), 1, "{sql}");
    }

    let outer = select("SELECT * FROM (SELECT 1 FROM t FOR UPDATE) AS x");
    let TableFactor::Derived { subquery, .. } = &outer.from[0].relation else {
        panic!("not a subquery");
    };
    assert_eq!(subquery.locks.len(), 1);
}

#[test]
fn other_forms_of_locks_are_unreadable() {
    assert_unreadable("SELECT 1 FROM t LOCK IN SHARE MODE");
    assert_unreadable("SELECT 1 FROM t FOR UPDATE OF a, b");
}

#[test]
fn common_reads_are_read_completely() {
    for sql in [
        "WITH a AS (SELECT 1) SELECT * FROM a",
        "WITH RECURSIVE a (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM a WHERE n < 5) SELECT * FROM a",
        "SELECT RANK() OVER (PARTITION BY a ORDER BY b) FROM t",
        "SELECT SUM(x) OVER w FROM t WINDOW w AS (ORDER BY y)",
        "SELECT d ->> '$.a', d -> '$.b' FROM t",
        "SELECT 1 FROM t AS x USE INDEX (a)",
        "SELECT 1 FROM t FORCE INDEX FOR JOIN (a) IGNORE INDEX (b)",
        "SELECT NOW() - INTERVAL 1 DAY",
        "SELECT GROUP_CONCAT(DISTINCT a ORDER BY b DESC SEPARATOR ', ') FROM t",
        "SELECT * FROM a NATURAL JOIN b",
        "SELECT * FROM a RIGHT JOIN b USING(x)",
        "SELECT a FROM t GROUP BY a WITH ROLLUP",
        "SELECT 1 FROM t WHERE MATCH (a) AGAINST ('x' IN BOOLEAN MODE)",
        "SELECT CAST(a AS CHAR), CONVERT(a USING utf8mb4) FROM t",
    ] {
        assert_read_completely(sql);
    }
}

#[test]
fn json_table_has_a_type_of_its_own() {
    let sql = "SELECT * FROM JSON_TABLE('[1]', '$[*]' COLUMNS(a INT PATH '$')) AS j";

    assert_read_completely(sql);
    assert!(matches!(
        select(sql).from[0].relation,
        TableFactor::JsonTable { .. }
    ));
}

#[test]
fn some_harmless_reads_are_unreadable() {
    assert_unreadable("SELECT DATE_ADD(d, INTERVAL '1:1' MINUTE_SECOND) FROM t");
    assert_unreadable("SELECT INTERVAL(1, 2, 3)");
    assert_unreadable("TABLE t");
}

#[test]
fn explain_keeps_everything_that_makes_it_more_than_plain() {
    let explain = |sql: &str| match parse(sql).unwrap().remove(0) {
        Statement::Explain {
            analyze,
            format,
            statement,
            ..
        } => (analyze, format, statement.to_string()),
        other => panic!("not an EXPLAIN: {other}"),
    };

    assert_eq!(
        explain("EXPLAIN SELECT 1"),
        (false, None, "SELECT 1".to_owned())
    );
    assert!(explain("EXPLAIN ANALYZE SELECT 1").0);
    assert_eq!(
        explain("EXPLAIN FORMAT=TREE SELECT 1").1,
        Some(AnalyzeFormatKind::Assignment(AnalyzeFormat::TREE))
    );
    assert_eq!(explain("EXPLAIN DELETE FROM t").2, "DELETE FROM t");
    assert_unreadable("EXPLAIN FORMAT=TRADITIONAL SELECT 1");
    assert_unreadable("EXPLAIN FOR CONNECTION 5");
}

#[test]
fn placeholders_and_variables_are_not_literals() {
    let first = |sql: &str| select(sql).projection.remove(0).to_string();

    assert_eq!(first("SELECT @x"), "@x");
    assert_eq!(first("SELECT @@version"), "@@version");

    let tokens = Tokenizer::new(&MySqlWithComments::new(), "SELECT ?")
        .tokenize()
        .unwrap();
    assert!(tokens.contains(&Token::Placeholder("?".to_owned())));
}

/// The depth limit of the parser does not count these chains, although each part adds a level to
/// the tree. Cloning such a tree on a 2 MiB stack ends the whole process.
#[test]
fn long_chains_can_be_parsed_and_cloned_when_the_stack_is_large() {
    let chains = [
        vec!["SELECT 1"; 1500].join(" UNION "),
        format!("SELECT 1 WHERE {}", vec!["a"; 1500].join(" OR ")),
        format!("SELECT {}", vec!["1"; 1500].join(" + ")),
    ];

    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || {
            for chain in chains {
                let statements = parse(&chain).unwrap();
                assert_eq!(statements.clone(), statements);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn nested_parentheses_are_stopped_by_the_depth_limit() {
    let nested = format!("SELECT {}1{}", "(".repeat(500), ")".repeat(500));

    assert_eq!(parse(&nested), Err(ParserError::RecursionLimitExceeded));
}
