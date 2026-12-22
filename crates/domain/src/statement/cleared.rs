use crate::profile::{Connection, Environment, Profile};

use super::CheckedRead;

/// What the user sees before an agent's statement runs on a production server. It holds the exact
/// connection and statement that an approval clears.
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    connection: Connection,
    server_uuid: String,
    statement: CheckedRead,
}

impl ApprovalRequest {
    pub fn new(profile: &Profile, statement: CheckedRead) -> Self {
        Self {
            connection: profile.connection.clone(),
            server_uuid: profile.catalog.server.uuid.clone(),
            statement,
        }
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn statement(&self) -> &CheckedRead {
        &self.statement
    }
}

/// The user's answer to an [`ApprovalRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    Approved,
    Refused,
    /// No answer in time.
    Expired,
    /// The question could not be shown.
    NotAsked,
    /// So many questions wait already that this one was not shown.
    TooMany,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClearanceError {
    #[error("this server needs the user's approval")]
    ApprovalRequired,
    #[error("the user has refused this query: do not repeat it")]
    RefusedByUser,
    #[error("the user did not answer in time")]
    NoAnswer,
    #[error("the user could not be asked, because the approval window did not open")]
    NotAsked,
    #[error("too many queries wait for the user already")]
    TooManyWaiting,
}

/// A read that may be sent to a server on behalf of an agent.
///
/// The fields are private, so a production statement cannot get here without a decision.
#[derive(Debug)]
pub struct ClearedRead {
    connection: Connection,
    server_uuid: String,
    statement: CheckedRead,
}

impl ClearedRead {
    /// `Local` runs without approval. Every other environment is refused here.
    pub fn local(profile: &Profile, statement: CheckedRead) -> Result<Self, ClearanceError> {
        if profile.connection.environment() != Environment::Local {
            return Err(ClearanceError::ApprovalRequired);
        }
        let ApprovalRequest {
            connection,
            server_uuid,
            statement,
        } = ApprovalRequest::new(profile, statement);
        Ok(Self {
            connection,
            server_uuid,
            statement,
        })
    }

    pub fn after_approval(
        request: ApprovalRequest,
        approval: Approval,
    ) -> Result<Self, ClearanceError> {
        match approval {
            Approval::Approved => Ok(Self {
                connection: request.connection,
                server_uuid: request.server_uuid,
                statement: request.statement,
            }),
            Approval::Refused => Err(ClearanceError::RefusedByUser),
            Approval::Expired => Err(ClearanceError::NoAnswer),
            Approval::NotAsked => Err(ClearanceError::NotAsked),
            Approval::TooMany => Err(ClearanceError::TooManyWaiting),
        }
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// The server that was there at the last check of the rights.
    pub fn server_uuid(&self) -> &str {
        &self.server_uuid
    }

    pub fn sql(&self) -> &str {
        self.statement.statement().sql()
    }

    /// The one that names without a database belong to.
    pub fn database(&self) -> Option<&str> {
        self.statement.database()
    }
}
