//! A torrent that is running, with what the server knows about it.

use super::status::{CacheState, Stat, TorrentStatus, file_stats};
use super::{Details, Library};
use crate::config::{InfoHash, TorrentRecord};
use crate::engine::metainfo::Info;
use crate::engine::torrent::Torrent;
use crate::engine::torrshash::TorrsHash;
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use portable_atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;
use tokio::time::Instant;

pub struct Entry {
    pub torrent: Arc<Torrent>,
    library: Weak<Library>,
    state: Mutex<State>,
    /// The last `torrs://` token and what it was made of: the status is asked for every second
    token: Mutex<(TorrsHash, String)>,
}

struct State {
    details: Details,
    timestamp: i64,
    /// From the database, before the info is known
    size: i64,
    stat: Stat,
    /// When it is closed if nobody uses it
    expires: Instant,
    speed: Speed,
    preloaded: u64,
    preload_size: u64,
    bit_rate: String,
    duration: f64,
    /// The file that was played first, and the work that fills the cache for it
    first_play: Option<(usize, Shared<BoxFuture<'static, ()>>)>,
}

struct Speed {
    download: f64,
    upload: f64,
    /// Bytes counted and the time at the last measurement
    read: u64,
    written: u64,
    measured: Instant,
}

impl Entry {
    pub(super) fn new(torrent: Arc<Torrent>, library: Weak<Library>, lifetime: Duration) -> Arc<Self> {
        let now = Instant::now();
        let speed = Speed { download: 0.0, upload: 0.0, read: 0, written: 0, measured: now };
        let state = State {
            details: Details::default(),
            timestamp: chrono::Utc::now().timestamp(),
            size: 0,
            stat: Stat::Added,
            expires: now + lifetime,
            speed,
            preloaded: 0,
            preload_size: 0,
            bit_rate: String::new(),
            duration: 0.0,
            first_play: None,
        };
        Arc::new(Self { torrent, library, state: Mutex::new(state), token: Mutex::default() })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn hash(&self) -> InfoHash {
        self.torrent.hash
    }

    pub fn info(&self) -> Option<Arc<Info>> {
        self.torrent.info()
    }

    /// The name from the info, or from the link, or else the hash.
    pub fn name(&self) -> String {
        match self.info() {
            Some(info) => info.name.clone(),
            None if self.torrent.name.is_empty() => format!("infohash:{}", self.hash()),
            None => self.torrent.name.clone(),
        }
    }

    pub fn details(&self) -> Details {
        self.state().details.clone()
    }

    pub fn change_details(&self, change: impl FnOnce(&mut Details)) {
        change(&mut self.state().details);
    }

    pub fn timestamp(&self) -> i64 {
        self.state().timestamp
    }

    pub fn stat(&self) -> Stat {
        self.state().stat
    }

    /// Takes over what is saved about the torrent.
    pub(super) fn restore(&self, record: &TorrentRecord) {
        let mut state = self.state();
        state.details = Details::of_record(record);
        (state.timestamp, state.size) = (record.timestamp, record.size);
    }

    /// Keeps the torrent running for at least this long.
    pub fn extend(&self, time: Duration) {
        let mut state = self.state();
        state.expires = state.expires.max(Instant::now() + time);
    }

    /// Keeps it running for the time set in the settings.
    pub fn touch(&self) {
        if let Some(library) = self.library.upgrade() {
            self.extend(library.disconnect_timeout());
        }
    }

    /// Waits until the files are known. If nobody has the info in time, the torrent is closed.
    pub async fn ready(self: &Arc<Self>) -> bool {
        {
            let mut state = self.state();
            match state.stat {
                Stat::Closed => return false,
                Stat::Preload => return true,
                Stat::Working if self.info().is_some() => {
                    drop(state);
                    self.touch();
                    return true;
                }
                _ => state.stat = Stat::GettingInfo,
            }
        }
        // in a task of its own: it goes on if the client that has asked leaves
        let entry = Arc::clone(self);
        tokio::spawn(async move { entry.wait_info().await }).await.unwrap_or(false)
    }

    async fn wait_info(self: &Arc<Self>) -> bool {
        let Some(library) = self.library.upgrade() else { return false };
        let patience = Duration::from_secs(60) + library.disconnect_timeout();
        let info = tokio::time::timeout(patience, self.torrent.wait_info()).await.ok().flatten();
        if info.is_none() {
            library.close(self);
            return false;
        }
        {
            let mut state = self.state();
            match state.stat {
                Stat::GettingInfo => state.stat = Stat::Working,
                Stat::Closed => return false,
                _ => {}
            }
        }
        self.touch();
        true
    }

    /// Changes the state only from one to another. Returns whether it was so.
    pub(super) fn switch(&self, from: Stat, to: Stat) -> bool {
        let mut state = self.state();
        let is_so = state.stat == from;
        if is_so {
            state.stat = to;
        }
        is_so
    }

    /// Ends the torrent; the library must have forgotten it already.
    pub(super) fn end(&self) {
        self.state().stat = Stat::Closed;
        self.torrent.close();
    }

    /// The first call for a torrent starts the work. Returns it as long as it concerns this file.
    pub(super) fn first_play(&self, file: usize, work: impl FnOnce() -> BoxFuture<'static, ()>) -> Option<Shared<BoxFuture<'static, ()>>> {
        let mut state = self.state();
        let (first, work) = state.first_play.get_or_insert_with(|| (file, work().shared()));
        (*first == file).then(|| work.clone())
    }

    pub(super) fn set_preload_size(&self, size: u64) {
        self.state().preload_size = size;
    }

    pub(super) fn set_media(&self, bit_rate: String, duration: f64) {
        let mut state = self.state();
        (state.bit_rate, state.duration) = (bit_rate, duration);
    }

    /// Whether nobody has used it for a while.
    pub(super) fn is_expired(&self) -> bool {
        let is_unused = self.info().is_some() && self.torrent.reader_count() == 0;
        let state = self.state();
        is_unused && state.expires < Instant::now() && matches!(state.stat, Stat::Working | Stat::Closed)
    }

    /// Measures the speed; to be called every second.
    pub(super) fn tick(&self) {
        self.torrent.tick();
        let count = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let stats = &self.torrent.stats;
        let (read, written) = (count(&stats.read), count(&stats.written));
        let filled = self.filled();
        let mut state = self.state();
        state.preloaded = filled.unwrap_or(0);
        let speed = &mut state.speed;
        let time = speed.measured.elapsed().as_secs_f64().max(0.001);
        if filled.is_some() {
            speed.download = read.saturating_sub(speed.read) as f64 / time;
            speed.upload = written.saturating_sub(speed.written) as f64 / time;
        }
        (speed.read, speed.written, speed.measured) = (read, written, Instant::now());
    }

    /// Bytes in the cache; `None` before there is one.
    fn filled(&self) -> Option<u64> {
        let (_, pieces, _) = self.torrent.cache_state()?;
        Some(pieces.values().map(|piece| piece.size).sum())
    }

    pub fn status(&self) -> TorrentStatus {
        let count = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let (info, stats) = (self.info(), &self.torrent.stats);
        let peers = *stats.peers.lock().unwrap_or_else(PoisonError::into_inner);
        let loaded_size = self.torrent.downloaded();
        let state = self.state();
        let Details { title, category, poster, data } = state.details.clone();
        let mut status = TorrentStatus {
            title,
            category,
            poster,
            data,
            timestamp: state.timestamp,
            name: self.name(),
            hash: self.hash().to_string(),
            loaded_size,
            torrent_size: state.size,
            preloaded_bytes: state.preloaded,
            preload_size: state.preload_size,
            download_speed: state.speed.download,
            upload_speed: state.speed.upload,
            total_peers: peers.total,
            pending_peers: peers.pending,
            active_peers: peers.active,
            connected_seeders: peers.seeders,
            half_open_peers: peers.half_open,
            bytes_written: count(&stats.written),
            bytes_written_data: count(&stats.written_data),
            bytes_read: count(&stats.read),
            bytes_read_data: count(&stats.read_data),
            bytes_read_useful_data: count(&stats.read_useful),
            chunks_written: count(&stats.chunks_written),
            chunks_read: count(&stats.chunks_read),
            chunks_read_useful: count(&stats.chunks_useful),
            chunks_read_wasted: count(&stats.chunks_read).saturating_sub(count(&stats.chunks_useful)),
            pieces_dirtied_good: count(&stats.pieces_good),
            pieces_dirtied_bad: count(&stats.pieces_bad),
            duration_seconds: state.duration,
            bit_rate: state.bit_rate.clone(),
            ..TorrentStatus::with_stat(state.stat)
        };
        drop(state);
        if let Some(info) = info {
            status.torrent_size = i64::try_from(info.length).unwrap_or(i64::MAX);
            status.file_stats = file_stats(&info);
            status.torrs_hash = self.torrs_token(&status);
        }
        status
    }

    fn torrs_token(&self, status: &TorrentStatus) -> String {
        let content = TorrsHash {
            hash: self.hash(),
            title: status.title.clone(),
            poster: status.poster.clone(),
            category: status.category.clone(),
            trackers: self.torrent.trackers.first().cloned().unwrap_or_default(),
            size: status.torrent_size,
        };
        let mut token = self.token.lock().unwrap_or_else(PoisonError::into_inner);
        if token.0 != content {
            *token = (content.clone(), content.pack());
        }
        token.1.clone()
    }

    /// `None` before the files are known.
    pub fn cache_state(&self) -> Option<CacheState> {
        let info = self.info()?;
        let (capacity, pieces, readers) = self.torrent.cache_state()?;
        Some(CacheState {
            hash: self.hash().to_string(),
            capacity,
            filled: pieces.values().map(|piece| piece.size).sum(),
            pieces_length: info.piece_length,
            pieces_count: info.piece_count(),
            torrent: self.status(),
            pieces,
            readers,
        })
    }

    /// What is saved about the torrent, except for its data.
    pub(super) fn record(&self) -> TorrentRecord {
        let info = self.info();
        let details = self.details();
        let size = match self.state().size {
            0 => info.as_ref().map_or(0, |info| i64::try_from(info.length).unwrap_or(i64::MAX)),
            size => size,
        };
        let tier = |tier: &Vec<String>| (!tier.is_empty()).then(|| tier.clone());
        let trackers = &self.torrent.trackers;
        TorrentRecord {
            trackers: (!trackers.is_empty()).then(|| trackers.iter().map(tier).collect()),
            info_hash: self.hash(),
            info_bytes: info.map(|info| info.raw.to_vec()),
            display_name: self.torrent.name.clone(),
            title: details.title,
            category: details.category,
            poster: details.poster,
            data: details.data,
            timestamp: self.timestamp(),
            size,
            ..TorrentRecord::default()
        }
    }
}
