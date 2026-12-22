//! The exact form of the messages, and what happens to lines that are none.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use query_pass_ipc::{
    Broken, Call, Environment, Lines, Reply, ReplyBody, Request, RequestBody, TooLong, VERSION,
    WireError, encode, read_reply, read_request,
};

fn line(message: &impl serde::Serialize) -> String {
    String::from_utf8(encode(message).unwrap()).unwrap()
}

/// Puts the current version into a line that is written with `1` to keep it short.
fn versioned(line: &str) -> String {
    line.replacen(r#""version":1"#, &format!(r#""version":"{VERSION}""#), 1)
}

fn request(body: RequestBody) -> Request {
    Request::new(7, body)
}

/// Everything an agent can say to the app. The `match` stops compiling when a message is added,
/// so somebody has to decide that agents may send it.
#[test]
fn agents_can_ask_for_exactly_this() {
    let agent = || "sample agent".to_owned();
    let all = [
        RequestBody::Call(Call::Query {
            agent: agent(),
            environment: Environment::Prod,
            sql: "SELECT 1".to_owned(),
        }),
        RequestBody::Call(Call::ListTables {
            agent: agent(),
            environment: Environment::Local,
            database: None,
        }),
        RequestBody::Call(Call::DescribeTable {
            agent: agent(),
            environment: Environment::Local,
            database: "app_db".to_owned(),
            table: "users".to_owned(),
        }),
        RequestBody::Cancel,
    ];
    let expected = [
        r#"{"version":1,"id":7,"body":{"call":{"tool":"query","agent":"sample agent","environment":"prod","sql":"SELECT 1"}}}"#,
        r#"{"version":1,"id":7,"body":{"call":{"tool":"list_tables","agent":"sample agent","environment":"local","database":null}}}"#,
        r#"{"version":1,"id":7,"body":{"call":{"tool":"describe_table","agent":"sample agent","environment":"local","database":"app_db","table":"users"}}}"#,
        r#"{"version":1,"id":7,"body":"cancel"}"#,
    ];

    for (body, expected) in all.into_iter().zip(expected) {
        match &body {
            RequestBody::Call(
                Call::Query { .. } | Call::ListTables { .. } | Call::DescribeTable { .. },
            )
            | RequestBody::Cancel => {}
        }
        let request = request(body);
        let expected = versioned(expected);
        assert_eq!(line(&request), format!("{expected}\n"));
        assert_eq!(read_request(expected.as_bytes()), Ok(request));
    }
}

#[test]
fn replies_have_exactly_this_form() {
    let reply = |id, body| Reply::new(id, body);
    let answer = ReplyBody::Answer {
        text: "two\nlines".to_owned(),
        is_refusal: false,
    };
    for (reply, expected) in [
        (
            reply(Some(7), answer),
            r#"{"version":1,"id":7,"body":{"answer":{"text":"two\nlines","is_refusal":false}}}"#,
        ),
        (
            reply(None, ReplyBody::Error(WireError::Unreadable)),
            r#"{"version":1,"id":null,"body":{"error":"unreadable"}}"#,
        ),
    ] {
        let expected = versioned(expected);
        assert_eq!(line(&reply), format!("{expected}\n"));
        assert_eq!(read_reply(expected.as_bytes()), Ok(reply));
    }
}

#[test]
fn a_line_that_is_no_message_says_why() {
    use WireError::{Unreadable, Version};
    for (text, id, reason) in [
        ("", None, Unreadable),
        ("SELECT 1", None, Unreadable),
        ("[]", None, Unreadable),
        ("{}", None, Unreadable),
        (r#"{"id":7}"#, Some(7), Unreadable),
        (r#"{"version":1,"id":-7,"body":"cancel"}"#, None, Unreadable),
        (
            r#"{"version":1,"id":7,"body":"approve"}"#,
            Some(7),
            Unreadable,
        ),
        (
            r#"{"version":1,"id":7,"body":{"unmask":{}}}"#,
            Some(7),
            Unreadable,
        ),
        // An unknown field could be something that the sender relies on.
        (
            r#"{"version":1,"id":7,"body":"cancel","approved":true}"#,
            Some(7),
            Unreadable,
        ),
        (
            r#"{"version":1,"id":7,"body":{"call":{"tool":"query","agent":"a","environment":"local","sql":"SELECT 1","approved":true}}}"#,
            Some(7),
            Unreadable,
        ),
        // Neither the environment nor its spelling is guessed.
        (
            r#"{"version":1,"id":7,"body":{"call":{"tool":"query","agent":"a","sql":"SELECT 1"}}}"#,
            Some(7),
            Unreadable,
        ),
        (
            r#"{"version":1,"id":7,"body":{"call":{"tool":"query","agent":"a","environment":"Prod","sql":"SELECT 1"}}}"#,
            Some(7),
            Unreadable,
        ),
        (r#"{"version":2,"id":7,"new_form":[]}"#, Some(7), Version),
        // After an update of the package one of the two programs can be the old one.
        (
            r#"{"version":"0.0.1","id":7,"body":"cancel"}"#,
            Some(7),
            Version,
        ),
    ] {
        assert_eq!(
            read_request(versioned(text).as_bytes()),
            Err(Broken { id, reason }),
            "{text}"
        );
    }
    let not_utf8 = [b"{\"version\":1,\"id\":7,\"body\":\"", &[0xff][..], b"\"}"].concat();
    assert!(read_request(&not_utf8).is_err());
    let deep = "[".repeat(100_000);
    assert!(read_request(deep.as_bytes()).is_err());
}

#[test]
fn lines_are_found_however_the_bytes_arrive() {
    let stream = b"one\n\ntwo\nthree";
    for size in 1..=stream.len() {
        let mut lines = Lines::new(10);
        let found: Vec<_> = stream
            .chunks(size)
            .flat_map(|part| lines.push(part))
            .collect();
        assert_eq!(
            found,
            [Ok(b"one".to_vec()), Ok(vec![]), Ok(b"two".to_vec())]
        );
        assert_eq!(lines.push(b"\n"), [Ok(b"three".to_vec())]);
    }
}

#[test]
fn a_line_above_the_limit_is_skipped_to_its_end() {
    let stream = b"12345\n123456\n1234567890123\nok\n";
    for size in 1..=stream.len() {
        let mut lines = Lines::new(5);
        let found: Vec<_> = stream
            .chunks(size)
            .flat_map(|part| lines.push(part))
            .collect();
        let expected = [
            Ok(b"12345".to_vec()),
            Err(TooLong),
            Err(TooLong),
            Ok(b"ok".to_vec()),
        ];
        assert_eq!(found, expected, "in parts of {size}");
    }
}
