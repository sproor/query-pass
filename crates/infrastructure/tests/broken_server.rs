//! A server that answers like no real MySQL does. The check of it must end with an error.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

use query_pass_domain::{
    ports::{ConnectError, RightsReader},
    profile::{Connection, ConnectionSettings, Environment, ProfileId, Secret, Tls},
};
use query_pass_infrastructure::{mysql::MySql, ssh::SshTunnels};
use tokio::time::timeout;

const OK: &[u8] = &[0, 0, 0, 2, 0, 0, 0];
const END: &[u8] = &[0xfe, 0, 0, 2, 0];

#[derive(Debug, Clone, Copy)]
enum Fault {
    /// The version is `NULL`.
    Null,
    /// The rows with the columns never end.
    Endless,
    /// The greeting ends after so many bytes.
    ShortGreeting(usize),
    /// Every row ends after so many bytes.
    ShortRow(usize),
}

struct Peer {
    stream: TcpStream,
    number: u8,
    fault: Fault,
}

impl Peer {
    fn send(&mut self, packet: &[u8]) -> std::io::Result<()> {
        let length = u32::try_from(packet.len()).unwrap().to_le_bytes();
        let head = [length[0], length[1], length[2], self.number];
        self.number = self.number.wrapping_add(1);
        self.stream.write_all(&[&head, packet].concat())
    }

    fn receive(&mut self) -> std::io::Result<Vec<u8>> {
        let mut head = [0; 4];
        self.stream.read_exact(&mut head)?;
        self.number = head[3].wrapping_add(1);
        let length = u32::from_le_bytes([head[0], head[1], head[2], 0]);
        let mut packet = vec![0; length as usize];
        self.stream.read_exact(&mut packet)?;
        Ok(packet)
    }

    fn greet(&mut self) -> std::io::Result<()> {
        let greeting = [
            b"\x0a8.0.0\0\x07\0\0\0abcdefgh\0".as_slice(),
            b"\x89\xa2\x2d\x02\0\x08\0\x15",
            &[0; 10],
            b"ijklmnopqrst\0mysql_native_password\0",
        ]
        .concat();
        let length = match self.fault {
            Fault::ShortGreeting(length) => length.min(greeting.len()),
            _ => greeting.len(),
        };
        self.send(&greeting[..length])?;
        self.receive()?;
        self.send(OK)
    }

    /// `None` is `NULL`.
    fn row(&mut self, values: &[Option<&[u8]>]) -> std::io::Result<()> {
        let mut packet = Vec::new();
        for value in values {
            match value {
                None => packet.push(0xfb),
                Some(value) => {
                    packet.push(0xfd);
                    let length = u32::try_from(value.len()).unwrap().to_le_bytes();
                    packet.extend_from_slice(&length[..3]);
                    packet.extend_from_slice(value);
                }
            }
        }
        if let Fault::ShortRow(length) = self.fault {
            packet.truncate(length);
        }
        self.send(&packet)
    }

    fn columns(&mut self, count: u8) -> std::io::Result<()> {
        self.send(&[count])?;
        for _ in 0..count {
            let text = b"\x03def\0\0\0\x01x\0\x0c\x2d\0\0\x04\0\0\xfd\0\0\0\0\0";
            self.send(text)?;
        }
        self.send(END)
    }

    fn answer(&mut self, sql: &str) -> std::io::Result<()> {
        if !sql.starts_with("SELECT") && !sql.starts_with("SHOW") {
            return self.send(OK);
        }
        if sql.contains("@@version") {
            self.columns(5)?;
            let version = (!matches!(self.fault, Fault::Null)).then_some(b"8.0.0".as_slice());
            self.row(&[version, Some(b"h"), Some(b"u"), Some(b"0"), Some(b"0")])?;
        } else if sql.contains("information_schema.COLUMNS") {
            self.columns(9)?;
            let long = vec![b'x'; 1_000_000];
            while matches!(self.fault, Fault::Endless) {
                self.row(&[Some(long.as_slice()); 9])?;
            }
        } else {
            // The driver asks for numbers while it connects.
            let is_number = sql.contains("max_allowed_packet") || sql.contains("timeout");
            let value: &[u8] = if is_number { b"16777216" } else { b"" };
            self.columns(1)?;
            self.row(&[Some(value)])?;
        }
        self.send(END)
    }

    fn serve(&mut self) -> std::io::Result<()> {
        self.greet()?;
        loop {
            let packet = self.receive()?;
            match packet.first() {
                Some(3) => self.answer(&String::from_utf8_lossy(&packet[1..]))?,
                // A prepared statement without values and without columns.
                Some(0x16) => {
                    let count = packet.iter().filter(|byte| **byte == b'?').count();
                    let count = u8::try_from(count).unwrap();
                    self.send(&[0, 1, 0, 0, 0, 0, 0, count, 0, 0, 0, 0])?;
                    if count > 0 {
                        for _ in 0..count {
                            self.send(b"\x03def\0\0\0\x01x\0\x0c\x2d\0\0\x04\0\0\xfd\0\0\0\0\0")?;
                        }
                        self.send(END)?;
                    }
                }
                Some(1) | None => return Ok(()),
                Some(0x19) => {}
                Some(_) => self.send(OK)?,
            }
        }
    }
}

fn start(fault: Fault) -> Connection {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let mut peer = Peer {
                stream,
                number: 0,
                fault,
            };
            // It ends when the app has closed the connection.
            thread::spawn(move || peer.serve());
        }
    });
    Connection::new(ConnectionSettings {
        id: ProfileId("broken".to_owned()),
        name: "Broken".to_owned(),
        environment: Environment::Prod,
        host: "127.0.0.1".to_owned(),
        port,
        user: "app_user".to_owned(),
        tunnel: None,
        tls: Tls::Off,
        available_to_agents: false,
    })
    .unwrap()
}

async fn check(fault: Fault) -> ConnectError {
    let connection = start(fault);
    let mysql = MySql::new(SshTunnels::default());
    let password = Secret::new("sample-password".to_owned());
    let checked = mysql.read_rights(&connection, &password);
    let checked = timeout(Duration::from_secs(40), checked).await;
    checked
        .expect("no end")
        .expect_err("a broken server passed")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_value_is_an_error() {
    let error = check(Fault::Null).await;
    assert!(error.to_string().contains("unexpected answer"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_without_an_end_are_not_collected() {
    let error = check(Fault::Endless).await;
    assert!(error.to_string().contains("too much"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_that_end_too_early_are_errors() {
    for length in 0..70 {
        check(Fault::ShortGreeting(length)).await;
    }
    for length in 0..12 {
        check(Fault::ShortRow(length)).await;
    }
}
