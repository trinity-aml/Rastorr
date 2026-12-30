//! Folders the server works with besides its settings: the cache, `--torrentsdir`, and the
//! database of very old versions.

use super::{Details, Library};
use crate::config::bolt::Bolt;
use crate::config::{BtSets, InfoHash, Store, TorrentRecord};
use crate::engine::disk;
use crate::engine::metainfo::{Spec, parse_magnet};
use notify::{EventKind, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// The folder of the cache, unless the settings name something it cannot be.
fn cache_dir(sets: &BtSets) -> Option<&Path> {
    let path = sets.torrents_save_path.as_str();
    (sets.use_disk && !matches!(path, "" | "/")).then(|| Path::new(path))
}

pub fn remove_cache(sets: &BtSets, hash: InfoHash) {
    if let Some(dir) = cache_dir(sets) {
        disk::remove(dir, hash);
    }
}

/// Deletes the cache of torrents that are not saved any more, or all of it if it is not to
/// outlive its torrent.
pub async fn clean_cache(store: Arc<Store>) {
    let clean = move || {
        let sets = store.sets();
        let Some(dir) = cache_dir(&sets) else { return };
        let is_kept = !sets.remove_cache_on_drop;
        let saved: HashSet<InfoHash> = store.torrents().into_iter().filter(|_| is_kept).map(|record| record.info_hash).collect();
        for hash in disk::torrents(dir).into_iter().filter(|hash| !saved.contains(hash)) {
            tracing::info!("Remove unused cache: {hash}");
            disk::remove(dir, hash);
        }
    };
    let _ = tokio::task::spawn_blocking(clean).await;
}

/// Adds `.torrent` files that are put into a folder, and deletes them.
pub async fn watch_torrents(library: Arc<Library>, dir: PathBuf) {
    let dir = std::path::absolute(&dir).unwrap_or(dir);
    let (sender, mut changes) = mpsc::unbounded_channel();
    let handler = move |event: notify::Result<notify::Event>| match event {
        Ok(event) if matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_)) => {
            event.paths.into_iter().for_each(|path| drop(sender.send(path)));
        }
        Ok(_) => {}
        Err(err) => tracing::error!("Watcher error: {err}"),
    };
    let watcher = notify::recommended_watcher(handler).and_then(|mut watcher| {
        watcher.watch(&dir, RecursiveMode::NonRecursive)?;
        Ok(watcher)
    });
    let _watcher = match watcher {
        Ok(watcher) => watcher,
        Err(err) => return tracing::error!("Cannot watch the folder {}: {err}", dir.display()),
    };
    tracing::info!("Watching for .torrent files in {}", dir.display());
    let is_torrent = |path: &PathBuf| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("torrent"));
    // those that came while the server was off
    let mut waiting: HashSet<PathBuf> =
        std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|file| file.path()).filter(is_torrent).collect();
    loop {
        // a file may still be being written, so wait for a quiet moment
        let change = match waiting.is_empty() {
            true => library.stop.run_until_cancelled(changes.recv()).await.map(Ok),
            false => library.stop.run_until_cancelled(tokio::time::timeout(Duration::from_millis(300), changes.recv())).await,
        };
        match change {
            None | Some(Ok(None)) => return,
            Some(Ok(Some(path))) => waiting.extend(Some(path).filter(is_torrent)),
            Some(Err(_)) => {
                for path in waiting.drain() {
                    tokio::spawn(add_file(Arc::clone(&library), path));
                }
            }
        }
    }
}

async fn add_file(library: Arc<Library>, path: PathBuf) {
    // it is gone if two events came for it
    let Ok(data) = tokio::fs::read(&path).await else { return };
    let spec = match Spec::from_torrent(&data) {
        Ok(spec) => spec,
        Err(err) => return tracing::error!("Error parse file {}: {err}", path.display()),
    };
    tracing::info!("add torrent from {}", path.display());
    let entry = match library.add(spec, Details::default()).await {
        Ok(entry) => entry,
        Err(err) => return tracing::error!("Error parse torrent file {}: {err}", path.display()),
    };
    if !entry.ready().await {
        return tracing::error!("Error get info from torrent {}", path.display());
    }
    let is_saved = library.save(&entry).await;
    // in read-only mode nothing was saved, so the file is still needed
    if is_saved
        && !library.store.read_only()
        && let Err(err) = tokio::fs::remove_file(&path).await
    {
        tracing::error!("Error removing torrent file {}: {err}", path.display());
    }
}

/// Moves the torrents of `torrserver.db`, which versions up to 1.1 used.
pub fn import_old_database(store: &Store) {
    let path = store.dir().join("torrserver.db");
    if store.read_only() || !path.exists() {
        return;
    }
    let result = Bolt::open(&path, Duration::from_secs(5)).and_then(|db| {
        for hash in db.keys(&["Torrents"])? {
            let Ok(hash) = std::str::from_utf8(&hash) else { continue };
            let bucket = ["Torrents", hash];
            let text = |key| Ok::<_, crate::config::bolt::BoltError>(db.get(&bucket, key)?.map(|text| String::from_utf8_lossy(&text).into_owned()));
            let number = |key| Ok::<_, crate::config::bolt::BoltError>(db.get(&bucket, key)?.and_then(|bytes| Some(i64::from_be_bytes(bytes.try_into().ok()?))));
            let (Some(name), Some(magnet)) = (text("Name")?, text("Link")?) else { continue };
            let Ok(spec) = parse_magnet(&magnet) else { continue };
            tracing::info!("Migrate torrent {name} {hash}");
            let record = TorrentRecord {
                trackers: spec.record_trackers(),
                info_hash: spec.hash,
                title: if spec.name.len() > name.len() { spec.name.clone() } else { name },
                display_name: spec.name,
                timestamp: number("Timestamp")?.unwrap_or(0),
                size: number("Size")?.unwrap_or(0),
                ..TorrentRecord::default()
            };
            if let Err(err) = store.save_torrent(&record) {
                tracing::error!("Error saving torrent {hash}: {err}");
                return Ok(false);
            }
        }
        Ok(true)
    });
    match result {
        // everything is in the new database now
        Ok(true) => drop(std::fs::remove_file(&path).inspect_err(|err| tracing::warn!("Cannot delete {}: {err}", path.display()))),
        Ok(false) => {}
        Err(err) => tracing::error!("Cannot read {}: {err}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StoreOptions;

    #[test]
    fn the_old_database_is_imported() {
        const HASH: &str = "18b51b5fb4c93a24861820fefc1d6b274fa849b9";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("torrserver.db");
        let db = Bolt::open(&path, Duration::from_secs(1)).unwrap();
        let magnet = format!("magnet:?xt=urn:btih:{HASH}&tr=http://t");
        let values = [("Name", b"Movie".to_vec()), ("Link", magnet.into_bytes()), ("Size", 7_i64.to_be_bytes().to_vec()), ("Timestamp", 9_i64.to_be_bytes().to_vec())];
        for (key, value) in &values {
            db.put(&["Torrents", HASH], key, value).unwrap();
        }
        drop(db);
        let store = Store::open(StoreOptions::from_env(dir.path(), false)).unwrap();
        import_old_database(&store);
        let records = store.torrents();
        assert_eq!(records.len(), 1);
        assert_eq!((&*records[0].title, records[0].size, records[0].timestamp), ("Movie", 7, 9));
        assert_eq!(records[0].trackers().collect::<Vec<_>>(), ["http://t"]);
        assert!(!path.exists());
    }
}
