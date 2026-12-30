//! The torrents of the server: those that run and those that are saved.

pub mod entry;
mod folders;
pub mod link;
mod poster;
mod preload;
pub mod status;

use crate::cli::Args;
use crate::config::{BtSets, InfoHash, Store, TorrentRecord};
use crate::engine::metainfo::Spec;
use crate::engine::retrackers::{self, TrackerList};
use crate::engine::session::{Config, Engine};
use entry::Entry;
use poster::Poster;
use status::{SavedFiles, TorrentStatus};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

/// How often the engine is tried to be started: its port may still be in use.
const START_ATTEMPTS: usize = 30;

/// What a user can set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    pub title: String,
    pub category: String,
    pub poster: String,
    /// Belongs to the client; by default it is the list of files
    pub data: String,
}

impl Details {
    fn of_record(record: &TorrentRecord) -> Self {
        Self {
            title: record.title.clone(),
            category: record.category.clone(),
            poster: record.poster.clone(),
            data: record.data.clone(),
        }
    }

    /// Takes what is not set from the other.
    pub fn fill_from(&mut self, other: &Self) {
        let pairs = [
            (&mut self.title, &other.title),
            (&mut self.category, &other.category),
            (&mut self.poster, &other.poster),
            (&mut self.data, &other.data),
        ];
        for (own, other) in pairs {
            if own.is_empty() {
                own.clone_from(other);
            }
        }
    }
}

pub enum Found {
    Live(Arc<Entry>),
    /// Saved, but not running yet
    Saved(Box<TorrentRecord>),
}

impl Found {
    pub fn details(&self) -> Details {
        match self {
            Self::Live(entry) => entry.details(),
            Self::Saved(record) => Details::of_record(record),
        }
    }

    pub fn hash(&self) -> InfoHash {
        match self {
            Self::Live(entry) => entry.hash(),
            Self::Saved(record) => record.info_hash,
        }
    }

    pub fn timestamp(&self) -> i64 {
        match self {
            Self::Live(entry) => entry.timestamp(),
            Self::Saved(record) => record.timestamp,
        }
    }

    pub fn status(&self) -> TorrentStatus {
        match self {
            Self::Live(entry) => entry.status(),
            Self::Saved(record) => TorrentStatus::of_record(record),
        }
    }
}

/// `data` of a torrent whose client has not set its own.
fn default_data(info: Option<&crate::engine::metainfo::Info>) -> String {
    String::from_utf8(crate::gojson::to_vec(&SavedFiles::new(info)).unwrap_or_default()).unwrap_or_default()
}

#[derive(Debug, thiserror::Error)]
#[error("BT client not connected")]
pub struct NotConnected;

pub struct Library {
    args: Args,
    pub store: Arc<Store>,
    trackers: Arc<TrackerList>,
    engine: RwLock<Option<Arc<Engine>>>,
    entries: Mutex<HashMap<InfoHash, Arc<Entry>>>,
    /// Held while the engine is restarted
    restart: tokio::sync::Mutex<()>,
    /// Where the server reaches itself
    own_url: String,
    runtime: Handle,
    stop: CancellationToken,
}

pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(err) => std::panic::resume_unwind(err.into_panic()),
    }
}

impl Library {
    /// Starts the engine and everything that works in the background. Must run inside a Tokio
    /// runtime.
    pub fn start(args: Args, store: Arc<Store>, own_url: String, stop: CancellationToken) -> Arc<Self> {
        folders::import_old_database(&store);
        let library = Arc::new(Self {
            trackers: TrackerList::start(Arc::clone(&store), args.offline, stop.clone()),
            engine: RwLock::default(),
            entries: Mutex::default(),
            restart: tokio::sync::Mutex::default(),
            own_url,
            runtime: Handle::current(),
            args,
            store,
            stop,
        });
        if let Err(err) = library.start_engine() {
            tracing::error!("connect error, retrying: {err}");
            let library = Arc::clone(&library);
            tokio::spawn(async move { library.restart_engine().await });
        }
        tokio::spawn(Arc::clone(&library).watch());
        tokio::spawn(folders::clean_cache(Arc::clone(&library.store)));
        if let Some(dir) = library.args.torrents_dir.clone() {
            tokio::spawn(folders::watch_torrents(Arc::clone(&library), dir));
        }
        library
    }

    /// Without an engine and a network, for tests
    #[cfg(test)]
    fn offline(store: Arc<Store>) -> Arc<Self> {
        let stop = CancellationToken::new();
        Arc::new(Self {
            trackers: TrackerList::start(Arc::clone(&store), true, stop.clone()),
            engine: RwLock::default(),
            entries: Mutex::default(),
            restart: tokio::sync::Mutex::default(),
            own_url: String::new(),
            runtime: Handle::current(),
            args: Args::default(),
            store,
            stop,
        })
    }

    fn start_engine(&self) -> std::io::Result<()> {
        let config = Config::new(&self.args, &self.store.sets(), &self.store);
        let engine = Engine::start(config)?;
        *self.engine.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(engine));
        Ok(())
    }

    fn engine(&self) -> Option<Arc<Engine>> {
        self.engine.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn entries(&self) -> MutexGuard<'_, HashMap<InfoHash, Arc<Entry>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stops the engine and starts it with the current settings.
    async fn restart_engine(self: &Arc<Self>) {
        let _restart = self.restart.lock().await;
        self.stop_engine().await;
        for attempt in 1..=START_ATTEMPTS {
            if self.stop.is_cancelled() {
                return;
            }
            let library = Arc::clone(self);
            match blocking(move || library.start_engine()).await {
                Ok(()) => return,
                Err(err) => tracing::error!("connect error, attempt {attempt}: {err}"),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        tracing::error!("connect failed: torrents do not work until the settings are saved or the server is restarted");
    }

    /// Closes all torrents and connections.
    async fn stop_engine(&self) {
        let engine = self.engine.write().unwrap_or_else(PoisonError::into_inner).take();
        let entries: Vec<_> = self.entries().drain().map(|(_, entry)| entry).collect();
        entries.iter().for_each(|entry| entry.end());
        if let Some(engine) = engine {
            blocking(move || engine.shutdown()).await;
        }
    }

    /// Stops the engine for good, also one that is being restarted. `stop` must be cancelled.
    pub async fn shutdown(&self) {
        let _restart = self.restart.lock().await;
        self.stop_engine().await;
    }

    /// Saves settings, or the defaults if there are none, and applies them. This closes all
    /// torrents. If they cannot be saved, nothing changes.
    pub async fn change_settings(self: &Arc<Self>, sets: Option<BtSets>) -> crate::config::Result<()> {
        if self.store.read_only() {
            tracing::warn!("Settings are not changed: read-only mode");
            return Ok(());
        }
        let store = Arc::clone(&self.store);
        blocking(move || match sets {
            Some(sets) => store.set_sets(sets),
            None => store.set_default_sets(),
        })
        .await
        .inspect_err(|err| tracing::error!("Error saving settings: {err}"))?;
        self.trackers.invalidate();
        // like the save itself, it goes on if the client leaves
        let library = Arc::clone(self);
        let _ = tokio::spawn(async move { library.restart_engine().await }).await;
        Ok(())
    }

    pub fn disconnect_timeout(&self) -> Duration {
        Duration::from_secs(u64::try_from(self.store.sets().torrent_disconnect_timeout).unwrap_or(0))
    }

    /// Largest file that may be streamed (`--maxsize`)
    pub fn max_size(&self) -> Option<u64> {
        self.args.max_size.as_ref()?.parse().ok().filter(|size| *size > 0)
    }

    /// The port for peers, 0 if the engine does not run.
    pub fn engine_port(&self) -> u16 {
        self.engine().map_or(0, |engine| engine.port)
    }

    /// The addresses at which the Internet sees this computer, as far as they are known.
    pub fn public_ips(&self) -> Vec<IpAddr> {
        let ips = self.engine().map(|engine| engine.public_ips()).unwrap_or_default();
        ips.v4.map(IpAddr::from).into_iter().chain(ips.v6.map(IpAddr::from)).collect()
    }

    /// Describes all connections for people.
    pub async fn engine_status(&self) -> String {
        match self.engine() {
            Some(engine) => engine.status().await,
            None => "Torrent client is not connected\n".to_owned(),
        }
    }

    // ---- torrents ----

    /// Runs a torrent. If it runs already, that one is returned with the new trackers added.
    pub async fn add(self: &Arc<Self>, mut spec: Spec, details: Details) -> Result<Arc<Entry>, NotConnected> {
        let (store, hash) = (Arc::clone(&self.store), spec.hash);
        let (saved, more_trackers) = blocking(move || (store.torrent(hash), retrackers::from_file(store.dir()))).await;
        match self.store.sets().retrackers_mode {
            1 => spec.trackers.push(self.trackers.current()),
            2 => spec.trackers.clear(),
            3 => spec.trackers = vec![self.trackers.current()],
            _ => {}
        }
        if !more_trackers.is_empty() {
            spec.trackers.push(more_trackers);
        }
        if spec.info.is_none() {
            spec.info = saved.as_ref().and_then(|record| Spec::from_record(record).info);
        }
        let entry = self.run(spec)?;
        let info_name = entry.info().map(|info| info.name.clone());
        entry.change_details(|current| {
            current.fill_from(&details);
            if let Some(record) = &saved {
                current.fill_from(&Details::of_record(record));
            }
            if let (true, Some(name)) = (current.title.is_empty(), info_name) {
                current.title = name;
            }
        });
        Ok(entry)
    }

    fn run(self: &Arc<Self>, spec: Spec) -> Result<Arc<Entry>, NotConnected> {
        // in this order: an engine that is being stopped ends all torrents that are here by then
        let mut entries = self.entries();
        let engine = self.engine().ok_or(NotConnected)?;
        if let Some(entry) = entries.get(&spec.hash) {
            if let Some(info) = spec.info {
                entry.torrent.set_info(info);
            }
            engine.add_trackers(spec.hash, spec.trackers.concat());
            return Ok(Arc::clone(entry));
        }
        let hash = spec.hash;
        let torrent = engine.add(spec, self.runtime.clone());
        let lifetime = self.disconnect_timeout().min(Duration::from_secs(60));
        let entry = Entry::new(torrent, Arc::downgrade(self), lifetime);
        entries.insert(hash, Arc::clone(&entry));
        Ok(entry)
    }

    /// Finds a torrent. One that is only saved is started in the background.
    pub async fn get(self: &Arc<Self>, hash: InfoHash) -> Option<Found> {
        let live = self.entries().get(&hash).cloned();
        if let Some(entry) = live {
            entry.extend(self.disconnect_timeout().min(Duration::from_secs(60)));
            return Some(Found::Live(entry));
        }
        let store = Arc::clone(&self.store);
        let record = blocking(move || store.torrent(hash)).await?;
        tokio::spawn({
            let (library, record) = (Arc::clone(self), record.clone());
            async move {
                if let Some(entry) = library.start_saved(&record).await {
                    entry.ready().await;
                }
            }
        });
        Some(Found::Saved(Box::new(record)))
    }

    /// Keeps a torrent that runs for the time from the settings.
    pub fn touch(&self, hash: InfoHash) {
        let live = self.entries().get(&hash).cloned();
        if let Some(entry) = live {
            entry.touch();
        }
    }

    /// Finds a torrent without starting it.
    pub async fn find(&self, hash: InfoHash) -> Option<Found> {
        if let Some(entry) = self.entries().get(&hash).cloned() {
            return Some(Found::Live(entry));
        }
        let store = Arc::clone(&self.store);
        blocking(move || store.torrent(hash)).await.map(|record| Found::Saved(Box::new(record)))
    }

    /// Whether a torrent is here, without starting it.
    pub async fn contains(&self, hash: InfoHash) -> bool {
        let store = Arc::clone(&self.store);
        self.entries().contains_key(&hash) || blocking(move || store.torrent(hash)).await.is_some()
    }

    async fn start_saved(self: &Arc<Self>, record: &TorrentRecord) -> Option<Arc<Entry>> {
        tracing::info!("New torrent {}", record.info_hash);
        let entry = self.add(Spec::from_record(record), Details::default()).await;
        let entry = entry.inspect_err(|err| tracing::error!("error add torrent: {err}")).ok()?;
        entry.restore(record);
        Some(entry)
    }

    /// Makes sure that a torrent runs. `None` if the engine is off.
    pub async fn load(self: &Arc<Self>, found: Found) -> Option<Arc<Entry>> {
        match found {
            Found::Live(entry) => Some(entry),
            Found::Saved(record) => self.start_saved(&record).await,
        }
    }

    /// All torrents, the newest first.
    pub async fn list(&self) -> Vec<Found> {
        let store = Arc::clone(&self.store);
        let saved = blocking(move || store.torrents()).await;
        let entries = self.entries().clone();
        let saved = saved.into_iter().filter(|record| !entries.contains_key(&record.info_hash));
        let mut list: Vec<Found> = saved.map(|record| Found::Saved(Box::new(record))).collect();
        list.extend(entries.values().cloned().map(Found::Live));
        list.sort_by_cached_key(|found| {
            std::cmp::Reverse((found.timestamp(), found.details().title))
        });
        list
    }

    /// Changes title, poster and category, and `data` if it is not empty. An empty title becomes
    /// the name of the torrent.
    pub async fn set(self: &Arc<Self>, hash: InfoHash, mut details: Details) {
        let store = Arc::clone(&self.store);
        let saved = blocking(move || store.torrent(hash)).await;
        let mut entry = self.entries().get(&hash).cloned();
        if let (true, None, Some(record)) = (details.title.is_empty(), &entry, &saved) {
            entry = self.start_saved(record).await;
            if let Some(entry) = &entry {
                entry.ready().await;
            }
        }
        if let (true, Some(info)) = (details.title.is_empty(), entry.as_ref().and_then(|entry| entry.info())) {
            details.title.clone_from(&info.name);
        }
        let change = |current: &mut Details| {
            let data = if details.data.is_empty() { current.data.clone() } else { details.data.clone() };
            *current = Details { data, ..details.clone() };
        };
        if let Some(entry) = &entry {
            entry.change_details(change);
        }
        if let Some(mut record) = saved {
            let mut current = Details::of_record(&record);
            change(&mut current);
            Details { title: record.title, category: record.category, poster: record.poster, data: record.data } = current;
            self.save_record(record).await;
        }
    }

    /// Saves a running torrent. Returns whether it is in the database now.
    pub async fn save(&self, entry: &Entry) -> bool {
        tracing::info!("save to db: {}", entry.hash());
        entry.change_details(|details| {
            if details.data.is_empty() {
                details.data = default_data(entry.info().as_deref());
            }
        });
        self.save_record(entry.record()).await
    }

    async fn save_record(&self, mut record: TorrentRecord) -> bool {
        if record.data.is_empty() {
            record.data = default_data(None);
        }
        let (store, hash) = (Arc::clone(&self.store), record.info_hash);
        let old = blocking(move || store.torrent(hash)).await.map(|record| record.poster).unwrap_or_default();
        let is_new = !record.poster.is_empty() && record.poster != old;
        let poster = is_new.then(|| std::mem::replace(&mut record.poster, old.clone()));
        let is_saved = self.write(move |store| store.save_torrent(&record)).await;
        // the check may take seconds, and the torrent must not get lost if it is closed meanwhile
        let Some(poster) = poster.filter(|_| is_saved) else { return is_saved };
        let is_usable = match poster::check(&poster, self.args.offline).await {
            Poster::Image => true,
            Poster::Unknown => old.is_empty(),
            Poster::NotImage => false,
        };
        if is_usable {
            // nor must it come back if it has been removed
            self.write(move |store| match store.torrent(hash) {
                Some(record) => store.save_torrent(&TorrentRecord { poster, ..record }),
                None => Ok(()),
            })
            .await;
        }
        is_saved
    }

    async fn write(&self, write: impl FnOnce(&Store) -> crate::config::Result<()> + Send + 'static) -> bool {
        let store = Arc::clone(&self.store);
        let result = blocking(move || write(&store)).await;
        result.inspect_err(|err| tracing::error!("Error saving a torrent: {err}")).is_ok()
    }

    /// Ends a torrent. In read-only mode this is not done while somebody watches it, as others
    /// may use the same server.
    pub fn close(&self, entry: &Arc<Entry>) -> bool {
        if self.store.read_only() && entry.torrent.reader_count() > 0 {
            return false;
        }
        let mut entries = self.entries();
        if entries.get(&entry.hash()).is_some_and(|current| Arc::ptr_eq(current, entry)) {
            entries.remove(&entry.hash());
        }
        drop(entries);
        entry.end();
        true
    }

    pub fn drop_torrent(&self, hash: InfoHash) {
        let entry = self.entries().get(&hash).cloned();
        if let Some(entry) = entry {
            self.close(&entry);
        }
    }

    /// Ends a torrent unless somebody watches it. A connection that has just been closed is noticed
    /// only a moment later.
    pub async fn drop_unwatched(&self, hash: InfoHash) {
        let Some(entry) = self.entries().get(&hash).cloned() else { return };
        for _ in 0..20 {
            if entry.torrent.reader_count() == 0 {
                self.close(&entry);
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        entry.touch();
    }

    /// Ends a torrent and deletes it together with its cache.
    pub async fn remove(&self, hash: InfoHash) {
        if self.store.read_only() {
            return tracing::warn!("Torrent {hash} is not removed: read-only mode");
        }
        let entry = self.entries().get(&hash).cloned();
        if let Some(entry) = entry {
            self.close(&entry);
            if let Some(deletion) = entry.torrent.delete_files() {
                let _ = tokio::time::timeout(Duration::from_secs(5), deletion).await;
            }
        }
        let store = Arc::clone(&self.store);
        blocking(move || {
            folders::remove_cache(&store.sets(), hash);
            if let Err(err) = store.remove_torrent(hash) {
                tracing::error!("Error removing torrent {hash}: {err}");
            }
        })
        .await;
    }

    /// Measures speeds and closes torrents nobody uses.
    async fn watch(self: Arc<Self>) {
        let mut timer = tokio::time::interval(Duration::from_secs(1));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        while self.stop.run_until_cancelled(timer.tick()).await.is_some() {
            let entries: Vec<_> = self.entries().values().cloned().collect();
            for entry in entries {
                if entry.is_expired() {
                    if self.close(&entry) {
                        tracing::info!("Torrent close by timeout {}", entry.hash());
                    }
                } else {
                    entry.tick();
                }
            }
        }
    }
}
