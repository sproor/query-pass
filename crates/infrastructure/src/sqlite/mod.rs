//! Everything the app remembers on this computer, in one SQLite file.

mod activity;
mod catalogs;
mod connections;
mod history;
mod migrations;
mod settings;

use std::{
    fs::{self, OpenOptions, Permissions},
    io,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use query_pass_domain::ports::StoreError;
use rusqlite::{Connection, functions::FunctionFlags};

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("the local storage was written by a newer version of query-pass, update the app")]
    NewerVersion,
    #[error("the local storage cannot be opened: {0}")]
    File(#[from] io::Error),
    #[error("the local storage cannot be opened: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("neither XDG_DATA_HOME nor HOME is set")]
    NoHome,
}

/// Why one operation failed.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    #[error("the saved data is damaged")]
    Damaged(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct Storage {
    connection: Arc<Mutex<Connection>>,
    /// The size of the file above which the oldest entries of the activity log are deleted.
    size_limit: i64,
}

const SIZE_LIMIT: i64 = 500 * 1024 * 1024;

/// `$XDG_DATA_HOME/query-pass`, or the usual place in the home directory.
pub fn data_dir() -> Result<PathBuf, OpenError> {
    let from = |name| {
        let path = std::env::var_os(name).map(PathBuf::from);
        path.filter(|path| path.is_absolute())
    };
    let data = from("XDG_DATA_HOME").or_else(|| Some(from("HOME")?.join(".local/share")));
    data.map(|data| data.join("query-pass"))
        .ok_or(OpenError::NoHome)
}

impl Storage {
    /// Opens the file in `dir`, or creates it. Only the current user can read either.
    pub fn open(dir: &Path) -> Result<Self, OpenError> {
        let opened = Self::open_file(dir);
        if let Err(error) = &opened {
            tracing::error!(%error, "local storage was not opened");
        }
        opened
    }

    fn open_file(dir: &Path) -> Result<Self, OpenError> {
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, Permissions::from_mode(0o700))?;
        let file = dir.join("query-pass.db");
        // Before SQLite touches it, because its own files take the mode of this one.
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&file)?;
        fs::set_permissions(&file, Permissions::from_mode(0o600))?;

        let mut connection = Connection::open(&file)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        // Deleted answers can hold personal data, so they are overwritten.
        connection.pragma_update(None, "secure_delete", true)?;
        // The `lower` of SQLite knows only the letters of ASCII.
        let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
        connection.create_scalar_function("lower_text", 1, flags, |context| {
            Ok(context.get::<String>(0)?.to_lowercase())
        })?;
        migrations::migrate(&mut connection)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            size_limit: SIZE_LIMIT,
        })
    }

    /// Runs `work` in one transaction, away from the threads that must not wait.
    async fn run<T: Send + 'static>(
        &self,
        operation: &'static str,
        work: impl FnOnce(&Connection) -> Result<T, Failure> + Send + 'static,
    ) -> Result<T, StoreError> {
        let connection = Arc::clone(&self.connection);
        let done = tokio::task::spawn_blocking(move || {
            // A panic in the middle of a transaction has rolled it back.
            let mut connection = connection.lock().unwrap_or_else(PoisonError::into_inner);
            let transaction = connection.transaction()?;
            let result = work(&transaction)?;
            transaction.commit()?;
            Ok::<_, Failure>(result)
        });
        let reason = match done.await {
            Ok(Ok(result)) => return Ok(result),
            Ok(Err(failure)) => failure.to_string(),
            Err(_) => "the operation was interrupted".to_owned(),
        };
        tracing::error!(operation, reason, "local storage failed");
        Err(StoreError { operation, reason })
    }
}

#[cfg(test)]
mod tests;
