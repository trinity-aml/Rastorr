//! All films that are being converted.

use super::config::Config;
use super::discover::{self, Probe};
use super::film::{self, Film};
use super::task::Task;
use super::{Error, cues, runtime};
use crate::config::{Store, StoreError, query_escape};
use crate::engine::metainfo::parse_hash;
use crate::library::status::{CacheState, TorrentStatus};
use crate::library::{Found, Library};
use crate::web::api::playlist::path_escape;
use crate::web::api::stream::PIPELINE;
use futures_util::future::join_all;
use serde::Serialize;
use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::spawn_blocking;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use utoipa::ToSchema;

/// Between the hash of a torrent and the name of a viewer
const SEPARATOR: char = '.';
const MAX_VIEWER: usize = 64;
/// How long is remembered what a film consists of
const PROBE_LIFETIME: Duration = Duration::from_secs(60 * 60);
const CLEANUP_INTERVAL: Duration = Duration::from_secs(1);
/// Players ask for a segment every few seconds, so a shorter time says nothing.
const MIN_PATIENCE: Duration = Duration::from_secs(10);
/// A task is removed this long after the time from the settings.
const REMOVE_DELAY: Duration = Duration::from_secs(20 * 60);

/// The hash in the name of a task
pub fn hash_of(id: &str) -> &str {
    id.split_once(SEPARATOR).map_or(id, |(hash, _)| hash)
}

/// Every viewer has a task, so that two of them do not make each other's pipeline jump back and
/// forth.
fn task_id(hash: &str, viewer: &str) -> String {
    let is_valid = (1..=MAX_VIEWER).contains(&viewer.len())
        && viewer.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if is_valid { format!("{hash}{SEPARATOR}{viewer}") } else { hash.to_owned() }
}

/// An address of this server for a file
pub fn address(own_url: &str, name: &str, hash: &str, file: &str) -> String {
    format!("{own_url}/{name}/{}/{}", path_escape(hash), path_escape(file))
}

fn source(own_url: &str, config: &Config, hash: &str, file: &str) -> String {
    if config.source == "play" {
        address(own_url, "play", hash, file)
    } else {
        format!("{own_url}/stream/?link={}&index={}&play", query_escape(hash), query_escape(file))
    }
}

/// The same for a pipeline. The torrent does not wait for it when it ends, only for the viewer.
fn pipeline_source(own_url: &str, config: &Config, hash: &str, file: &str) -> String {
    let url = source(own_url, config, hash, file);
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}{PIPELINE}")
}

pub struct Service {
    library: Arc<Library>,
    store: Arc<Store>,
    own_url: String,
    config: RwLock<Config>,
    tasks: Mutex<HashMap<String, Arc<Task>>>,
    probes: Mutex<HashMap<(String, String), (Probe, Instant)>>,
    probing: Arc<Calls<(String, String), Probe>>,
    creating: Arc<Calls<String, Arc<Task>>>,
    /// Cancelled when the server stops
    stop: CancellationToken,
}

/// What clients that show statistics get while they play
#[derive(Serialize, ToSchema)]
#[serde(untagged)]
pub enum Heartbeat {
    Cache(CacheState),
    Torrent {
        #[serde(rename = "Hash")]
        hash: String,
        #[serde(rename = "Torrent", skip_serializing_if = "Option::is_none")]
        torrent: Option<TorrentStatus>,
    },
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Service {
    pub fn start(library: Arc<Library>, store: Arc<Store>, own_url: String) -> Arc<Self> {
        let config = Config::from_stored(store.gstreamer());
        let service = Arc::new(Self {
            library,
            store,
            own_url,
            config: RwLock::new(config),
            tasks: Mutex::default(),
            probes: Mutex::default(),
            probing: Arc::default(),
            creating: Arc::default(),
            stop: CancellationToken::new(),
        });
        let (weak, stop) = (Arc::downgrade(&service), service.stop.clone());
        tokio::spawn(stop.run_until_cancelled_owned(async move {
            loop {
                tokio::time::sleep(CLEANUP_INTERVAL).await;
                let Some(service) = weak.upgrade() else { return };
                service.clean_up().await;
            }
        }));
        service
    }

    pub fn own_url(&self) -> &str {
        &self.own_url
    }

    // ----- settings

    pub fn config(&self) -> Config {
        self.config.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The settings with the version that has really been loaded. This loads GStreamer.
    pub async fn config_with_version(&self) -> Config {
        let mut config = self.config();
        let task = spawn_blocking(move || {
            // why it cannot be loaded is in the log and in `/gst/echo`
            let _ = runtime::load(&config);
            config.gst_version = runtime::version(&config).as_config();
            config
        });
        task.await.unwrap_or_else(|_| self.config())
    }

    pub async fn change_config(&self, config: Config) -> Result<(), StoreError> {
        let config = config.normalized();
        let (store, value) = (Arc::clone(&self.store), serde_json::to_value(&config).unwrap_or_default());
        crate::library::blocking(move || store.set_gstreamer(value)).await?;
        *self.config.write().unwrap_or_else(PoisonError::into_inner) = config;
        let evicted = self.evict(&mut lock(&self.tasks), "");
        remove_all(evicted).await;
        Ok(())
    }

    // ----- what films consist of

    pub async fn probe(self: &Arc<Self>, hash: &str, file: &str) -> Result<Probe, Error> {
        if hash.is_empty() || file.is_empty() {
            return Err(Error::Source);
        }
        let key = (hash.to_owned(), file.to_owned());
        let known = {
            let mut probes = lock(&self.probes);
            probes.retain(|_, (_, time)| time.elapsed() < PROBE_LIFETIME);
            probes.get(&key).map(|(probe, _)| probe.clone())
        };
        let mut probe = match known {
            Some(probe) => probe,
            None => {
                let service = Arc::clone(self);
                let (hash, file) = key.clone();
                let work = async move {
                    let config = service.config();
                    let url = source(&service.own_url, &config, &hash, &file);
                    let mut probe = match discover::discover(&url, &config).await {
                        // a torrent that has just been added may have had no data in time
                        Err(err) if err != Error::NoDiscoverer => {
                            let size = service.size_of(&hash, &file).await.unwrap_or(0);
                            let is_there = cues::warm_up(&url, u64::try_from(size).unwrap_or(0)).await;
                            if is_there { discover::discover(&url, &config).await? } else { return Err(err) }
                        }
                        result => result?,
                    };
                    service.add_size(&mut probe, &hash, &file).await;
                    film::check(&config, &probe)?;
                    Ok(probe)
                };
                self.probing.join(&key, work).await?
            }
        };
        self.add_size(&mut probe, hash, file).await;
        // the settings may have changed
        film::check(&self.config(), &probe)?;
        if self.stop.is_cancelled() {
            return Err(Error::Closed);
        }
        lock(&self.probes).insert(key, (probe.clone(), Instant::now()));
        Ok(probe)
    }

    /// The torrent knows the size of the file.
    async fn size_of(&self, hash: &str, file: &str) -> Option<i64> {
        let (hash, file) = (parse_hash(hash).ok()?, file.parse::<usize>().ok()?);
        let status = self.library.get(hash).await?.status();
        let length = status.file_stats.iter().find(|stat| stat.id == file)?.length;
        i64::try_from(length).ok().filter(|length| *length > 0)
    }

    async fn add_size(&self, probe: &mut Probe, hash: &str, file: &str) {
        if let Some(size) = self.size_of(hash, file).await {
            probe.file_size = size;
        }
    }

    /// The number of the audio track for a viewer who wants this one, or -1 for any.
    pub async fn choose_audio(self: &Arc<Self>, hash: &str, file: &str, wanted: i64) -> Result<i64, Error> {
        if hash.contains(SEPARATOR) {
            return Err(Error::Source);
        }
        Ok(self.probe(hash, file).await?.choose_audio(wanted, &self.config().audio_lang))
    }

    // ----- tasks

    /// Finds the task of a viewer, or makes one. The film it had before is ended.
    pub async fn open(self: &Arc<Self>, hash: &str, viewer: &str, file: &str, audio: i64) -> Result<Arc<Task>, Error> {
        if hash.is_empty() || file.is_empty() || hash.contains(SEPARATOR) {
            return Err(Error::Source);
        }
        let id = task_id(hash, viewer);
        loop {
            if self.stop.is_cancelled() {
                return Err(Error::Closed);
            }
            let (service, new_id, file_id) = (Arc::clone(self), id.clone(), file.to_owned());
            let task = self.creating.join(&id, async move { service.create(new_id, file_id, audio).await }).await?;
            // somebody else may have asked for another film under the same name
            if task.film.file == file && task.film.audio == audio && !task.is_removed() {
                return Ok(task);
            }
        }
    }

    async fn create(self: Arc<Self>, id: String, file: String, audio: i64) -> Result<Arc<Task>, Error> {
        if let Some(task) = self.find(&id).filter(|task| task.film.file == file && task.film.audio == audio) {
            return Ok(task);
        }
        let config = self.config();
        let hash = hash_of(&id).to_owned();
        let probe = self.probe(&hash, &file).await?;
        let url = pipeline_source(&self.own_url, &config, &hash, &file);
        let size = u64::try_from(probe.file_size).unwrap_or(0);
        let duration = u64::try_from(probe.duration_ns).unwrap_or(0);
        let cues = if film::uses_cues(&config, &probe) { cues::read(&url, size, duration).await } else { None };
        let task = Task::create(Film { id: id.clone(), file, audio, url, probe, cues, config }).await?;

        let removed = {
            let mut tasks = lock(&self.tasks);
            if self.stop.is_cancelled() {
                None
            } else {
                let replaced = tasks.insert(id.clone(), Arc::clone(&task));
                let mut removed = self.evict(&mut tasks, &id);
                removed.extend(replaced);
                Some(removed)
            }
        };
        let Some(removed) = removed else {
            task.remove().await;
            return Err(Error::Closed);
        };
        remove_all(removed).await;
        Ok(task)
    }

    /// Takes out tasks if there are more than allowed: first the one that was not used for the
    /// longest time, but never `newest`.
    fn evict(&self, tasks: &mut HashMap<String, Arc<Task>>, newest: &str) -> Vec<Arc<Task>> {
        let limit = usize::try_from(self.config().max_tasks).unwrap_or(0);
        let excess = if limit == 0 { 0 } else { tasks.len().saturating_sub(limit) };
        let mut ids: Vec<_> = tasks.iter().filter(|(id, _)| *id != newest).collect();
        ids.sort_by_key(|(_, task)| task.last_active());
        let ids: Vec<String> = ids.into_iter().take(excess).map(|(id, _)| id.clone()).collect();
        ids.iter().filter_map(|id| tasks.remove(id)).collect()
    }

    pub fn find(&self, id: &str) -> Option<Arc<Task>> {
        let task = lock(&self.tasks).get(id).cloned()?;
        self.touch(&task);
        Some(task)
    }

    /// A task of any viewer of a torrent
    pub fn find_any(&self, hash: &str) -> Option<Arc<Task>> {
        let task = lock(&self.tasks).iter().find(|(id, _)| hash_of(id) == hash).map(|(_, task)| Arc::clone(task))?;
        self.touch(&task);
        Some(task)
    }

    /// Notes that the viewer is there. The torrent stays for the time from the settings after that.
    fn touch(&self, task: &Task) {
        task.touch();
        if let Ok(hash) = parse_hash(task.film.hash()) {
            self.library.touch(hash);
        }
    }

    /// Statistics of a torrent if somebody watches it.
    pub async fn heartbeat(&self, id: &str) -> Option<Heartbeat> {
        let is_hash = !id.contains(SEPARATOR);
        let task = self.find(id).or_else(|| self.find_any(id).filter(|_| is_hash))?;
        let hash = task.film.hash().to_owned();
        let found = match parse_hash(&hash) {
            Ok(hash) => self.library.get(hash).await,
            Err(_) => None,
        };
        if let Some(Found::Live(entry)) = &found
            && let Some(state) = entry.cache_state()
        {
            return Some(Heartbeat::Cache(state));
        }
        Some(Heartbeat::Torrent { hash, torrent: found.map(|found| found.status()) })
    }

    /// Ends the task of a viewer, and with `drops` the torrent too if nobody else watches it.
    pub async fn remove(&self, id: &str, drops: bool) -> bool {
        // the viewer may have left before the film was open
        self.creating.wait(id).await;
        let Some(task) = lock(&self.tasks).remove(id) else { return false };
        remove_all(vec![task]).await;
        let is_watched = lock(&self.tasks).keys().any(|other| hash_of(other) == hash_of(id));
        match parse_hash(hash_of(id)) {
            Ok(hash) if drops && !is_watched => self.library.drop_unwatched(hash).await,
            Ok(hash) => self.library.touch(hash),
            Err(_) => {}
        }
        true
    }

    /// Ends the tasks of all viewers of a torrent.
    pub async fn remove_torrent(&self, hash: &str) {
        let removed = {
            let mut tasks = lock(&self.tasks);
            let ids: Vec<String> = tasks.keys().filter(|id| hash_of(id).eq_ignore_ascii_case(hash)).cloned().collect();
            ids.iter().filter_map(|id| tasks.remove(id)).collect()
        };
        remove_all(removed).await;
    }

    /// Pauses tasks nobody uses, and removes them later. A pipeline reads its film even if nobody
    /// watches, so it must not go on for longer than the torrent has to stay.
    async fn clean_up(&self) {
        let (now, inactive) = (Instant::now(), self.config().inactive_time());
        let patience = inactive.min(self.library.disconnect_timeout().max(MIN_PATIENCE));
        let (Some(freeze), remove) = (now.checked_sub(patience), now.checked_sub(inactive + REMOVE_DELAY)) else { return };
        let (mut removed, mut inactive) = (Vec::new(), Vec::new());
        lock(&self.tasks).retain(|_, task| {
            if task.is_busy() {
                self.touch(task);
            }
            let last_active = task.last_active();
            let is_kept = remove.is_none_or(|time| last_active >= time);
            if !is_kept {
                removed.push(Arc::clone(task));
            } else if last_active < freeze && task.is_running() {
                inactive.push(Arc::clone(task));
            }
            is_kept
        });
        remove_all(removed).await;
        join_all(inactive.iter().map(|task| task.freeze_if_inactive(freeze))).await;
    }

    /// Ends everything when the server stops.
    pub async fn shutdown(&self) {
        self.stop.cancel();
        let tasks = std::mem::take(&mut *lock(&self.tasks));
        remove_all(tasks.into_values().collect()).await;
    }
}

/// Goes on if the client leaves.
async fn remove_all(tasks: Vec<Arc<Task>>) {
    if !tasks.is_empty() {
        let removal = async move { join_all(tasks.iter().map(|task| task.remove())).await };
        let _ = tokio::spawn(removal).await;
        crate::memory::give_back(&tokio::runtime::Handle::current());
    }
}

/// Gets the result when it is there.
type Call<T> = watch::Receiver<Option<Result<T, Error>>>;

/// Work that several requests wait for, but that is done only once. It goes on if they leave.
struct Calls<K, T>(Mutex<HashMap<K, Call<T>>>);

impl<K, T> Default for Calls<K, T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Clone + Eq + Hash + Send + 'static, T: Clone + Send + Sync + 'static> Calls<K, T> {
    /// Waits until the work is done if there is any.
    async fn wait<Q: Eq + Hash + ?Sized>(&self, key: &Q)
    where
        K: Borrow<Q>,
    {
        let call = lock(&self.0).get(key).cloned();
        if let Some(mut call) = call {
            let _ = call.wait_for(Option::is_some).await;
        }
    }

    async fn join(self: &Arc<Self>, key: &K, work: impl Future<Output = Result<T, Error>> + Send + 'static) -> Result<T, Error> {
        let mut result = {
            let mut calls = lock(&self.0);
            match calls.get(key) {
                // the work of one that has panicked will never end
                Some(call) if call.has_changed().is_ok() => call.clone(),
                _ => {
                    let (sender, result) = watch::channel(None);
                    calls.insert(key.clone(), result.clone());
                    let (calls, key) = (Arc::clone(self), key.clone());
                    tokio::spawn(async move {
                        let result = work.await;
                        lock(&calls.0).remove(&key);
                        let _ = sender.send(Some(result));
                    });
                    result
                }
            }
        };
        let result = result.wait_for(Option::is_some).await;
        result.ok().and_then(|result| result.clone()).unwrap_or(Err(Error::Closed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::time::sleep;

    #[test]
    fn names_of_tasks() {
        assert_eq!((task_id("abc", "tv-1_x"), task_id("abc", "")), ("abc.tv-1_x".to_owned(), "abc".to_owned()));
        assert_eq!((task_id("abc", "a/b"), task_id("abc", &"x".repeat(65))), ("abc".to_owned(), "abc".to_owned()));
        assert_eq!((hash_of("abc.tv"), hash_of("abc")), ("abc", "abc"));
    }

    #[test]
    fn where_films_are_read_from() {
        let mut config = Config::default();
        assert_eq!(source("http://h", &config, "a b", "1"), "http://h/stream/?link=a+b&index=1&play");
        config.source = "play".to_owned();
        assert_eq!(source("http://h", &config, "a b", "1/2"), "http://h/play/a%20b/1%2F2");
        assert_eq!(pipeline_source("http://h", &config, "a", "1"), "http://h/play/a/1?pipeline");
        config.source.clear();
        assert_eq!(pipeline_source("http://h", &config, "a", "1"), "http://h/stream/?link=a&index=1&play&pipeline");
    }

    #[tokio::test(start_paused = true)]
    async fn work_is_done_once() {
        let (calls, count) = (Arc::new(Calls::default()), Arc::new(AtomicU32::new(0)));
        let work = |count: &Arc<AtomicU32>| {
            let count = Arc::clone(count);
            async move {
                sleep(Duration::from_secs(1)).await;
                match count.fetch_add(1, Ordering::Relaxed) {
                    2 => panic!("on purpose"),
                    3 => Err(Error::Video),
                    number => Ok(number),
                }
            }
        };
        // the one who has started it leaves
        let first = tokio::time::timeout(Duration::from_millis(10), calls.join(&1, work(&count)));
        assert!(first.await.is_err());
        let (a, b) = tokio::join!(calls.join(&1, work(&count)), calls.join(&1, work(&count)));
        assert_eq!((a, b), (Ok(0), Ok(0)));
        assert_eq!(calls.join(&1, work(&count)).await, Ok(1), "it is not remembered");
        assert_eq!(calls.join(&1, work(&count)).await, Err(Error::Closed));
        assert_eq!(calls.join(&1, work(&count)).await, Err(Error::Video), "it works again after a panic");
        assert!(lock(&calls.0).is_empty());
    }
}
