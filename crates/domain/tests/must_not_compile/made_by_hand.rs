use query_pass_domain::{
    profile::Connection,
    statement::{CheckedRead, ClearedRead},
};

fn clear(connection: Connection, statement: CheckedRead) -> ClearedRead {
    ClearedRead {
        connection,
        statement,
        is_unasked: true,
    }
}

fn main() {}
