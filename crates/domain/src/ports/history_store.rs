use crate::history::{HistoryEntry, SavedEntry};

use super::StoreError;

pub trait HistoryStore {
    fn add_to_history(
        &self,
        entry: &HistoryEntry,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// The newest entries whose SQL contains `text`, older than the entry `before`.
    fn history(
        &self,
        text: &str,
        before: Option<i64>,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<SavedEntry>, StoreError>> + Send;
}
