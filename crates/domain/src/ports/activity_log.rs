use crate::activity::{ActivityFilter, Completion, EntryId, NewEntry, SavedActivity};

use super::StoreError;

pub trait ActivityLog {
    fn open_entry(
        &self,
        entry: &NewEntry,
    ) -> impl Future<Output = Result<EntryId, StoreError>> + Send;

    /// `answer` is exactly what the agent gets. Fails if there is no such open entry.
    fn complete_entry(
        &self,
        id: EntryId,
        completion: &Completion,
        answer: &str,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// The newest entries first, older than `before`.
    fn entries(
        &self,
        filter: ActivityFilter,
        before: Option<EntryId>,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<SavedActivity>, StoreError>> + Send;

    /// `None` if the entry is gone or not completed.
    fn answer(
        &self,
        id: EntryId,
    ) -> impl Future<Output = Result<Option<String>, StoreError>> + Send;

    /// Returns how many entries were deleted.
    fn delete_entries_before(
        &self,
        at: i64,
    ) -> impl Future<Output = Result<usize, StoreError>> + Send;
}
