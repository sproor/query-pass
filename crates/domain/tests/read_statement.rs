//! What an agent may run, and the nearest thing it may not.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use proptest::prelude::*;
use query_pass_domain::statement::{ReadStatement, StatementError};

fn accept(sql: &str) -> ReadStatement {
    ReadStatement::parse(sql).unwrap_or_else(|error| panic!("refused: {sql}\n{error}"))
}

fn refuse(sql: &str) -> StatementError {
    match ReadStatement::parse(sql) {
        Ok(_) => panic!("accepted: {sql}"),
        Err(error) => error,
    }
}

fn tables(sql: &str) -> Vec<String> {
    accept(sql)
        .tables()
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn keeps_the_text_as_it_was_written() {
    let sql = "select  `id` from app_db.users\nwhere name = \"O'Neil\" ;";

    assert_eq!(accept(sql).sql(), sql);
}

#[test]
fn accepts_ordinary_reads() {
    for sql in [
        "SELECT 1",
        "SELECT * FROM users",
        "SELECT u.*, o.total FROM users u JOIN orders AS o ON o.user_id = u.id WHERE u.id IN (1, 2)",
        "SELECT DISTINCT name FROM users ORDER BY 1 DESC LIMIT 10 OFFSET 5",
        "SELECT name FROM users LIMIT 5, 10",
        "SELECT COUNT(*), COUNT(DISTINCT email), MAX(id) FROM users GROUP BY name WITH ROLLUP HAVING COUNT(*) > 1",
        "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5) SELECT i FROM n",
        "SELECT id FROM users UNION ALL (SELECT id FROM orders ORDER BY id LIMIT 1)",
        "SELECT id FROM users EXCEPT SELECT user_id FROM orders",
        "SELECT RANK() OVER (PARTITION BY a ORDER BY b ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) FROM t",
        "SELECT SUM(x) OVER w FROM t WINDOW w AS (ORDER BY y)",
        "SELECT doc->>'$.a', doc->'$.b', JSON_EXTRACT(doc, '$.c') FROM t",
        "SELECT j.a FROM t, JSON_TABLE(t.doc, '$[*]' COLUMNS (a INT PATH '$')) AS j",
        "SELECT * FROM (a JOIN b USING (x)) RIGHT JOIN c ON c.y = a.y",
        "SELECT * FROM a NATURAL JOIN b STRAIGHT_JOIN c CROSS JOIN d",
        "SELECT 1 FROM t PARTITION (p0) FORCE INDEX (i)",
        "SELECT CASE WHEN a > 1 THEN 'x' ELSE NULL END, IF(a, b, c), a BETWEEN 1 AND 2 FROM t",
        "SELECT a <=> b, a && b, a || b, NOT a, ~a, a ^ b, a << 1, a DIV 2, a % 2 FROM t",
        "SELECT a LIKE 'x%' ESCAPE '!', a REGEXP 'x', a NOT RLIKE 'y' FROM t",
        "SELECT NOW() - INTERVAL 1 DAY, DATE_ADD(d, INTERVAL 2 HOUR), EXTRACT(YEAR FROM d) FROM t",
        "SELECT DATE '2026-01-01', TIMESTAMP '2026-01-01 00:00:00', CURRENT_TIMESTAMP, X'41', b'1', N'x'",
        "SELECT CAST(a AS CHAR), CAST(a AS DECIMAL(10, 2)), CONVERT(a, UNSIGNED), CONVERT(a USING utf8mb4) FROM t",
        "SELECT SUBSTRING(a, 2), SUBSTRING(a FROM 2 FOR 3), TRIM(BOTH ' ' FROM a), POSITION('x' IN a) FROM t",
        "SELECT GROUP_CONCAT(DISTINCT a ORDER BY b DESC SEPARATOR ', ') FROM t",
        "SELECT _utf8mb4'x' COLLATE utf8mb4_bin",
        "SELECT 1 FROM t WHERE MATCH (a, b) AGAINST ('x' IN BOOLEAN MODE)",
        "SELECT 1 WHERE EXISTS (SELECT 1) AND 2 = ANY (SELECT 2) AND 3 >= ALL (SELECT 3)",
        "SELECT 1 WHERE (1, 2) IN (SELECT a, b FROM t)",
        "SELECT 1 WHERE 17 MEMBER OF ('[17]')",
        "EXPLAIN SELECT * FROM users",
    ] {
        accept(sql);
    }
}

#[test]
fn accepts_dangerous_words_inside_strings_and_names() {
    for sql in [
        "SELECT 'DELETE FROM users; -- /*! x */ @a ? SLEEP(1)'",
        "SELECT \"it's /* not */ a comment\"",
        "SELECT 'a\\'; DROP TABLE users; -- '",
        "SELECT 'it''s; DROP TABLE users'",
        "SELECT `into`, `for update` FROM `sleep`",
        "SELECT 'a\u{a0}b\u{1}c'",
    ] {
        accept(sql);
    }
}

#[test]
fn refuses_everything_that_is_not_a_query() {
    for sql in [
        "INSERT INTO users VALUES (1)",
        "UPDATE users SET id = 1",
        "DELETE FROM users",
        "REPLACE INTO users VALUES (1)",
        "WITH a AS (SELECT 1) DELETE FROM users",
        "WITH a AS (SELECT 1) UPDATE users SET id = 1",
        "TRUNCATE users",
        "DROP TABLE users",
        "CREATE TABLE a AS SELECT 1",
        "ALTER TABLE users ADD a INT",
        "SET @a = 1",
        "SET GLOBAL max_connections = 1",
        "CALL p()",
        "SHOW TABLES",
        "DESCRIBE users",
        "EXPLAIN users",
        "USE app_db",
        "BEGIN",
        "COMMIT",
        "LOCK TABLES users READ",
        "GRANT SELECT ON a TO b",
        "HANDLER users OPEN",
        "LOAD DATA INFILE 'x' INTO TABLE users",
        "KILL 1",
        "FLUSH TABLES",
        "PREPARE s FROM 'SELECT 1'",
        "VALUES ROW(1)",
        "TABLE users",
        "",
        ";",
        "SELECT",
    ] {
        refuse(sql);
    }
}

#[test]
fn refuses_several_statements() {
    assert_eq!(
        refuse("SELECT 1; SELECT 2"),
        StatementError::SeveralStatements
    );
    refuse("SELECT 1; DELETE FROM users");
    accept("SELECT 1;");
}

#[test]
fn refuses_comments_in_every_form() {
    assert_eq!(refuse("SELECT 1 /* a */"), StatementError::Comment);
    assert_eq!(refuse("SELECT 1 -- a"), StatementError::Comment);
    assert_eq!(refuse("SELECT 1 # a"), StatementError::Comment);
    assert_eq!(
        refuse("SELECT 1 /*!50000 , 2 */"),
        StatementError::ExecutableComment
    );
    assert_eq!(
        refuse("SELECT 1 /*! INTO OUTFILE 'x' */"),
        StatementError::ExecutableComment
    );
    assert_eq!(
        refuse("SELECT /*+ SET_VAR(a=1) */ 1"),
        StatementError::OptimizerHint
    );
    assert_eq!(
        refuse("SELECT 1 FROM t /*+ X */"),
        StatementError::OptimizerHint
    );
    refuse("SELECT 1 /* open");
    accept("SELECT 1--1");
}

#[test]
fn refuses_characters_that_mysql_reads_differently() {
    assert_eq!(refuse("SELECT\u{a0}1"), StatementError::Character('\u{a0}'));
    assert_eq!(
        refuse("SELECT 1 --\u{a0}x"),
        StatementError::Character('\u{a0}')
    );
    for sql in [
        "SELECT 1 --\u{1}x",
        "SELECT\u{b}1",
        "SELECT\u{c}1",
        "SELECT 1\0",
        "SELECT\u{2028}1",
        "SELECT\u{3000}1",
        "SELECT `a\u{a0}b`",
    ] {
        refuse(sql);
    }
    accept("SELECT\t1,\r\n2");
}

#[test]
fn refuses_literals_that_are_names_for_mysql() {
    for sql in [
        "SELECT 1e5x FROM t",
        "SELECT 1e FROM t",
        "SELECT 0x4g FROM t",
        "SELECT t.1 FROM t",
    ] {
        refuse(sql);
    }
    accept("SELECT 1, 1.5, .5, 1., 1e5, 1.5E-3, 0x41, 1x, 1_000, t.1e5 FROM t");
}

#[test]
fn refuses_placeholders_and_variables() {
    for sql in [
        "SELECT ?",
        "SELECT :name",
        "SELECT @a",
        "SELECT @a := 1",
        "SELECT @`a`",
        "SELECT @'a'",
        "SELECT id FROM users WHERE (@a := email) IS NOT NULL",
        "SELECT @@version",
        "SELECT @@global.secure_file_priv",
        "SELECT {d '2026-01-01'}",
        "SELECT a := 1",
    ] {
        refuse(sql);
    }
}

#[test]
fn refuses_into_and_locks_at_every_level() {
    assert_eq!(refuse("SELECT 1 FROM t FOR UPDATE"), StatementError::Lock);
    assert_eq!(refuse("SELECT 1 FROM t FOR SHARE"), StatementError::Lock);
    for sql in [
        "SELECT * FROM (SELECT 1 FROM t FOR UPDATE) x",
        "WITH a AS (SELECT 1 FROM t FOR SHARE) SELECT * FROM a",
        "SELECT (SELECT 1 FROM t FOR UPDATE SKIP LOCKED)",
        "(SELECT 1 FROM t FOR UPDATE) UNION SELECT 1",
        "SELECT 1 FROM t LOCK IN SHARE MODE",
        "SELECT 1 INTO a",
        "SELECT 1 INTO @a",
        "SELECT 1 INTO OUTFILE '/tmp/x'",
        "SELECT 1 INTO DUMPFILE '/tmp/x'",
        "SELECT 1 FROM t INTO OUTFILE '/tmp/x'",
        "SELECT 1 UNION SELECT 2 INTO OUTFILE '/tmp/x'",
        "SELECT 1 UNION SELECT 2 INTO a",
        "SELECT * FROM t PROCEDURE ANALYSE()",
    ] {
        refuse(sql);
    }
}

/// The parser stops at END and returns what it has read so far.
#[test]
fn refuses_text_that_the_parser_skips() {
    for sql in [
        "SELECT 1 END",
        "SELECT 1 END INTO OUTFILE '/tmp/x'",
        "SELECT id FROM users END WHERE SLEEP(5)",
        "SELECT id FROM users END FOR UPDATE",
        "SELECT id FROM users END JOIN orders",
        "EXPLAIN SELECT 1 END INTO OUTFILE '/tmp/x'",
    ] {
        assert!(
            matches!(refuse(sql), StatementError::Unreadable(_)),
            "{sql}"
        );
    }
    accept("SELECT CASE WHEN 1 THEN 2 END AS `end` FROM users");
    accept("SELECT DISTINCTROW id FROM users");
}

#[test]
fn refuses_functions_that_are_not_on_the_list() {
    let unknown = |name: &str| StatementError::UnknownFunction(name.to_owned());

    assert_eq!(refuse("SELECT SLEEP(1)"), unknown("SLEEP"));
    assert_eq!(refuse("SELECT sleep(1)"), unknown("sleep"));
    for name in [
        "BENCHMARK",
        "GET_LOCK",
        "RELEASE_LOCK",
        "LOAD_FILE",
        "EXTRACTVALUE",
        "UPDATEXML",
        "LAST_INSERT_ID",
        "MASTER_POS_WAIT",
        "SOURCE_POS_WAIT",
        "WAIT_FOR_EXECUTED_GTID_SET",
        "USER",
        "CURRENT_USER",
        "my_function",
    ] {
        assert_eq!(refuse(&format!("SELECT {name}(1)")), unknown(name));
    }
    for sql in [
        "SELECT CURRENT_USER",
        "SELECT app_db.my_function(1)",
        "SELECT app_db.CONCAT(1)",
        "WITH a AS (SELECT SLEEP(1)) SELECT * FROM a",
        "SELECT 1 FROM t ORDER BY SLEEP(1)",
        "SELECT 1 FROM t GROUP BY SLEEP(1)",
        "SELECT 1 FROM t HAVING SLEEP(1)",
        "SELECT 1 FROM t LIMIT SLEEP(1)",
        "SELECT 1 FROM a JOIN b ON SLEEP(1)",
        "SELECT COUNT(DISTINCT SLEEP(1))",
        "SELECT GROUP_CONCAT(a ORDER BY SLEEP(1)) FROM t",
        "SELECT SUM(a) OVER (ORDER BY SLEEP(1)) FROM t",
        "SELECT SUM(a) OVER w FROM t WINDOW w AS (PARTITION BY SLEEP(1))",
        "SELECT CASE WHEN SLEEP(1) THEN 1 END",
        "SELECT CASE 1 WHEN 1 THEN 1 ELSE SLEEP(1) END",
        "SELECT 1 WHERE 1 IN (1, SLEEP(1))",
        "SELECT 1 WHERE 1 BETWEEN 0 AND SLEEP(1)",
        "SELECT NOW() - INTERVAL SLEEP(1) DAY",
        "SELECT * FROM JSON_TABLE(SLEEP(1), '$' COLUMNS (a INT PATH '$')) j",
        "SELECT CAST(SLEEP(1) AS CHAR)",
        "SELECT TRIM(SLEEP(1))",
        "SELECT SUBSTRING('a', SLEEP(1))",
        "SELECT -SLEEP(1)",
        "SELECT (1, SLEEP(1)) = (1, 1)",
        "EXPLAIN SELECT SLEEP(1)",
    ] {
        refuse(sql);
    }
}

#[test]
fn refuses_spellings_that_call_a_stored_function() {
    let spelling = |name: &str| StatementError::FunctionSpelling(name.to_owned());

    assert_eq!(refuse("SELECT COUNT (id) FROM users"), spelling("COUNT"));
    assert_eq!(refuse("SELECT substring\n('a', 1)"), spelling("substring"));
    refuse("SELECT `COUNT`(id) FROM users");
    refuse("SELECT `concat`('a')");
    accept("SELECT COUNT(id) FROM users");
    accept("SELECT CONCAT ('a', 'b')");
}

#[test]
fn refuses_system_databases() {
    let database = |name: &str| StatementError::SystemDatabase(name.to_owned());

    assert_eq!(refuse("SELECT * FROM mysql.user"), database("mysql"));
    assert_eq!(
        refuse("SELECT 1 WHERE EXISTS (SELECT 1 FROM `Information_Schema`.tables)"),
        database("Information_Schema")
    );
    refuse("SELECT * FROM sys.processlist");
    refuse("SELECT * FROM sys.version");
    refuse("SELECT * FROM app_db.users JOIN performance_schema.threads");
    accept("SELECT * FROM mysql_backup.user");
}

#[test]
fn refuses_modifiers_and_options() {
    assert_eq!(refuse("SELECT SQL_NO_CACHE 1"), StatementError::Modifier);
    assert_eq!(
        refuse("SELECT SQL_CALC_FOUND_ROWS 1"),
        StatementError::Modifier
    );
    assert_eq!(
        refuse("EXPLAIN ANALYZE SELECT 1"),
        StatementError::ExplainOption
    );
    assert_eq!(
        refuse("EXPLAIN FORMAT=TREE SELECT 1"),
        StatementError::ExplainOption
    );
    for sql in [
        "EXPLAIN DELETE FROM users",
        "EXPLAIN EXPLAIN SELECT 1",
        "SELECT TOP 1 id FROM t",
        "SELECT DISTINCT ON (a) b FROM t",
        "SELECT * EXCEPT (a) FROM t",
        "SELECT a FROM t FETCH FIRST 1 ROWS ONLY",
        "SELECT a::int FROM t",
        "SELECT * FROM generate_series(1, 2)",
        "SELECT * FROM users TABLESAMPLE (10)",
        "FROM users SELECT id",
        "SELECT * FROM a.b.c.d",
    ] {
        refuse(sql);
    }
}

#[test]
fn names_from_with_are_not_tables() {
    assert_eq!(
        tables("WITH a AS (SELECT * FROM app_db.users) SELECT * FROM a JOIN orders"),
        ["app_db.users", "orders"]
    );
    // Without RECURSIVE the inner name is the real table.
    assert_eq!(
        tables("WITH users AS (SELECT * FROM users) SELECT * FROM users"),
        ["users"]
    );
    assert!(
        tables("WITH RECURSIVE a AS (SELECT 1 x UNION SELECT x FROM a) SELECT * FROM a").is_empty()
    );
    // A later name cannot be seen by an earlier one.
    assert_eq!(
        tables("WITH a AS (SELECT * FROM b), b AS (SELECT 1) SELECT * FROM a, b"),
        ["b"]
    );
    // The name ends with its query.
    assert_eq!(
        tables("SELECT * FROM (WITH a AS (SELECT 1) SELECT * FROM a) x, a"),
        ["a"]
    );
    // A database in front always means a table.
    assert_eq!(
        tables("WITH a AS (SELECT 1) SELECT * FROM app_db.a"),
        ["app_db.a"]
    );
    assert_eq!(
        refuse("WITH a AS (SELECT 1) SELECT * FROM A"),
        StatementError::AmbiguousName("A".to_owned())
    );
    refuse("WITH `u\u{17f}ers` AS (SELECT 1) SELECT * FROM users");
}

#[test]
fn tables_are_found_at_every_level() {
    let sql = "SELECT (SELECT 1 FROM a) FROM b JOIN (SELECT * FROM c) x ON EXISTS (SELECT 1 FROM d) \
               WHERE 1 IN (SELECT 1 FROM e) GROUP BY (SELECT 1 FROM f) HAVING (SELECT 1 FROM g) \
               UNION SELECT 1 FROM h ORDER BY (SELECT 1 FROM i)";
    let mut found = tables(sql);
    found.sort();

    assert_eq!(found, ["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
}

fn on_small_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn long_chains_are_accepted_up_to_the_limit() {
    on_small_stack(|| {
        accept(&format!("SELECT 1 WHERE {}", vec!["a"; 1490].join(" OR ")));
        accept(&format!("SELECT {}", vec!["1"; 2990].join(" + ")));
        accept(&vec!["SELECT 1"; 1490].join(" UNION "));
        accept(&format!("SELECT {}1", "- ".repeat(40)));
    });
}

#[test]
fn chains_above_the_limit_are_refused() {
    on_small_stack(|| {
        for sql in [
            format!("SELECT 1 WHERE {}", vec!["a"; 1600].join(" OR ")),
            format!("SELECT {}", vec!["1"; 3100].join(" + ")),
            vec!["SELECT 1"; 1600].join(" UNION "),
        ] {
            assert_eq!(refuse(&sql), StatementError::TooLong);
        }
        refuse(&format!("SELECT {}1{}", "(".repeat(5000), ")".repeat(5000)));
        refuse(&format!("SELECT {}1", "NOT ".repeat(2500)));
    });
}

#[test]
fn long_lists_are_accepted() {
    let numbers: Vec<_> = (0..5_000).map(|number| number.to_string()).collect();

    accept(&format!(
        "SELECT id FROM users WHERE id IN ({})",
        numbers.join(", ")
    ));
}

#[test]
fn nested_parentheses_do_not_take_forever() {
    let started = std::time::Instant::now();
    for depth in [10, 20, 30, 40, 45] {
        let (open, close) = ("(".repeat(depth), ")".repeat(depth));
        for sql in [
            format!("SELECT {open}1{close}"),
            format!("{open}SELECT 1{close}"),
            format!("SELECT * FROM {open}t{close}"),
            format!("SELECT * FROM {open}SELECT 1{close} x"),
            format!("SELECT 1 WHERE 1 IN {open}SELECT 1{close}"),
            format!("SELECT {}1{close}", "ABS(".repeat(depth)),
            format!(
                "SELECT {}1{}",
                "CASE WHEN ".repeat(depth),
                " THEN 1 END".repeat(depth)
            ),
        ] {
            let _ = ReadStatement::parse(&sql);
            assert!(started.elapsed().as_secs() < 20, "{sql}");
        }
    }
}

proptest! {
    #[test]
    fn random_tokens_never_panic(words in proptest::collection::vec(prop::sample::select(vec![
        "SELECT", "FROM", "WHERE", "WITH", "RECURSIVE", "AS", "UNION", "ALL", "JOIN", "ON", "USING",
        "NATURAL", "LEFT", "GROUP BY", "ORDER BY", "HAVING", "LIMIT", "OVER", "WINDOW", "EXPLAIN",
        "INTO", "FOR UPDATE", "CASE", "WHEN", "THEN", "END", "IN", "EXISTS", "INTERVAL", "DAY",
        "users", "`a`", "t.id", "*", "(", ")", ",", ".", ";", "1", "'x'", "\"y\"", "=", "+", "-",
        "--", "/*", "*/", "/*!", "#", "@a", "@@b", "?", "\\", "'", "`", "\u{a0}", "\u{0}", "\n",
        "COUNT(*)", "SLEEP(1)", "CAST(", "JSON_TABLE(", "->>", ":=", "{", "}", "é", "\u{1f600}",
    ]), 0..25)) {
        let _ = ReadStatement::parse(&words.join(" "));
        let _ = ReadStatement::parse(&words.concat());
    }
}

#[test]
fn refuses_words_that_only_the_parser_takes_for_a_literal() {
    for sql in [
        "SELECT TIMETZ 'x' FROM t",
        "SELECT TIMESTAMPTZ 'x' FROM t",
        "SELECT TIMETZ(3) 'x'",
        "SELECT TIMESTAMPTZ(3) 'x'",
        "SELECT TIME(3) 'x'",
        "SELECT TIMESTAMP(3) 'x'",
        "SELECT TIMESTAMP WITH TIME ZONE 'x'",
        "SELECT DATETIME 'x'",
        "SELECT _d 'x' FROM t",
        "SELECT _d'x' FROM t",
        "SELECT `_utf8mb4` 'x' FROM t",
        "SELECT _ 'x' FROM t",
        "SELECT 0x FROM t",
        "SELECT CONCAT(0x, 'z') FROM t",
    ] {
        refuse(sql);
    }
    accept("SELECT DATE '2026-01-01', TIME '10:00', TIMESTAMP '2026-01-01 10:00'");
    accept("SELECT _utf8mb4'x', _latin1 'x', _binary 'x', 0x41, _d, _d AS x FROM t");
}

#[test]
fn refuses_what_a_server_cannot_be_trusted_with() {
    // MySQL 8.0.46 crashes on this one when ONLY_FULL_GROUP_BY is off.
    refuse(
        "SELECT (WITH q AS (SELECT e, (x) FROM (SELECT 3) t2) SELECT x FROM \
         ((SELECT * FROM a) t1 JOIN LATERAL (SELECT m, IF(t1.e, t1.k, t1.x) FROM \
         (SELECT CASE WHEN NULL THEN t1.e END) a LIMIT 3) t2 USING (m)) NATURAL JOIN q) \
         FROM (SELECT m e, x FROM a LIMIT 3) t1 GROUP BY e",
    );
    refuse("SELECT * FROM users u, LATERAL (SELECT u.id) x");
    refuse("SELECT * FROM users u JOIN LATERAL (SELECT u.id) x ON 1");
    // Neither a time limit nor KILL stops a function in the middle.
    refuse("SELECT REPEAT('a', 1000000)");
    refuse("SELECT SPACE(1000000)");
    refuse("SELECT LPAD('a', 1000001, 'b')");
    refuse("SELECT RPAD('a', id, 'b') FROM users");
    refuse("SELECT RPAD('a', 500 + 500, 'b') FROM users");
    accept("SELECT LPAD(id, 10, '0'), RPAD('a', 1000, 'b') FROM users");
}

#[test]
fn refuses_statements_that_are_too_large() {
    let tables = |count: usize| format!("SELECT 1 FROM a{}", " JOIN a".repeat(count - 1));
    accept(&tables(61));
    assert_eq!(refuse(&tables(62)), StatementError::TooManyTables);
    assert_eq!(refuse(&tables(1400)), StatementError::TooManyTables);
    let split = format!(
        "SELECT ({}) FROM a",
        vec!["(SELECT 1 FROM a)"; 61].join(" + ")
    );
    assert_eq!(refuse(&split), StatementError::TooManyTables);

    accept(&format!("SELECT '{}'", "a".repeat(31 * 1024)));
    assert_eq!(
        refuse(&format!("SELECT '{}'", "a".repeat(33 * 1024))),
        StatementError::TooLong
    );
}

#[test]
fn a_refused_mod_says_what_to_write() {
    assert!(
        refuse("SELECT id MOD 2 FROM products")
            .to_string()
            .contains('%')
    );
    accept("SELECT MOD(id, 2), id % 2 FROM products");
}

#[test]
fn the_hidden_name_of_a_key_is_refused() {
    for sql in [
        "SELECT _rowid FROM cards",
        "SELECT _ROWID FROM cards",
        "SELECT c.`_rowId` FROM cards c",
        "SELECT 1 AS _rowid FROM cards ORDER BY UUID_TO_BIN(_rowid)",
        "SELECT a.label, (SELECT _rowid FROM cards c WHERE c.label = a.label) AS n FROM (SELECT label, 1 AS _rowid FROM cards) a",
        "WITH q AS (SELECT 1 AS _rowid) SELECT (SELECT _rowid FROM cards) FROM q",
    ] {
        let refused = ReadStatement::parse(sql).map(|_| ());
        assert!(
            matches!(refused, Err(StatementError::RowId)),
            "{sql}\n{refused:?}"
        );
    }
    assert!(ReadStatement::parse("SELECT row_id, '_rowid' FROM cards").is_ok());
}
