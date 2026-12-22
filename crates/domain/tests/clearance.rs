//! Nothing but an accepted, checked and cleared statement can be handed to the executor.

#[test]
fn neither_raw_sql_nor_an_unapproved_statement_compiles() {
    trybuild::TestCases::new().compile_fail("tests/must_not_compile/*.rs");
}
