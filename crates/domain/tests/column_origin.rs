//! Where each result column comes from.

mod common;

use common::{catalog, database, table, view};
use query_pass_domain::{
    masking::{Analysis, ColumnRef, Origin, analyse},
    schema::{Catalog, TableNames},
    statement::{CheckError, CheckedRead, ReadStatement},
};

fn structure() -> Catalog {
    let mut with_invisible = table("secrets", "id email note");
    with_invisible.columns[1].invisible = true;
    let mut partly_hidden = table("partial", "id name");
    partly_hidden.has_hidden_columns = true;
    let mut generated = table("leads", "id email login copy hash note");
    for (index, expression) in [
        (2, "lower(`email`)"),
        (3, "`login`"),
        (4, "concat(`id`,_utf8mb4\\' \\')"),
        (5, "my_function(`id`)"),
    ] {
        generated.columns[index].generated = Some(expression.to_owned());
    }
    let sql = |columns: &str| format!("select {columns} from `app_db`.`users`");
    let contacts = sql("`app_db`.`users`.`id` AS `id`,`app_db`.`users`.`email` AS `contact`");
    let counted = sql("count(0) AS `number`,max(`app_db`.`users`.`email`) AS `last`");
    let stored = sql("`app_db`.`my_function`(`app_db`.`users`.`email`) AS `x`");
    let nested = "select `v`.`contact` AS `who` from `app_db`.`contacts` `v`";
    let aliased = "select `app_db`.`v`.`contact` AS `who` from `app_db`.`contacts` `v`";
    let endless = "select `app_db`.`endless`.`x` AS `x` from `app_db`.`endless`";

    catalog(vec![
        database(
            "app_db",
            vec![
                table("users", "id email name"),
                table("orders", "id email total"),
                table("products", "id name price"),
                table("wide", &"c ".repeat(200)),
                generated,
                with_invisible,
                partly_hidden,
                view("contacts", "id contact", Some(&contacts)),
                view("counted", "number last", Some(&counted)),
                view("stored", "x", Some(&stored)),
                view("nested", "who", Some(nested)),
                view("aliased", "who", Some(aliased)),
                view("endless", "x", Some(endless)),
                view("closed", "id email", None),
                view("changed", "id email name", Some(&contacts)),
                view("strange", "id", Some("select 1 INTO OUTFILE 'x'")),
                view(
                    "around_stored",
                    "x",
                    Some("select `x` AS `x` from `app_db`.`stored`"),
                ),
                view("locking", "x", Some("select get_lock('a',0) AS `x`")),
                view(
                    "of_system",
                    "x",
                    Some("select `sql_text` AS `x` from `performance_schema`.`events`"),
                ),
                view(
                    "of_hidden",
                    "x",
                    Some("select count(0) AS `x` from `hr_db`.`people`"),
                ),
                view(
                    "right_view",
                    "x",
                    Some(
                        "select 1 AS `x` from (`app_db`.`users` `a` left join `app_db`.`orders` `b` on(1)) right join `app_db`.`products` `c` on(1)",
                    ),
                ),
            ],
        ),
        database("other_db", vec![table("users", "id login")]),
    ])
}

fn analysis(sql: &str) -> Analysis {
    checked(sql, &structure()).unwrap_or_else(|error| panic!("{sql}\n{error}"))
}

fn checked(sql: &str, catalog: &Catalog) -> Result<Analysis, CheckError> {
    let statement = ReadStatement::parse(sql).unwrap_or_else(|error| panic!("{sql}\n{error}"));
    let read = CheckedRead::new(statement, catalog, Some("app_db"))?;
    Ok(analyse(&read, catalog))
}

fn short(column: &ColumnRef) -> String {
    let ColumnRef {
        database,
        table,
        column,
        holds: _,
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
        "NULLIF(email, 'x') IS NULL",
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
        ("SELECT * FROM changed", "?, ?, ?"),
        ("SELECT * FROM endless", "?"),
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
        ("SELECT users.id FROM users JOIN other_db.users", "?"),
        (
            "SELECT other_db.users.login FROM users JOIN other_db.users",
            "other_db.users.login",
        ),
        ("SELECT app_db.t.id FROM (SELECT 1 AS id) t", "?"),
    ]);

    let mut catalog = structure();
    catalog.table_names = TableNames::CaseInsensitive;
    let columns = checked("SELECT U.email FROM Users u", &catalog)
        .unwrap()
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
        // It may be one of the columns the login cannot see.
        ("SELECT (SELECT email FROM partial LIMIT 1) FROM users", "?"),
        ("SELECT id, name FROM partial", "partial.id, partial.name"),
    ]);
}

/// A stored function can do anything, and what cannot be looked up is not trusted.
#[test]
fn views_that_do_more_than_read_are_refused() {
    let refusal = |sql: &str| match checked(sql, &structure()) {
        Ok(_) => panic!("accepted: {sql}"),
        Err(error) => error.to_string(),
    };
    for (sql, view, reason) in [
        ("SELECT x FROM stored", "app_db.stored", "my_function"),
        (
            "SELECT 1 FROM users WHERE id IN (SELECT 1 FROM stored)",
            "app_db.stored",
            "my_function",
        ),
        (
            "EXPLAIN SELECT 1 FROM stored",
            "app_db.stored",
            "my_function",
        ),
        (
            "SELECT 1 FROM around_stored",
            "app_db.stored",
            "my_function",
        ),
        ("SELECT 1 FROM closed", "app_db.closed", "cannot be read"),
        ("SELECT 1 FROM strange", "app_db.strange", "cannot be read"),
        (
            "SELECT 1 FROM of_system",
            "app_db.of_system",
            "performance_schema",
        ),
        (
            "SELECT 1 FROM of_hidden",
            "app_db.of_hidden",
            "hr_db.people",
        ),
        ("SELECT 1 FROM locking", "app_db.locking", "GET_LOCK"),
    ] {
        let refusal = refusal(sql);
        assert!(refusal.contains(view), "{sql}\n{refusal}");
        assert!(
            refusal.to_lowercase().contains(&reason.to_lowercase()),
            "{sql}\n{refusal}"
        );
    }
    for sql in ["SELECT id FROM nothing", "SELECT id FROM Users"] {
        assert!(refusal(sql).contains("cannot see the table"), "{sql}");
    }
    assert!(checked("SELECT 1 FROM nested", &structure()).is_ok());
}

#[test]
fn without_a_database_short_names_are_refused() {
    let statement = ReadStatement::parse("SELECT id FROM users").unwrap();

    assert!(matches!(
        CheckedRead::new(statement, &structure(), None),
        Err(CheckError::Unknown(_))
    ));
}

#[test]
fn generated_columns_are_as_personal_as_their_source() {
    check(&[
        (
            "SELECT * FROM leads",
            "leads.id, leads.email, (leads.email leads.login), \
             (leads.copy leads.email leads.login), (leads.hash leads.id), ?",
        ),
        (
            "SELECT x FROM (SELECT login AS x FROM leads) t",
            "(leads.email leads.login)",
        ),
    ]);
    assert_eq!(
        used("SELECT login FROM leads"),
        ("leads.email leads.login".to_owned(), false)
    );
    // Not read, so neither its source nor its unknown function matters.
    assert_eq!(used("SELECT id FROM leads"), ("leads.id".to_owned(), false));
}

#[test]
fn units_are_not_columns() {
    check(&[
        (
            "SELECT TIMESTAMPDIFF(DAY, id, NOW()) FROM users",
            "(users.id)",
        ),
        (
            "SELECT TIMESTAMPADD(minute, 1, id) FROM users",
            "(users.id)",
        ),
        (
            "SELECT TIMESTAMPDIFF(email, id, 1) FROM users",
            "(users.email users.id)",
        ),
        ("SELECT CONCAT(DAY, id) FROM users", "?"),
    ]);
    assert!(!used("SELECT TIMESTAMPDIFF(DAY, id, NOW()) FROM users").1);
}

#[test]
fn rare_forms_are_marked() {
    for sql in [
        "SELECT x FROM users, JSON_TABLE('[1]', '$' COLUMNS (x INT PATH '$')) j",
        "SELECT 1 FROM users RIGHT JOIN orders ON 1 JOIN products ON 1",
        "SELECT 1 FROM users RIGHT JOIN orders",
        "SELECT 1 FROM users NATURAL JOIN orders",
        "SELECT 1 FROM users u JOIN products p JOIN orders o USING (id)",
        "SELECT 1 FROM users u, products p JOIN orders o USING (id)",
        "SELECT 1 FROM users u JOIN (products p JOIN orders o ON 1) USING (id)",
        "WITH RECURSIVE n (i) AS (SELECT 1 UNION SELECT i FROM n) SELECT i FROM n",
        "WITH users AS (SELECT id FROM users) SELECT id FROM users",
        "WITH a AS (SELECT 1 x) SELECT * FROM (WITH A AS (SELECT 2 x) SELECT x FROM A) t, a",
        "WITH a AS (SELECT 1 x) SELECT 1 FROM users a",
        "SELECT 1 FROM users a, (WITH a AS (SELECT 1 x) SELECT x FROM a) t",
        "SELECT 1 FROM users products",
        "SELECT 1 FROM (SELECT 1 x) products",
        "SELECT app_db.u.id FROM users u",
        "SELECT (SELECT id) FROM users u",
        "SELECT 1 FROM right_view",
    ] {
        assert!(analysis(sql).has_rare_form, "{sql}");
    }
    for sql in [
        "SELECT * FROM users u JOIN orders o USING (id) LEFT JOIN products p USING (id)",
        "SELECT * FROM users u LEFT JOIN orders o ON u.id = o.id, products p",
        "SELECT * FROM users u CROSS JOIN products p",
        "WITH a AS (SELECT id FROM users), b AS (SELECT id FROM a) SELECT id FROM b",
        "SELECT x FROM (SELECT id x FROM users) t WHERE x IN (SELECT id FROM orders)",
        "SELECT app_db.users.id FROM users",
        "SELECT id FROM users UNION SELECT id FROM orders ORDER BY id",
        "SELECT 1 FROM app_db.users users",
        "SELECT * FROM contacts",
    ] {
        assert!(!analysis(sql).has_rare_form, "{sql}");
    }
}

#[test]
fn in_a_rare_form_a_name_counts_for_every_table() {
    let sql =
        "SELECT 1 FROM users JOIN orders ON 1 RIGHT JOIN products ON 1 WHERE products.name = 'x'";
    assert_eq!(used(sql).0, "products.name users.name");
    let sql = "SELECT 1 FROM users LEFT JOIN products ON 1 WHERE products.name = 'x'";
    assert_eq!(used(sql).0, "products.name");
}

#[test]
fn literals_are_known_by_their_place() {
    let literals = |sql: &str| analysis(sql).literals;

    assert_eq!(
        literals("SELECT 1, id, COUNT(*), 'x' AS y, 1 + 1 FROM users"),
        [true, false, true, true, false]
    );
    assert_eq!(literals("SELECT 1, * FROM users"), []);
    assert_eq!(literals("SELECT 1 UNION SELECT id FROM users"), []);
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
    ] {
        assert!(used(sql).1, "{sql}");
    }
}

#[test]
fn queries_that_double_their_columns_do_not_exhaust_the_memory() {
    let mut sql = "WITH a0 AS (SELECT * FROM users)".to_owned();
    for level in 1..30 {
        sql += &format!(", a{level} AS (SELECT * FROM a{0} x, a{0} y)", level - 1);
    }
    let started = std::time::Instant::now();

    assert_eq!(origins(&(sql + " SELECT * FROM a29")), "???");

    let tables: Vec<_> = (0..61).map(|number| format!("wide t{number}")).collect();
    assert_eq!(
        origins(&format!("SELECT * FROM {}", tables.join(", "))),
        "???"
    );
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn long_chains_do_not_exhaust_the_stack() {
    let sum = vec!["id"; 1490].join(" + ");
    assert_eq!(origins(&format!("SELECT {sum} FROM users")), "(users.id)");
    assert_eq!(
        origins(&format!(
            "SELECT {} FROM users",
            vec!["1"; 2990].join(" + ")
        )),
        "-"
    );
    assert_eq!(origins(&vec!["SELECT 1"; 1490].join(" UNION ")), "-");
}

#[test]
fn the_hidden_name_of_a_key_in_a_view_is_unknown() {
    let sql = "select `app_db`.`cards`.`_rowid` AS `n` from `app_db`.`cards`";
    let short = "select `_rowid` AS `n` from (select 1 AS `_rowid`) `t`";
    let catalog = catalog(vec![database(
        "app_db",
        vec![
            table("cards", "card_number label"),
            view("keys", "n", Some(sql)),
            view("odd", "n", Some(short)),
        ],
    )]);

    for name in ["keys", "odd"] {
        let analysis = checked(&format!("SELECT n FROM {name}"), &catalog).unwrap();
        assert_eq!(analysis.columns, Some(vec![Origin::Unknown]), "{name}");
        assert!(analysis.has_unresolved);
    }
}

#[test]
fn a_view_is_checked_also_when_a_with_has_its_name() {
    let calls = "select `app_db`.`lock_it`() AS `l`";
    let around = "with `v_lock` as (select 1 AS `l`) select `v_lock`.`l` AS `l` from `v_lock`";
    let catalog = catalog(vec![
        database(
            "app_db",
            vec![
                table("products", "id"),
                view("v_lock", "l", Some(calls)),
                view("around", "l", Some(around)),
            ],
        ),
        database("a", vec![view("b.c", "id", Some("select 1 AS `id`"))]),
        database("a.b", vec![view("c", "l", Some(calls))]),
    ]);

    for sql in [
        "WITH v_lock AS (SELECT * FROM products) SELECT * FROM \
         (WITH products AS (SELECT * FROM v_lock) SELECT * FROM v_lock) z",
        "WITH v_lock AS (SELECT 1 AS l) SELECT * FROM v_lock",
        "SELECT * FROM around",
        "SELECT * FROM `a`.`b.c`, `a.b`.`c`",
        "SELECT * FROM `a.b`.`c`, `a`.`b.c`",
    ] {
        let refused = checked(sql, &catalog).map(|_| ());
        assert!(
            matches!(refused, Err(CheckError::View { .. })),
            "{sql}\n{refused:?}"
        );
    }
    for sql in [
        "WITH q AS (SELECT 1 AS id) SELECT * FROM q",
        "WITH products AS (SELECT 1 AS id) SELECT * FROM products",
        "SELECT * FROM `a`.`b.c`",
    ] {
        assert!(checked(sql, &catalog).is_ok(), "{sql}");
    }
}

#[test]
fn ordinary_references_to_an_outer_query_are_no_rare_form() {
    for sql in [
        "SELECT u.id, u.name, (SELECT COUNT(*) FROM orders o WHERE o.id = u.id) AS n FROM users u",
        "SELECT o.id FROM orders o WHERE EXISTS (SELECT 1 FROM users u WHERE u.id = o.id AND u.email IS NOT NULL)",
        "SELECT id, name FROM products p WHERE EXISTS (SELECT 1 FROM orders o WHERE o.id = p.id)",
        "SELECT users.id FROM users WHERE users.id IN (SELECT orders.id FROM orders WHERE orders.email = users.email)",
        "SELECT o.id, p.name FROM orders o RIGHT JOIN products p ON o.id = p.id",
    ] {
        assert!(!analysis(sql).has_rare_form, "{sql}");
    }
    for sql in [
        // Without a table in front, or with a name that something else has too.
        "SELECT id FROM users u WHERE EXISTS (SELECT 1 FROM orders o WHERE o.id = name)",
        "SELECT u.id FROM users u WHERE EXISTS (SELECT 1 FROM orders u2, (SELECT 1 AS x) u WHERE u2.id = u.x AND name = 1)",
        "SELECT u.id FROM users u WHERE EXISTS (SELECT 1 FROM orders o WHERE o.id = u.id) AND EXISTS (SELECT 1 FROM products u)",
        "SELECT orders.id FROM users orders WHERE EXISTS (SELECT 1 FROM app_db.orders o WHERE o.id = orders.id)",
        "WITH u AS (SELECT 1 AS id) SELECT u.id FROM users u WHERE EXISTS (SELECT 1 FROM orders o WHERE o.id = u.id)",
        "SELECT id FROM users WHERE EXISTS (SELECT 1 FROM orders o WHERE o.id = app_db.users.id)",
        // More than two plain tables.
        "SELECT 1 FROM orders o JOIN users u ON o.id = u.id RIGHT JOIN products p ON o.id = p.id",
        "SELECT 1 FROM (SELECT id FROM orders) o RIGHT JOIN products p ON o.id = p.id",
        "WITH q AS (SELECT 1 AS id) SELECT 1 FROM q RIGHT JOIN products p ON q.id = p.id",
        "SELECT 1 FROM contacts c RIGHT JOIN products p ON c.id = p.id",
        "SELECT 1 FROM orders o RIGHT JOIN products p USING (id)",
    ] {
        assert!(analysis(sql).has_rare_form, "{sql}");
    }
}

#[test]
fn dual_has_no_columns() {
    let analysis = analysis("SELECT 1, 'x' FROM DUAL");

    assert_eq!(analysis.columns, Some(vec![Origin::Safe, Origin::Safe]));
    assert!(!analysis.has_unresolved);
}

/// The server writes `database.alias.column` for the alias of another view.
#[test]
fn an_alias_in_a_view_over_a_view_is_no_rare_form() {
    let analysis = analysis("SELECT who FROM aliased");

    assert!(!analysis.has_rare_form);
    assert_eq!(
        origins("SELECT who FROM aliased"),
        origins("SELECT who FROM nested").replace("nested", "aliased")
    );
}
