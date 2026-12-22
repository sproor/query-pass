//! Passwords in the keyring of the desktop, through the Secret Service.

use keyring::{Entry, Error};
use query_pass_domain::{
    ports::{SecretError, SecretStore},
    profile::{ProfileId, Secret},
};

const SERVICE: &str = "query-pass";

#[derive(Debug, Clone, Copy, Default)]
pub struct Keyring;

impl SecretStore for Keyring {
    async fn password(&self, id: &ProfileId) -> Result<Option<Secret>, SecretError> {
        let found = with_entry("read", id, |entry| match entry.get_password() {
            Err(Error::NoEntry) => Ok(None),
            result => result.map(Some),
        });
        Ok(found.await?.map(Secret::new))
    }

    async fn save_password(&self, id: &ProfileId, password: &Secret) -> Result<(), SecretError> {
        let password = password.clone();
        with_entry("save", id, move |entry| {
            entry.set_password(password.reveal())
        })
        .await
    }

    async fn delete_password(&self, id: &ProfileId) -> Result<(), SecretError> {
        with_entry("delete", id, |entry| match entry.delete_credential() {
            Err(Error::NoEntry) => Ok(()),
            result => result,
        })
        .await
    }
}

/// The keyring may ask the user to unlock it, so the call waits on a thread of its own.
async fn with_entry<T: Send + 'static>(
    operation: &'static str,
    id: &ProfileId,
    work: impl FnOnce(&Entry) -> Result<T, Error> + Send + 'static,
) -> Result<T, SecretError> {
    tracing::debug!(operation, connection = %id, "keyring");
    let id = id.0.clone();
    let done = tokio::task::spawn_blocking(move || work(&Entry::new(SERVICE, &id)?));
    match done.await {
        Ok(result) => result.map_err(|error| explain(&error)),
        Err(_) => Err(SecretError::Failed("the call was interrupted".to_owned())),
    }
}

/// Some errors of the keyring carry the password, so only known texts leave this function.
fn explain(error: &Error) -> SecretError {
    match error {
        Error::NoStorageAccess(_) => SecretError::Locked,
        Error::NoDefaultStore => SecretError::Missing,
        Error::PlatformFailure(reason) => SecretError::Failed(reason.to_string()),
        Error::BadEncoding(_) | Error::BadDataFormat(..) => {
            SecretError::Failed("the saved password is damaged, enter it again".to_owned())
        }
        Error::Ambiguous(_) => {
            SecretError::Failed("it has several passwords for this connection".to_owned())
        }
        _ => SecretError::Failed("unexpected answer".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_never_shows_the_password() {
        let password = b"sample-password".to_vec();
        for error in [
            Error::BadEncoding(password.clone()),
            Error::BadDataFormat(password, "sample-password".into()),
        ] {
            let explained = explain(&error);
            assert!(!format!("{explained} {explained:?}").contains("sample"));
        }
    }

    #[test]
    fn a_locked_and_a_missing_keyring_are_told_apart() {
        let locked = explain(&Error::NoStorageAccess("locked".into()));

        assert_eq!(locked, SecretError::Locked);
        assert_eq!(explain(&Error::NoDefaultStore), SecretError::Missing);
    }

    #[tokio::test]
    #[ignore = "writes a sample entry to the real keyring and deletes it"]
    async fn the_real_keyring_keeps_a_password() {
        let id = ProfileId(format!("query-pass-test-{}", std::process::id()));
        let password = Secret::new("sample-password".to_owned());

        let saved = Keyring.save_password(&id, &password).await;
        let read = Keyring.password(&id).await;
        let deleted = Keyring.delete_password(&id).await;

        assert_eq!((saved, read, deleted), (Ok(()), Ok(Some(password)), Ok(())));
        assert_eq!(Keyring.password(&id).await, Ok(None));
        assert_eq!(Keyring.delete_password(&id).await, Ok(()));
    }
}
