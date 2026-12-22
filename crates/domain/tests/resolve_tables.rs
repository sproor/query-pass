//! Which database a short table name belongs to.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

mod common;

use common::{catalog, database, table};
use query_pass_domain::{
    schema::{Catalog, Resolved, TableNames, resolve},
    statement::{ReadStatement, TableRef},
};

fn two_databases() -> Catalog {
    catalog(vec![
        database(
            "app_db",
            vec![table("users", "id"), table("settings", "id")],
        ),
        database(
            "other_db",
            vec![table("invoices", "id"), table("settings", "id")],
        ),
        database("mysql", vec![table("user", "id"), table("invoices", "id")]),
    ])
}

fn resolve_in(sql: &str, catalogs: &[&Catalog], chosen: Option<&str>) -> Resolved {
    let statement = ReadStatement::parse(sql).unwrap();
    resolve(
        &statement.tables().iter().collect::<Vec<_>>(),
        catalogs,
        chosen,
    )
}

fn found(database: &str) -> Resolved {
    Resolved::Database(Some(database.to_owned()))
}

fn unknown(tables: &[&str]) -> Resolved {
    let tables = tables.iter().map(|table| match table.split_once('.') {
        Some((database, name)) => TableRef {
            database: Some(database.to_owned()),
            name: name.to_owned(),
        },
        None => TableRef {
            database: None,
            name: (*table).to_owned(),
        },
    });
    Resolved::Unknown(tables.collect())
}

#[test]
fn a_table_of_one_database_is_found() {
    let catalog = two_databases();

    assert_eq!(
        resolve_in("SELECT * FROM users", &[&catalog], None),
        found("app_db")
    );
    assert_eq!(
        resolve_in("SELECT * FROM settings JOIN invoices", &[&catalog], None),
        found("other_db")
    );
}

#[test]
fn a_table_of_several_databases_is_a_question() {
    let catalog = two_databases();
    let both = Resolved::Ambiguous(vec!["app_db".to_owned(), "other_db".to_owned()]);

    assert_eq!(
        resolve_in("SELECT * FROM settings", &[&catalog], None),
        both
    );
    assert_eq!(
        resolve_in("SELECT * FROM settings", &[&catalog], Some("other_db")),
        found("other_db")
    );
    assert_eq!(
        resolve_in("SELECT * FROM users", &[&catalog], Some("other_db")),
        unknown(&["users"])
    );
}

#[test]
fn tables_that_are_nowhere_together_are_unknown() {
    let catalog = two_databases();

    assert_eq!(
        resolve_in("SELECT * FROM users JOIN nothing", &[&catalog], None),
        unknown(&["nothing"])
    );
    assert_eq!(
        resolve_in("SELECT * FROM users JOIN invoices", &[&catalog], None),
        unknown(&["users", "invoices"])
    );
    assert_eq!(
        resolve_in("SELECT * FROM other_db.users JOIN users", &[&catalog], None),
        unknown(&["other_db.users"])
    );
}

#[test]
fn full_names_need_no_database() {
    let catalog = two_databases();
    let sql = "SELECT * FROM app_db.users JOIN other_db.invoices";

    assert_eq!(resolve_in(sql, &[&catalog], None), Resolved::Database(None));
    assert_eq!(
        resolve_in("SELECT 1", &[&catalog], None),
        Resolved::Database(None)
    );
}

#[test]
fn system_databases_are_never_guessed() {
    let catalog = two_databases();

    assert_eq!(
        resolve_in("SELECT * FROM user", &[&catalog], None),
        unknown(&["user"])
    );
    assert_eq!(
        resolve_in("SELECT * FROM invoices", &[&catalog], None),
        found("other_db")
    );
}

#[test]
fn different_logins_see_parts_of_one_database() {
    let first = catalog(vec![database("app_db", vec![table("users", "id")])]);
    let second = catalog(vec![database("app_db", vec![table("orders", "id")])]);

    assert_eq!(
        resolve_in("SELECT * FROM users JOIN orders", &[&first, &second], None),
        found("app_db")
    );
}

#[test]
fn case_matters_only_when_the_server_says_so() {
    let mut catalog = two_databases();
    assert_eq!(
        resolve_in("SELECT * FROM USERS", &[&catalog], None),
        unknown(&["USERS"])
    );

    catalog.table_names = TableNames::CaseInsensitive;
    assert_eq!(
        resolve_in("SELECT * FROM USERS", &[&catalog], None),
        found("app_db")
    );
}

#[test]
fn names_from_with_are_not_looked_up() {
    let catalog = two_databases();
    let sql = "WITH recent AS (SELECT * FROM users) SELECT * FROM recent";

    assert_eq!(resolve_in(sql, &[&catalog], None), found("app_db"));
}
