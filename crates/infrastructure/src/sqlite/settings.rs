use query_pass_domain::{
    history::EditorTabs,
    masking::Rules,
    ports::{SettingsStore, StoreError},
    statement::without_passwords,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use super::{Failure, Storage};

const MASKING: &str = "masking";
const TABS: &str = "tabs";

impl SettingsStore for Storage {
    async fn masking_rules(&self) -> Result<Rules, StoreError> {
        self.run("read the masking rules", |database| load(database, MASKING))
            .await
    }

    async fn save_masking_rules(&self, rules: &Rules) -> Result<(), StoreError> {
        let rules = rules.clone();
        self.run("save the masking rules", move |database| {
            save(database, MASKING, &rules)
        })
        .await
    }

    async fn editor_tabs(&self) -> Result<EditorTabs, StoreError> {
        self.run("read the editor tabs", |database| load(database, TABS))
            .await
    }

    async fn save_editor_tabs(&self, tabs: &EditorTabs) -> Result<(), StoreError> {
        let mut tabs = tabs.clone();
        for tab in &mut tabs.tabs {
            if let Some(text) = without_passwords(&tab.text) {
                tab.text = text;
            }
        }
        self.run("save the editor tabs", move |database| {
            save(database, TABS, &tabs)
        })
        .await
    }
}

fn load<T: Default + DeserializeOwned>(database: &Connection, name: &str) -> Result<T, Failure> {
    let sql = "SELECT value FROM settings WHERE name = ?1";
    let value: Option<String> = database
        .query_row(sql, [name], |row| row.get(0))
        .optional()?;
    match value {
        Some(value) => Ok(serde_json::from_str(&value)?),
        None => Ok(T::default()),
    }
}

fn save(database: &Connection, name: &str, value: &impl Serialize) -> Result<(), Failure> {
    database.execute(
        "INSERT INTO settings (name, value) VALUES (?1, ?2)
         ON CONFLICT (name) DO UPDATE SET value = excluded.value",
        params![name, serde_json::to_string(value)?],
    )?;
    Ok(())
}
