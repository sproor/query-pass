//! The user's own queries, without their results, and the tabs of the editor.

use serde::{Deserialize, Serialize};

use crate::profile::{Environment, ProfileId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// Milliseconds since 1970.
    pub at: i64,
    pub profile: ProfileId,
    /// The name at that time. The connection may be renamed or deleted later.
    pub profile_name: String,
    /// `None` for entries of the first versions.
    pub environment: Option<Environment>,
    pub sql: String,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    Failed(String),
    Cancelled,
    /// The connection was lost before the server answered.
    Unknown,
}

/// A saved entry. Newer entries have larger ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedEntry {
    pub id: i64,
    pub entry: HistoryEntry,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorTabs {
    pub tabs: Vec<EditorTab>,
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorTab {
    pub title: String,
    pub text: String,
}
