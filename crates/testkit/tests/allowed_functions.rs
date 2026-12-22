//! Every function an agent may call is built into the server. A name the server does not know
//! would call a stored function instead.

use query_pass_domain::statement::{ALLOWED_FUNCTIONS, INTRODUCERS};
use query_pass_testkit::MySql;

const FUNCTION_DOES_NOT_EXIST: &str = "ERROR 1305";
const EXECUTE_DENIED: &str = "ERROR 1370";

#[test]
fn every_allowed_function_is_built_in() {
    let server = MySql::start().unwrap();

    let stored = |name: &str| {
        let answer = server.run_as_root(&format!("USE app_db; SELECT {name}();"));
        answer.is_err_and(|error| {
            let error = error.to_string();
            error.contains(FUNCTION_DOES_NOT_EXIST) || error.contains(EXECUTE_DENIED)
        })
    };

    assert!(stored("no_such_function"));
    let unknown: Vec<_> = ALLOWED_FUNCTIONS
        .iter()
        .filter(|name| stored(name))
        .collect();
    assert!(unknown.is_empty(), "{unknown:?}");
}

/// MySQL reads any other name in front of a text as a column.
#[test]
fn every_introducer_is_a_character_set() {
    let server = MySql::start().unwrap();
    let is_known = |name: &str| server.run_as_root(&format!("SELECT {name}'aaaa'")).is_ok();

    assert!(!is_known("_no_such_set"));
    let unknown: Vec<_> = INTRODUCERS.iter().filter(|name| !is_known(name)).collect();
    assert!(unknown.is_empty(), "{unknown:?}");
}
