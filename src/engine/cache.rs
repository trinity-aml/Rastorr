//! The pieces of one torrent that are kept, and what to download next.
//!
//! This is a ring buffer over the torrent: every reader has a window around its position, pieces
//! outside of all windows make room for new ones. Nothing here waits or does I/O: slow work is
//! handed out as [`Job`]s, whose results come back through methods.

use super::metainfo::{Info, TorrentFile};
use bytes::Bytes;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::net::IpAddr;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What peers are asked for at once
pub const BLOCK: u32 = 16 << 10;
/// How far ahead of a reader everything is requested, whatever the other limits are
const READAHEAD: u64 = 16 << 20;
/// Kept at both ends of a file that is being read: players return there for indexes
const FILE_ENDS: u64 = 8 << 20;
/// Used if `CacheSize` is 0
const DEFAULT_CAPACITY: u64 = 48 << 20;
/// Unfinished pieces are in RAM even if the cache is on disk. This much of them may be left
/// behind by seeking.
const MAX_ABANDONED: u64 = 64 << 20;
/// The same for complete pieces that wait for a slow disk
const MAX_UNSAVED: u64 = 64 << 20;
/// A paused reader keeps its window this long if there are others
const READER_IDLE: Duration = Duration::from_secs(60);
/// Players close a connection and open another one to seek, some even for every few megabytes.
/// Until the next one comes, the download goes on for this time.
const READER_GAP: Duration = Duration::from_secs(5);
/// After a player has moved on with a new connection, what it does with the old one counts for
/// nothing for this time
const LEAVING: Duration = Duration::from_secs(3);
/// How long peers are told that we are interested after the last reader has gone
const INTEREST: Duration = Duration::from_secs(60);
/// The same block is requested from this many peers if it is late
const MAX_REQUESTS: u8 = 3;
/// Seconds of downloading ahead of a reader where late blocks matter, with limits in bytes
const NEAR: f64 = 2.0;
const NEAR_BYTES: Range<u64> = 2 << 20..16 << 20;
/// A reader that waits for so long gets the next blocks from more peers
const STUCK: Duration = Duration::from_millis(250);
const STUCK_BYTES: u64 = 4 * BLOCK as u64;
/// Seconds a block may take longer than expected
const TOLERANCE: f64 = 0.3;
/// Pieces on disk that are checked at the same time
const MAX_LOADS: usize = 2;

pub type PeerKey = u64;
pub type ReaderKey = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId {
    pub piece: u32,
    pub block: u32,
}

/// Settings that shape the cache.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `CacheSize`
    pub capacity: u64,
    /// `ReaderReadAHead`: the part of a window that is ahead of the reader, in percent
    pub ahead: u64,
    /// `ConnectionsLimit`, which also limits unfinished pieces beyond the readahead
    pub connections: usize,
    /// Keep complete pieces on disk instead of RAM
    pub on_disk: bool,
}

/// Work for other threads.
#[derive(Debug, PartialEq, Eq)]
pub enum Job {
    /// Compare with the hash of the piece, then call [`Cache::checked`]
    Check { piece: u32, data: Bytes },
    /// Write to disk, then call [`Cache::saved`]
    Save { piece: u32, data: Bytes },
    /// Check a piece found on disk, then call [`Cache::loaded`]
    Load { piece: u32 },
    /// Delete from disk
    Delete { piece: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Missing,
    /// When it should come, and when the last peer that was asked is late with it
    Requested { expected: Instant, late: Instant, count: u8 },
    Received,
}

#[derive(Debug)]
struct Partial {
    data: Vec<u8>,
    blocks: Vec<Block>,
    /// Number of blocks that are not requested yet
    missing: u32,
    received: u32,
    size: u32,
    /// Who sent each block
    sources: Vec<PeerKey>,
}

#[derive(Debug)]
enum Content {
    Partial(Partial),
    /// All blocks are there, the hash is being computed
    Checking { data: Bytes, sources: Vec<PeerKey> },
    Memory(Bytes),
    /// Complete and being written to disk
    Saving(Bytes),
    Disk,
    /// Found on disk at the start and not checked yet
    Unchecked { loading: bool },
}

#[derive(Debug)]
struct Piece {
    content: Content,
    accessed: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderKind {
    /// Data goes to a player. If `responsive`, blocks are passed on before their piece is checked.
    Stream { responsive: bool },
    /// Fills the cache before playback starts: up to `end`, a position in the torrent.
    Preload { end: u64 },
}

#[derive(Debug)]
struct Reader {
    kind: ReaderKind,
    /// The file as a part of the torrent
    file: Range<u64>,
    /// Where it started, for preloading
    start: u64,
    pos: u64,
    /// Since when it waits for data at its position
    waiting: Option<Instant>,
    /// Its window counts. Readers that are idle for long are parked if there are others.
    active: bool,
    accessed: Instant,
    /// Whose player it is, if that is known
    client: Option<IpAddr>,
    /// It has not been used yet: a request is answered from another position than the start
    is_new: bool,
    /// When the player opened another connection to seek
    left: Option<Instant>,
    /// When it was closed; it stays for a short time if it was the last one
    closed: Option<Instant>,
}

impl Reader {
    fn is_stream(&self) -> bool {
        matches!(self.kind, ReaderKind::Stream { .. })
    }
}

/// What a peer can do, to choose blocks that it can send in time. Times are in seconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    /// Until the peer answers if it has nothing else to do
    pub latency: f64,
    /// Until the peer has sent what it was asked for already
    pub delay: f64,
    /// For each further block
    pub per_block: f64,
    /// The same as `arrival(0)` for the peer that would be the first to send another block
    pub best: f64,
    /// Bytes per second of all peers together
    pub total: f64,
}

impl Pace {
    /// When a block arrives that is requested after `count` others
    fn arrival(&self, count: usize) -> f64 {
        self.delay + (count + 1) as f64 * self.per_block
    }

    /// When a block is needed at the latest, if everything before it is downloaded first
    fn need(&self, distance: u64) -> f64 {
        if self.total > 0.0 { distance as f64 / self.total } else { 0.0 }
    }
}

/// A range of blocks to download
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Want {
    piece: u32,
    from: u32,
    to: u32,
    /// A reader is about to need it
    urgent: bool,
    /// From the reader to the first block
    distance: u64,
    /// The reader and its position then, if the distance shrinks as it goes on
    from_reader: Option<(ReaderKey, u64)>,
}

impl Want {
    /// The distance of a block from a reader that has moved on by `moved` bytes
    fn distance_of(&self, block: u32, moved: u64) -> u64 {
        (self.distance + u64::from(block - self.from) * u64::from(BLOCK)).saturating_sub(moved)
    }

    fn blocks(&self) -> (u32, u32, u32) {
        (self.piece, self.from, self.to)
    }
}

/// What a reader gets.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    Data(Bytes),
    /// Read this part of the piece from disk
    Disk { piece: u32, range: Range<u64> },
    /// Nothing yet; [`Received::wake_readers`] tells when to try again
    Wait,
    /// The end of the file
    End,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Received {
    /// The block was needed
    pub useful: bool,
    /// Data a reader waits for has arrived
    pub wake_readers: bool,
    pub job: Option<Job>,
}

/// The result of comparing a piece with its hash.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Checked {
    /// Who sent each block
    pub sources: Vec<PeerKey>,
    pub wake_readers: bool,
    pub job: Option<Job>,
}

/// The state shown by the web UI, with the names Go gives the fields.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PieceState {
    pub id: u32,
    pub length: u64,
    pub size: u64,
    pub completed: bool,
    pub priority: u8,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ReaderState {
    pub start: u32,
    pub end: u32,
    pub reader: u32,
}

/// What the status page tells about the pieces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overview {
    pub count: u32,
    pub complete: usize,
    /// Bytes that are here, without those of pieces that are being checked
    pub loaded: u64,
    /// How many pieces in a row are in which state, in the letters of the Go server
    pub runs: Vec<(u32, String)>,
    /// For each reader the piece it is at, and the first one it does not need yet
    pub readers: Vec<(u32, u32)>,
    /// What is to be downloaded, most urgent first
    pub wanted: Vec<u32>,
    /// How many unfinished pieces have something from a peer
    pub touched: BTreeMap<PeerKey, usize>,
}

pub struct Cache {
    info: Arc<Info>,
    limits: Limits,
    pieces: BTreeMap<u32, Piece>,
    readers: BTreeMap<ReaderKey, Reader>,
    next_reader: ReaderKey,
    /// Most urgent first
    wanted: Vec<Want>,
    /// `wanted` must be computed again
    is_stale: bool,
    /// What the pieces occupy
    filled: u64,
    /// Writing to disk failed, new pieces stay in RAM
    disk_failed: bool,
    /// Bytes that wait for the disk
    unsaved: u64,
    /// Pieces were not started because the disk is slow
    waits_for_disk: bool,
    /// It has caught up since: peers should look for work again
    has_room: bool,
    /// The file that was read last, and until when
    last_file: Option<(Range<u64>, Instant)>,
}

impl Cache {
    /// `on_disk` are pieces with files of the right size.
    pub fn new(info: Arc<Info>, mut limits: Limits, on_disk: impl IntoIterator<Item = u32>, now: Instant) -> Self {
        if limits.capacity == 0 {
            limits.capacity = DEFAULT_CAPACITY;
        }
        limits.ahead = limits.ahead.clamp(5, 100);
        let pieces: BTreeMap<_, _> = on_disk
            .into_iter()
            .filter(|piece| *piece < info.piece_count())
            .map(|piece| (piece, Piece { content: Content::Unchecked { loading: false }, accessed: now }))
            .collect();
        let filled = pieces.keys().map(|piece| u64::from(info.piece_size(*piece))).sum();
        Self {
            info,
            limits,
            pieces,
            readers: BTreeMap::new(),
            next_reader: 1,
            wanted: Vec::new(),
            is_stale: false,
            filled,
            disk_failed: false,
            unsaved: 0,
            waits_for_disk: false,
            has_room: false,
            last_file: None,
        }
    }

    /// Frees everything. The cache must not be used after that.
    pub fn clear(&mut self) {
        self.pieces.clear();
        self.readers.clear();
        self.wanted = Vec::new();
        (self.filled, self.unsaved) = (0, 0);
    }

    pub fn info(&self) -> &Arc<Info> {
        &self.info
    }

    pub fn capacity(&self) -> u64 {
        self.limits.capacity
    }

    pub fn reader_count(&self) -> usize {
        self.readers.values().filter(|reader| reader.is_stream() && reader.closed.is_none()).count()
    }

    /// The number of downloaded bytes in the cache
    pub fn downloaded(&self) -> u64 {
        self.pieces.iter().map(|(id, piece)| self.size(*id, piece)).sum()
    }

    fn size(&self, id: u32, piece: &Piece) -> u64 {
        match &piece.content {
            Content::Partial(partial) => partial.size.into(),
            _ => self.info.piece_size(id).into(),
        }
    }

    pub fn has_piece(&self, piece: u32) -> bool {
        self.pieces.get(&piece).is_some_and(|piece| is_complete(&piece.content))
    }

    /// The pieces to offer to peers. Those found on disk have to be checked before sending them.
    pub fn complete_pieces(&self) -> impl Iterator<Item = u32> {
        let is_offered = |content: &Content| is_complete(content) || matches!(content, Content::Unchecked { .. });
        self.pieces.iter().filter(move |(_, piece)| is_offered(&piece.content)).map(|(id, _)| *id)
    }

    pub fn is_unchecked(&self, piece: u32) -> bool {
        matches!(self.pieces.get(&piece), Some(Piece { content: Content::Unchecked { .. }, .. }))
    }

    /// A part of a complete piece for a peer.
    pub fn read_piece(&self, piece: u32, range: Range<u64>) -> Read {
        if range.start >= range.end || range.end > self.info.piece_size(piece).into() {
            return Read::End;
        }
        match self.pieces.get(&piece).map(|piece| &piece.content) {
            Some(Content::Memory(data) | Content::Saving(data)) => Read::Data(data.slice(range.start as usize..range.end as usize)),
            Some(Content::Disk) => Read::Disk { piece, range },
            _ => Read::Wait,
        }
    }

    // ---- readers ----

    pub fn add_reader(&mut self, file: &TorrentFile, kind: ReaderKind, offset: u64, now: Instant) -> ReaderKey {
        let key = self.insert_reader(file, kind, offset, None, now);
        self.start(key, now);
        key
    }

    /// Adds a reader for a request of a player. It counts from its first use on, when its position
    /// is known.
    pub fn add_player(&mut self, file: &TorrentFile, kind: ReaderKind, client: Option<IpAddr>, now: Instant) -> ReaderKey {
        self.insert_reader(file, kind, 0, client, now)
    }

    fn insert_reader(&mut self, file: &TorrentFile, kind: ReaderKind, offset: u64, client: Option<IpAddr>, now: Instant) -> ReaderKey {
        let key = self.next_reader;
        self.next_reader += 1;
        let pos = file.offset + offset.min(file.length);
        let reader = Reader {
            kind,
            file: file.offset..file.offset + file.length,
            start: pos,
            pos,
            waiting: None,
            active: false,
            accessed: now,
            client,
            is_new: true,
            left: None,
            closed: None,
        };
        self.readers.insert(key, reader);
        key
    }

    /// Makes a new reader count, and others not any more that it has come for.
    fn start(&mut self, key: ReaderKey, now: Instant) {
        self.is_stale = true;
        let Some(reader) = self.readers.get_mut(&key) else { return };
        (reader.is_new, reader.active, reader.accessed) = (false, true, now);
        let (file, pos, client) = (reader.file.clone(), reader.pos, reader.client);
        let is_stream = reader.is_stream();
        self.readers.retain(|_, reader| reader.closed.is_none());
        if !is_stream {
            return;
        }
        // A jump to where nothing is yet, by a player that has another connection: it seeks, and
        // will close the old one. At the ends of a file it only looks something up.
        let piece = self.piece_at(pos);
        if client.is_none() || pos >= file.end || self.pieces.contains_key(&piece) || self.is_at_file_end(&file, piece) {
            return;
        }
        for (other, reader) in &mut self.readers {
            let is_same = *other != key && reader.client == client && reader.file == file && reader.is_stream();
            if is_same && reader.active && reader.pos.abs_diff(pos) > READAHEAD {
                (reader.active, reader.left) = (false, Some(now));
            }
        }
    }

    pub fn remove_reader(&mut self, key: ReaderKey, now: Instant) {
        let is_last = self.reader_count() == 1;
        let Some(reader) = self.readers.get_mut(&key) else { return };
        if reader.is_new {
            self.readers.remove(&key);
            return;
        }
        self.is_stale = true;
        if reader.is_stream() {
            self.last_file = Some((reader.file.clone(), now + INTEREST));
            if is_last {
                (reader.closed, reader.waiting, reader.active) = (Some(now), None, true);
                return;
            }
        }
        self.readers.remove(&key);
    }

    /// Moves a reader; `offset` is a position in its file.
    pub fn seek(&mut self, key: ReaderKey, offset: u64, now: Instant) {
        if let Some(reader) = self.readers.get_mut(&key) {
            let pos = (reader.file.start + offset).min(reader.file.end);
            (reader.pos, reader.start, reader.waiting, reader.accessed) = (pos, pos, None, now);
            (reader.active, reader.left) = (true, None);
            self.is_stale = true;
            if reader.is_new {
                self.start(key, now);
            }
        }
    }

    /// Gets data at the position of a reader, at most `max` bytes. The position stays.
    pub fn read(&mut self, key: ReaderKey, max: usize, now: Instant) -> Read {
        if self.readers.get(&key).is_some_and(|reader| reader.is_new) {
            self.start(key, now);
        }
        let is_preloaded = self.readers.get(&key).is_some_and(|reader| !reader.is_stream() && reader.pos >= self.window(reader).end);
        let Some(reader) = self.readers.get_mut(&key).filter(|_| !is_preloaded) else { return Read::End };
        reader.accessed = now;
        let waited = reader.waiting.take();
        if reader.left.is_none_or(|left| now.duration_since(left) > LEAVING) {
            self.is_stale |= !reader.active;
            (reader.active, reader.left) = (true, None);
        }
        if reader.pos >= reader.file.end {
            return Read::End;
        }
        let id = (reader.pos / self.info.piece_length) as u32;
        let start = reader.pos % self.info.piece_length;
        let piece_size = u64::from(self.info.piece_size(id));
        let end = piece_size.min(start + (reader.file.end - reader.pos)).min(start + max as u64);
        let responsive = reader.kind != ReaderKind::Stream { responsive: false };
        let read = match self.pieces.get_mut(&id) {
            None => Read::Wait,
            Some(piece) => {
                piece.accessed = now;
                match &piece.content {
                    Content::Memory(data) | Content::Saving(data) => Read::Data(data.slice(start as usize..end as usize)),
                    Content::Checking { data, .. } if responsive => Read::Data(data.slice(start as usize..end as usize)),
                    Content::Disk => Read::Disk { piece: id, range: start..end },
                    Content::Partial(partial) if responsive => {
                        let first = start / u64::from(BLOCK);
                        let received = partial.blocks[first as usize..].iter().take_while(|block| **block == Block::Received).count();
                        let end = end.min((first + received as u64) * u64::from(BLOCK));
                        match end > start {
                            true => Read::Data(Bytes::copy_from_slice(&partial.data[start as usize..end as usize])),
                            false => Read::Wait,
                        }
                    }
                    _ => Read::Wait,
                }
            }
        };
        reader.waiting = (read == Read::Wait).then_some(waited.unwrap_or(now));
        read
    }

    /// Moves a reader past the data it has got.
    pub fn advance(&mut self, key: ReaderKey, length: u64) {
        if let Some(reader) = self.readers.get_mut(&key) {
            // the distance to what is wanted changes too
            let step = self.info.piece_length.min(1 << 20);
            let before = reader.pos / step;
            reader.pos = (reader.pos + length).min(reader.file.end);
            self.is_stale |= reader.pos / step != before;
        }
    }

    /// Forgets closed readers and parks those that have not read for long; to be called regularly.
    pub fn tidy_readers(&mut self, now: Instant) {
        let count = self.readers.len();
        self.readers.retain(|_, reader| reader.closed.is_none_or(|closed| now.duration_since(closed) < READER_GAP));
        self.is_stale |= self.readers.len() != count;
        for reader in self.readers.values_mut() {
            // it is still in use after all
            if reader.waiting.is_some() && reader.left.is_some_and(|left| now.duration_since(left) > LEAVING) {
                (reader.active, reader.left) = (true, None);
                self.is_stale = true;
            }
        }
        if self.reader_count() < 2 {
            return;
        }
        for reader in self.readers.values_mut().filter(|reader| reader.active && reader.waiting.is_none()) {
            if reader.is_stream() && now.duration_since(reader.accessed) > READER_IDLE {
                reader.active = false;
                self.is_stale = true;
            }
        }
    }

    fn piece_at(&self, pos: u64) -> u32 {
        (pos / self.info.piece_length) as u32
    }

    fn streams(&self) -> impl Iterator<Item = &Reader> + Clone {
        self.readers.values().filter(|reader| reader.active && reader.is_stream())
    }

    /// The part of the torrent a reader needs in the cache.
    fn window(&self, reader: &Reader) -> Range<u64> {
        if let ReaderKind::Preload { end } = reader.kind {
            // most of what fits into RAM if there is no disk any more
            let most = if self.disk_failed { self.effective_capacity() / 4 * 3 } else { u64::MAX };
            return reader.start..end.min(reader.start.saturating_add(most));
        }
        let share = self.effective_capacity() / self.streams().count().max(1) as u64;
        let behind = share * (100 - self.limits.ahead) / 100;
        let ahead = share * self.limits.ahead / 100;
        reader.pos.saturating_sub(behind).max(reader.file.start)..(reader.pos + ahead).min(reader.file.end)
    }

    /// How much stays at each end of a file. With a small cache that is less, or nothing else
    /// would fit.
    fn file_ends(&self) -> u64 {
        FILE_ENDS.max(self.info.piece_length).min(self.effective_capacity() / 4)
    }

    /// Whether the position is at an end of its file, where a player only looks something up.
    fn is_at_file_end(&self, file: &Range<u64>, piece: u32) -> bool {
        let ends = self.file_ends();
        let (first, last) = (self.piece_at(file.start), self.piece_at(file.end));
        (first..self.piece_at(file.start + ends)).contains(&piece)
            || (piece <= last && i64::from(piece) > (file.end as i64 - ends as i64) / self.info.piece_length as i64)
    }

    /// Pieces that must stay, as inclusive ranges.
    fn protected(&self) -> Vec<(u32, u32)> {
        let ends = self.file_ends();
        let mut ranges = Vec::new();
        for reader in self.readers.values().filter(|reader| reader.active && !reader.file.is_empty()) {
            let window = self.window(reader);
            ranges.push((self.piece_at(window.start), self.piece_at(window.end.max(window.start + 1) - 1)));
            if reader.is_stream() {
                let file = &reader.file;
                ranges.push((self.piece_at(file.start), self.piece_at((file.start + ends).min(file.end) - 1)));
                ranges.push((self.piece_at(file.end.saturating_sub(ends).max(file.start)), self.piece_at(file.end - 1)));
            }
        }
        ranges
    }

    // ---- downloading ----

    /// Computes what to download, and which pieces on disk to check. Returns whether it has
    /// changed, in which case peers should look for work again.
    pub fn update(&mut self, jobs: &mut Vec<Job>) -> bool {
        if !self.is_stale {
            return false;
        }
        self.is_stale = false;
        // pieces that were being checked or saved could not be removed for what was urgent
        self.evict(0, jobs);
        let mut wants: Vec<Want> = Vec::new();
        for (key, reader) in self.readers.iter().filter(|(_, reader)| reader.active && reader.pos < reader.file.end) {
            self.add_wants(*key, reader, &mut wants);
        }
        // the piece closest to its reader first
        wants.sort_by_key(|want| want.distance);
        let mut wanted: Vec<Want> = Vec::with_capacity(wants.len());
        let mut seen = HashSet::with_capacity(wants.len());
        for want in wants {
            // several readers may want the same
            if seen.insert(want.blocks()) {
                wanted.push(want);
            }
        }
        let mut loading = self.pieces.values().filter(|piece| matches!(piece.content, Content::Unchecked { loading: true })).count();
        for want in &wanted {
            if let Some(Piece { content: Content::Unchecked { loading: is_loading @ false }, .. }) = self.pieces.get_mut(&want.piece)
                && loading < MAX_LOADS
            {
                *is_loading = true;
                loading += 1;
                jobs.push(Job::Load { piece: want.piece });
            }
        }
        let is_changed = std::mem::take(&mut self.has_room) || !wanted.iter().map(Want::blocks).eq(self.wanted.iter().map(Want::blocks));
        self.wanted = wanted;
        is_changed
    }

    /// Adds what a reader needs, with the distance from it.
    fn add_wants(&self, key: ReaderKey, reader: &Reader, wants: &mut Vec<Want>) {
        let first = self.piece_at(reader.pos);
        let window = self.window(reader);
        let readahead = (reader.pos + READAHEAD.min(self.limits.capacity)).min(window.end.max(reader.pos + 1));
        let is_lookup = reader.is_stream() && self.is_at_file_end(&reader.file, first);
        let end = if is_lookup { window.end.min(reader.pos + READAHEAD) } else { window.end };
        let max_unfinished = self.limits.connections / self.streams().count().max(1);
        let mut unfinished = 0;
        for piece in first..=self.piece_at(end.max(reader.pos + 1) - 1) {
            let start = u64::from(piece) * self.info.piece_length;
            if start >= readahead && unfinished >= max_unfinished {
                break;
            }
            if self.has_piece(piece) {
                continue;
            }
            unfinished += 1;
            let blocks = self.info.piece_size(piece).div_ceil(BLOCK);
            let distance = start.saturating_sub(reader.pos);
            let want = Want { piece, from: 0, to: blocks, urgent: piece <= first + 1, distance, from_reader: Some((key, reader.pos)) };
            let current = (reader.pos % self.info.piece_length / u64::from(BLOCK)) as u32;
            if piece == first && current > 0 && reader.kind != (ReaderKind::Stream { responsive: false }) {
                // The reader can go on without the beginning of its piece, which is only needed to
                // check the piece and to keep it
                wants.push(Want { from: current, ..want });
                wants.push(Want { to: current, urgent: false, distance: FILE_ENDS, from_reader: None, ..want });
            } else {
                wants.push(want);
            }
        }
    }

    /// Whether a peer with these pieces has something to download.
    pub fn wants_from(&self, has: impl Fn(u32) -> bool) -> bool {
        self.wanted.iter().any(|want| has(want.piece) && !self.has_piece(want.piece))
    }

    /// Whether we may want something from a peer with these pieces, now or after a seek. It takes
    /// long to get a place among those it sends to, so the place is kept while the cache is full.
    pub fn is_interested(&self, has: impl Fn(u32) -> bool, now: Instant) -> bool {
        let may_read = |file: &Range<u64>| {
            !file.is_empty() && (self.piece_at(file.start)..=self.piece_at(file.end - 1)).any(|piece| has(piece) && !self.has_piece(piece))
        };
        self.readers.values().any(|reader| reader.is_stream() && !reader.is_new && may_read(&reader.file))
            || self.last_file.as_ref().is_some_and(|(file, end)| now < *end && may_read(file))
            || self.wants_from(&has)
    }

    /// How far the reader has got since its wants were computed
    fn moved(&self, want: &Want) -> u64 {
        let moved = want.from_reader.and_then(|(key, pos)| Some(self.readers.get(&key)?.pos.saturating_sub(pos)));
        moved.unwrap_or_default()
    }

    /// Whether a requested block is still of use.
    pub fn is_needed(&self, id: BlockId) -> bool {
        self.wanted.iter().any(|want| want.piece == id.piece)
            && match self.pieces.get(&id.piece).map(|piece| &piece.content) {
                Some(Content::Partial(partial)) => partial.blocks[id.block as usize] != Block::Received,
                _ => false,
            }
    }

    /// Of the blocks a peer was asked for, those to take back. That is what nobody needs any
    /// more, and after a seek also what can wait, or the peer would send all of it first.
    pub fn obsolete(&self, asked: &[BlockId], has: impl Fn(u32) -> bool, pace: &Pace) -> Vec<BlockId> {
        let near = near(pace);
        let is_far = |id: BlockId| {
            let want = self.wanted.iter().find(|want| want.piece == id.piece && (want.from..want.to).contains(&id.block));
            want.is_some_and(|want| want.distance_of(id.block, self.moved(want)) > near)
        };
        // blocks that nobody was asked for, and that the peer can send in time if it has nothing else to do
        let start = (pace.latency + pace.per_block - pace.latency.min(pace.best) - TOLERANCE).max(0.0) * pace.total;
        let has_urgent = || {
            self.wanted.iter().take_while(|want| want.distance < near).any(|want| {
                want.distance >= start as u64
                    && has(want.piece)
                    && match self.pieces.get(&want.piece).map(|piece| &piece.content) {
                        None => true,
                        Some(Content::Partial(partial)) => partial.blocks[want.from as usize..want.to as usize].contains(&Block::Missing),
                        _ => false,
                    }
            })
        };
        let is_urgent = asked.iter().any(|id| is_far(*id)) && has_urgent();
        asked.iter().copied().filter(|id| !self.is_needed(*id) || (is_urgent && is_far(*id))).collect()
    }

    /// Chooses up to `count` blocks to request from a peer that has the pieces `has` and was
    /// asked for the blocks `asked` already.
    ///
    /// Everything is wanted in the order in which it is read, but a slow peer must not hold up the
    /// reader: it gets blocks that are needed only by the time it has sent them. The faster ones
    /// download what comes before, also if somebody else is late with it.
    pub fn pick(
        &mut self,
        has: impl Fn(u32) -> bool,
        asked: impl Fn(BlockId) -> bool,
        count: usize,
        pace: &Pace,
        now: Instant,
        jobs: &mut Vec<Job>,
    ) -> Vec<BlockId> {
        self.update(jobs);
        let mut picked = Vec::new();
        let wanted = std::mem::take(&mut self.wanted);
        // the longer a reader waits, the less choosy it can be
        let waited = self.readers.values().filter_map(|reader| Some(now.duration_since(reader.waiting?))).max().unwrap_or_default();
        let patience = pace.best + TOLERANCE + waited.as_secs_f64();
        let max_requests = MAX_REQUESTS.saturating_add(waited.as_secs().try_into().unwrap_or(u8::MAX));
        let near = near(pace);
        for want in wanted.iter().filter(|want| has(want.piece)) {
            let moved = self.moved(want);
            // the first block the peer can send in time
            let first_block = |picked: usize| {
                let distance = (pace.arrival(picked) - patience).max(0.0) * pace.total;
                want.from.saturating_add((distance as u64 + moved).saturating_sub(want.distance).div_ceil(BLOCK.into()).try_into().unwrap_or(u32::MAX))
            };
            if picked.len() == count {
                break;
            }
            if first_block(picked.len()) >= want.to {
                continue;
            }
            if !self.pieces.contains_key(&want.piece) && !self.start_piece(want, now, jobs) {
                continue;
            }
            let Some(Piece { content: Content::Partial(partial), .. }) = self.pieces.get_mut(&want.piece) else { continue };
            if partial.missing == 0 && want.distance_of(want.from, moved) > near {
                continue;
            }
            let mut block = want.from;
            while picked.len() < count {
                block = block.max(first_block(picked.len()));
                if block >= want.to {
                    break;
                }
                let id = BlockId { piece: want.piece, block };
                let distance = want.distance_of(block, moved);
                let arrival = pace.arrival(picked.len()).min(60.0);
                let expects = now + Duration::from_secs_f64(arrival);
                let deadline = expects + Duration::from_secs_f64(arrival * 0.25 + TOLERANCE);
                match &mut partial.blocks[block as usize] {
                    state @ Block::Missing => {
                        *state = Block::Requested { expected: expects, late: deadline, count: 1 };
                        partial.missing -= 1;
                        picked.push(id);
                    }
                    Block::Requested { expected, late, count } if distance <= near && *count < max_requests => {
                        // a reader is stuck because of this block
                        let is_stuck = distance < STUCK_BYTES && waited > STUCK * (*count).into();
                        let is_too_slow = expected.saturating_duration_since(now).as_secs_f64() > pace.need(distance) + patience + TOLERANCE;
                        if (*late < now || is_stuck || is_too_slow) && !asked(id) {
                            (*expected, *late, *count) = (expects.min(*expected), deadline, *count + 1);
                            picked.push(id);
                        }
                    }
                    _ => {}
                }
                block += 1;
            }
        }
        self.wanted = wanted;
        picked
    }

    /// Makes room for a piece. Returns `false` if there is none and the piece can wait.
    fn start_piece(&mut self, want: &Want, now: Instant, jobs: &mut Vec<Job>) -> bool {
        let size = self.info.piece_size(want.piece);
        // Here even a reader has to wait: a disk that is slower than the peers must not fill the RAM
        if self.unsaved + u64::from(size) > MAX_UNSAVED.min(self.limits.capacity).max(2 * self.info.piece_length) {
            self.waits_for_disk = true;
            return false;
        }
        self.evict(size.into(), jobs);
        if self.filled + u64::from(size) > self.effective_capacity() && !want.urgent {
            return false;
        }
        let blocks = size.div_ceil(BLOCK);
        let partial = Partial {
            data: vec![0; size as usize],
            blocks: vec![Block::Missing; blocks as usize],
            missing: blocks,
            received: 0,
            size: 0,
            sources: vec![0; blocks as usize],
        };
        self.pieces.insert(want.piece, Piece { content: Content::Partial(partial), accessed: now });
        self.filled += u64::from(size);
        true
    }

    /// With a failed disk everything new is in RAM, which has less room.
    fn effective_capacity(&self) -> u64 {
        if self.disk_failed { self.limits.capacity.min(MAX_ABANDONED) } else { self.limits.capacity }
    }

    /// Removes pieces nobody needs until `extra` more bytes fit, the least recently used first.
    fn evict(&mut self, extra: u64, jobs: &mut Vec<Job>) {
        let excess = (self.filled + extra).saturating_sub(self.effective_capacity());
        let abandoned: u64 = match self.limits.on_disk {
            true => self.pieces.iter().filter(|(_, p)| matches!(p.content, Content::Partial(_))).map(|(id, _)| u64::from(self.info.piece_size(*id))).sum(),
            false => 0,
        };
        if excess == 0 && abandoned <= MAX_ABANDONED {
            return;
        }
        let protected = self.protected();
        let is_protected = |id: u32| protected.iter().any(|(start, end)| (*start..=*end).contains(&id));
        let mut candidates: Vec<_> = self
            .pieces
            .iter()
            .filter(|(id, piece)| !is_protected(**id) && !is_busy(&piece.content))
            .map(|(id, piece)| (matches!(piece.content, Content::Partial(_)), piece.accessed, *id))
            .collect();
        candidates.sort_unstable();
        let (mut freed, mut released) = (0, 0);
        for (is_partial, _, id) in candidates {
            let size = u64::from(self.info.piece_size(id));
            if freed < excess || (is_partial && abandoned > released + MAX_ABANDONED) {
                self.remove(id, jobs);
                freed += size;
                released += if is_partial { size } else { 0 };
            }
        }
    }

    fn remove(&mut self, id: u32, jobs: &mut Vec<Job>) {
        if let Some(piece) = self.pieces.remove(&id) {
            self.filled -= u64::from(self.info.piece_size(id));
            if matches!(piece.content, Content::Disk | Content::Unchecked { .. }) {
                jobs.push(Job::Delete { piece: id });
            }
        }
    }

    /// Takes back requests a peer will not answer.
    pub fn release(&mut self, blocks: impl IntoIterator<Item = BlockId>) {
        for id in blocks {
            if let Some(Piece { content: Content::Partial(partial), .. }) = self.pieces.get_mut(&id.piece)
                && let state @ Block::Requested { .. } = &mut partial.blocks[id.block as usize]
            {
                match state {
                    Block::Requested { count, .. } if *count > 1 => *count -= 1,
                    _ => {
                        *state = Block::Missing;
                        partial.missing += 1;
                    }
                }
            }
        }
    }

    /// Stores a block from a peer.
    pub fn receive(&mut self, peer: PeerKey, id: BlockId, data: &[u8], now: Instant) -> Received {
        let Some(piece) = self.pieces.get_mut(&id.piece) else { return Received::default() };
        let Content::Partial(partial) = &mut piece.content else { return Received::default() };
        let start = id.block as usize * BLOCK as usize;
        let end = partial.data.len().min(start + BLOCK as usize);
        let Some(target) = partial.data.get_mut(start..end).filter(|target| target.len() == data.len()) else {
            return Received::default();
        };
        let state = &mut partial.blocks[id.block as usize];
        if *state == Block::Received {
            return Received::default();
        }
        partial.missing -= u32::from(*state == Block::Missing);
        *state = Block::Received;
        target.copy_from_slice(data);
        partial.received += 1;
        partial.size += data.len() as u32;
        partial.sources[id.block as usize] = peer;
        piece.accessed = now;
        let mut job = None;
        if partial.received as usize == partial.blocks.len() {
            let data = Bytes::from(std::mem::take(&mut partial.data));
            let sources = std::mem::take(&mut partial.sources);
            piece.content = Content::Checking { data: data.clone(), sources };
            job = Some(Job::Check { piece: id.piece, data });
        }
        let position = u64::from(id.piece) * self.info.piece_length + start as u64;
        let is_awaited = |reader: &Reader| {
            reader.waiting.is_some()
                && reader.kind != (ReaderKind::Stream { responsive: false })
                && (position..position + data.len() as u64).contains(&reader.pos)
        };
        Received { useful: true, wake_readers: self.readers.values().any(is_awaited), job }
    }

    fn is_awaited(&self, piece: u32) -> bool {
        self.readers.values().any(|reader| reader.waiting.is_some() && self.piece_at(reader.pos) == piece)
    }

    /// Who has sent the blocks of a piece that is being checked.
    pub fn sources(&self, id: u32) -> Vec<PeerKey> {
        match self.pieces.get(&id).map(|piece| &piece.content) {
            Some(Content::Checking { sources, .. }) => sources.clone(),
            _ => Vec::new(),
        }
    }

    /// Takes the result of a [`Job::Check`].
    pub fn checked(&mut self, id: u32, is_good: bool) -> Checked {
        let wake_readers = self.is_awaited(id);
        let Some(piece) = self.pieces.get_mut(&id) else { return Checked::default() };
        let Content::Checking { data, sources } = &mut piece.content else { return Checked::default() };
        let (data, sources) = (std::mem::take(data), std::mem::take(sources));
        self.is_stale = true;
        if !is_good {
            self.remove(id, &mut Vec::new());
            return Checked { sources, wake_readers: false, job: None };
        }
        let to_disk = self.limits.on_disk && !self.disk_failed;
        let job = to_disk.then(|| Job::Save { piece: id, data: data.clone() });
        self.unsaved += if to_disk { data.len() as u64 } else { 0 };
        piece.content = if to_disk { Content::Saving(data) } else { Content::Memory(data) };
        Checked { sources, wake_readers, job }
    }

    /// Takes the result of a [`Job::Save`]. After a failure pieces stay in RAM.
    pub fn saved(&mut self, id: u32, is_saved: bool) {
        self.disk_failed |= !is_saved;
        self.is_stale = true;
        self.has_room |= std::mem::take(&mut self.waits_for_disk);
        if let Some(piece) = self.pieces.get_mut(&id)
            && let Content::Saving(data) = &mut piece.content
        {
            self.unsaved -= data.len() as u64;
            piece.content = if is_saved { Content::Disk } else { Content::Memory(std::mem::take(data)) };
        }
    }

    /// Takes the result of a [`Job::Load`]. Returns whether readers should look again.
    pub fn loaded(&mut self, id: u32, is_good: bool, jobs: &mut Vec<Job>) -> bool {
        // it may have been checked twice at the same time, or evicted meanwhile
        if !self.is_unchecked(id) {
            return false;
        }
        self.is_stale = true;
        if !is_good {
            self.remove(id, jobs);
            return false;
        }
        if let Some(piece) = self.pieces.get_mut(&id) {
            piece.content = Content::Disk;
        }
        self.is_awaited(id)
    }

    /// Forgets a piece whose file cannot be read any more.
    pub fn lost(&mut self, id: u32) {
        if matches!(self.pieces.get(&id), Some(Piece { content: Content::Disk, .. })) {
            self.remove(id, &mut Vec::new());
            self.is_stale = true;
        }
    }

    // ---- state ----

    pub fn piece_states(&self) -> BTreeMap<u32, PieceState> {
        let states = self.pieces.iter().filter_map(|(id, piece)| {
            let size = self.size(*id, piece);
            let completed = matches!(piece.content, Content::Unchecked { .. }) || is_complete(&piece.content);
            let state = PieceState { id: *id, length: self.info.piece_length, size, completed, priority: self.priority(*id) };
            (size > 0).then_some((*id, state))
        });
        states.collect()
    }

    /// The priority Go gives the piece, for the map of the cache.
    fn priority(&self, piece: u32) -> u8 {
        let of_reader = |reader: &Reader| {
            let first = self.piece_at(reader.pos);
            let readahead = self.piece_at(reader.pos + READAHEAD.min(self.limits.capacity));
            let end = self.piece_at(self.window(reader).end);
            match piece {
                _ if piece < first || piece > end => 0,
                _ if piece == first => 5,
                _ if piece == first + 1 => 4,
                _ if piece <= readahead => 3,
                _ if piece <= readahead + 5 => 2,
                _ => 1,
            }
        };
        self.streams().map(of_reader).max().unwrap_or(0)
    }

    /// `C`: complete, `H`: being checked, `P`: parts of it are here. A letter before that is the
    /// priority.
    fn letters(&self, id: u32) -> String {
        let priority = ["", ".", "H", "R", "N", "!"][usize::from(self.priority(id))];
        match self.pieces.get(&id).map(|piece| &piece.content) {
            Some(Content::Checking { .. }) => "H".to_owned(),
            Some(Content::Partial(partial)) if partial.received > 0 => format!("{priority}P"),
            None | Some(Content::Partial(_)) => priority.to_owned(),
            Some(_) => "C".to_owned(),
        }
    }

    pub fn overview(&self) -> Overview {
        let mut overview = Overview { count: self.info.piece_count(), complete: self.complete_pieces().count(), ..Overview::default() };
        for id in 0..overview.count {
            let state = self.letters(id);
            match overview.runs.last_mut() {
                Some((length, last)) if *last == state => *length += 1,
                _ => overview.runs.push((1, state)),
            }
        }
        for (id, piece) in &self.pieces {
            let sources = match &piece.content {
                Content::Partial(partial) => &partial.sources[..],
                Content::Checking { sources, .. } => sources,
                _ => &[],
            };
            // 0 is nobody
            for peer in sources.iter().filter(|peer| **peer != 0).collect::<BTreeSet<_>>() {
                *overview.touched.entry(*peer).or_default() += 1;
            }
            overview.loaded += if matches!(piece.content, Content::Checking { .. }) { 0 } else { self.size(*id, piece) };
        }
        let readers = self.readers.values().filter(|reader| !reader.is_new && reader.closed.is_none() && reader.pos < reader.file.end);
        overview.readers = readers
            .map(|reader| {
                let end = if reader.active { self.window(reader).end } else { 0 };
                (self.piece_at(reader.pos), self.piece_at(end.max(reader.pos + 1) - 1) + 1)
            })
            .collect();
        for want in &self.wanted {
            let is_open = matches!(self.pieces.get(&want.piece), None | Some(Piece { content: Content::Partial(_), .. }));
            if is_open && !overview.wanted.contains(&want.piece) {
                overview.wanted.push(want.piece);
            }
        }
        overview
    }

    pub fn reader_states(&self) -> Vec<ReaderState> {
        let streams = self.readers.values().filter(|reader| reader.is_stream() && !reader.is_new && reader.closed.is_none());
        let state = |reader: &Reader| {
            let window = self.window(reader);
            ReaderState { start: self.piece_at(window.start), end: self.piece_at(window.end), reader: self.piece_at(reader.pos) }
        };
        streams.map(state).collect()
    }
}

/// How far from a reader late blocks matter
fn near(pace: &Pace) -> u64 {
    ((pace.total * NEAR) as u64).clamp(NEAR_BYTES.start, NEAR_BYTES.end)
}

fn is_complete(content: &Content) -> bool {
    matches!(content, Content::Memory(_) | Content::Saving(_) | Content::Disk)
}

/// Other threads work on the piece.
fn is_busy(content: &Content) -> bool {
    matches!(content, Content::Checking { .. } | Content::Saving(_) | Content::Unchecked { loading: true })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::metainfo::tests::info;

    const PIECE: u32 = 4 * BLOCK;

    struct Test {
        cache: Cache,
        data: Vec<u8>,
        now: Instant,
        jobs: Vec<Job>,
        on_disk: Vec<u32>,
    }

    impl Test {
        /// A torrent with one file per entry, whose lengths are in blocks.
        fn new(files: &[usize], capacity_in_pieces: u64, on_disk: bool) -> Self {
            let names: Vec<_> = (0..files.len()).map(|i| format!("{i}")).collect();
            let files: Vec<_> = names.iter().zip(files).map(|(name, blocks)| (&**name, blocks * BLOCK as usize)).collect();
            let data: Vec<u8> = (0..files.iter().map(|file| file.1).sum::<usize>()).map(|i| (i / 1000) as u8).collect();
            let info = Info::parse(info("t", PIECE as usize, &files, &data)).unwrap();
            let limits = Limits { capacity: capacity_in_pieces * u64::from(PIECE), ahead: 75, connections: 8, on_disk };
            let now = Instant::now();
            Self { cache: Cache::new(Arc::new(info), limits, [], now), data, now, jobs: Vec::new(), on_disk: Vec::new() }
        }

        fn reader(&mut self, file: usize, responsive: bool, offset: u64) -> ReaderKey {
            let info = Arc::clone(self.cache.info());
            self.cache.add_reader(&info.files[file], ReaderKind::Stream { responsive }, offset, self.now)
        }

        fn pick(&mut self, count: usize) -> Vec<(u32, u32)> {
            self.pick_at(count, &Pace::default())
        }

        fn pick_at(&mut self, count: usize, pace: &Pace) -> Vec<(u32, u32)> {
            let picked = self.cache.pick(|_| true, |_| false, count, pace, self.now, &mut self.jobs);
            picked.iter().map(|id| (id.piece, id.block)).collect()
        }

        fn receive(&mut self, piece: u32, block: u32) -> Received {
            let start = (piece * PIECE + block * BLOCK) as usize;
            let end = self.data.len().min(start + BLOCK as usize);
            let received = self.cache.receive(1, BlockId { piece, block }, &self.data[start..end], self.now);
            if let Some(job) = &received.job {
                assert!(matches!(job, Job::Check { piece: checked, .. } if *checked == piece));
            }
            received
        }

        /// Downloads everything that is wanted.
        fn download(&mut self) -> Vec<u32> {
            let mut pieces = Vec::new();
            while pieces.len() < 100 {
                let picked = self.pick(1);
                let Some((piece, block)) = picked.first() else { break };
                if self.receive(*piece, *block).job.is_some() {
                    pieces.push(*piece);
                    let checked = self.cache.checked(*piece, true);
                    self.jobs.extend(checked.job);
                }
                self.run_jobs();
                assert!(self.cache.filled <= self.cache.limits.capacity + 2 * u64::from(PIECE), "the cache has a limit");
            }
            let real: u64 = self.cache.pieces.keys().map(|id| u64::from(self.cache.info.piece_size(*id))).sum();
            assert_eq!(self.cache.filled, real);
            pieces
        }

        fn run_jobs(&mut self) {
            for job in std::mem::take(&mut self.jobs) {
                match job {
                    Job::Save { piece, .. } => {
                        self.on_disk.push(piece);
                        self.cache.saved(piece, true);
                    }
                    Job::Delete { piece } => self.on_disk.retain(|other| *other != piece),
                    other => panic!("unexpected {other:?}"),
                }
            }
        }

        /// Reads to the end or until there is no data, and checks what was read.
        fn read_all(&mut self, reader: ReaderKey, mut from: usize) -> usize {
            let start = from;
            loop {
                let data = match self.cache.read(reader, 10_000, self.now) {
                    Read::Data(data) => data,
                    Read::Disk { piece, range } => {
                        assert!(self.on_disk.contains(&piece));
                        let start = (piece * PIECE) as usize;
                        Bytes::copy_from_slice(&self.data[start + range.start as usize..start + range.end as usize])
                    }
                    Read::Wait | Read::End => return from - start,
                };
                assert_eq!(data, self.data[from..from + data.len()]);
                from += data.len();
                self.cache.advance(reader, data.len() as u64);
            }
        }
    }

    #[test]
    fn nothing_is_downloaded_without_readers() {
        let mut test = Test::new(&[40], 4, false);
        assert!(test.pick(10).is_empty());
        let reader = test.reader(0, true, 0);
        assert_eq!(test.pick(2), [(0, 0), (0, 1)]);
        test.cache.remove_reader(reader, test.now);
        assert_eq!((test.cache.reader_count(), test.cache.reader_states()), (0, vec![]));
        assert_eq!(test.pick(2), [(0, 2), (0, 3)], "a player may only be changing its connection");
        test.now += READER_GAP;
        test.cache.tidy_readers(test.now);
        assert!(test.pick(10).is_empty());
        assert!(!test.cache.is_needed(BlockId { piece: 0, block: 0 }));
    }

    #[test]
    fn a_file_larger_than_the_cache_is_streamed_in_order() {
        for (on_disk, responsive) in [(false, true), (false, false), (true, true)] {
            // files end within pieces
            let mut test = Test::new(&[6, 101, 3], 8, on_disk);
            let reader = test.reader(1, responsive, 0);
            let (mut position, mut pieces) = (6 * BLOCK as usize, Vec::new());
            while position < 107 * BLOCK as usize && pieces.len() < 100 {
                pieces.extend(test.download());
                let length = test.read_all(reader, position);
                assert!(length > 0, "stuck at {position}");
                position += length;
            }
            assert_eq!(test.cache.read(reader, 1, test.now), Read::End);
            // piece 1 begins in another file, which only delays its beginning
            pieces.sort_unstable();
            assert_eq!(pieces, (1..27).collect::<Vec<_>>());
            assert_eq!(test.on_disk.len(), if on_disk { test.cache.pieces.len() } else { 0 });
        }
    }

    #[test]
    fn seeking_moves_the_window_and_starts_at_the_exact_block() {
        let mut test = Test::new(&[400], 8, false);
        let reader = test.reader(0, true, 0);
        assert_eq!(test.pick(5), [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0)]);
        // block 2 of piece 50
        test.cache.seek(reader, u64::from(50 * PIECE + 2 * BLOCK + 5), test.now);
        assert_eq!(test.pick(4), [(50, 2), (50, 3), (51, 0), (51, 1)]);
        assert!(!test.cache.is_needed(BlockId { piece: 0, block: 0 }) && test.cache.is_needed(BlockId { piece: 50, block: 2 }));
        // the skipped beginning is downloaded too, but later
        assert!(test.pick(100).contains(&(50, 0)));
        // a reader that waits for whole pieces needs the beginning first
        test.cache.remove_reader(reader, test.now);
        test.reader(0, false, u64::from(80 * PIECE + 2 * BLOCK));
        assert_eq!(test.pick(3), [(80, 0), (80, 1), (80, 2)]);
    }

    #[test]
    fn responsive_readers_get_unchecked_blocks() {
        let mut test = Test::new(&[40], 8, false);
        let (fast, slow) = (test.reader(0, true, 100), test.reader(0, false, 100));
        for reader in [fast, slow] {
            assert_eq!(test.cache.read(reader, 1000, test.now), Read::Wait);
        }
        test.pick(4);
        assert!(!test.receive(0, 1).wake_readers, "not the awaited block");
        assert!(test.receive(0, 0).wake_readers);
        assert_eq!(test.read_all(fast, 100), 2 * BLOCK as usize - 100);
        assert_eq!(test.cache.read(slow, 1000, test.now), Read::Wait);
        test.receive(0, 2);
        assert_eq!(test.receive(0, 2), Received::default(), "a duplicate");
        assert!(test.receive(0, 3).job.is_some());
        let checked = test.cache.checked(0, true);
        assert_eq!((checked.wake_readers, checked.sources), (true, vec![1; 4]));
        assert_eq!(test.read_all(slow, 100), PIECE as usize - 100);
    }

    #[test]
    fn the_overview_tells_the_state_of_the_pieces() {
        let mut test = Test::new(&[40], 8, false);
        let runs = |test: &Test| test.cache.overview().runs.iter().map(|(count, state)| format!("{count}{state}")).collect::<Vec<_>>().join(" ");
        assert_eq!(runs(&test), "10");
        let reader = test.reader(0, true, 0);
        assert_eq!(test.cache.read(reader, 1, test.now), Read::Wait);
        assert_eq!(test.pick(4).len(), 4);
        assert_eq!(runs(&test), "1! 1N 5R 3");
        test.receive(0, 0);
        let overview = test.cache.overview();
        assert_eq!((overview.count, overview.complete, overview.loaded), (10, 0, BLOCK.into()));
        assert_eq!((&overview.readers[..], &overview.wanted[..]), (&[(0, 6)][..], &[0, 1, 2, 3, 4, 5][..]));
        assert_eq!((runs(&test), overview.touched), ("1!P 1N 5R 3".to_owned(), BTreeMap::from([(1, 1)])));
        (1..4).for_each(|block| drop(test.receive(0, block)));
        let overview = test.cache.overview();
        assert_eq!((runs(&test), overview.loaded, overview.touched.len(), overview.wanted[0]), ("1H 1N 5R 3".to_owned(), 0, 1, 1));
        test.cache.checked(0, true);
        let overview = test.cache.overview();
        assert_eq!((runs(&test), overview.complete, overview.loaded), ("1C 1N 5R 3".to_owned(), 1, PIECE.into()));
        assert!(overview.touched.is_empty());
    }

    #[test]
    fn bad_pieces_are_downloaded_again() {
        let mut test = Test::new(&[8], 8, false);
        let reader = test.reader(0, false, 0);
        test.pick(4);
        (0..4).for_each(|block| drop(test.receive(0, block)));
        assert_eq!(test.cache.checked(0, false).sources, [1; 4]);
        assert_eq!(test.cache.read(reader, 1, test.now), Read::Wait);
        assert_eq!(test.pick(1), [(0, 0)]);
        // data that was not asked for or has a wrong length is ignored
        assert_eq!(test.cache.receive(1, BlockId { piece: 0, block: 0 }, &[1], test.now), Received::default());
        assert_eq!(test.cache.receive(1, BlockId { piece: 0, block: 9 }, &[1], test.now), Received::default());
        assert_eq!(test.cache.receive(1, BlockId { piece: 1, block: 0 }, &[1; BLOCK as usize], test.now), Received::default());
        assert_eq!(test.cache.downloaded(), 0);
    }

    #[test]
    fn late_blocks_are_requested_twice_and_released_ones_again() {
        let mut test = Test::new(&[8], 8, false);
        test.reader(0, true, 0);
        assert_eq!(test.pick(100).len(), 8);
        assert!(test.pick(100).is_empty());
        test.cache.release([BlockId { piece: 1, block: 3 }]);
        assert_eq!(test.pick(100), [(1, 3)]);
        test.now += Duration::from_secs(1);
        let asked = |id: BlockId| id.piece == 0;
        let picked = test.cache.pick(|_| true, asked, 100, &Pace::default(), test.now, &mut test.jobs);
        assert_eq!(picked.len(), 4, "only what this peer was not asked for: {picked:?}");
        assert_eq!(test.pick(2).len(), 2);
        // the block is still requested from the other peer
        test.cache.release([BlockId { piece: 1, block: 0 }]);
        assert!(!test.pick(100).contains(&(1, 0)));
    }

    /// A peer without open requests that needs this long for a block, in a swarm that sends 100
    /// blocks in a second
    fn pace(per_block: f64) -> Pace {
        Pace { latency: 0.0, delay: 0.0, per_block, best: 0.01, total: f64::from(BLOCK) * 100.0 }
    }

    #[test]
    fn slow_peers_do_not_hold_up_the_reader() {
        let mut test = Test::new(&[4000], 200, false);
        let reader = test.reader(0, true, 0);
        // its blocks take 1 and 2 seconds, and what it gets is needed about that much later
        let slow = test.pick_at(2, &pace(1.0));
        let blocks: Vec<_> = slow.iter().map(|(piece, block)| piece * 4 + block).collect();
        assert!((60..100).contains(&blocks[0]) && (160..200).contains(&blocks[1]), "{blocks:?}");
        assert_eq!(test.pick_at(3, &pace(0.01)), [(0, 0), (0, 1), (0, 2)]);
        // the reader waits, and there is still nobody better
        assert_eq!(test.cache.read(reader, 1, test.now), Read::Wait);
        test.now += Duration::from_millis(900);
        assert!(test.pick_at(1, &pace(1.0))[0].0 < 2);
        // the slow one is asked for something that a reader needs at once
        let (piece, block) = slow[1];
        test.cache.seek(reader, u64::from(piece * PIECE + block * BLOCK), test.now);
        test.now += Duration::from_millis(1);
        assert_eq!(test.pick_at(2, &pace(0.01)), [(piece, block), (piece, block + 1)]);
    }

    #[test]
    fn a_reader_is_not_stuck_because_of_one_block() {
        let mut test = Test::new(&[4000], 200, false);
        let reader = test.reader(0, true, 0);
        assert_eq!(test.pick(40).len(), 40);
        let waits = |test: &mut Test| assert_eq!(test.cache.read(reader, 1, test.now), Read::Wait);
        waits(&mut test);
        assert_eq!(test.pick(1), [(10, 0)]);
        test.now += STUCK + Duration::from_millis(1);
        waits(&mut test);
        let more = test.pick(5);
        assert_eq!(more, [(0, 0), (0, 1), (0, 2), (0, 3), (10, 1)], "the next blocks again, then others");
        // even if several peers in a row do not answer
        for _ in 0..8 {
            test.now += Duration::from_secs(1);
            assert_eq!(test.pick(1), [(0, 0)]);
        }
    }

    #[test]
    fn what_can_wait_is_taken_back_after_a_seek() {
        let mut test = Test::new(&[40_000], 8000, false);
        let position = |piece: u32| u64::from(piece) * u64::from(PIECE);
        let reader = test.reader(0, true, position(4000));
        let asked: Vec<_> = test.cache.pick(|_| true, |_| false, 10, &Pace::default(), test.now, &mut test.jobs);
        let obsolete = |test: &Test, pace: &Pace| test.cache.obsolete(&asked, |_| true, pace).len();
        assert_eq!(obsolete(&test, &pace(0.01)), 0);
        // the same blocks are still wanted, but far behind the new position
        test.cache.seek(reader, position(3800), test.now);
        test.cache.update(&mut test.jobs);
        assert!(asked.iter().all(|id| test.cache.is_needed(*id)));
        assert_eq!(obsolete(&test, &pace(0.01)), 10);
        assert_eq!(obsolete(&test, &pace(5.0)), 0, "a slow peer cannot help now");
        assert_eq!(test.cache.obsolete(&asked, |piece| piece > 3900, &pace(0.01)), [], "this one has nothing else");
        test.cache.seek(reader, position(5000), test.now);
        test.cache.update(&mut test.jobs);
        assert_eq!(obsolete(&test, &pace(5.0)), 10, "nobody needs them");
    }

    #[test]
    fn a_player_seeks_with_a_new_connection() {
        let mut test = Test::new(&[40_000], 4000, false);
        let file = test.cache.info().files[0].clone();
        let position = |piece: u32| u64::from(piece) * u64::from(PIECE);
        let (tv, phone) = (Some([10, 0, 0, 2].into()), Some([10, 0, 0, 3].into()));
        let open = |test: &mut Test, client, piece: u32| {
            let reader = test.cache.add_player(&file, ReaderKind::Stream { responsive: true }, client, test.now);
            assert!(test.cache.pick(|_| true, |_| false, 1, &Pace::default(), test.now, &mut Vec::new()).iter().all(|id| id.piece != 0), "not from the start");
            test.cache.seek(reader, position(piece), test.now);
            assert_eq!(test.cache.read(reader, 1, test.now), Read::Wait);
            reader
        };
        let active = |test: &Test| test.cache.readers.iter().filter(|(_, reader)| reader.active).map(|(key, _)| *key).collect::<Vec<_>>();
        let first = open(&mut test, tv, 2000);
        let second = open(&mut test, tv, 6000);
        assert_eq!(active(&test), [second]);
        assert!(test.pick(200).iter().all(|(piece, _)| *piece >= 6000));
        // the old connection still reads something before the player closes it
        assert_eq!(test.cache.read(first, 1, test.now), Read::Wait);
        assert_eq!(active(&test), [second]);
        let third = open(&mut test, phone, 3000);
        assert_eq!(active(&test), [second, third], "another player has its own position");
        let end = open(&mut test, tv, 9999);
        assert_eq!(active(&test), [second, third, end], "at the end of the file there is only an index");
        // the player still uses the first one
        test.now += LEAVING + Duration::from_millis(1);
        test.cache.tidy_readers(test.now);
        assert_eq!(active(&test), [first, second, third, end]);
    }

    #[test]
    fn peers_stay_interesting_while_the_cache_is_full() {
        let mut test = Test::new(&[40, 400], 8, false);
        assert!(!test.cache.is_interested(|_| true, test.now));
        let reader = test.reader(1, true, 0);
        test.download();
        assert!(!test.cache.wants_from(|_| true));
        assert!(test.cache.is_interested(|piece| piece == 100, test.now));
        assert!(!test.cache.is_interested(|piece| piece < 10, test.now), "only pieces of another file");
        test.cache.remove_reader(reader, test.now);
        test.now += READER_GAP;
        test.cache.tidy_readers(test.now);
        assert!(test.cache.is_interested(|piece| piece == 100, test.now), "the player may come back");
        test.now += INTEREST;
        assert!(!test.cache.is_interested(|_| true, test.now));
    }

    #[test]
    fn both_ends_of_a_file_stay_while_it_is_read() {
        // the ends are 8 MiB or one piece, so this needs larger pieces than the other tests
        let piece = 8 << 20;
        let data = vec![0; 10 * piece];
        let info = Arc::new(Info::parse(info("t", piece, &[("a", data.len())], &data)).unwrap());
        let limits = Limits { capacity: 4 * piece as u64, ahead: 50, connections: 8, on_disk: false };
        let now = Instant::now();
        let mut cache = Cache::new(Arc::clone(&info), limits, [], now);
        let kind = ReaderKind::Stream { responsive: true };
        let reader = cache.add_reader(&info.files[0], kind, 0, now);
        let download = |cache: &mut Cache, position: usize| {
            cache.seek(reader, position as u64, now);
            while let [id] = cache.pick(|_| true, |_| false, 1, &Pace::default(), now, &mut Vec::new())[..] {
                if cache.receive(1, id, &data[..BLOCK as usize], now).job.is_some() {
                    cache.checked(id.piece, true);
                }
            }
            cache.pieces.keys().copied().collect::<Vec<_>>()
        };
        assert_eq!(download(&mut cache, 0), [0, 1]);
        assert_eq!(download(&mut cache, 9 * piece), [0, 1, 9]);
        assert_eq!(download(&mut cache, 5 * piece), [0, 5, 6, 9]);
        assert_eq!(download(&mut cache, 6 * piece), [0, 5, 6, 7, 9], "the next piece is loaded even if the cache is full");
        let states = cache.piece_states();
        assert_eq!(states.values().map(|state| state.priority).collect::<Vec<_>>(), [0, 0, 5, 4, 0]);
        assert_eq!(cache.reader_states(), [ReaderState { start: 4, end: 8, reader: 6 }]);
    }

    #[test]
    fn a_film_plays_to_the_end_whatever_part_of_the_cache_is_ahead() {
        for ahead in [50, 95, 100] {
            let mut test = Test::new(&[400], 8, false);
            test.cache.limits.ahead = ahead;
            let reader = test.reader(0, false, 0);
            let mut pos = 0;
            while pos < test.data.len() {
                test.download();
                let read = test.read_all(reader, pos);
                assert!(read > 0, "with {ahead}% it stops at {pos}");
                pos += read;
            }
        }
    }

    #[test]
    fn idle_readers_give_up_their_window() {
        let mut test = Test::new(&[4000], 100, false);
        test.reader(0, true, u64::from(300 * PIECE));
        let one = test.cache.reader_states()[0].clone();
        test.now += Duration::from_secs(100);
        test.cache.tidy_readers(test.now);
        assert_eq!(test.cache.reader_states()[0], one, "the only reader stays");
        let second = test.reader(0, true, u64::from(600 * PIECE));
        assert!(test.cache.reader_states()[1].end < 700, "two readers share the cache");
        test.cache.tidy_readers(test.now);
        assert_eq!(test.pick(1), [(600, 0)]);
        assert_eq!(test.cache.streams().count(), 1);
        test.cache.remove_reader(second, test.now);
        assert_eq!(test.cache.read(1, 1, test.now), Read::Wait);
        assert_eq!(test.pick(1), [(300, 0)], "reading brings it back");
    }

    #[test]
    fn preloading_stops_at_its_end() {
        let mut test = Test::new(&[400], 100, false);
        let info = Arc::clone(test.cache.info());
        let end = u64::from(5 * PIECE);
        let reader = test.cache.add_reader(&info.files[0], ReaderKind::Preload { end }, 0, test.now);
        assert_eq!((test.cache.reader_count(), test.cache.reader_states()), (0, vec![]));
        assert_eq!(test.download(), [0, 1, 2, 3, 4]);
        test.cache.advance(reader, end);
        assert!(test.pick(1).iter().all(|(piece, _)| *piece == 5));
    }

    #[test]
    fn pieces_on_disk_are_checked_before_use() {
        let mut test = Test::new(&[40], 100, true);
        let info = Arc::clone(test.cache.info());
        test.cache = Cache::new(info, test.cache.limits, [0, 1, 2, 3, 99], test.now);
        assert_eq!(test.cache.downloaded(), u64::from(4 * PIECE));
        assert!(test.cache.piece_states()[&0].completed && !test.cache.has_piece(0));
        let reader = test.reader(0, true, 0);
        assert_eq!(test.pick(1), [(4, 0)]);
        assert_eq!(std::mem::take(&mut test.jobs), [Job::Load { piece: 0 }, Job::Load { piece: 1 }]);
        assert_eq!(test.cache.read(reader, 10, test.now), Read::Wait);
        assert!(test.cache.loaded(0, true, &mut test.jobs));
        assert_eq!(test.cache.read(reader, 10, test.now), Read::Disk { piece: 0, range: 0..10 });
        assert!(!test.cache.loaded(1, false, &mut test.jobs));
        assert_eq!(test.pick(1), [(1, 0)], "a bad piece is downloaded");
        assert_eq!(test.jobs, [Job::Delete { piece: 1 }, Job::Load { piece: 2 }, Job::Load { piece: 3 }]);
        test.cache.lost(0);
        assert_eq!(test.pick(1), [(0, 0)]);
    }

    #[test]
    fn a_slow_disk_does_not_fill_the_memory() {
        let mut test = Test::new(&[400], 20, true);
        let reader = test.reader(0, true, 0);
        let (mut waiting, mut position) = (Vec::new(), 0);
        while let Some((piece, block)) = test.pick(1).first().copied() {
            if test.receive(piece, block).job.is_some() {
                waiting.extend(test.cache.checked(piece, true).job);
            }
            // the player is as fast as the peers
            while let Read::Data(data) = test.cache.read(reader, 1 << 20, test.now) {
                position += data.len();
                test.cache.advance(reader, data.len() as u64);
            }
        }
        assert_eq!((waiting.len(), position), (20, 20 * PIECE as usize));
        assert!(!test.cache.update(&mut test.jobs), "nothing has changed yet");
        let Some(Job::Save { piece, .. }) = waiting.first() else { panic!("no work for the disk") };
        test.cache.saved(*piece, true);
        assert!(test.cache.update(&mut test.jobs), "peers have to look for work again");
        assert_eq!(test.pick(1), [(20, 0)]);
    }

    #[test]
    fn preloading_ends_early_if_the_disk_fails() {
        let blocks = (100 << 20) / BLOCK as usize;
        let mut test = Test::new(&[blocks], (90 << 20) / u64::from(PIECE), true);
        let info = Arc::clone(test.cache.info());
        let reader = test.cache.add_reader(&info.files[0], ReaderKind::Preload { end: 80 << 20 }, 0, test.now);
        let mut read = 0;
        loop {
            match test.cache.read(reader, 1 << 20, test.now) {
                Read::Data(data) => {
                    read += data.len() as u64;
                    test.cache.advance(reader, data.len() as u64);
                }
                Read::Wait => {
                    let (piece, block) = test.pick(1)[0];
                    if test.receive(piece, block).job.is_some() && test.cache.checked(piece, true).job.is_some() {
                        test.cache.saved(piece, false);
                    }
                }
                other => break assert_eq!(other, Read::End),
            }
        }
        assert_eq!(read, MAX_ABANDONED / 4 * 3);
        assert!(test.cache.downloaded() <= MAX_ABANDONED);
    }

    #[test]
    fn a_full_disk_leaves_pieces_in_ram() {
        let mut test = Test::new(&[40], 100, true);
        let reader = test.reader(0, true, 0);
        test.pick(8);
        for piece in [0, 1] {
            (0..4).for_each(|block| drop(test.receive(piece, block)));
            let job = test.cache.checked(piece, true).job;
            assert_eq!(job.is_some(), piece == 0);
            test.cache.saved(piece, false);
        }
        assert_eq!(test.read_all(reader, 0), 2 * PIECE as usize);
    }
}
