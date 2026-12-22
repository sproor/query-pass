use rusqlite::Connection;

use super::OpenError;

/// Never change a migration that was released. Add a new one.
const MIGRATIONS: [&str; 2] = [
    include_str!("migrations/0001_init.sql"),
    include_str!("migrations/0002_activity_log.sql"),
];

/// Brings the file to the current version, which is the number of migrations.
pub(super) fn migrate(connection: &mut Connection) -> Result<(), OpenError> {
    let version: usize = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > MIGRATIONS.len() {
        return Err(OpenError::NewerVersion);
    }

    for (index, migration) in MIGRATIONS.iter().enumerate().skip(version) {
        let next = index + 1;
        let transaction = connection.transaction()?;
        transaction.execute_batch(migration)?;
        transaction.pragma_update(None, "user_version", next)?;
        transaction.commit()?;
        tracing::info!(version = next, "local storage updated");
    }
    Ok(())
}
