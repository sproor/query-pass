//! Old entries of the activity log leave by themselves.

use std::time::{Duration, UNIX_EPOCH};

use query_pass_domain::ports::{ActivityLog, Clock, StoreError};

const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Deletes entries that are older than 30 days.
pub async fn expire<S: ActivityLog, C: Clock>(store: &S, clock: &C) -> Result<(), StoreError> {
    let now = clock.now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let limit = now.saturating_sub(KEPT).as_millis();
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let deleted = store.delete_entries_before(limit).await?;
    if deleted > 0 {
        tracing::info!(deleted, "old entries of the activity log deleted");
    }
    Ok(())
}
