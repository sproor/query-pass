//! Where each result column comes from.

mod common;

use common::{catalog, database, table, view};
use query_pass_domain::{
    masking::{Analysis, ColumnRef, Origin, analyse},
    schema::{Catalog, TableNames},
    statement::ReadStatement,
};

fn structure() -> Catalog {
    let mut with_invisible = table("secrets", "id email note");
    with_invisible.columns[1].invisible = true;
    let mut partly_hidden = table("partial", "id name");
    partly_hidden.has_hidden_columns = true;
    let sql = |columns: &str| format!("select {columns} from `app_db`.`users`");
    let contacts = sql("`app_db`.`users`.`id` AS `id`,`app_db`.`users`.`email` AS `contact`");
    let counted = sql("count(0) AS `number`,max(`app_db`.`users`.`email`) AS `last`");
    let stored = sql("`app_db`.`my_function`(`app_db`.`users`.`email`) AS `x`");
    let nested = "select `v`.`contact` AS `who` from `app_db`.`contacts` `v`";
    let endless = "select `app_db`.`endless`.`x` AS `x` from `app_db`.`endless`";

    catalog(vec![
        database(
            "app_db",
            vec![
                table("users", "id email name"),
                table("orders", "id email total"),
                table("products", "id name price"),
                with_invisible,
                partly_hidden,
                view("contacts", "id contact", Some(&contacts)),
                view("counted", "number last", Some(&counted)),
                view("stored", "x", Some(&stored)),
                view("nested", "who", Some(nested)),
                view("endless", "x", Some(endless)),
                view("closed", "id email", None),
                view("changed", "id email name", Some(&contacts)),
                view("strange", "id", Some("select 1 INTO OUTFILE 'x'")),
            ],
        ),
        database("other_db", vec![table("users", "id login")]),
    ])
}

fn analysis(sql: &str) -> Analysis {
    let statement = ReadStatement::parse(sql).unwrap_or_else(|error| panic!("{sql}\n{error}"));
    analyse(&statement, &structure(), Some("app_db"))
}

fn short(column: &ColumnRef) -> String {
    let ColumnRef {
        database,
        table,
        column,
    } = column;
    match database.as_str() {
        "app_db" => format!("{table}.{column}"),
        _ => format!("{database}.{table}.{column}"),
    }
}

/// `users.email` for a direct origin, `(users.email)` for a computed one, `-` for a safe one, `?`
/// for an unknown one, `???` if the columns are not known at all.
fn origins(sql: &str) -> String {
    let Some(columns) = analysis(sql).columns else {
        return "???".to_owned();
    };
    let show = |origin: &Origin| match origin {
        Origin::Direct { column, through } => {
            let through = through.iter().map(|column| format!("<{}", short(column)));
            short(column) + &through.collect::<String>()
        }
        Origin::Computed(columns) => {
            let columns: Vec<_> = columns.iter().map(short).collect();
            format!("({})", columns.join(" "))
        }
        Origin::Safe => "-".to_owned(),
        Origin::Unknown => "?".to_owned(),
    };
    columns.iter().map(show).collect::<Vec<_>>().join(", ")
}

fn used(sql: &str) -> (String, bool) {
    let analysis = analysis(sql);
    let used: Vec<_> = analysis.used.iter().map(short).collect();
    (used.join(" "), analysis.has_unresolved)
}

fn check(cases: &[(&str, &str)]) {
    for (sql, expected) in cases {
        assert_eq!(origins(sql), *expected, "{sql}");
    }
}

#[test]
fn an_alias_does_not_hide_the_column() {
    check(&[
        ("SELECT email FROM users", "users.email"),
        ("SELECT email AS id FROM users", "users.email"),
        ("SELECT (email) id FROM users", "users.email"),
        ("SELECT EMAIL FROM users", "users.email"),
        ("SELECT `email` FROM `app_db`.`users`", "users.email"),
        ("SELECT u.email FROM users u", "users.email"),
        ("SELECT app_db.users.email FROM users", "users.email"),
        (
            "SELECT id FROM (SELECT email AS id FROM users) t",
            "users.email",
        ),
        (
            "SELECT id FROM (SELECT DISTINCT email AS id FROM users) t",
            "users.email",
        ),
        (
            "SELECT x FROM (SELECT id AS x FROM (SELECT email AS id FROM users) a) b",
            "users.email",
        ),
        (
            "SELECT id FROM (SELECT id, email FROM users) t (email, id)",
            "users.email",
        ),
        (
            "WITH t AS (SELECT email AS id FROM users) SELECT id FROM t",
            "users.email",
        ),
        (
            "WITH t (id) AS (SELECT email FROM users) SELECT t.id FROM t",
            "users.email",
        ),
        (
            "WITH a AS (SELECT email AS x FROM users), b AS (SELECT x AS y FROM a) SELECT y FROM b",
            "users.email",
        ),
        (
            "WITH users AS (SELECT email AS id FROM users) SELECT id FROM users",
            "users.email",
        ),
        (
            "SELECT (SELECT email FROM users LIMIT 1) AS id",
            "users.email",
        ),
        ("SELECT (SELECT u.email) AS id FROM users u", "users.email"),
    ]);
}

#[test]
fn wildcards_give_every_column_in_order() {
    check(&[
        ("SELECT * FROM users", "users.id, users.email, users.name"),
        (
            "SELECT u.*, 1 FROM users u",
            "users.id, users.email, users.name, -",
        ),
        (
            "SELECT orders.*, users.id FROM users, orders",
            "orders.id, orders.email, orders.total, users.id",
        ),
        (
            "SELECT * FROM (SELECT * FROM users) t",
            "users.id, users.email, users.name",
        ),
        (
            "SELECT * FROM (SELECT * FROM users) t (a, b, c)",
            "users.id, users.email, users.name",
        ),
        ("SELECT * FROM secrets", "secrets.id, secrets.note"),
        ("SELECT email FROM secrets", "secrets.email"),
        ("SELECT * FROM (SELECT * FROM users) t (a, b)", "???"),
        ("SELECT * FROM nothing", "???"),
        ("SELECT 1, nothing.* FROM users", "???"),
    ]);
}

#[test]
fn joined_columns_come_first() {
    let both = "(orders.email users.email)";
    check(&[
        (
            "SELECT * FROM users JOIN orders USING (email)",
            &format!("{both}, users.id, users.name, orders.id, orders.total"),
        ),
        (
            "SELECT * FROM users RIGHT JOIN orders USING (email)",
            &format!("{both}, orders.id, orders.total, users.id, users.name"),
        ),
        (
            "SELECT * FROM users JOIN orders USING (email, id)",
            &format!("(orders.id users.id), {both}, users.name, orders.total"),
        ),
        (
            "SELECT * FROM users NATURAL JOIN orders",
            &format!("(orders.id users.id), {both}, users.name, orders.total"),
        ),
        ("SELECT email FROM users JOIN orders USING (email)", both),
        (
            "SELECT users.email FROM users JOIN orders USING (email)",
            "users.email",
        ),
        // Two tables have it, so MySQL refuses.
        (
            "SELECT email FROM users JOIN orders ON users.id = orders.id",
            "?",
        ),
        // The order is not certain.
        ("SELECT * FROM users NATURAL JOIN secrets", "???"),
        ("SELECT * FROM users JOIN secrets USING (email)", "???"),
        (
            "SELECT * FROM users NATURAL JOIN (SELECT MAX(id) FROM orders) x",
            "???",
        ),
        ("SELECT * FROM users JOIN orders USING (nothing)", "???"),
        (
            "SELECT * FROM users RIGHT JOIN products ON 1 LEFT JOIN orders USING (email)",
            "???",
        ),
        (
            "SELECT * FROM orders JOIN (users RIGHT JOIN products ON 1) USING (email)",
            "???",
        ),
        ("SELECT * FROM users NATURAL JOIN partial", "???"),
    ]);
}

#[test]
fn a_renamed_joined_table_keeps_its_order() {
    check(&[(
        "SELECT d FROM (SELECT DISTINCT * FROM users JOIN orders USING (email)) t (d, b, e, f, g)",
        "(orders.email users.email)",
    )]);
    let union = "SELECT 1, 2, 3, 4, 5 UNION ALL SELECT * FROM users JOIN orders USING (email)";
    assert!(origins(union).starts_with("(orders.email users.email), "));
}

#[test]
fn unions_are_joined_by_position() {
    check(&[
        (
            "SELECT email FROM users UNION SELECT email FROM users",
            "users.email",
        ),
        (
            "SELECT id FROM users UNION SELECT email FROM users",
            "(users.email users.id)",
        ),
        ("SELECT 'x' UNION SELECT email FROM users", "(users.email)"),
        ("SELECT 1 UNION SELECT 2", "-"),
        (
            "SELECT id FROM (SELECT 1 AS id UNION SELECT email FROM users) t",
            "(users.email)",
        ),
        (
            "(SELECT id FROM users) UNION ALL (SELECT name FROM products)",
            "(products.name users.id)",
        ),
        (
            "SELECT id FROM users EXCEPT SELECT email FROM users",
            "(users.email users.id)",
        ),
        (
            "SELECT id, email FROM users UNION SELECT id FROM users",
            "???",
        ),
        ("SELECT id FROM users UNION SELECT nothing FROM users", "?"),
    ]);
}

#[test]
fn values_worked_out_from_a_column_are_computed() {
    for expr in [
        "MAX(email)",
        "CONCAT('a', email)",
        "SUBSTRING(email, 2)",
        "email LIKE 'a%'",
        "email = 'a'",
        "email IS NULL",
        "CASE WHEN email > 'a' THEN 1 ELSE 0 END",
        "CASE email WHEN 'a' THEN 1 END",
        "IF(email > 'a', 1, 0)",
        "GROUP_CONCAT(email ORDER BY 1)",
        "GROUP_CONCAT('x' ORDER BY email)",
        "CAST(email AS CHAR)",
        "CONVERT(email USING utf8mb4)",
        "email COLLATE utf8mb4_bin",
        "TRIM(LEADING 'x' FROM email)",
        "POSITION('a' IN email)",
        "email->>'$.a'",
        "JSON_ARRAY(1, email)",
        "FIRST_VALUE(email) OVER ()",
        "RANK() OVER (ORDER BY email)",
        "SUM(1) OVER (PARTITION BY email)",
        "SUM(1) OVER w",
        "SUM(1) OVER (w ROWS 1 PRECEDING)",
        "MATCH (email) AGAINST ('x')",
        "email BETWEEN 'a' AND 'b'",
        "'x' IN (1, email)",
        "('x', 1) = (email, 1)",
        "email || 'x'",
        "-email",
        "NOW() - INTERVAL email DAY",
        "1 + (SELECT MAX(email) FROM users)",
        "'x' IN (SELECT email FROM users)",
        "'x' = ANY (SELECT email FROM users)",
        "1 MEMBER OF (email)",
    ] {
        let sql = format!("SELECT {expr} FROM users WINDOW w AS (ORDER BY email)");
        assert_eq!(origins(&sql), "(users.email)", "{expr}");
    }
}

#[test]
fn counting_and_literals_are_safe() {
    check(&[
        (
            "SELECT COUNT(email), COUNT(DISTINCT email), COUNT(*) FROM users",
            "-, -, -",
        ),
        ("SELECT COUNT(*) OVER (PARTITION BY email) FROM users", "-"),
        ("SELECT EXISTS (SELECT email FROM users)", "-"),
        (
            "SELECT 1, 'email', NULL, NOW(), CURRENT_DATE, UTC_DATE, DATE '2026-01-01'",
            "-, -, -, -, -, -, -",
        ),
        (
            "SELECT (SELECT COUNT(*) FROM users WHERE email LIKE 'a%')",
            "-",
        ),
        ("SELECT 1 + 2, CONCAT('a', 'b')", "-, -"),
    ]);
}

#[test]
fn views_are_followed_to_their_tables() {
    check(&[
        (
            "SELECT * FROM contacts",
            "users.id<contacts.id, users.email<contacts.contact",
        ),
        (
            "SELECT id FROM (SELECT contact AS id FROM contacts) t",
            "users.email<contacts.contact",
        ),
        (
            "SELECT who FROM nested",
            "users.email<contacts.contact<nested.who",
        ),
        (
            "SELECT number, last FROM counted",
            "(counted.number), (counted.last users.email)",
        ),
        ("SELECT x FROM stored", "(stored.x users.email)"),
        ("SELECT * FROM closed", "?, ?"),
        ("SELECT * FROM changed", "?, ?, ?"),
        ("SELECT * FROM endless", "?"),
        ("SELECT * FROM strange", "?"),
    ]);
}

#[test]
fn recursive_queries_count_everything_they_use() {
    check(&[
        (
            "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5) SELECT i FROM n",
            "-",
        ),
        (
            "WITH RECURSIVE t AS (SELECT id, 1 AS x FROM users UNION ALL SELECT id, email FROM users JOIN t USING (id)) SELECT id FROM t",
            "(users.email users.id)",
        ),
        (
            "WITH RECURSIVE t (a, b) AS (SELECT 1, 2 UNION ALL SELECT b, (SELECT MAX(email) FROM users) FROM t) SELECT a FROM t",
            "(users.email)",
        ),
        // Not recursive in spite of the word.
        (
            "WITH RECURSIVE t AS (SELECT email AS id FROM users) SELECT id FROM t",
            "users.email",
        ),
        (
            "WITH RECURSIVE t AS (SELECT * FROM users UNION SELECT * FROM t) SELECT * FROM t",
            "???",
        ),
    ]);
}

#[test]
fn json_tables_take_the_origin_of_their_document() {
    check(&[
        (
            "SELECT id FROM users, JSON_TABLE(email, '$' COLUMNS (x TEXT PATH '$')) j",
            "users.id",
        ),
        (
            "SELECT j.*, x FROM users, JSON_TABLE(email, '$' COLUMNS (n FOR ORDINALITY, x TEXT PATH '$', NESTED PATH '$' COLUMNS (y TEXT PATH '$'))) j",
            "(users.email), (users.email), (users.email), (users.email)",
        ),
        (
            "SELECT x FROM JSON_TABLE('[1]', '$[*]' COLUMNS (x INT PATH '$')) j",
            "-",
        ),
    ]);
}

#[test]
fn inner_queries_see_outer_columns() {
    check(&[
        ("SELECT (SELECT name) FROM users", "users.name"),
        (
            "SELECT (SELECT u.email FROM products p LIMIT 1) FROM users u",
            "users.email",
        ),
        (
            "SELECT (SELECT price FROM products WHERE email = 'x') FROM users",
            "products.price",
        ),
        (
            "SELECT t.id FROM users u, LATERAL (SELECT u.email AS id) t",
            "users.email",
        ),
        (
            "SELECT x FROM users u JOIN LATERAL (SELECT u.email AS x) t ON TRUE",
            "users.email",
        ),
        // Without LATERAL a neighbour cannot be seen.
        ("SELECT x FROM users u, (SELECT u.email AS x) t", "?"),
        // The name of the SELECT list is seen from inside, but a real column wins.
        (
            "SELECT email AS zzz, (SELECT zzz) FROM users",
            "users.email, ?",
        ),
        (
            "SELECT email AS id, (SELECT id) FROM users",
            "users.email, users.id",
        ),
    ]);
}

/// Each of these showed the address as `products.id` until names were compared with care.
#[test]
fn names_that_mysql_changes_are_never_trusted() {
    let is_caught = |sql: &str| {
        let origin = origins(sql);
        assert!(
            ["?", "users.email"].contains(&origin.as_str()),
            "{sql}\n{origin}"
        );
    };
    for alias in [
        "' id'",
        "'i\\d'",
        "` id`",
        "`id `",
        "`\u{212a}`",
        "`\u{ed}d`",
        "`i\\d`",
        "\" id\"",
    ] {
        let inner = format!("SELECT email AS {alias} FROM users LIMIT 1");
        let sql = format!("SELECT (SELECT id FROM ({inner}) t) FROM products");
        is_caught(&sql);
        let sql = format!("SELECT (WITH t AS ({inner}) SELECT id FROM t) FROM products");
        is_caught(&sql);
        let sql =
            format!("SELECT (SELECT id FROM (SELECT email FROM users) t ({alias})) FROM products");
        if !alias.starts_with(['\'', '"']) {
            is_caught(&sql);
        }
    }
    check(&[
        (
            "SELECT (SELECT `MAX(email)` FROM (SELECT MAX(email) FROM users) t)",
            "?",
        ),
        (
            "SELECT (SELECT id FROM (SELECT MAX(email) FROM users) t) FROM products",
            "?",
        ),
    ]);
}

#[test]
fn table_names_are_compared_like_on_the_server() {
    check(&[
        ("SELECT u.email FROM users U", "?"),
        (
            "SELECT (SELECT u.id FROM users U LIMIT 1) FROM products u",
            "?",
        ),
        ("SELECT u.id FROM users u JOIN products U", "?"),
        ("SELECT id FROM Users", "?"),
        ("SELECT users.id FROM users JOIN other_db.users", "?"),
        (
            "SELECT other_db.users.login FROM users JOIN other_db.users",
            "other_db.users.login",
        ),
        ("SELECT app_db.t.id FROM (SELECT 1 AS id) t", "?"),
    ]);

    let mut catalog = structure();
    catalog.table_names = TableNames::CaseInsensitive;
    let statement = ReadStatement::parse("SELECT U.email FROM Users u").unwrap();
    let columns = analyse(&statement, &catalog, Some("app_db"))
        .columns
        .unwrap();
    assert!(matches!(&columns[0], Origin::Direct { column, .. } if short(column) == "users.email"));
}

#[test]
fn names_without_a_table_are_unknown() {
    check(&[
        ("SELECT nothing FROM users", "?"),
        ("SELECT nothing.id FROM users", "?"),
        ("SELECT users.nothing FROM users", "?"),
        ("SELECT CONCAT(nothing, 'x') FROM users", "?"),
        ("SELECT id FROM nothing", "?"),
        // It may be one of the columns the login cannot see.
        ("SELECT (SELECT email FROM partial LIMIT 1) FROM users", "?"),
        ("SELECT id, name FROM partial", "partial.id, partial.name"),
    ]);
}

#[test]
fn without_a_database_short_names_are_unknown() {
    let statement = ReadStatement::parse("SELECT id FROM users").unwrap();
    let columns = analyse(&statement, &structure(), None).columns.unwrap();

    assert_eq!(columns, [Origin::Unknown]);
}

#[test]
fn every_named_column_is_in_the_set() {
    let users = |sql: &str| {
        let (used, unresolved) = used(sql);
        assert!(!unresolved, "{sql}");
        used
    };
    for sql in [
        "SELECT id FROM users WHERE email = 'x'",
        "SELECT id FROM users ORDER BY email",
        "SELECT id FROM users GROUP BY id, email",
        "SELECT id FROM users GROUP BY id HAVING MAX(email) > 'x'",
        "SELECT id FROM users WHERE id IN (SELECT id FROM users WHERE email = 'x')",
        "SELECT id FROM users WHERE EXISTS (SELECT 1 WHERE email = 'x')",
        "SELECT id, COUNT(email) FROM users",
        "SELECT id, RANK() OVER w FROM users WINDOW w AS (ORDER BY email)",
        "SELECT id FROM users u JOIN (SELECT 1 x) t ON email = 'x'",
        "SELECT id FROM users UNION SELECT id FROM users ORDER BY (SELECT MAX(email) FROM users)",
        "EXPLAIN SELECT id FROM users WHERE email = 'x'",
    ] {
        assert_eq!(users(sql), "users.email users.id", "{sql}");
    }
    assert_eq!(
        users("SELECT email AS e FROM users ORDER BY e"),
        "users.email"
    );
    assert_eq!(users("SELECT COUNT(*) AS c FROM users HAVING c > 1"), "");
    assert_eq!(
        users("SELECT * FROM users"),
        "users.email users.id users.name"
    );
    assert_eq!(
        users("SELECT 1 FROM users JOIN orders USING (email)"),
        "orders.email users.email"
    );
    assert_eq!(
        users("SELECT id FROM contacts"),
        "contacts.id users.email users.id"
    );
}

#[test]
fn a_name_that_cannot_be_traced_is_marked() {
    for sql in [
        "SELECT 1 FROM users WHERE nothing = 1",
        "SELECT 1 FROM users ORDER BY nothing",
        "SELECT 1 FROM users NATURAL JOIN secrets",
        "SELECT 1 FROM closed",
        "SELECT * FROM nothing",
    ] {
        assert!(used(sql).1, "{sql}");
    }
}

#[test]
fn queries_that_double_their_columns_do_not_exhaust_the_memory() {
    let mut sql = "WITH a0 AS (SELECT * FROM users)".to_owned();
    for level in 1..60 {
        sql += &format!(", a{level} AS (SELECT * FROM a{0} x, a{0} y)", level - 1);
    }
    let started = std::time::Instant::now();

    assert_eq!(origins(&(sql + " SELECT * FROM a59")), "???");

    let tables: Vec<_> = (0..1400).map(|number| format!("users t{number}")).collect();
    assert_eq!(
        origins(&format!("SELECT * FROM {}", tables.join(", "))),
        "???"
    );
    assert!(started.elapsed().as_secs() < 5);
}
