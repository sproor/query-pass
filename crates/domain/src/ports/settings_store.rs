use crate::{history::EditorTabs, masking::Rules};

use super::StoreError;

/// Everything that was never saved has its default value.
pub trait SettingsStore {
    fn masking_rules(&self) -> impl Future<Output = Result<Rules, StoreError>> + Send;

    fn save_masking_rules(
        &self,
        rules: &Rules,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    fn editor_tabs(&self) -> impl Future<Output = Result<EditorTabs, StoreError>> + Send;

    fn save_editor_tabs(
        &self,
        tabs: &EditorTabs,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
}
