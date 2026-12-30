//! Additional trackers: `trackers.txt`, `DefaultTrackers` and the list at `TrackersListURL`.

use crate::config::Store;
use crate::config::btsets::{DEFAULT_TRACKERS, DEFAULT_TRACKERS_LIST_URLS};
use crate::http_client::{FetchError, fetch};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
const REFRESH_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_LIST: usize = 4 << 20;

/// The trackers `RetrackersMode` adds to torrents.
pub struct TrackerList {
    store: Arc<Store>,
    loaded: Mutex<Loaded>,
    changed: Notify,
}

#[derive(Default)]
struct Loaded {
    /// Counts changes of the settings, so an answer to an older request is not used
    generation: u64,
    /// The remote list together with the local one
    trackers: Option<Vec<String>>,
}

impl TrackerList {
    /// Starts loading the remote list in the background.
    pub fn start(store: Arc<Store>, offline: bool, stop: CancellationToken) -> Arc<Self> {
        let list = Arc::new(Self { store, loaded: Mutex::default(), changed: Notify::new() });
        if offline {
            return list;
        }
        let task = Arc::clone(&list);
        tokio::spawn(stop.run_until_cancelled_owned(async move {
            crate::dns::ready().await;
            loop {
                task.load().await;
                let _ = tokio::time::timeout(REFRESH_INTERVAL, task.changed.notified()).await;
            }
        }));
        list
    }

    /// The trackers known now. Until the remote list is there, these are the local ones.
    pub fn current(&self) -> Vec<String> {
        let loaded = self.loaded.lock().unwrap().trackers.clone();
        loaded.unwrap_or_else(|| self.local())
    }

    /// Forgets the remote list and loads it again after a change of the settings.
    pub fn invalidate(&self) {
        let mut loaded = self.loaded.lock().unwrap();
        loaded.generation += 1;
        loaded.trackers = None;
        self.changed.notify_one();
    }

    fn local(&self) -> Vec<String> {
        let trackers = parse_lines(&self.store.sets().default_trackers);
        if trackers.is_empty() { parse_lines(DEFAULT_TRACKERS) } else { trackers }
    }

    async fn load(&self) {
        let generation = self.loaded.lock().unwrap().generation;
        let local = self.local();
        let custom = self.store.sets().trackers_list_url.trim().to_owned();
        let mirrors = DEFAULT_TRACKERS_LIST_URLS.iter().copied().filter(|url| *url != custom);
        let mut remote = None;
        for url in Some(&*custom).filter(|url| !url.is_empty()).into_iter().chain(mirrors) {
            match fetch_list(url).await {
                Ok(trackers) => {
                    remote = Some((url, trackers));
                    break;
                }
                Err(err) => tracing::warn!("trackerslist fetch failed ({url}): {err}"),
            }
        }
        let mut loaded = self.loaded.lock().unwrap();
        if loaded.generation != generation {
            return;
        }
        if let Some((url, mut trackers)) = remote {
            tracing::info!("trackerslist loaded from {url}: {} remote + {} local", trackers.len(), local.len());
            trackers.extend(local);
            loaded.trackers = Some(trackers);
        } else if loaded.trackers.is_none() {
            tracing::warn!("trackerslist fetch failed, using DefaultTrackers");
        }
    }
}

async fn fetch_list(url: &str) -> Result<Vec<String>, FetchError> {
    let user_agent = concat!("Rastorr/", env!("TS_VERSION"));
    let text = fetch(url, user_agent, FETCH_TIMEOUT, MAX_LIST).await?;
    let trackers: Vec<_> = lines(&String::from_utf8_lossy(&text)).map(str::to_owned).collect();
    if trackers.is_empty() { Err(FetchError::Request("empty list".to_owned())) } else { Ok(trackers) }
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'))
}

fn parse_lines(text: &str) -> Vec<String> {
    lines(text).filter(|line| ["udp", "http", "wss"].iter().any(|scheme| line.starts_with(scheme))).map(str::to_owned).collect()
}

/// Trackers from `trackers.txt` in the configuration directory, which are added in every mode.
pub fn from_file(dir: &Path) -> Vec<String> {
    let text = std::fs::read(dir.join("trackers.txt")).unwrap_or_default();
    let is_tracker = |line: &&str| line.starts_with("udp") || line.starts_with("http");
    String::from_utf8_lossy(&text).lines().map(str::trim).filter(is_tracker).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_read_line_by_line() {
        let text = " udp://a \r\n\n# comment\nhttps://b\nwss://c\nftp://d";
        assert_eq!(parse_lines(text), ["udp://a", "https://b", "wss://c"]);
        assert!(!parse_lines(DEFAULT_TRACKERS).is_empty());
        let dir = tempfile::tempdir().unwrap();
        assert!(from_file(dir.path()).is_empty());
        std::fs::write(dir.path().join("trackers.txt"), text).unwrap();
        assert_eq!(from_file(dir.path()), ["udp://a", "https://b"]);
    }
}
