use crate::profile::{ProfileId, Secret};

/// Passwords of connections, kept by the desktop.
pub trait SecretStore {
    /// `None` if there is no password for this connection.
    fn password(
        &self,
        id: &ProfileId,
    ) -> impl Future<Output = Result<Option<Secret>, SecretError>> + Send;

    fn save_password(
        &self,
        id: &ProfileId,
        password: &Secret,
    ) -> impl Future<Output = Result<(), SecretError>> + Send;

    /// Does nothing if there is no password.
    fn delete_password(
        &self,
        id: &ProfileId,
    ) -> impl Future<Output = Result<(), SecretError>> + Send;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    #[error("the keyring is locked: unlock it and try again")]
    Locked,
    #[error("no keyring was found: query-pass needs one that offers the Secret Service")]
    Missing,
    #[error("the keyring failed: {0}")]
    Failed(String),
}
