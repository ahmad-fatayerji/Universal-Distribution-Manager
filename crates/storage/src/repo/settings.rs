//! Settings, one versioned JSON object. An older app must not destroy what a
//! newer one wrote, and one unreadable value must not cost the others.

use rusqlite::{Connection, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use udm_core::{Error, ErrorKind, Result};

use super::{execute, optional};
use crate::Database;

const SETTINGS_VERSION: u32 = 1;
const MAX_SETTINGS_BYTES: usize = 1 << 20;

fn stored(connection: &Connection) -> Result<Map<String, Value>> {
    let text: Option<String> = optional(connection, "SELECT json FROM settings WHERE id = 1", [], |r| r.get(0))?;
    let Some(text) = text else { return Ok(Map::new()) };
    serde_json::from_str(&text)
        .map_err(|e| Error::new(ErrorKind::Database, format!("the saved settings could not be read: {e}")))
}

fn object(value: &impl Serialize) -> Result<Map<String, Value>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(Error::internal("settings must be a record")),
    }
}

/// Whether `T` accepts this value for this key.
fn readable<T: Serialize + DeserializeOwned + Default>(base: &Map<String, Value>, key: &str, value: &Value) -> bool {
    let mut probe = base.clone();
    probe.insert(key.to_owned(), value.clone());
    serde_json::from_value::<T>(Value::Object(probe)).is_ok()
}

impl Database {
    /// The saved settings over the defaults. Unknown fields are ignored; a
    /// field this version cannot read keeps its default.
    pub fn load_settings<T: Serialize + DeserializeOwned + Default>(&self) -> Result<T> {
        let saved = self.read(stored)?;
        let mut merged = object(&T::default())?;
        for (key, value) in saved {
            if readable::<T>(&merged, &key, &value) {
                merged.insert(key, value);
            }
        }
        serde_json::from_value(Value::Object(merged)).map_err(|e| Error::internal(format!("settings: {e}")))
    }

    /// Saves, keeping fields this version does not know, and values it cannot
    /// read for fields that are still at their default.
    pub fn save_settings<T: Serialize + DeserializeOwned + Default>(&self, settings: &T) -> Result<()> {
        let new = object(settings)?;
        let defaults = object(&T::default())?;
        self.write(|tx| {
            let mut merged = stored(tx)?;
            for (key, value) in new {
                let keep = merged
                    .get(&key)
                    .is_some_and(|old| defaults.get(&key) == Some(&value) && !readable::<T>(&defaults, &key, old));
                if !keep {
                    merged.insert(key, value);
                }
            }
            let text = Value::Object(merged).to_string();
            if text.len() > MAX_SETTINGS_BYTES {
                return Err(Error::new(ErrorKind::LimitExceeded, "the settings are too large"));
            }
            // What a newer app wrote stays marked as such.
            let query = "INSERT INTO settings VALUES (1, ?1, ?2) \
                         ON CONFLICT(id) DO UPDATE SET version = max(version, excluded.version), json = excluded.json";
            execute(tx, query, params![SETTINGS_VERSION, text]).map(drop)
        })
    }

    #[cfg(test)]
    pub(crate) fn set_setting_raw_for_test(&self, version: u32, text: &str) {
        let query = "INSERT OR REPLACE INTO settings VALUES (1, ?1, ?2)";
        self.write(|tx| execute(tx, query, params![version, text])).unwrap();
    }
}
