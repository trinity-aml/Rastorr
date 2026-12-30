//! Settings kept in JSON files: `Settings` lives in `settings.json`, `Viewed` in `viewed.json`.
//! Each file is one object whose keys are the entries.

use crate::gojson;
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Debug, thiserror::Error)]
pub enum JsonDbError {
    #[error("{path}: {source}", path = path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{path}: invalid JSON: {source}", path = path.display())]
    Parse { path: PathBuf, source: serde_json::Error },
    #[error("the value is not a JSON object")]
    NotAnObject,
}

type Result<T> = std::result::Result<T, JsonDbError>;

pub struct JsonDb {
    dir: PathBuf,
    /// Serialises read-modify-write cycles.
    lock: Mutex<()>,
}

impl JsonDb {
    pub fn new(dir: &Path) -> Self {
        Self { dir: dir.to_owned(), lock: Mutex::new(()) }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self, table: &str) -> PathBuf {
        self.dir.join(format!("{}.json", table.to_lowercase()))
    }

    pub fn get(&self, table: &str, name: &str) -> Result<Option<Value>> {
        let _guard = self.lock();
        Ok(read(&self.file(table))?.remove(name))
    }

    /// All entries; a file is read only as a whole.
    pub fn all(&self, table: &str) -> Result<Map<String, Value>> {
        let _guard = self.lock();
        read(&self.file(table))
    }

    pub fn keys(&self, table: &str) -> Result<Vec<String>> {
        let _guard = self.lock();
        Ok(read(&self.file(table))?.into_iter().map(|(key, _)| key).collect())
    }

    /// Stores an entry. A file that does not parse is moved to `<name>.bad` first, so saving
    /// works again and the old content is still there to recover from.
    pub fn set(&self, table: &str, name: &str, value: Value) -> Result<()> {
        if !value.is_object() {
            return Err(JsonDbError::NotAnObject);
        }
        self.change(table, |root| {
            root.insert(name.to_owned(), value);
        })
    }

    /// Stores many entries at once.
    pub fn set_all(&self, table: &str, entries: impl IntoIterator<Item = (String, Value)>) -> Result<()> {
        self.change(table, |root| root.extend(entries))
    }

    pub fn remove(&self, table: &str, name: &str) -> Result<()> {
        self.change(table, |root| {
            root.remove(name);
        })
    }

    pub fn clear(&self, table: &str) -> Result<()> {
        let _guard = self.lock();
        write(&self.file(table), &Map::new())
    }

    /// Like `set`, but fails on a damaged file instead of setting it aside.
    pub fn set_strict(&self, table: &str, name: &str, value: Value) -> Result<()> {
        let _guard = self.lock();
        let path = self.file(table);
        let mut root = read(&path)?;
        root.insert(name.to_owned(), value);
        write(&path, &root)
    }

    fn change(&self, table: &str, edit: impl FnOnce(&mut Map<String, Value>)) -> Result<()> {
        let _guard = self.lock();
        let path = self.file(table);
        let mut root = match read(&path) {
            Err(JsonDbError::Parse { path, source }) => {
                let bad = with_suffix(&path, ".bad");
                fs::rename(&path, &bad).map_err(|source| JsonDbError::Io { path: bad.clone(), source })?;
                tracing::warn!("{} is damaged ({source}), moved it to {}", path.display(), bad.display());
                Map::new()
            }
            other => other?,
        };
        edit(&mut root);
        write(&path, &root)
    }
}

pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// An absent file is an empty object; a damaged one is an error, so nothing overwrites it by
/// mistake.
fn read(path: &Path) -> Result<Map<String, Value>> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(source) => return Err(JsonDbError::Io { path: path.to_owned(), source }),
    };
    let root: Option<Map<String, Value>> =
        serde_json::from_slice(&data).map_err(|source| JsonDbError::Parse { path: path.to_owned(), source })?;
    Ok(root.unwrap_or_default())
}

/// Replaces the file atomically, so a crash or a full disk never leaves half of it.
fn write(path: &Path, root: &Map<String, Value>) -> Result<()> {
    let io_error = |source| JsonDbError::Io { path: path.to_owned(), source };
    let data = gojson::to_vec_indent(root).map_err(|err| io_error(err.into()))?;
    let tmp = with_suffix(path, ".tmp");
    let result = File::create(&tmp)
        .and_then(|mut file| file.write_all(&data).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if let Err(source) = result {
        let _ = fs::remove_file(&tmp);
        return Err(io_error(source));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn set_keeps_other_entries_and_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"other":"keep","large":9007199254740993}"#).unwrap();
        let db = JsonDb::new(dir.path());
        db.set("Settings", "BitTorr", json!({"CacheSize": 67108864, "B&B": 1.0})).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "{\n  \"BitTorr\": {\n    \"B\\u0026B\": 1,\n    \"CacheSize\": 67108864\n  },\n  \"large\": 9007199254740993,\n  \"other\": \"keep\"\n}"
        );
        assert!(!with_suffix(&path, ".tmp").exists());
        assert!(matches!(db.set("Settings", "x", json!(1)), Err(JsonDbError::NotAnObject)));
    }

    #[test]
    fn damaged_file_is_moved_aside_only_on_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let damaged = r#"{"BitTorr": {"CacheSize": 1073741824}, "waf": {"Allow"#;
        fs::write(&path, damaged).unwrap();
        let db = JsonDb::new(dir.path());
        assert!(db.get("Settings", "BitTorr").is_err());
        assert!(db.set_strict("Settings", "waf", json!({})).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
        db.set("Settings", "BitTorr", json!({"CacheSize": 1})).unwrap();
        assert_eq!(fs::read_to_string(with_suffix(&path, ".bad")).unwrap(), damaged);
        assert_eq!(db.get("Settings", "BitTorr").unwrap(), Some(json!({"CacheSize": 1})));
    }
}
