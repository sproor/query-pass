use serde::{Deserialize, Serialize};

/// From an agent to the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u32,
    /// Chosen by the sender. It means nothing on any other connection.
    pub id: u64,
    pub body: RequestBody,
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
    pub version: u32,
    /// `None` if the id of the request could not be read.
    pub id: Option<u64>,
    pub body: ReplyBody,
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
    #[error("query-pass and query-pass-mcp have different versions. Restart both.")]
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
