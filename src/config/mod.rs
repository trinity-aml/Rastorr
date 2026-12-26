//! Persistent state: settings, saved torrents, viewed files and WAF lists.
//!
//! Torrents always live in `config.db`. Settings and viewed files live either there or in JSON
//! files, as chosen by the `StoreSettingsInJson` and `StoreViewedInJson` settings.

pub mod bolt;
pub mod btsets;
#[cfg(feature = "gst")]
mod gstdb;
pub mod jsondb;
pub mod records;
mod storage;
mod wafdb;

pub use btsets::{BtSets, TmdbConfig, TorznabConfig};
#[cfg(feature = "gst")]
pub use gstdb::gstreamer_in;
pub use records::{InfoHash, TorrentRecord, Viewed, query_escape};
pub use storage::StoragePreferences;
pub use wafdb::{WafConfig, text_to_list};

use crate::gojson;
use bolt::{Bolt, BoltError};
use jsondb::{JsonDb, JsonDbError};
use records::ViewedFiles;
use serde::Serialize;
use serde_json::Value;
use std::fs::DirEntry;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

const SETTINGS: &str = "Settings";
const VIEWED: &str = "Viewed";
const TORRENTS: &str = "Torrents";
const BT_SETS: &str = "BitTorr";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Bolt(#[from] BoltError),
    #[error(transparent)]
    Json(#[from] JsonDbError),
    #[error("invalid stored value: {0}")]
    Value(#[from] serde_json::Error),
    #[error("invalid stored value: {0}")]
    Decode(#[from] gojson::DecodeError),
    #[error("read-only mode")]
    ReadOnly,
    #[error("unknown migration direction: {0}")]
    UnknownMigration(String),
    #[error("waf setting must be an object")]
    WafNotAnObject,
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Json,
    Bolt,
}

impl Backend {
    fn json(use_json: bool) -> Self {
        if use_json { Self::Json } else { Self::Bolt }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Bolt => "BBolt",
        }
    }
}

/// Where and how to open the store. The last three come from `TS_MIGRATION_MODE`,
/// `TS_SETTINGS_STORAGE` and `TS_VIEWED_STORAGE`.
#[derive(Clone, Debug, Default)]
pub struct StoreOptions {
    pub dir: PathBuf,
    pub read_only: bool,
    pub migration_mode: Option<String>,
    pub settings_storage: Option<String>,
    pub viewed_storage: Option<String>,
}

impl StoreOptions {
    pub fn from_env(dir: &Path, read_only: bool) -> Self {
        let var = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
        Self {
            dir: dir.to_owned(),
            read_only,
            migration_mode: var("TS_MIGRATION_MODE"),
            settings_storage: var("TS_SETTINGS_STORAGE"),
            viewed_storage: var("TS_VIEWED_STORAGE"),
        }
    }
}

pub struct Store {
    dir: PathBuf,
    read_only: bool,
    bolt: Bolt,
    json: JsonDb,
    /// Chosen at start; switching the storage takes effect after a restart.
    settings_backend: Backend,
    viewed_backend: Backend,
    sets: RwLock<Arc<BtSets>>,
    /// Serialises read-modify-write changes of records.
    changes: Mutex<()>,
}

impl Store {
    pub fn open(options: StoreOptions) -> Result<Arc<Self>> {
        let bolt = Bolt::open(&options.dir.join("config.db"), Duration::from_secs(5))?;
        let mut store = Self {
            json: JsonDb::new(&options.dir),
            dir: options.dir,
            read_only: options.read_only,
            bolt,
            settings_backend: Backend::Json,
            viewed_backend: Backend::Bolt,
            sets: RwLock::default(),
            changes: Mutex::default(),
        };
        if let Some(mode) = &options.migration_mode {
            tracing::info!("Executing forced migration: {mode}");
            let result = if store.read_only { Err(StoreError::ReadOnly) } else { store.forced_migration(mode) };
            if let Err(err) = result {
                tracing::warn!("Migration warning: {err}");
            }
        }
        let (mut settings, mut viewed) =
            store.preferred_backends(options.settings_storage.as_deref(), options.viewed_storage.as_deref());
        if store.read_only {
            settings = store.backend_with_data(settings, SETTINGS);
            viewed = store.backend_with_data(viewed, VIEWED);
        } else {
            store.migrate_to_preferred(settings, viewed);
        }
        store.settings_backend = settings;
        store.viewed_backend = viewed;

        let store = Arc::new(store);
        store.load_sets();
        let sets = store.sets();
        let (settings_in_json, viewed_in_json) = (settings == Backend::Json, viewed == Backend::Json);
        if (sets.store_settings_in_json, sets.store_viewed_in_json) != (settings_in_json, viewed_in_json) {
            store.set_sets(BtSets {
                store_settings_in_json: settings_in_json,
                store_viewed_in_json: viewed_in_json,
                ..(*sets).clone()
            });
        }
        store.migrate_waf_lists();
        tracing::info!("Storage: Settings->{}, Viewed->{}, Torrents->BBolt", settings.name(), viewed.name());
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    // ----- raw entries: every value is JSON in both backends

    fn read(&self, backend: Backend, table: &str, name: &str) -> Result<Option<Value>> {
        Ok(match backend {
            Backend::Json => self.json.get(table, name)?,
            Backend::Bolt => match self.bolt.get(&[table], name)? {
                Some(data) if !data.is_empty() => Some(serde_json::from_slice(&data)?),
                _ => None,
            },
        })
    }

    fn write<T: Serialize>(&self, backend: Backend, table: &str, name: &str, value: &T) -> Result<()> {
        match backend {
            Backend::Json => self.json.set(table, name, serde_json::to_value(value)?)?,
            Backend::Bolt => self.bolt.put(&[table], name, &gojson::to_vec(value)?)?,
        }
        Ok(())
    }

    fn names(&self, backend: Backend, table: &str) -> Result<Vec<String>> {
        Ok(match backend {
            Backend::Json => self.json.keys(table)?,
            Backend::Bolt => {
                self.bolt.keys(&[table])?.into_iter().filter_map(|key| String::from_utf8(key).ok()).collect()
            }
        })
    }

    fn remove(&self, backend: Backend, table: &str, name: &str) -> Result<()> {
        match backend {
            Backend::Json => self.json.remove(table, name)?,
            Backend::Bolt => self.bolt.delete(&[table], name)?,
        }
        Ok(())
    }

    fn clear(&self, backend: Backend, table: &str) -> Result<()> {
        match backend {
            Backend::Json => self.json.clear(table)?,
            Backend::Bolt => self.bolt.clear(&[table])?,
        }
        Ok(())
    }

    // ----- settings

    pub fn sets(&self) -> Arc<BtSets> {
        self.sets.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn replace_sets(&self, sets: BtSets) {
        crate::logging::set_debug(sets.enable_debug);
        *self.sets.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(sets);
    }

    fn load_sets(&self) {
        let stored = self.read(self.settings_backend, SETTINGS, BT_SETS).and_then(|value| {
            let Some(value) = value else { return Ok(None) };
            let mut sets: BtSets = gojson::from_value(value.clone())?;
            sets.upgrade(&value);
            Ok(Some(sets))
        });
        match stored {
            Ok(Some(sets)) => self.replace_sets(sets),
            Ok(None) => self.set_default_sets(),
            Err(err) => {
                tracing::error!("Error loading settings, using the defaults: {err}");
                self.set_default_sets();
            }
        }
    }

    pub fn set_default_sets(&self) {
        self.replace_sets(BtSets::standard());
        self.save_sets();
    }

    /// Applies and stores new settings. Ignored in read-only mode.
    pub fn set_sets(self: &Arc<Self>, mut sets: BtSets) {
        if self.read_only {
            return;
        }
        sets.sanitize();
        let cache_dir = sets.use_disk.then(|| PathBuf::from(&sets.torrents_save_path));
        self.replace_sets(sets);
        self.save_sets();
        if let Some(dir) = cache_dir {
            let store = Arc::clone(self);
            std::thread::spawn(move || store.use_tsc_dir(&dir));
        }
    }

    fn save_sets(&self) {
        if self.read_only {
            return;
        }
        if let Err(err) = self.write(self.settings_backend, SETTINGS, BT_SETS, &*self.sets()) {
            tracing::error!("Error saving settings: {err}");
        }
    }

    /// A `.tsc` directory anywhere below the cache path becomes the cache directory, e.g. one
    /// on a USB drive when the path is the common mount point.
    fn use_tsc_dir(&self, root: &Path) {
        let Some(found) = find_tsc_dir(root) else { return };
        let sets = self.sets();
        if Path::new(&sets.torrents_save_path) != root {
            return; // changed again in the meantime
        }
        let path = found.to_string_lossy().into_owned();
        tracing::info!("Find directory \"{path}\", use as cache dir");
        self.replace_sets(BtSets { torrents_save_path: path, ..(*sets).clone() });
    }

    // ----- torrents

    /// Saved torrents, newest first. Unreadable records are skipped.
    pub fn torrents(&self) -> Vec<TorrentRecord> {
        let mut list = Vec::new();
        for name in self.names(Backend::Bolt, TORRENTS).unwrap_or_else(|err| log_default("list torrents", err)) {
            match self.read(Backend::Bolt, TORRENTS, &name).and_then(|value| {
                value.map(serde_json::from_value::<TorrentRecord>).transpose().map_err(StoreError::from)
            }) {
                Ok(record) => list.extend(record),
                Err(err) => tracing::debug!("Skipping torrent record {name}: {err}"),
            }
        }
        list.sort_by_key(|torrent| std::cmp::Reverse(torrent.timestamp));
        list
    }

    pub fn torrent(&self, hash: InfoHash) -> Option<TorrentRecord> {
        let value = self.read(Backend::Bolt, TORRENTS, &hash.to_string()).unwrap_or_else(|err| log_default("read torrent", err));
        value.and_then(|value| {
            let record = serde_json::from_value(value);
            record.inspect_err(|err| tracing::warn!("Unreadable torrent record {hash}: {err}")).ok()
        })
    }

    pub fn save_torrent(&self, torrent: &TorrentRecord) -> Result<()> {
        if self.read_only {
            return Ok(());
        }
        self.write(Backend::Bolt, TORRENTS, &torrent.info_hash.to_string(), torrent)
    }

    pub fn remove_torrent(&self, hash: InfoHash) -> Result<()> {
        if self.read_only {
            return Ok(());
        }
        self.remove(Backend::Bolt, TORRENTS, &hash.to_string())
    }

    // ----- viewed files

    fn viewed_files(&self, hash: &str) -> Option<ViewedFiles> {
        let value = self.read(self.viewed_backend, VIEWED, hash).unwrap_or_else(|err| log_default("read viewed", err));
        value.map(|value| ViewedFiles::parse(&value))
    }

    pub fn set_viewed(&self, viewed: &Viewed) -> Result<()> {
        if self.read_only {
            return Ok(());
        }
        let _guard = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        let time = if self.sets().track_timecode { viewed.timecode } else { 0.0 };
        let mut files = self.viewed_files(&viewed.hash).unwrap_or_default();
        files.0.insert(viewed.file_index, time);
        self.write(self.viewed_backend, VIEWED, &viewed.hash, &files.to_json())
    }

    /// Removes one file, or the whole torrent if `file_index` is -1.
    pub fn remove_viewed(&self, viewed: &Viewed) -> Result<()> {
        if self.read_only {
            return Ok(());
        }
        let _guard = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        if viewed.file_index == -1 {
            return self.remove(self.viewed_backend, VIEWED, &viewed.hash);
        }
        let mut files = self.viewed_files(&viewed.hash).unwrap_or_default();
        files.0.remove(&viewed.file_index);
        self.write(self.viewed_backend, VIEWED, &viewed.hash, &files.to_json())
    }

    /// Viewed files of one torrent, or of all if `hash` is empty. `None` is what Go returns as
    /// `null`: something was looked up, but there are no files in it.
    pub fn viewed(&self, hash: &str) -> Option<Vec<Viewed>> {
        let hashes = if hash.is_empty() { self.viewed_hashes() } else { vec![hash.to_owned()] };
        let mut list = Vec::new();
        for name in hashes {
            match self.viewed_files(&name) {
                Some(files) => list.extend(files.0.into_iter().map(|(file_index, timecode)| Viewed {
                    hash: name.clone(),
                    file_index,
                    timecode,
                })),
                None if !hash.is_empty() => return Some(Vec::new()),
                None => {}
            }
        }
        (!list.is_empty()).then_some(list)
    }

    fn viewed_hashes(&self) -> Vec<String> {
        self.names(self.viewed_backend, VIEWED).unwrap_or_else(|err| log_default("list viewed", err))
    }
}

fn log_default<T: Default>(action: &str, err: StoreError) -> T {
    tracing::error!("Error: {action}: {err}");
    T::default()
}

/// Depth-first search in name order that skips hidden directories. Stops at the first error,
/// as a partly readable tree says nothing about where the marker directory is.
fn find_tsc_dir(dir: &Path) -> Option<PathBuf> {
    let name = dir.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name == ".tsc" {
        return Some(dir.to_owned());
    }
    if name.starts_with('.') {
        return None;
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry: &DirEntry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    dirs.sort_unstable();
    dirs.iter().find_map(|dir| find_tsc_dir(dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn options(dir: &Path) -> StoreOptions {
        StoreOptions { dir: dir.to_owned(), ..Default::default() }
    }

    fn settings_file(dir: &Path) -> Value {
        serde_json::from_slice(&fs::read(dir.join("settings.json")).unwrap()).unwrap()
    }

    #[test]
    fn first_start_writes_defaults_to_json() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(options(dir.path())).unwrap();
        assert_eq!(*store.sets(), BtSets::standard());
        assert_eq!(settings_file(dir.path())["BitTorr"]["CacheSize"], json!(67108864));
        assert_eq!(store.bolt.get(&[SETTINGS], BT_SETS).unwrap(), None);
    }

    #[test]
    fn environment_chooses_the_storage_only_on_first_start() {
        let dir = tempfile::tempdir().unwrap();
        let bolt = StoreOptions { settings_storage: Some("bbolt".into()), viewed_storage: Some("json".into()), ..options(dir.path()) };
        let store = Store::open(bolt).unwrap();
        assert!(!store.sets().store_settings_in_json && store.sets().store_viewed_in_json);
        assert!(!dir.path().join("settings.json").exists());
        store.set_viewed(&Viewed { hash: "ab".into(), file_index: 2, timecode: 5.0 }).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("viewed.json")).unwrap(), "{\n  \"ab\": {\n    \"2\": 0\n  }\n}");
        drop(store);
        let other = StoreOptions { settings_storage: Some("json".into()), ..options(dir.path()) };
        assert_eq!(Store::open(other).unwrap().settings_backend, Backend::Bolt, "stored settings win");
    }

    #[test]
    fn settings_survive_a_restart_and_old_ones_are_upgraded() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("settings.json"), r#"{"BitTorr":{"CacheSize":123456789,"StoreSettingsInJson":true},"custom":{"a":1}}"#).unwrap();
        let store = Store::open(options(dir.path())).unwrap();
        let sets = store.sets();
        assert_eq!((sets.cache_size, sets.reader_read_a_head, sets.enable_bonjour), (123456789, 5, true));
        assert_eq!(sets.tmdb_settings, TmdbConfig::standard());
        assert_eq!(sets.default_trackers, btsets::DEFAULT_TRACKERS);
        store.set_sets(BtSets { friendly_name: "TV".into(), store_settings_in_json: true, ..Default::default() });
        drop(store);
        assert_eq!(settings_file(dir.path())["custom"], json!({"a":1}));
        assert_eq!(Store::open(options(dir.path())).unwrap().sets().friendly_name, "TV");
    }

    #[test]
    fn read_only_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(options(dir.path())).unwrap());
        let before = fs::read(dir.path().join("settings.json")).unwrap();
        let store = Store::open(StoreOptions { read_only: true, ..options(dir.path()) }).unwrap();
        store.set_sets(BtSets::default());
        store.save_torrent(&TorrentRecord::default()).unwrap();
        store.set_viewed(&Viewed { hash: "ab".into(), file_index: 1, timecode: 0.0 }).unwrap();
        assert!(matches!(store.set_waf_config(WafConfig::default()), Err(StoreError::ReadOnly)));
        assert_eq!(*store.sets(), BtSets::standard());
        assert!(store.torrents().is_empty() && store.viewed("").is_none());
        assert_eq!(fs::read(dir.path().join("settings.json")).unwrap(), before);
    }

    #[test]
    fn viewed_list_matches_go() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(options(dir.path())).unwrap();
        let file = |file_index, timecode| Viewed { hash: "ab".into(), file_index, timecode };
        assert_eq!(store.viewed(""), None);
        assert_eq!(store.viewed("ab"), Some(vec![]));
        store.set_viewed(&file(10, 7.5)).unwrap();
        store.set_sets(BtSets { track_timecode: true, ..(*store.sets()).clone() });
        store.set_viewed(&file(2, 7.5)).unwrap();
        assert_eq!(store.viewed(""), Some(vec![file(2, 7.5), file(10, 0.0)]));
        store.remove_viewed(&file(2, 0.0)).unwrap();
        store.remove_viewed(&file(10, 0.0)).unwrap();
        assert_eq!(store.viewed("ab"), None);
        store.remove_viewed(&file(-1, 0.0)).unwrap();
        assert_eq!(store.viewed("ab"), Some(vec![]));
    }

    #[test]
    fn torrents_are_sorted_and_bad_records_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(options(dir.path())).unwrap();
        for (id, timestamp) in [(1, 10), (2, 30), (3, 20)] {
            store.save_torrent(&TorrentRecord { info_hash: InfoHash([id; 20]), timestamp, ..Default::default() }).unwrap();
        }
        store.bolt.put(&[TORRENTS], "broken", b"{").unwrap();
        let ids = |store: &Store| store.torrents().iter().map(|t| t.info_hash.0[0]).collect::<Vec<_>>();
        assert_eq!(ids(&store), [2, 3, 1]);
        store.remove_torrent(InfoHash([3; 20])).unwrap();
        assert_eq!(ids(&store), [2, 1]);
    }

    #[test]
    fn finds_the_tsc_directory() {
        let dir = tempfile::tempdir().unwrap();
        // temporary directories start with a dot, which the search would skip
        let root = dir.path().join("media");
        fs::create_dir_all(root.join("b/usb/.TSC")).unwrap();
        fs::create_dir_all(root.join(".hidden/.tsc")).unwrap();
        assert_eq!(find_tsc_dir(&root), Some(root.join("b/usb/.TSC")));
        assert_eq!(find_tsc_dir(&root.join(".hidden")), None);
    }
}
