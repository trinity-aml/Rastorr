//! The pieces of one torrent that are kept, and what to download next.
//!
//! This is a ring buffer over the torrent: every reader has a window around its position, pieces
//! outside of all windows make room for new ones. Nothing here waits or does I/O: slow work is
//! handed out as [`Job`]s, whose results come back through methods.

use super::metainfo::{Info, TorrentFile};
use bytes::Bytes;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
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
/// A paused reader keeps its window this long if there are others
const READER_IDLE: Duration = Duration::from_secs(60);
/// A block that a reader is about to need is requested again from another peer after this time
const LATE: Duration = Duration::from_secs(2);
const MAX_REQUESTS: u8 = 3;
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
    Requested { at: Instant, count: u8 },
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
    /// Waits for data at its position
    waiting: bool,
    /// Its window counts. Readers that are idle for long are parked if there are others.
    active: bool,
    accessed: Instant,
}

/// A range of blocks to download
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Want {
    piece: u32,
    from: u32,
    to: u32,
    /// A reader is about to need it
    urgent: bool,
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
        }
    }

    pub fn info(&self) -> &Arc<Info> {
        &self.info
    }

    pub fn capacity(&self) -> u64 {
        self.limits.capacity
    }

    pub fn reader_count(&self) -> usize {
        self.readers.values().filter(|reader| matches!(reader.kind, ReaderKind::Stream { .. })).count()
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
        let key = self.next_reader;
        self.next_reader += 1;
        let pos = file.offset + offset.min(file.length);
        let file = file.offset..file.offset + file.length;
        self.readers.insert(key, Reader { kind, file, start: pos, pos, waiting: false, active: true, accessed: now });
        self.is_stale = true;
        key
    }

    pub fn remove_reader(&mut self, key: ReaderKey) {
        self.is_stale |= self.readers.remove(&key).is_some();
    }

    /// Moves a reader; `offset` is a position in its file.
    pub fn seek(&mut self, key: ReaderKey, offset: u64, now: Instant) {
        if let Some(reader) = self.readers.get_mut(&key) {
            let pos = (reader.file.start + offset).min(reader.file.end);
            (reader.pos, reader.start, reader.waiting, reader.active, reader.accessed) = (pos, pos, false, true, now);
            self.is_stale = true;
        }
    }

    /// Gets data at the position of a reader, at most `max` bytes. The position stays.
    pub fn read(&mut self, key: ReaderKey, max: usize, now: Instant) -> Read {
        let Some(reader) = self.readers.get_mut(&key) else { return Read::End };
        reader.accessed = now;
        self.is_stale |= !reader.active;
        (reader.active, reader.waiting) = (true, false);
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
        reader.waiting = read == Read::Wait;
        read
    }

    /// Moves a reader past the data it has got.
    pub fn advance(&mut self, key: ReaderKey, length: u64) {
        if let Some(reader) = self.readers.get_mut(&key) {
            let before = reader.pos / self.info.piece_length;
            reader.pos = (reader.pos + length).min(reader.file.end);
            self.is_stale |= reader.pos / self.info.piece_length != before;
        }
    }

    /// Parks readers that have not read for long; to be called regularly.
    pub fn park_idle_readers(&mut self, now: Instant) {
        if self.reader_count() < 2 {
            return;
        }
        for reader in self.readers.values_mut().filter(|reader| reader.active && !reader.waiting) {
            if matches!(reader.kind, ReaderKind::Stream { .. }) && now.duration_since(reader.accessed) > READER_IDLE {
                reader.active = false;
                self.is_stale = true;
            }
        }
    }

    fn piece_at(&self, pos: u64) -> u32 {
        (pos / self.info.piece_length) as u32
    }

    fn streams(&self) -> impl Iterator<Item = &Reader> + Clone {
        self.readers.values().filter(|reader| reader.active && matches!(reader.kind, ReaderKind::Stream { .. }))
    }

    /// The part of the torrent a reader needs in the cache.
    fn window(&self, reader: &Reader) -> Range<u64> {
        if let ReaderKind::Preload { end } = reader.kind {
            return reader.start..end;
        }
        let share = self.limits.capacity / self.streams().count().max(1) as u64;
        let behind = share * (100 - self.limits.ahead) / 100;
        let ahead = share * self.limits.ahead / 100;
        reader.pos.saturating_sub(behind).max(reader.file.start)..(reader.pos + ahead).min(reader.file.end)
    }

    /// How much stays at each end of a file. With a small cache that is less, or nothing else
    /// would fit.
    fn file_ends(&self) -> u64 {
        FILE_ENDS.max(self.info.piece_length).min(self.limits.capacity / 4)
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
            if matches!(reader.kind, ReaderKind::Stream { .. }) {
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
        let mut wants: Vec<(u64, Want)> = Vec::new();
        for reader in self.readers.values().filter(|reader| reader.active && reader.pos < reader.file.end) {
            self.add_wants(reader, &mut wants);
        }
        // the piece closest to its reader first
        wants.sort_by_key(|(distance, _)| *distance);
        let mut wanted: Vec<Want> = Vec::with_capacity(wants.len());
        let mut seen = HashSet::with_capacity(wants.len());
        for (_, want) in wants {
            // several readers may want the same
            if seen.insert((want.piece, want.from, want.to)) {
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
        let is_changed = wanted != self.wanted;
        self.wanted = wanted;
        is_changed
    }

    /// Adds what a reader needs, with the distance from it.
    fn add_wants(&self, reader: &Reader, wants: &mut Vec<(u64, Want)>) {
        let first = self.piece_at(reader.pos);
        let window = self.window(reader);
        let readahead = (reader.pos + READAHEAD.min(self.limits.capacity)).min(window.end.max(reader.pos + 1));
        let is_lookup = matches!(reader.kind, ReaderKind::Stream { .. }) && self.is_at_file_end(&reader.file, first);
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
            let want = Want { piece, from: 0, to: blocks, urgent: piece <= first + 1 };
            let distance = start.saturating_sub(reader.pos);
            let current = (reader.pos % self.info.piece_length / u64::from(BLOCK)) as u32;
            if piece == first && current > 0 && reader.kind != (ReaderKind::Stream { responsive: false }) {
                // The reader can go on without the beginning of its piece, which is only needed to
                // check the piece and to keep it
                wants.push((distance, Want { from: current, ..want }));
                wants.push((FILE_ENDS, Want { to: current, urgent: false, ..want }));
            } else {
                wants.push((distance, want));
            }
        }
    }

    /// Whether a peer with these pieces has something to download.
    pub fn wants_from(&self, has: impl Fn(u32) -> bool) -> bool {
        self.wanted.iter().any(|want| has(want.piece) && !self.has_piece(want.piece))
    }

    /// Whether a requested block is still of use.
    pub fn is_needed(&self, id: BlockId) -> bool {
        self.wanted.iter().any(|want| want.piece == id.piece)
            && match self.pieces.get(&id.piece).map(|piece| &piece.content) {
                Some(Content::Partial(partial)) => partial.blocks[id.block as usize] != Block::Received,
                _ => false,
            }
    }

    /// Chooses up to `count` blocks to request from a peer that has the pieces `has` and was
    /// asked for the blocks `asked` already.
    pub fn pick(
        &mut self,
        has: impl Fn(u32) -> bool,
        asked: impl Fn(BlockId) -> bool,
        count: usize,
        now: Instant,
        jobs: &mut Vec<Job>,
    ) -> Vec<BlockId> {
        self.update(jobs);
        let mut picked = Vec::new();
        let wanted = std::mem::take(&mut self.wanted);
        for want in wanted.iter().filter(|want| has(want.piece)) {
            if picked.len() == count {
                break;
            }
            if !self.pieces.contains_key(&want.piece) && !self.start_piece(want, now, jobs) {
                continue;
            }
            let Some(Piece { content: Content::Partial(partial), .. }) = self.pieces.get_mut(&want.piece) else { continue };
            if partial.missing == 0 {
                continue;
            }
            for block in want.from..want.to {
                if picked.len() == count {
                    break;
                }
                let state = &mut partial.blocks[block as usize];
                if *state == Block::Missing {
                    *state = Block::Requested { at: now, count: 1 };
                    partial.missing -= 1;
                    picked.push(BlockId { piece: want.piece, block });
                }
            }
        }
        // help out peers that are late with what a reader needs next
        for want in wanted.iter().filter(|want| want.urgent && has(want.piece)) {
            let Some(Piece { content: Content::Partial(partial), .. }) = self.pieces.get_mut(&want.piece) else { continue };
            for block in want.from..want.to {
                let id = BlockId { piece: want.piece, block };
                if let Block::Requested { at, count: requests } = &mut partial.blocks[block as usize]
                    && picked.len() < count
                    && *requests < MAX_REQUESTS
                    && now.duration_since(*at) > LATE
                    && !asked(id)
                {
                    (*at, *requests) = (now, *requests + 1);
                    picked.push(id);
                }
            }
        }
        self.wanted = wanted;
        picked
    }

    /// Makes room for a piece. Returns `false` if there is none and the piece can wait.
    fn start_piece(&mut self, want: &Want, now: Instant, jobs: &mut Vec<Job>) -> bool {
        let size = self.info.piece_size(want.piece);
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
            reader.waiting
                && reader.kind != (ReaderKind::Stream { responsive: false })
                && (position..position + data.len() as u64).contains(&reader.pos)
        };
        Received { useful: true, wake_readers: self.readers.values().any(is_awaited), job }
    }

    fn is_awaited(&self, piece: u32) -> bool {
        self.readers.values().any(|reader| reader.waiting && self.piece_at(reader.pos) == piece)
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
        piece.content = if to_disk { Content::Saving(data) } else { Content::Memory(data) };
        Checked { sources, wake_readers, job }
    }

    /// Takes the result of a [`Job::Save`]. After a failure pieces stay in RAM.
    pub fn saved(&mut self, id: u32, is_saved: bool) {
        self.disk_failed |= !is_saved;
        self.is_stale = true;
        if let Some(piece) = self.pieces.get_mut(&id)
            && let Content::Saving(data) = &mut piece.content
        {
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

    pub fn reader_states(&self) -> Vec<ReaderState> {
        let streams = self.readers.values().filter(|reader| matches!(reader.kind, ReaderKind::Stream { .. }));
        let state = |reader: &Reader| {
            let window = self.window(reader);
            ReaderState { start: self.piece_at(window.start), end: self.piece_at(window.end), reader: self.piece_at(reader.pos) }
        };
        streams.map(state).collect()
    }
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
            let picked = self.cache.pick(|_| true, |_| false, count, self.now, &mut self.jobs);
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
        test.cache.remove_reader(reader);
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
        test.cache.remove_reader(reader);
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
        test.now += LATE + Duration::from_millis(1);
        let asked = |id: BlockId| id.piece == 0;
        let picked = test.cache.pick(|_| true, asked, 100, test.now, &mut test.jobs);
        assert_eq!(picked.len(), 4, "only what this peer was not asked for: {picked:?}");
        assert_eq!(test.pick(2).len(), 2);
        // the block is still requested from the other peer
        test.cache.release([BlockId { piece: 1, block: 0 }]);
        assert!(!test.pick(100).contains(&(1, 0)));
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
            while let [id] = cache.pick(|_| true, |_| false, 1, now, &mut Vec::new())[..] {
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
    fn idle_readers_give_up_their_window() {
        let mut test = Test::new(&[4000], 100, false);
        test.reader(0, true, u64::from(300 * PIECE));
        let one = test.cache.reader_states()[0].clone();
        test.now += Duration::from_secs(100);
        test.cache.park_idle_readers(test.now);
        assert_eq!(test.cache.reader_states()[0], one, "the only reader stays");
        let second = test.reader(0, true, u64::from(600 * PIECE));
        assert!(test.cache.reader_states()[1].end < 700, "two readers share the cache");
        test.cache.park_idle_readers(test.now);
        assert_eq!(test.pick(1), [(600, 0)]);
        assert_eq!(test.cache.streams().count(), 1);
        test.cache.remove_reader(second);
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
