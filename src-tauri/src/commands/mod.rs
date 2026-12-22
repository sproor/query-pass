//! What the windows can ask for. Each command converts its arguments and calls one use case.

pub mod activity;
pub mod approval;
pub mod connections;
pub mod editor;
pub mod export;
pub mod history;
pub mod masking;
pub mod query;

use std::fmt;

use serde::Serialize;

/// An error for the UI: a text to show, and a kind when the UI offers something to do about it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandError {
    pub kind: ErrorKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    /// The server could not be checked. The connection can be saved without it.
    CheckFailed,
    Other,
}

impl CommandError {
    fn other(error: impl fmt::Display) -> Self {
        Self {
            kind: ErrorKind::Other,
            message: error.to_string(),
        }
    }
}
