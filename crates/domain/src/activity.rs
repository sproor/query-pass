//! What agents have asked and what they got. Kept on this computer for the user.

use serde::{Deserialize, Serialize};

use crate::profile::Environment;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId(pub i64);

/// One running agent. The app gives the number, so unlike the name it cannot be made up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AgentId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Question {
    Query {
        sql: String,
    },
    ListTables {
        database: Option<String>,
    },
    DescribeTable {
        database: Option<String>,
        table: String,
    },
}

/// Written before anything else happens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEntry {
    /// Milliseconds since 1970.
    pub at: i64,
    /// What the agent calls itself.
    pub agent: String,
    pub environment: Environment,
    pub question: Question,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOutcome {
    Answered,
    /// By the rules of the app.
    Refused,
    RefusedByUser,
    /// Nobody answered in time.
    Expired,
    /// The agent has given up.
    Cancelled,
    /// The server did not run it to its end.
    Failed,
}

/// Written before the agent gets its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub took_ms: i64,
    pub outcome: AgentOutcome,
    /// The name of the connection, if one was chosen.
    pub connection: Option<String>,
    pub rows: Option<usize>,
    /// Masking was switched off, so the answer holds real values.
    pub is_unmasked: bool,
    /// More about it for the user. The agent does not get it.
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedActivity {
    pub id: EntryId,
    pub entry: NewEntry,
    /// `None` if the app ended in between, or if the agent still waits.
    pub completion: Option<Completion>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActivityFilter {
    pub environment: Option<Environment>,
    pub outcome: Option<OutcomeFilter>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeFilter {
    Unfinished,
    Ended(AgentOutcome),
}
