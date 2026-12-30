//! Choosing between JSON files and `config.db`, and moving entries from one to the other.

use super::records::ViewedFiles;
use super::{BT_SETS, Backend, BtSets, Result, SETTINGS, Store, StoreError, VIEWED};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use utoipa::ToSchema;

/// The answer of `GET /storage/settings`.
#[derive(Debug, Serialize, ToSchema)]
pub struct StoragePreferences {
    /// `json` or `bbolt`
    pub settings: &'static str,
    /// `json` or `bbolt`
    pub viewed: &'static str,
    #[serde(rename = "viewedCount")]
    pub viewed_count: usize,
}

impl Store {
    /// Stored settings decide; the environment only sets up a new install.
    pub(super) fn preferred_backends(&self, settings: Option<&str>, viewed: Option<&str>) -> (Backend, Backend) {
        for backend in [Backend::Json, Backend::Bolt] {
            let stored = self.read(backend, SETTINGS, BT_SETS).ok().flatten();
            if let Some(sets) = stored.and_then(|value| crate::gojson::from_value::<BtSets>(value).ok()) {
                return (Backend::json(sets.store_settings_in_json), Backend::json(sets.store_viewed_in_json));
            }
        }
        (
            Backend::json(settings.is_none_or(|value| value == "json")),
            Backend::json(viewed.is_some_and(|value| value == "json")),
        )
    }

    /// Moves entries that are in the other storage, e.g. after the setting was changed. Settings
    /// that are already in the right place are the ones in use, so a copy elsewhere is outdated.
    pub(super) fn migrate_to_preferred(&self, settings: Backend, viewed: Backend) {
        self.migrate_viewed(viewed);
        let source = settings.other();
        let is_usable = |value: &Value| crate::gojson::from_value::<BtSets>(value.clone()).is_ok();
        let moved = match (self.read(source, SETTINGS, BT_SETS), self.read(settings, SETTINGS, BT_SETS)) {
            (Ok(None), _) => return,
            (Ok(Some(_)), Ok(Some(value))) if is_usable(&value) => {
                tracing::info!("Removing outdated {SETTINGS}/{BT_SETS} from {}", source.name());
                Ok(())
            }
            (Ok(Some(value)), target) => {
                if !matches!(target, Ok(None)) {
                    self.keep_unusable_sets(settings);
                }
                self.write(settings, SETTINGS, BT_SETS, &value)
            }
            (Err(err), _) => Err(err),
        };
        match moved.and_then(|()| self.remove(source, SETTINGS, BT_SETS)) {
            Ok(()) => tracing::info!("{SETTINGS}/{BT_SETS} is in {}", settings.name()),
            Err(err) => tracing::error!("Migration error for {SETTINGS}/{BT_SETS}: {err}"),
        }
    }

    /// Moves viewed files left in the other storage, merging torrents that are in both.
    fn migrate_viewed(&self, target: Backend) {
        let source = target.other();
        let result = self.names(source, VIEWED).and_then(|names| {
            if !names.is_empty() {
                self.merge_viewed(&[target])?;
                self.clear(source, VIEWED)?;
            }
            Ok(names.len())
        });
        match result {
            Ok(0) => {}
            Ok(count) => tracing::info!("Migrated {count} {VIEWED} entries to {}", target.name()),
            Err(err) => tracing::error!("{VIEWED} migration error: {err}"),
        }
    }

    /// In read-only mode nothing is moved, so entries are used from where they are.
    pub(super) fn backend_with_data(&self, preferred: Backend, table: &str) -> Backend {
        let has_data = |backend| {
            self.names(backend, table).is_ok_and(|names| names.iter().any(|name| table != SETTINGS || name == BT_SETS))
        };
        if !has_data(preferred) && has_data(preferred.other()) { preferred.other() } else { preferred }
    }

    /// Copies one entry unless the target already has the same value. Returns whether it did.
    fn migrate_entry(&self, source: Backend, target: Backend, table: &str, name: &str) -> Result<bool> {
        let Some(value) = self.read(source, table, name)? else { return Ok(false) };
        // a target that cannot be read is overwritten, like an absent one
        if self.read(target, table, name).ok().flatten().as_ref() == Some(&value) {
            return Ok(false);
        }
        self.write(target, table, name, &value)?;
        Ok(true)
    }

    fn copy_missing(&self, source: Backend, target: Backend, table: &str) -> Result<()> {
        let present: HashSet<String> = self.all(target, table)?.into_iter().map(|(name, _)| name).collect();
        let missing = self.all(source, table)?.into_iter().filter(|(name, _)| !present.contains(name)).collect();
        self.write_all(target, table, missing)
    }

    /// `TS_MIGRATION_MODE`: copies without removing the source.
    pub(super) fn forced_migration(&self, mode: &str) -> Result<()> {
        use Backend::{Bolt, Json};
        match mode {
            "viewed_to_json" => self.copy_missing(Bolt, Json, VIEWED),
            "viewed_to_bbolt" => self.copy_missing(Json, Bolt, VIEWED),
            "settings_to_json" => self.migrate_entry(Bolt, Json, SETTINGS, BT_SETS).map(drop),
            "settings_to_bbolt" => self.migrate_entry(Json, Bolt, SETTINGS, BT_SETS).map(drop),
            "sync_both" => {
                for (source, target) in [(Bolt, Json), (Json, Bolt)] {
                    if self.read(target, SETTINGS, BT_SETS)?.is_none() {
                        self.migrate_entry(source, target, SETTINGS, BT_SETS)?;
                    }
                }
                self.merge_viewed(&[Json, Bolt])
            }
            _ => Err(StoreError::UnknownMigration(mode.to_owned())),
        }
    }

    /// Writes the union of the viewed files in both storages to `targets`.
    fn merge_viewed(&self, targets: &[Backend]) -> Result<()> {
        let mut torrents: BTreeMap<String, ViewedFiles> = BTreeMap::new();
        for backend in [Backend::Json, Backend::Bolt] {
            for (name, value) in self.all(backend, VIEWED)? {
                let files = torrents.entry(name).or_default();
                for (index, time) in ViewedFiles::parse(&value).0 {
                    let known = files.0.entry(index).or_insert(time);
                    *known = known.max(time);
                }
            }
        }
        let entries: Vec<_> = torrents.into_iter().map(|(name, files)| (name, files.to_json())).collect();
        targets.iter().try_for_each(|backend| self.write_all(*backend, VIEWED, entries.clone()))
    }

    pub fn storage_preferences(&self) -> StoragePreferences {
        let name = |json| if json { "json" } else { "bbolt" };
        let sets = self.sets();
        StoragePreferences {
            settings: name(sets.store_settings_in_json),
            viewed: name(sets.store_viewed_in_json),
            viewed_count: self.names(self.viewed_backend, VIEWED).map_or(0, |names| names.len()),
        }
    }

    /// Changes where settings and viewed files are kept. This process keeps using the old place,
    /// and the next start moves everything. A copy made now would be out of date by then, and so
    /// is one that is already there.
    pub fn set_storage_preferences(self: &Arc<Self>, settings: Option<&str>, viewed: Option<&str>) -> Result<()> {
        if self.read_only {
            return Err(StoreError::ReadOnly);
        }
        let sets = self.sets();
        let changed = BtSets {
            store_settings_in_json: settings.map_or(sets.store_settings_in_json, |value| value == "json"),
            store_viewed_in_json: viewed.map_or(sets.store_viewed_in_json, |value| value == "json"),
            ..(*sets).clone()
        };
        if changed != *sets {
            tracing::info!(
                "Storage switched: Settings->{}, Viewed->{}. Restart required.",
                Backend::json(changed.store_settings_in_json).name(),
                Backend::json(changed.store_viewed_in_json).name()
            );
            let place = Backend::json(changed.store_settings_in_json);
            self.set_sets(changed)?;
            if place != self.settings_backend {
                self.remove(place, SETTINGS, BT_SETS)?;
            }
        }
        Ok(())
    }
}

impl Backend {
    fn other(self) -> Self {
        match self {
            Self::Json => Self::Bolt,
            Self::Bolt => Self::Json,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{StoreOptions, Viewed};
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn open(dir: &Path) -> Arc<Store> {
        Store::open(StoreOptions { dir: dir.to_owned(), ..Default::default() }).unwrap()
    }

    fn viewed(file_index: i64) -> Viewed {
        Viewed { hash: "ab".into(), file_index, timecode: 0.0 }
    }

    #[test]
    fn switching_storage_keeps_everything_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        store.set_viewed(&viewed(1)).unwrap();
        store.set_storage_preferences(Some("bbolt"), Some("json")).unwrap();
        // changes made before the restart must not be lost
        store.set_sets(BtSets { friendly_name: "TV".into(), ..(*store.sets()).clone() }).unwrap();
        store.set_viewed(&Viewed { hash: "cd".into(), ..viewed(3) }).unwrap();
        drop(store);

        let store = open(dir.path());
        assert_eq!((store.settings_backend, store.viewed_backend), (Backend::Bolt, Backend::Json));
        assert_eq!(store.sets().friendly_name, "TV");
        assert_eq!(store.viewed(""), Some(vec![viewed(1), Viewed { hash: "cd".into(), ..viewed(3) }]));
        assert_eq!(store.read(Backend::Json, SETTINGS, BT_SETS).unwrap(), None);
        store.set_storage_preferences(Some("json"), Some("bbolt")).unwrap();
        drop(store);

        let store = open(dir.path());
        assert_eq!((store.settings_backend, store.viewed_backend), (Backend::Json, Backend::Bolt));
        assert_eq!(store.sets().friendly_name, "TV");
        assert_eq!(store.viewed("").unwrap().len(), 2);
    }

    #[test]
    fn an_outdated_copy_of_the_settings_is_dropped() {
        for (used, stale) in [(Backend::Bolt, Backend::Json), (Backend::Json, Backend::Bolt)] {
            let dir = tempfile::tempdir().unwrap();
            let store = open(dir.path());
            let sets = |name: &str| json!({"FriendlyName": name, "StoreSettingsInJson": used == Backend::Json});
            store.write(used, SETTINGS, BT_SETS, &sets("used")).unwrap();
            store.write(stale, SETTINGS, BT_SETS, &sets("stale")).unwrap();
            drop(store);
            let store = open(dir.path());
            assert_eq!((store.settings_backend, &*store.sets().friendly_name), (used, "used"));
            assert_eq!(store.read(stale, SETTINGS, BT_SETS).unwrap(), None);

            // a switch and a return to where an old copy could be
            store.write(stale, SETTINGS, BT_SETS, &sets("stale")).unwrap();
            store.set_storage_preferences(Some(&stale.name().to_lowercase()), None).unwrap();
            drop(store);
            let store = open(dir.path());
            assert_eq!((store.settings_backend, &*store.sets().friendly_name), (stale, "used"));
        }
    }

    #[test]
    fn a_changed_value_of_the_same_length_is_migrated() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        store.write(Backend::Bolt, SETTINGS, BT_SETS, &json!({"PreloadCache": 60})).unwrap();
        store.write(Backend::Json, SETTINGS, BT_SETS, &json!({"PreloadCache": 50})).unwrap();
        assert!(store.migrate_entry(Backend::Bolt, Backend::Json, SETTINGS, BT_SETS).unwrap());
        assert_eq!(store.read(Backend::Json, SETTINGS, BT_SETS).unwrap(), Some(json!({"PreloadCache": 60})));
    }

    #[test]
    fn sync_both_merges_viewed_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        store.write(Backend::Bolt, VIEWED, "ab", &json!({"1": 5, "2": 0})).unwrap();
        store.write(Backend::Json, VIEWED, "ab", &json!({"1": 0, "3": {}})).unwrap();
        store.forced_migration("sync_both").unwrap();
        for backend in [Backend::Json, Backend::Bolt] {
            let files = store.read(backend, VIEWED, "ab").unwrap().unwrap();
            assert_eq!(ViewedFiles::parse(&files), ViewedFiles([(1, 5.0), (2, 0.0), (3, 0.0)].into()));
        }
        assert!(store.forced_migration("nonsense").is_err());
    }
}
