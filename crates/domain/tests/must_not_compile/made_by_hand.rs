use query_pass_domain::{
    profile::Connection,
    statement::{CheckedRead, ClearedRead},
};

fn clear(connection: Connection, statement: CheckedRead) -> ClearedRead {
    ClearedRead {
        connection,
        server_uuid: String::new(),
        statement,
    }
}

fn main() {}
