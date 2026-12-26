//! The `gstreamer` object of `settings.json`. It is there even if the settings themselves are
//! kept in `config.db`.

use super::jsondb::JsonDb;
use super::{Result, SETTINGS, Store, StoreError};
use serde_json::Value;
use std::path::Path;

const NAME: &str = "gstreamer";
const OLD_NAMES: [&str; 2] = ["GStreamer", "gst"];

fn read(json: &JsonDb) -> Option<Value> {
    let names = [NAME].into_iter().chain(OLD_NAMES);
    names.into_iter().find_map(|name| json.get(SETTINGS, name).ok().flatten()).filter(|value| !value.is_null())
}

/// For the time before the store is open.
pub fn gstreamer_in(dir: &Path) -> Option<Value> {
    read(&JsonDb::new(dir))
}

impl Store {
    pub fn gstreamer(&self) -> Option<Value> {
        read(&self.json)
    }

    pub fn set_gstreamer(&self, value: Value) -> Result<()> {
        if self.read_only {
            return Err(StoreError::ReadOnly);
        }
        self.json.set(SETTINGS, NAME, value)?;
        for name in OLD_NAMES {
            self.json.remove(SETTINGS, name)?;
        }
        Ok(())
    }
}
