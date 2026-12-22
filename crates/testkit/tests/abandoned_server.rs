//! A run that is killed cannot stop its server, so the next run has to.

use std::{
    io::{BufRead, BufReader},
    net::TcpStream,
    process::{Command, Stdio},
};

use query_pass_testkit::MySql;

const CHILD_VARIABLE: &str = "QUERY_PASS_TEST_ABANDON";

/// Not a check of its own: the test below runs it in a second process and kills it.
#[test]
fn child_that_never_stops_its_server() {
    if std::env::var_os(CHILD_VARIABLE).is_none() {
        return;
    }
    let server = MySql::start().unwrap();
    println!("\nport={}", server.port());
    loop {
        std::thread::park();
    }
}

#[test]
fn a_server_left_by_a_killed_run_is_stopped_by_the_next_one() {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "child_that_never_stops_its_server",
            "--nocapture",
        ])
        .env(CHILD_VARIABLE, "1")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let port: u16 = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .find_map(|line| line.unwrap().strip_prefix("port=")?.parse().ok())
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());

    let _next = MySql::start().unwrap();

    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
}
