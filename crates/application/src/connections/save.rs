use query_pass_domain::{
    ports::{
        CatalogStore, ConnectError, ConnectionStore, RightsReader, SecretError, SecretStore,
        StoreError,
    },
    profile::{Connection, ConnectionError, ConnectionSettings, Secret},
    schema::Catalog,
};

use super::Connections;

#[derive(Debug, Clone)]
pub struct SaveRequest {
    /// With the id of an existing connection this is a change of it.
    pub settings: ConnectionSettings,
    /// `None` keeps the password that is already saved.
    pub password: Option<Secret>,
    /// The user has seen that the check failed and wants to save anyway.
    pub without_check: bool,
}

/// `None` if the connection was saved without a check.
pub type Saved = Option<Catalog>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SaveError {
    #[error(transparent)]
    Invalid(#[from] ConnectionError),
    #[error("enter the password")]
    NoPassword,
    /// Nothing was saved.
    #[error(transparent)]
    CheckFailed(ConnectError),
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl<S, K, R, T> Connections<S, K, R, T>
where
    S: ConnectionStore + CatalogStore + Sync,
    K: SecretStore + Sync,
    R: RightsReader + Sync,
    T: Sync,
{
    /// Checks the connection and saves it. Nothing is saved when the check fails.
    pub async fn save(&self, request: SaveRequest) -> Result<Saved, SaveError> {
        let connection = Connection::new(request.settings)?;
        let id = connection.id();
        let old_password = self.secrets.password(id).await?;
        let password = request.password.as_ref().or(old_password.as_ref());
        let password = password.ok_or(SaveError::NoPassword)?;

        let catalog = if request.without_check {
            None
        } else {
            let read = self.rights.read_rights(&connection, password).await;
            Some(read.map_err(SaveError::CheckFailed)?)
        };

        if let Some(password) = &request.password {
            self.secrets.save_password(id, password).await?;
        }
        if let Err(error) = self.store.save_connection(&connection).await {
            if request.password.is_some() {
                self.restore_password(&connection, old_password).await;
            }
            return Err(error.into());
        }
        match &catalog {
            Some(catalog) => self.store.save_catalog(id, catalog).await?,
            // What is remembered may belong to another server or login.
            None => self.store.forget_catalog(id).await?,
        }
        tracing::info!(connection = %id, checked = catalog.is_some(), "connection saved");
        Ok(catalog)
    }

    /// A password without its connection would stay in the keyring forever.
    async fn restore_password(&self, connection: &Connection, old: Option<Secret>) {
        let id = connection.id();
        let restored = match old {
            Some(old) => self.secrets.save_password(id, &old).await,
            None => self.secrets.delete_password(id).await,
        };
        if let Err(error) = restored {
            tracing::error!(connection = %id, %error, "the password was not put back");
        }
    }
}
