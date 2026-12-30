//! A torrent that is being used: shared by the network thread, readers and the API.

use super::cache::{BLOCK, BlockId, Cache, Job, Limits, Overview, Pace, PeerKey, PieceState, Read, ReaderKey, ReaderKind, ReaderState};
use super::disk::{self, PieceDir};
use super::metainfo::{Info, Spec, TorrentFile};
use crate::config::InfoHash;
use crate::memory;
use bytes::Bytes;
use sha1::{Digest, Sha1};
use portable_atomic::AtomicU64;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::future::Future;
use std::io;
use std::net::IpAddr;
use std::ops::Range;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncSeek, ReadBuf, SeekFrom};
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Where and how much to cache.
#[derive(Clone, Debug)]
pub struct CacheSettings {
    pub limits: Limits,
    /// `TorrentsSavePath`, if pieces are kept on disk
    pub path: Option<PathBuf>,
    /// Delete the pieces on disk when the torrent is closed
    pub remove_on_drop: bool,
}

/// The counters of [`Stats`] in the order in which Go shows them
pub type Counts = [u64; 12];

/// Counters shown in the status of a torrent. "Chunks" are blocks.
#[derive(Default)]
pub struct Stats {
    pub read: AtomicU64,
    pub read_data: AtomicU64,
    pub read_useful: AtomicU64,
    pub written: AtomicU64,
    pub written_data: AtomicU64,
    pub chunks_read: AtomicU64,
    pub chunks_useful: AtomicU64,
    pub chunks_written: AtomicU64,
    /// Parts of the info
    pub info_chunks: AtomicU64,
    pub pieces_good: AtomicU64,
    pub pieces_bad: AtomicU64,
    pub peers: Mutex<PeerCounts>,
}

impl Stats {
    pub fn counts(&self) -> Counts {
        let [read, useful] = [&self.chunks_read, &self.chunks_useful].map(|count| count.load(Ordering::Relaxed));
        let count = |count: &AtomicU64| count.load(Ordering::Relaxed);
        [
            count(&self.written),
            count(&self.written_data),
            count(&self.read),
            count(&self.read_data),
            count(&self.read_useful),
            count(&self.chunks_written),
            read,
            useful,
            read.saturating_sub(useful),
            count(&self.info_chunks),
            count(&self.pieces_good),
            count(&self.pieces_bad),
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerCounts {
    pub total: usize,
    pub pending: usize,
    pub active: usize,
    pub seeders: usize,
    pub half_open: usize,
}

/// What the network thread has to know about data.
#[derive(Debug)]
pub enum DataEvent {
    /// The data from these peers did not match the hash of the piece
    BadPiece(BTreeSet<PeerKey>),
    GoodPiece(BTreeSet<PeerKey>),
    /// A good copy shows that these peers sent damaged blocks, and that the others did not
    Liars { liars: BTreeSet<PeerKey>, honest: BTreeSet<PeerKey> },
}

/// A block of a damaged piece. Which one is wrong is known when the piece has arrived again.
struct Suspect {
    block: usize,
    peer: PeerKey,
    hash: [u8; 20],
}

/// Damaged pieces to remember; only an attack makes more of them
const MAX_SUSPECT_PIECES: usize = 64;

struct Data {
    cache: Mutex<Cache>,
    dir: Option<PieceDir>,
    /// Work on the disk, done one by one: a piece may be deleted and saved again
    disk_jobs: Mutex<DiskJobs>,
}

#[derive(Default)]
struct DiskJobs {
    queue: VecDeque<Job>,
    is_running: bool,
}

pub struct Torrent {
    pub hash: InfoHash,
    /// The name known before the info is
    pub name: String,
    pub trackers: Vec<Vec<String>>,
    settings: CacheSettings,
    data: OnceLock<Data>,
    info: watch::Sender<Option<Arc<Info>>>,
    pub stats: Stats,
    suspects: Mutex<HashMap<u32, Vec<Suspect>>>,
    /// Data has arrived that a reader may wait for
    data_ready: Arc<Notify>,
    /// The wanted pieces have changed
    work: watch::Sender<()>,
    events: mpsc::UnboundedSender<DataEvent>,
    stop: CancellationToken,
    /// Its thread pool does everything slow
    runtime: Handle,
    disk_error: AtomicBool,
}

impl Torrent {
    pub fn new(spec: Spec, settings: CacheSettings, runtime: Handle) -> (Arc<Self>, mpsc::UnboundedReceiver<DataEvent>) {
        let (events, receiver) = mpsc::unbounded_channel();
        let torrent = Arc::new(Self {
            hash: spec.hash,
            name: spec.name,
            trackers: spec.trackers,
            settings,
            data: OnceLock::new(),
            info: watch::Sender::new(None),
            stats: Stats::default(),
            suspects: Mutex::default(),
            data_ready: Arc::new(Notify::new()),
            work: watch::Sender::new(()),
            events,
            stop: CancellationToken::new(),
            runtime,
            disk_error: AtomicBool::new(false),
        });
        if let Some(info) = spec.info {
            torrent.set_info(info);
        }
        (torrent, receiver)
    }

    /// Creates the cache once the info is known.
    pub fn set_info(&self, info: Arc<Info>) {
        self.data.get_or_init(|| {
            tracing::info!("Create cache for: {} {}", info.name, self.hash);
            let mut on_disk = Vec::new();
            let dir = self.settings.path.as_ref().and_then(|base| match PieceDir::open(base, self.hash) {
                Ok((dir, pieces)) => {
                    let is_whole = |(piece, size): &(u32, u64)| *piece < info.piece_count() && u64::from(info.piece_size(*piece)) == *size;
                    on_disk.extend(pieces.into_iter().filter(is_whole).map(|(piece, _)| piece));
                    Some(dir)
                }
                Err(err) => {
                    tracing::error!("Cannot use {} for the cache, keeping it in memory: {err}", base.display());
                    None
                }
            });
            let mut limits = self.settings.limits;
            if limits.on_disk && dir.is_none() {
                limits.on_disk = false;
                limits.capacity = limits.capacity.min(64 << 20);
            }
            let cache = Mutex::new(Cache::new(Arc::clone(&info), limits, on_disk, Instant::now()));
            Data { cache, dir, disk_jobs: Mutex::default() }
        });
        self.info.send_if_modified(|current| {
            let is_new = current.is_none();
            current.get_or_insert(info);
            is_new
        });
        self.work.send_replace(());
    }

    pub fn info(&self) -> Option<Arc<Info>> {
        self.info.borrow().clone()
    }

    /// Waits for the info; `None` if the torrent is closed before.
    pub async fn wait_info(&self) -> Option<Arc<Info>> {
        let mut receiver = self.info.subscribe();
        let info = self.stop.run_until_cancelled(receiver.wait_for(Option::is_some)).await?;
        info.ok()?.clone()
    }

    pub fn is_closed(&self) -> bool {
        self.stop.is_cancelled()
    }

    pub async fn closed(&self) {
        self.stop.cancelled().await;
    }

    /// Ends all readers and connections, and frees the cache. That on disk is deleted if the
    /// settings say so.
    pub fn close(self: &Arc<Self>) {
        if self.is_closed() {
            return;
        }
        self.stop.cancel();
        self.data_ready.notify_waiters();
        self.work.send_replace(());
        tracing::info!("Close cache for: {} {}", self.info().map_or_else(|| self.name.clone(), |info| info.name.clone()), self.hash);
        if let Some(dir) = self.data.get().and_then(|data| data.dir.as_ref()) {
            dir.release();
        }
        if self.settings.remove_on_drop {
            self.delete_files();
        }
        // Not left to the last owner: the connection of a player on pause may stay for hours
        let torrent = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            if let Some(data) = torrent.data.get() {
                data.cache.lock().unwrap().clear();
            }
        });
        memory::give_back(&self.runtime);
    }

    /// Deletes the pieces on disk; the torrent must be closed.
    pub fn delete_files(self: &Arc<Self>) -> Option<JoinHandle<()>> {
        let base = self.settings.path.clone()?;
        let torrent = Arc::clone(self);
        Some(self.runtime.spawn_blocking(move || {
            // no more jobs start once the torrent is closed, but one may still be running
            let is_busy = || torrent.data.get().is_some_and(|data| data.disk_jobs.lock().unwrap().is_running);
            while is_busy() {
                std::thread::sleep(Duration::from_millis(10));
            }
            disk::remove(&base, torrent.hash);
        }))
    }

    /// Tells when the wanted pieces change.
    pub fn work(&self) -> watch::Receiver<()> {
        self.work.subscribe()
    }

    /// Works with the cache and does what follows from the changes. There is none any more once
    /// the torrent is closed.
    fn with_cache<T: Default>(self: &Arc<Self>, action: impl FnOnce(&mut Cache, &mut Vec<Job>) -> T) -> T {
        let Some(data) = self.data.get() else { return T::default() };
        let mut jobs = Vec::new();
        let (result, has_changed) = {
            let mut cache = data.cache.lock().unwrap();
            if self.is_closed() {
                return T::default();
            }
            let result = action(&mut cache, &mut jobs);
            (result, cache.update(&mut jobs))
        };
        if has_changed {
            self.work.send_replace(());
        }
        jobs.into_iter().for_each(|job| self.run_job(data, job));
        result
    }

    fn run_job(self: &Arc<Self>, data: &Data, job: Job) {
        if self.is_closed() {
            return;
        }
        let torrent = Arc::clone(self);
        if let Job::Check { piece, data } = job {
            self.runtime.spawn_blocking(move || torrent.check(piece, &data));
            return;
        }
        let mut jobs = data.disk_jobs.lock().unwrap();
        jobs.queue.push_back(job);
        if !std::mem::replace(&mut jobs.is_running, true) {
            self.runtime.spawn_blocking(move || torrent.work_on_disk());
        }
    }

    fn is_good(&self, piece: u32, data: &[u8]) -> bool {
        self.info().is_some_and(|info| Sha1::digest(data)[..] == *info.piece_hash(piece))
    }

    fn check(self: &Arc<Self>, piece: u32, data: &[u8]) {
        let is_good = self.is_good(piece, data);
        if !is_good {
            // before the piece can be asked for again: a good copy may arrive at once
            let sources = self.with_cache(|cache, _| cache.sources(piece));
            self.remember_suspects(piece, data, &sources);
        }
        let checked = self.with_cache(|cache, jobs| {
            let mut checked = cache.checked(piece, is_good);
            jobs.extend(checked.job.take());
            checked
        });
        if checked.wake_readers {
            self.data_ready.notify_waiters();
        }
        let peers = checked.sources.iter().copied().collect();
        let (counter, event) = match is_good {
            true => (&self.stats.pieces_good, DataEvent::GoodPiece(peers)),
            false => (&self.stats.pieces_bad, DataEvent::BadPiece(peers)),
        };
        counter.fetch_add(1, Ordering::Relaxed);
        let _ = self.events.send(event);
        if is_good {
            self.find_liars(piece, data);
        }
    }

    fn remember_suspects(&self, piece: u32, data: &[u8], sources: &[PeerKey]) {
        let mut suspects = self.suspects.lock().unwrap();
        if suspects.len() >= MAX_SUSPECT_PIECES && !suspects.contains_key(&piece) {
            return;
        }
        let blocks = data.chunks(BLOCK as usize).zip(sources).enumerate();
        suspects.entry(piece).or_default().extend(blocks.map(|(block, (data, peer))| Suspect {
            block,
            peer: *peer,
            hash: Sha1::digest(data).into(),
        }));
    }

    /// Compares a good piece with the damaged copies of it.
    fn find_liars(&self, piece: u32, data: &[u8]) {
        let Some(suspects) = self.suspects.lock().unwrap().remove(&piece) else { return };
        let hashes: Vec<[u8; 20]> = data.chunks(BLOCK as usize).map(|block| Sha1::digest(block).into()).collect();
        let (liars, others): (Vec<_>, Vec<_>) = suspects.iter().partition(|suspect| hashes[suspect.block] != suspect.hash);
        let liars: BTreeSet<_> = liars.iter().map(|suspect| suspect.peer).collect();
        let honest = others.iter().map(|suspect| suspect.peer).filter(|peer| !liars.contains(peer)).collect();
        tracing::debug!("Piece {piece} of {}: {} peers sent damaged blocks", self.hash, liars.len());
        let _ = self.events.send(DataEvent::Liars { liars, honest });
    }

    fn check_file(self: &Arc<Self>, dir: &PieceDir, piece: u32) {
        let is_good = dir.load(piece).is_ok_and(|data| self.is_good(piece, &data));
        if !is_good {
            tracing::warn!("Piece {piece} of {} on disk is damaged, downloading it again", self.hash);
        }
        if self.with_cache(|cache, jobs| cache.loaded(piece, is_good, jobs)) {
            self.data_ready.notify_waiters();
        }
    }

    fn work_on_disk(self: &Arc<Self>) {
        let Some(Data { dir: Some(dir), disk_jobs, .. }) = self.data.get() else { return };
        loop {
            let job = {
                let mut jobs = disk_jobs.lock().unwrap();
                match jobs.queue.pop_front().filter(|_| !self.is_closed()) {
                    Some(job) => job,
                    None => {
                        // what is left when the torrent is closed
                        jobs.queue.clear();
                        jobs.is_running = false;
                        return;
                    }
                }
            };
            match job {
                Job::Save { piece, data } => {
                    let result = dir.save(piece, &data);
                    if let Err(err) = &result
                        && !self.disk_error.swap(true, Ordering::Relaxed)
                    {
                        tracing::error!("Cannot write to {}, keeping new pieces in memory: {err}", dir.path().display());
                    }
                    self.with_cache(|cache, _| cache.saved(piece, result.is_ok()));
                    if result.is_err() {
                        // less is preloaded without a disk, so somebody may wait for nothing
                        self.data_ready.notify_waiters();
                    }
                }
                Job::Load { piece } => self.check_file(dir, piece),
                Job::Delete { piece } => dir.delete(piece),
                Job::Check { .. } => {}
            }
        }
    }

    // ---- for peers ----

    pub fn is_interested(self: &Arc<Self>, has: impl Fn(u32) -> bool) -> bool {
        self.with_cache(|cache, _| cache.is_interested(has, Instant::now()))
    }

    pub fn pick(self: &Arc<Self>, has: impl Fn(u32) -> bool, asked: impl Fn(BlockId) -> bool, count: usize, pace: &Pace) -> Vec<BlockId> {
        self.with_cache(|cache, jobs| cache.pick(has, asked, count, pace, Instant::now(), jobs))
    }

    pub fn release(self: &Arc<Self>, blocks: impl IntoIterator<Item = BlockId>) {
        self.with_cache(|cache, _| cache.release(blocks));
    }

    /// Of the blocks a peer was asked for, those to take back
    pub fn obsolete(self: &Arc<Self>, asked: &[BlockId], has: impl Fn(u32) -> bool, pace: &Pace) -> Vec<BlockId> {
        if asked.is_empty() {
            return Vec::new();
        }
        self.with_cache(|cache, _| cache.obsolete(asked, has, pace))
    }

    /// Stores a block. Returns whether it was needed.
    pub fn receive(self: &Arc<Self>, peer: PeerKey, id: BlockId, data: &[u8]) -> bool {
        let length = data.len() as u64;
        self.stats.read_data.fetch_add(length, Ordering::Relaxed);
        self.stats.chunks_read.fetch_add(1, Ordering::Relaxed);
        let received = self.with_cache(|cache, jobs| {
            let mut received = cache.receive(peer, id, data, Instant::now());
            jobs.extend(received.job.take());
            received
        });
        if received.wake_readers {
            self.data_ready.notify_waiters();
        }
        if received.useful {
            self.stats.read_useful.fetch_add(length, Ordering::Relaxed);
            self.stats.chunks_useful.fetch_add(1, Ordering::Relaxed);
        }
        received.useful
    }

    pub fn complete_pieces(self: &Arc<Self>) -> Vec<u32> {
        self.with_cache(|cache, _| cache.complete_pieces().collect())
    }

    /// Reads a part of a complete piece to upload it.
    pub async fn read_piece(self: &Arc<Self>, piece: u32, range: Range<u64>) -> Option<Bytes> {
        if self.with_cache(|cache, _| cache.is_unchecked(piece)) {
            let torrent = Arc::clone(self);
            let check = move || {
                torrent.check_file(torrent.data.get()?.dir.as_ref()?, piece);
                Some(())
            };
            self.runtime.spawn_blocking(check).await.ok()??;
        }
        match self.with_cache(|cache, _| Some(cache.read_piece(piece, range)))? {
            Read::Data(data) => Some(data),
            Read::Disk { piece, range } => {
                let torrent = Arc::clone(self);
                let read = move || torrent.data.get()?.dir.as_ref()?.read(piece, range).ok();
                self.runtime.spawn_blocking(read).await.ok()?
            }
            Read::Wait | Read::End => None,
        }
    }

    // ---- for the API ----

    pub fn reader_count(self: &Arc<Self>) -> usize {
        self.with_cache(|cache, _| cache.reader_count())
    }

    pub fn downloaded(self: &Arc<Self>) -> u64 {
        self.with_cache(|cache, _| cache.downloaded())
    }

    /// The state of the cache: capacity, pieces and readers.
    pub fn cache_state(self: &Arc<Self>) -> Option<(u64, BTreeMap<u32, PieceState>, Vec<ReaderState>)> {
        self.with_cache(|cache, _| Some((cache.capacity(), cache.piece_states(), cache.reader_states())))
    }

    pub fn overview(self: &Arc<Self>) -> Overview {
        self.with_cache(|cache, _| cache.overview())
    }

    /// To be called every few seconds.
    pub fn tick(self: &Arc<Self>) {
        self.with_cache(|cache, _| cache.tidy_readers(Instant::now()));
    }

    /// Opens a file; the info must be known.
    pub fn reader(self: &Arc<Self>, file: &TorrentFile, kind: ReaderKind) -> Option<TorrentStreamReader> {
        self.reader_at(file, kind, 0)
    }

    pub fn reader_at(self: &Arc<Self>, file: &TorrentFile, kind: ReaderKind, position: u64) -> Option<TorrentStreamReader> {
        self.new_reader(file, position, |cache| cache.add_reader(file, kind, position, Instant::now()))
    }

    /// Opens a file for a request of a player at this address. Nothing is downloaded before the
    /// first seek or read.
    pub fn reader_for(self: &Arc<Self>, file: &TorrentFile, kind: ReaderKind, client: Option<IpAddr>) -> Option<TorrentStreamReader> {
        self.new_reader(file, 0, |cache| cache.add_player(file, kind, client, Instant::now()))
    }

    fn new_reader(
        self: &Arc<Self>,
        file: &TorrentFile,
        position: u64,
        add: impl FnOnce(&mut Cache) -> ReaderKey,
    ) -> Option<TorrentStreamReader> {
        if self.is_closed() {
            return None;
        }
        Some(TorrentStreamReader {
            torrent: Arc::clone(self),
            key: self.with_cache(|cache, _| Some(add(cache)))?,
            position,
            length: file.length,
            reading: None,
            waiting: None,
        })
    }
}

/// Reads a file of a torrent. Reading waits for data that is not downloaded yet, and the position
/// decides what is downloaded first.
///
/// It is an error only if the torrent is closed meanwhile.
pub struct TorrentStreamReader {
    torrent: Arc<Torrent>,
    key: ReaderKey,
    position: u64,
    length: u64,
    /// A piece being read from disk
    reading: Option<(u32, JoinHandle<io::Result<Bytes>>)>,
    waiting: Option<Pin<Box<dyn Future<Output = ()> + Send + Sync>>>,
}

impl TorrentStreamReader {
    pub fn len(&self) -> u64 {
        self.length
    }

    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    pub fn seek_to(&mut self, position: u64) {
        self.position = position;
        (self.reading, self.waiting) = (None, None);
        self.torrent.with_cache(|cache, _| cache.seek(self.key, position, Instant::now()));
    }

    /// Gets the next data without copying it, at most `max` bytes. It is empty at the end.
    pub async fn next_chunk(&mut self, max: usize) -> io::Result<Bytes> {
        std::future::poll_fn(|cx| self.poll_chunk(cx, max)).await
    }

    pub fn poll_chunk(&mut self, cx: &mut Context<'_>, max: usize) -> Poll<io::Result<Bytes>> {
        loop {
            if self.torrent.is_closed() {
                return Poll::Ready(Err(io::Error::new(io::ErrorKind::NotConnected, "torrent is closed")));
            }
            if let Some((piece, reading)) = &mut self.reading {
                let result = ready!(Pin::new(reading).poll(cx));
                let piece = *piece;
                self.reading = None;
                match result.map_err(io::Error::other).flatten() {
                    Ok(mut data) => {
                        // more may have been asked for before
                        data.truncate(max);
                        return Poll::Ready(Ok(self.advance(data)));
                    }
                    Err(err) => {
                        // it may have been evicted a moment ago
                        tracing::debug!("Cannot read piece {piece} of {} from disk: {err}", self.torrent.hash);
                        self.torrent.with_cache(|cache, _| cache.lost(piece));
                    }
                }
            }
            if let Some(waiting) = &mut self.waiting {
                ready!(waiting.as_mut().poll(cx));
                self.waiting = None;
            }
            // Listens before it looks, so nothing gets lost in between
            let mut notified = None;
            let mut read = self.torrent.with_cache(|cache, _| Some(cache.read(self.key, max, Instant::now())));
            if read == Some(Read::Wait) {
                let mut listener = Box::pin(Arc::clone(&self.torrent.data_ready).notified_owned());
                listener.as_mut().enable();
                notified = Some(listener);
                read = self.torrent.with_cache(|cache, _| Some(cache.read(self.key, max, Instant::now())));
            }
            match read {
                Some(Read::Data(data)) => return Poll::Ready(Ok(self.advance(data))),
                Some(Read::Disk { piece, range }) => {
                    let torrent = Arc::clone(&self.torrent);
                    let read = move || {
                        let dir = torrent.data.get().and_then(|data| data.dir.as_ref());
                        dir.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?.read(piece, range)
                    };
                    self.reading = Some((piece, self.torrent.runtime.spawn_blocking(read)));
                }
                Some(Read::Wait) => self.waiting = notified.map(|listener| listener as _),
                Some(Read::End) => return Poll::Ready(Ok(Bytes::new())),
                // closed a moment ago
                None => {}
            }
        }
    }

    fn advance(&mut self, data: Bytes) -> Bytes {
        self.position += data.len() as u64;
        self.torrent.with_cache(|cache, _| cache.advance(self.key, data.len() as u64));
        data
    }
}

impl Drop for TorrentStreamReader {
    fn drop(&mut self) {
        self.torrent.with_cache(|cache, _| cache.remove_reader(self.key, Instant::now()));
    }
}

impl AsyncRead for TorrentStreamReader {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if buf.remaining() > 0 {
            let data = ready!(self.poll_chunk(cx, buf.remaining()))?;
            buf.put_slice(&data);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncSeek for TorrentStreamReader {
    fn start_seek(mut self: Pin<&mut Self>, target: SeekFrom) -> io::Result<()> {
        let position = match target {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
        };
        let position = position.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        // asking for the position must not interrupt the download
        if position != self.position {
            self.seek_to(position);
        }
        Ok(())
    }

    fn poll_complete(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<u64>> {
        Poll::Ready(Ok(self.position))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::engine::cache::BLOCK;
    use crate::engine::metainfo::tests::info;
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    pub fn settings(capacity: u64, path: Option<PathBuf>) -> CacheSettings {
        let limits = Limits { capacity, ahead: 95, connections: 25, on_disk: path.is_some() };
        CacheSettings { limits, path, remove_on_drop: false }
    }

    fn torrent(settings: CacheSettings) -> (Arc<Torrent>, Vec<u8>, mpsc::UnboundedReceiver<DataEvent>) {
        let data: Vec<u8> = (0..3_000_000_u32).map(|i| (i % 253) as u8).collect();
        let info = Info::parse(info("t", 200_000, &[("a", 100_000), ("b", 2_900_000)], &data)).unwrap();
        let spec = Spec { hash: info.hash, info: Some(Arc::new(info)), ..Spec::default() };
        let (torrent, events) = Torrent::new(spec, settings, Handle::current());
        (torrent, data, events)
    }

    /// A peer that has everything.
    async fn serve(torrent: Arc<Torrent>, data: Vec<u8>) {
        let mut work = torrent.work();
        loop {
            work.borrow_and_update();
            for id in torrent.pick(|_| true, |_| false, 7, &Pace::default()) {
                tokio::task::yield_now().await;
                let start = id.piece as usize * 200_000 + (id.block * BLOCK) as usize;
                let end = data.len().min(start + BLOCK as usize).min((id.piece as usize + 1) * 200_000);
                assert!(torrent.receive(1, id, &data[start..end]));
            }
            let _ = tokio::time::timeout(Duration::from_millis(5), work.changed()).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reader_waits_seeks_and_reads_from_memory_and_disk() {
        let dir = tempfile::tempdir().unwrap();
        for (path, responsive) in [(None, true), (None, false), (Some(dir.path().to_owned()), true)] {
            let is_on_disk = path.is_some();
            let (torrent, data, _events) = torrent(settings(1_000_000, path));
            let info = torrent.info().unwrap();
            let mut reader = torrent.reader(&info.files[1], ReaderKind::Stream { responsive }).unwrap();
            let peer = tokio::spawn(serve(Arc::clone(&torrent), data.clone()));
            let mut received = Vec::new();
            reader.read_to_end(&mut received).await.unwrap();
            assert!(received == data[100_000..], "{} bytes", received.len());
            for position in [2_899_999, 0, 1_234_567, 1_234_000] {
                assert_eq!(reader.seek(SeekFrom::Start(position)).await.unwrap(), position);
                let mut part = vec![0; (2_900_000 - position as usize).min(5_000)];
                reader.read_exact(&mut part).await.unwrap();
                assert_eq!(part, data[100_000 + position as usize..][..part.len()]);
            }
            assert_eq!(reader.seek(SeekFrom::End(-1)).await.unwrap(), 2_899_999);
            // what is being checked cannot be removed yet, but it is soon
            let is_small = async {
                while torrent.downloaded() > 1_000_000 + 2 * 200_000 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), is_small).await.expect("the cache has a limit");
            peer.abort();
            drop(reader);
            assert_eq!(torrent.reader_count(), 0);
            torrent.close();
            if is_on_disk {
                let files = || std::fs::read_dir(dir.path().join(torrent.hash.to_string())).map_or(0, |files| files.count());
                assert!(files() > 0);
                torrent.delete_files().unwrap().await.unwrap();
                assert_eq!(files(), 0);
            }
        }
    }

    /// Keeps the only thread for the disk busy until the sender is dropped.
    fn block_disk(runtime: &Handle) -> std::sync::mpsc::Sender<()> {
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn_blocking(move || receiver.recv());
        sender
    }

    /// A runtime with a single thread for the disk
    fn with_slow_disk<F: Future<Output = ()>>(test: impl FnOnce(Handle) -> F) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(1).build().unwrap();
        runtime.block_on(test(runtime.handle().clone()));
    }

    #[test]
    fn a_torrent_that_ends_leaves_the_files_of_the_one_started_after_it() {
        with_slow_disk(async |runtime| {
            let dir = tempfile::tempdir().unwrap();
            let settings = CacheSettings { remove_on_drop: true, ..settings(1_000_000, Some(dir.path().to_owned())) };
            let (old, ..) = torrent(settings.clone());
            let path = dir.path().join(old.hash.to_string());
            std::fs::write(path.join("0"), "piece").unwrap();
            let disk = block_disk(&runtime);
            old.close();
            let (new, ..) = torrent(settings);
            drop(disk);
            runtime.spawn_blocking(|| {}).await.unwrap();
            assert!(path.join("0").exists());
            new.close();
            runtime.spawn_blocking(|| {}).await.unwrap();
            assert!(!path.exists());
        });
    }

    #[test]
    fn a_read_that_was_given_up_does_not_give_too_much_to_the_next_one() {
        with_slow_disk(async |runtime| {
            let dir = tempfile::tempdir().unwrap();
            let (torrent, data, _events) = torrent(settings(1_000_000, Some(dir.path().to_owned())));
            let info = torrent.info().unwrap();
            let mut reader = torrent.reader(&info.files[0], ReaderKind::Stream { responsive: true }).unwrap();
            let peer = tokio::spawn(serve(Arc::clone(&torrent), data.clone()));
            while !matches!(torrent.with_cache(|cache, _| Some(cache.read_piece(0, 0..1))), Some(Read::Disk { .. })) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            peer.abort();
            let disk = block_disk(&runtime);
            let mut much = [0; 4096];
            assert!(futures_util::poll!(std::pin::pin!(reader.read(&mut much))).is_pending());
            drop(disk);
            let mut little = [0; 3];
            assert_eq!(reader.read(&mut little).await.unwrap(), 3);
            assert_eq!(little, data[..3]);
        });
    }

    #[tokio::test]
    async fn closing_the_torrent_ends_waiting_readers() {
        let (torrent, _, _events) = torrent(settings(1_000_000, None));
        let info = torrent.info().unwrap();
        let mut reader = torrent.reader(&info.files[0], ReaderKind::Stream { responsive: true }).unwrap();
        let read = tokio::spawn(async move { reader.next_chunk(100).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!read.is_finished());
        torrent.close();
        assert_eq!(read.await.unwrap().unwrap_err().kind(), io::ErrorKind::NotConnected);
        assert_eq!(torrent.wait_info().await.map(|info| info.hash), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn closing_the_torrent_frees_the_cache_even_if_a_reader_stays() {
        let (torrent, data, _events) = torrent(settings(10_000_000, None));
        let info = torrent.info().unwrap();
        let peer = tokio::spawn(serve(Arc::clone(&torrent), data));
        let mut reader = torrent.reader(&info.files[1], ReaderKind::Stream { responsive: false }).unwrap();
        // shares the memory of its piece with the cache
        let chunk = reader.next_chunk(100).await.unwrap();
        assert!(!chunk.is_unique() && torrent.downloaded() > 0);
        torrent.close();
        while !chunk.is_unique() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // nothing gets in any more
        assert_eq!((torrent.pick(|_| true, |_| false, 7, &Pace::default()), torrent.downloaded()), (Vec::new(), 0));
        assert_eq!(reader.next_chunk(100).await.unwrap_err().kind(), io::ErrorKind::NotConnected);
        peer.abort();
    }

    #[tokio::test]
    async fn damaged_data_is_reported_and_not_passed_on() {
        let (torrent, data, mut events) = torrent(settings(1_000_000, None));
        let info = torrent.info().unwrap();
        let mut reader = torrent.reader(&info.files[0], ReaderKind::Stream { responsive: false }).unwrap();
        for id in torrent.pick(|piece| piece == 0, |_| false, 100, &Pace::default()) {
            let length = BLOCK.min(200_000 - id.block * BLOCK) as usize;
            torrent.receive(5, id, &vec![9; length]);
        }
        assert!(matches!(events.recv().await, Some(DataEvent::BadPiece(peers)) if peers == [5].into()));
        let peer = tokio::spawn(serve(Arc::clone(&torrent), data.clone()));
        let mut received = Vec::new();
        reader.read_to_end(&mut received).await.unwrap();
        assert!(received == data[..100_000]);
        assert!(matches!(events.recv().await, Some(DataEvent::GoodPiece(peers)) if peers == [1].into()));
        assert!(matches!(events.recv().await, Some(DataEvent::Liars { liars, honest }) if liars == [5].into() && honest.is_empty()));
        assert_eq!(torrent.stats.pieces_bad.load(Ordering::Relaxed), 1);
        peer.abort();
    }

    #[tokio::test]
    async fn one_liar_is_found_among_many_peers() {
        let (torrent, data, mut events) = torrent(settings(1_000_000, None));
        let info = torrent.info().unwrap();
        let _reader = torrent.reader(&info.files[0], ReaderKind::Stream { responsive: false }).unwrap();
        // every block comes from another peer, and that from peer 3 is wrong at first
        for wrong in [3, u32::MAX] {
            for id in torrent.pick(|piece| piece == 0, |_| false, 100, &Pace::default()) {
                let start = (id.block * BLOCK) as usize;
                let mut block = data[start..(start + BLOCK as usize).min(200_000)].to_vec();
                block[100] ^= u8::from(id.block == wrong);
                torrent.receive(id.block.into(), id, &block);
            }
            assert!(events.recv().await.is_some());
        }
        let everybody: BTreeSet<PeerKey> = (0..u64::from(200_000_u32.div_ceil(BLOCK))).collect();
        let Some(DataEvent::Liars { liars, honest }) = events.recv().await else { panic!("nobody is found") };
        assert_eq!(liars, [3].into());
        assert_eq!(honest, everybody.into_iter().filter(|peer| *peer != 3).collect());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_cache_on_disk_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = || Some(dir.path().to_owned());
        let (first, data, _events) = torrent(settings(10_000_000, path()));
        let info = first.info().unwrap();
        let peer = tokio::spawn(serve(Arc::clone(&first), data.clone()));
        let mut reader = first.reader(&info.files[1], ReaderKind::Stream { responsive: false }).unwrap();
        reader.read_to_end(&mut Vec::new()).await.unwrap();
        while std::fs::read_dir(dir.path().join(first.hash.to_string())).unwrap().count() < 15 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        first.close();
        peer.abort();
        // one piece gets damaged; it must not reach the player
        std::fs::write(dir.path().join(first.hash.to_string()).join("5"), vec![0; 200_000]).unwrap();

        let (second, _, _events) = torrent(settings(10_000_000, path()));
        assert_eq!(second.downloaded(), 3_000_000);
        let mut reader = second.reader(&info.files[1], ReaderKind::Stream { responsive: false }).unwrap();
        let mut received = vec![0; 900_000];
        reader.read_exact(&mut received).await.unwrap();
        assert!(received == data[100_000..1_000_000]);
        assert_eq!(second.stats.read_data.load(Ordering::Relaxed), 0);
        assert!(tokio::time::timeout(Duration::from_millis(100), reader.next_chunk(1)).await.is_err(), "piece 5 is bad");
        let peer = tokio::spawn(serve(Arc::clone(&second), data.clone()));
        received.clear();
        reader.read_to_end(&mut received).await.unwrap();
        assert!(received == data[1_000_000..]);
        assert_eq!(second.stats.read_data.load(Ordering::Relaxed), 200_000);
        peer.abort();
    }
}
