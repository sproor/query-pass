use serde::{Deserialize, Serialize};

use crate::VERSION;

/// From an agent to the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: String,
    /// Chosen by the sender. It means nothing on any other connection.
    pub id: u64,
    pub body: RequestBody,
}

impl Request {
    pub fn new(id: u64, body: RequestBody) -> Self {
        Self {
            version: VERSION.to_owned(),
            id,
            body,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestBody {
    Call(Call),
    /// Nobody waits any more for the request with this id. It has no reply of its own.
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "tool", deny_unknown_fields)]
pub enum Call {
    Query {
        /// What the agent calls itself.
        agent: String,
        environment: Environment,
        sql: String,
    },
    ListTables {
        agent: String,
        environment: Environment,
        database: Option<String>,
    },
    DescribeTable {
        agent: String,
        environment: Environment,
        database: String,
        table: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    Prod,
    Local,
}

/// From the app to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub version: String,
    /// `None` if the id of the request could not be read.
    pub id: Option<u64>,
    pub body: ReplyBody,
}

impl Reply {
    pub fn new(id: Option<u64>, body: ReplyBody) -> Self {
        Self {
            version: VERSION.to_owned(),
            id,
            body,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyBody {
    Answer {
        text: String,
        /// The agent did not get what it wanted.
        is_refusal: bool,
    },
    /// The app has not looked at the request, and the activity log does not have it.
    Error(WireError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum WireError {
    #[error("The app could not read the request.")]
    Unreadable,
    #[error(
        "query-pass and query-pass-mcp have different versions, probably after an update. Ask the \
         user to quit query-pass from its tray icon and to restart this agent."
    )]
    Version,
    #[error("The request is longer than 1 MiB.")]
    TooLong,
    #[error("This id is already in use.")]
    IdInUse,
    #[error(
        "Too many requests at the same time, so this one was not looked at. Wait for the answers \
         to the others first."
    )]
    TooManyRequests,
    #[error("Too many agents are connected to query-pass.")]
    TooManyConnections,
}
