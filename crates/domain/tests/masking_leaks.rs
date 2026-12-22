//! A masked value never appears in an answer, whatever the query does to its name.

mod common;

use common::{catalog, database, table, view};
use query_pass_domain::{
    masking::{Analysis, Masking, Rules, Treatment, analyse, decide, error_text},
    result::{ResultColumn, Value},
    schema::Catalog,
    statement::{CheckedRead, ReadStatement},
};

const EMAIL: &str = "ivy@example.com";

fn structure() -> Catalog {
    let contacts = "select `app_db`.`users`.`email` AS `contact` from `app_db`.`users`";
    catalog(vec![database(
        "app_db",
        vec![
            table("users", "id email name phone"),
            table("orders", "id email total"),
            table("products", "id name"),
            view("contacts", "contact", Some(contacts)),
        ],
    )])
}

fn analysis(sql: &str) -> (Analysis, bool) {
    let statement = ReadStatement::parse(sql).unwrap_or_else(|error| panic!("{sql}\n{error}"));
    let is_explain = statement.is_explain();
    let read = CheckedRead::new(statement, &structure(), Some("app_db"))
        .unwrap_or_else(|error| panic!("{sql}\n{error}"));
    (analyse(&read, &structure()), is_explain)
}

/// A column about which the server says nothing.
fn silent(name: &str) -> ResultColumn {
    ResultColumn {
        name: name.to_owned(),
        database: String::new(),
        table: String::new(),
        column: String::new(),
        ..ResultColumn::default()
    }
}

fn from_table(table: &str, column: &str) -> ResultColumn {
    ResultColumn {
        name: column.to_owned(),
        database: "app_db".to_owned(),
        table: table.to_owned(),
        column: column.to_owned(),
        ..ResultColumn::default()
    }
}

fn masking(sql: &str, columns: &[ResultColumn]) -> Masking {
    let (analysis, is_explain) = analysis(sql);
    decide(&analysis, columns, &Rules::default(), is_explain)
}

/// The answer when every column of the only row holds the same value.
fn answer(sql: &str, columns: &[ResultColumn], value: &str) -> Vec<String> {
    let row = vec![Value::Text(value.to_owned()); columns.len()];
    let rows = masking(sql, columns).apply(vec![row]);
    let show = |value: &Value| match value {
        Value::Null => "NULL".to_owned(),
        Value::Text(text) => text.clone(),
    };
    rows[0].iter().map(show).collect()
}

#[test]
fn a_renamed_address_is_masked_everywhere() {
    for sql in [
        "SELECT email FROM users",
        "SELECT email AS id FROM users",
        "SELECT id FROM (SELECT email AS id FROM users) t",
        "SELECT id FROM (SELECT DISTINCT email AS id FROM users) t",
        "SELECT x FROM (SELECT id AS x FROM (SELECT email AS id FROM users) a) b",
        "WITH t (id) AS (SELECT email FROM users) SELECT id FROM t",
        "SELECT id FROM users UNION SELECT email FROM users",
        "SELECT email FROM users UNION SELECT 'x'",
        "SELECT contact FROM contacts",
        "SELECT id FROM (SELECT contact AS id FROM contacts) t",
        "SELECT MAX(email) FROM users",
        "SELECT CONCAT(email) FROM users",
        "SELECT SUBSTRING(email, 2) FROM users",
        "SELECT (SELECT email FROM users LIMIT 1) FROM products",
        "SELECT CASE WHEN id > 0 THEN email END FROM users",
        "SELECT JSON_ARRAYAGG(email) FROM users",
        "SELECT GROUP_CONCAT(email) FROM users",
        "SELECT FIRST_VALUE(email) OVER () FROM users",
        "SELECT x FROM users, JSON_TABLE(JSON_ARRAY(email), '$[*]' COLUMNS (x TEXT PATH '$')) j",
        "SELECT nothing FROM users",
        "SELECT (SELECT id FROM (SELECT email AS ' id' FROM users) t) FROM products",
    ] {
        // The server names a harmless column, as it does for a materialized subquery.
        for column in [silent("id"), from_table("users", "id")] {
            let answer = answer(sql, &[column], EMAIL);
            assert!(
                ["i***@***.com", "[masked]"].contains(&answer[0].as_str()),
                "{sql}\n{answer:?}"
            );
        }
    }
}

#[test]
fn a_part_is_shown_only_for_an_unchanged_value() {
    let one = [silent("x")];

    assert_eq!(
        answer("SELECT email FROM users", &one, EMAIL),
        ["i***@***.com"]
    );
    assert_eq!(
        answer("SELECT name FROM users", &one, "Ivy Example"),
        ["I***"]
    );
    assert_eq!(
        answer("SELECT phone FROM users", &one, "+1 202 555 0142"),
        ["***42"]
    );
    assert_eq!(
        answer("SELECT LOWER(email) FROM users", &one, EMAIL),
        ["[masked]"]
    );
    assert_eq!(
        answer(
            "SELECT email FROM users UNION SELECT name FROM users",
            &one,
            EMAIL
        ),
        ["[masked]"]
    );
}

#[test]
fn harmless_columns_stay_readable() {
    let one = [silent("x")];

    for sql in [
        "SELECT id FROM users",
        "SELECT id AS email FROM users",
        "SELECT COUNT(email) FROM users",
        "SELECT total * 2 FROM orders WHERE email = 'x'",
        "SELECT 'email'",
    ] {
        assert_eq!(answer(sql, &one, "42"), ["42"], "{sql}");
    }
}

#[test]
fn an_empty_column_stays_null() {
    let masking = masking(
        "SELECT email, MAX(email) FROM users",
        &[silent("a"), silent("b")],
    );

    let rows = masking.apply(vec![vec![Value::Null, Value::Null]]);

    // For a value that was worked out `NULL` could be the answer to a question.
    assert_eq!(rows, [[Value::Null, Value::Text("[masked]".to_owned())]]);
}

#[test]
fn an_exception_shows_the_column_again() {
    let (analysis, _) = analysis("SELECT name FROM products");
    let columns = [from_table("products", "name")];
    let mut rules = Rules::default();
    assert_ne!(
        decide(&analysis, &columns, &rules, false).treatments(),
        [Treatment::Show]
    );

    rules.exceptions = vec!["products.name".parse().unwrap()];
    assert_eq!(
        decide(&analysis, &columns, &rules, false).treatments(),
        [Treatment::Show]
    );
}

#[test]
fn the_server_can_add_a_mask_but_not_remove_one() {
    let says = |table, column| [from_table(table, column)];

    // The server knows better than the analysis that this is an address.
    assert_eq!(
        answer("SELECT id FROM users", &says("users", "email"), EMAIL),
        ["[masked]"]
    );
    assert_eq!(
        answer("SELECT COUNT(*) FROM users", &says("users", "email"), EMAIL),
        ["[masked]"]
    );
    // It says that the address is a number.
    assert_eq!(
        answer("SELECT email FROM users", &says("users", "id"), EMAIL),
        ["i***@***.com"]
    );
    assert_eq!(
        answer("SELECT MAX(email) FROM users", &says("users", "id"), EMAIL),
        ["[masked]"]
    );
}

#[test]
fn another_number_of_columns_hides_everything() {
    let two = [silent("a"), silent("b")];

    assert_eq!(
        answer("SELECT id FROM users", &two, "42"),
        ["[masked]", "[masked]"]
    );
    assert_eq!(
        answer("SELECT 1, * FROM users", &two, "42"),
        ["[masked]", "[masked]"]
    );
    let one = masking("SELECT id FROM users", &[silent("a")]);
    let row = vec![Value::Text("42".to_owned()); 2];
    let hidden = Value::Text("[masked]".to_owned());
    assert_eq!(one.apply(vec![row]), [[hidden.clone(), hidden]]);
}

#[test]
fn explain_is_shown_only_in_the_traditional_format() {
    let sql = "EXPLAIN SELECT * FROM users WHERE email = 'x'";
    let traditional = [
        "id",
        "select_type",
        "table",
        "partitions",
        "type",
        "possible_keys",
        "key",
        "key_len",
        "ref",
        "rows",
        "filtered",
        "Extra",
    ]
    .map(silent);

    assert_eq!(answer(sql, &traditional, "users"), ["users"; 12]);
    assert_eq!(answer(sql, &traditional[..11], "users"), ["[masked]"; 11]);
    assert_eq!(answer(sql, &[silent("EXPLAIN")], EMAIL), ["[masked]"]);
}

#[test]
fn an_error_shows_the_text_of_the_server_only_for_harmless_codes() {
    let message = format!("Incorrect string value: '{EMAIL}' for function uuid_to_bin");
    let hidden = error_text(1411, &message);
    assert!(
        hidden.starts_with("MySQL error 1411: a value has the wrong form"),
        "{hidden}"
    );
    for code in [1, 1267, 1292, 1411, 1525, 1690, 3037, 3141, 3143, 65535] {
        let text = error_text(code, "the value sample-token-ivy is wrong");
        assert!(!text.contains("sample-token-ivy"), "{text}");
        assert!(text.contains(&code.to_string()), "{text}");
    }
    // The login is nothing for an agent either.
    let denied = error_text(1142, "SELECT command denied to user 'app_user'@'localhost'");
    assert!(!denied.contains("app_user"), "{denied}");

    let unknown = "Unknown column 'nothing' in 'field list'";
    assert_eq!(
        error_text(1054, unknown),
        format!("MySQL error 1054: {unknown}")
    );
}

#[test]
fn a_rare_form_next_to_a_masked_column_shows_only_literals() {
    let three = [silent("a"), silent("b"), silent("c")];
    let sql = "SELECT 7, o.total, COUNT(*) FROM products p JOIN users u ON 1 RIGHT JOIN orders o ON u.email = 'x'";
    assert_eq!(answer(sql, &three, "42"), ["42", "[masked]", "42"]);
    // Without a masked column nothing changes.
    let sql = "SELECT 7, o.total, COUNT(*) FROM products p JOIN users u ON 1 RIGHT JOIN orders o ON u.id = 1";
    assert_eq!(answer(sql, &three, "42"), ["42"; 3]);
    // The places are not certain.
    let sql =
        "SELECT 7, o.* FROM products p JOIN users u ON 1 RIGHT JOIN orders o ON u.email = 'x'";
    let four = [silent("a"), silent("b"), silent("c"), silent("d")];
    assert_eq!(answer(sql, &four, "42"), ["[masked]"; 4]);
}

#[test]
fn an_address_is_hidden_wherever_it_appears() {
    let one = [silent("x")];
    let json = r#"{"note": "write to ivy@example.com"}"#;

    assert_eq!(
        answer("SELECT total FROM orders", &one, EMAIL),
        ["i***@***.com"]
    );
    assert_eq!(
        answer("SELECT total FROM orders", &one, json),
        [r#"{"note": "write to i***@***.com"}"#]
    );
    assert_eq!(
        Masking::names(&[silent("'ivy@example.com'")]),
        ["'i***@***.com'"]
    );
    let text = error_text(1064, "near 'ivy@example.com'");
    assert_eq!(text, "MySQL error 1064: near 'i***@***.com'");
}
