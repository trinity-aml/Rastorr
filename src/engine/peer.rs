//! One connection to a peer: what is asked of it, and what it is given.

use super::cache::{BLOCK, BlockId, Overview, PeerKey};
use super::status::{Span, age, duration, quote};
use super::stream::Route;
use super::swarm::{EXCHANGE, Source, Swarm};
use bitvec::order::Msb0;
use bitvec::vec::BitVec;
use mtorrent_base::pwp::{
    BlockInfo, ChannelError, DownloadChannels, DownloadRxChannel, DownloadTxChannel, DownloaderMessage, ExtendedChannels,
    ExtendedHandshake, ExtendedMessage, ExtendedRxChannel, ExtendedTxChannel, Extension, PeerExchangeData, UploadChannels,
    UploadRxChannel, UploadTxChannel, UploaderMessage,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep};

pub type Channels = (DownloadChannels, UploadChannels, Option<ExtendedChannels>);
type Result<T> = std::result::Result<T, ChannelError>;

const USER_AGENT: &str = "qBittorrent/4.3.9";
/// For how many seconds a peer is asked ahead, besides twice the time it takes to answer. With
/// more, what becomes urgent would have to wait for all that was requested before.
const PIPELINE: f64 = 0.6;
const MAX_PIPELINE: f64 = 2.0;
/// Requests beyond that, for peers so slow that a second is less than a block
const SPARE_REQUESTS: f64 = 2.0;
/// How often the speed is measured
const TICK: Duration = Duration::from_millis(500);
/// The time until a peer answers, before it is known
const FIRST_LATENCY: f64 = 0.2;
/// Requests to a peer whose speed is not known yet
const FIRST_REQUESTS: f64 = 4.0;
const MAX_FIRST_REQUESTS: f64 = 64.0;
/// Most clients drop requests beyond this if they do not say otherwise
const DEFAULT_REQUEST_LIMIT: usize = 250;
const MAX_REQUESTS: usize = 500;
/// The most pieces whose bitfield fits into a message. If there are more, each is announced by itself.
const MAX_BITFIELD: u32 = 8 * (32 << 10);
/// More is requested when less than this part of the requests is open
const REFILL: f64 = 0.75;
/// A peer that sent nothing for this long loses its requests to others
const SNUBBED: Duration = Duration::from_secs(10);
/// A single request is given up after this time even if others are answered
const LOST: Duration = Duration::from_secs(45);
/// How much more than it gave us a peer gets
const UPLOAD_CREDIT: u64 = 100 << 10;
const PEX_INTERVAL: Duration = Duration::from_secs(60);
const MAX_PEX: usize = 50;
const METADATA_BLOCK: usize = 16 << 10;
const METADATA_TIMEOUT: Duration = Duration::from_secs(5);
const METADATA_REQUESTS: usize = 4;

pub struct Peer {
    pub key: PeerKey,
    pub addr: SocketAddr,
    pub id: [u8; 20],
    pub is_outgoing: bool,
    pub is_encrypted: bool,
    /// How we know its address
    source: Source,
    route: Route,
    /// What it says it can do
    extensions: [u8; 8],
    pub connected: Instant,
    /// When it last sent anything
    heard: Cell<Option<Instant>>,
    /// When it last sent something of use
    pub useful: Cell<Option<Instant>>,
    /// When it last got a block
    served: Cell<Option<Instant>>,
    has: RefCell<BitVec<u8, Msb0>>,
    /// It does not let us download
    choked: Cell<bool>,
    /// We told it that we want something
    interested: Cell<bool>,
    /// How long that was so, and how long it let us download then
    interest: RefCell<Span>,
    expectation: RefCell<Span>,
    peer_interested: Cell<bool>,
    /// We do not let it download
    choking: Cell<bool>,
    asked: RefCell<HashMap<BlockId, Instant>>,
    /// The peer has to be told that these are taken back
    cancels: RefCell<Vec<BlockId>>,
    /// Requests that were taken back since the last useful answer, and when
    cancelled: RefCell<HashSet<BlockId>>,
    cancelled_at: Cell<Instant>,
    /// It sends them all the same
    ignores_cancel: Cell<bool>,
    /// Bytes per second it can send. This is not less because we ask for less.
    pub speed: Cell<f64>,
    /// Bytes since the speed was last computed
    received: Cell<u64>,
    /// Whether there was a time without requests since then
    was_idle: Cell<bool>,
    /// Seconds from a request to its answer if there is nothing before it
    latency: Cell<Option<f64>>,
    /// A request to measure that with
    probe: Cell<Option<(BlockId, Instant)>>,
    /// Since when we wait for the next block
    waits_since: Cell<Instant>,
    /// How long we had waited in vain before the last requests were taken back
    waited: Cell<Duration>,
    /// How many requests it should have
    depth: Cell<f64>,
    request_limit: Cell<usize>,
    pub downloaded: Cell<u64>,
    pub uploaded: Cell<u64>,
    /// Blocks: all it sent, those that were needed, and those it got
    blocks: Cell<(u64, u64, u64)>,
    /// Requests of the peer
    requests: RefCell<VecDeque<BlockInfo>>,
    /// There may be something to request, or to send
    download_work: Notify,
    upload_work: Notify,
    /// The address others can reach it at
    pub listens_at: Cell<Option<SocketAddr>>,
}

impl Peer {
    pub fn new(key: PeerKey, addr: SocketAddr, (source, is_outgoing): (Source, bool), route: Route, channels: &Channels) -> Rc<Self> {
        let channel = &channels.0.0;
        Rc::new(Self {
            key,
            addr,
            id: channel.remote_info().peer_id,
            is_outgoing,
            is_encrypted: channel.is_encrypted(),
            source,
            route,
            extensions: channel.remote_info().reserved.data,
            connected: Instant::now(),
            heard: Cell::new(None),
            useful: Cell::new(None),
            served: Cell::new(None),
            has: RefCell::default(),
            choked: Cell::new(true),
            interested: Cell::new(false),
            interest: RefCell::default(),
            expectation: RefCell::default(),
            peer_interested: Cell::new(false),
            choking: Cell::new(true),
            asked: RefCell::default(),
            cancels: RefCell::default(),
            cancelled: RefCell::default(),
            cancelled_at: Cell::new(Instant::now()),
            ignores_cancel: Cell::new(false),
            speed: Cell::new(0.0),
            received: Cell::new(0),
            was_idle: Cell::new(true),
            latency: Cell::new(None),
            probe: Cell::new(None),
            waits_since: Cell::new(Instant::now()),
            waited: Cell::default(),
            depth: Cell::new(FIRST_REQUESTS),
            request_limit: Cell::new(DEFAULT_REQUEST_LIMIT),
            downloaded: Cell::new(0),
            uploaded: Cell::new(0),
            blocks: Cell::default(),
            requests: RefCell::default(),
            download_work: Notify::new(),
            upload_work: Notify::new(),
            listens_at: Cell::new(is_outgoing.then_some(addr)),
        })
    }

    pub fn has(&self, piece: u32) -> bool {
        self.has.borrow().get(piece as usize).is_some_and(|bit| *bit)
    }

    pub fn is_seeder(&self, piece_count: u32) -> bool {
        self.has.borrow().get(..piece_count as usize).is_some_and(|has| has.all())
    }

    fn keep_spans(&self) {
        let is_interested = self.interested.get();
        self.interest.borrow_mut().set(is_interested);
        self.expectation.borrow_mut().set(is_interested && !self.choked.get());
    }

    // ---- for the status page ----

    fn last_help(&self, swarm: &Swarm) -> Option<Instant> {
        self.useful.get().max(self.served.get().filter(|_| swarm.shared.config.seeds()))
    }

    pub fn usefulness(&self, swarm: &Swarm) -> impl Ord + use<> {
        (self.interested.get(), self.last_help(swarm), self.connected)
    }

    /// Three lines without the number before them. The letters are, for our side and then for the
    /// other one, `i`: is interested, `c`: does not send. Between them are `E`: encrypted, how the
    /// peer was found, and `U`: over uTP.
    pub fn describe(&self, swarm: &Swarm, overview: &Overview) -> String {
        let letters = |flags: &[(char, bool)]| flags.iter().filter(|(_, is_set)| *is_set).map(|(letter, _)| letter).collect::<String>();
        let flags = format!(
            "{}-{}{}{}-{}",
            letters(&[('i', self.interested.get()), ('c', self.choking.get())]),
            letters(&[('E', self.is_encrypted)]),
            self.source,
            letters(&[('U', self.route.is_utp)]),
            letters(&[('i', self.peer_interested.get()), ('c', self.choked.get())]),
        );
        let has = self.has.borrow();
        let count = if overview.count > 0 { overview.count as usize } else { has.len() };
        // the last byte may have more bits than there are pieces
        let complete = has.iter_ones().take_while(|piece| *piece < count).count();
        let next: Vec<_> = overview.wanted.iter().filter(|piece| self.has(**piece)).take(10).map(u32::to_string).collect();
        let (blocks, useful, sent) = self.blocks.get();
        let (interest, expectation) = (self.interest.borrow().total(), self.expectation.borrow().total());
        let depth = self.depth.get();
        format!(
            "{:<55} {} {}-{}\n    last msg: {}, connected: {}, last helpful: {}, itime: {}, etime: {}\n    \
             {complete}/{count} completed, {} pieces touched, good chunks: {useful}/{blocks}-{sent} \
             reqq: ({},{},{}]-{}, flags: {flags}, dr: {:.1} KiB/s\n    next pieces: [{}]",
            quote(&self.id),
            hex::encode(self.extensions),
            self.route.local.map(|local| local.to_string()).unwrap_or_default(),
            self.addr,
            age(self.heard.get()),
            age(Some(self.connected)),
            age(self.last_help(swarm)),
            duration(interest),
            duration(expectation),
            overview.touched.get(&self.key).copied().unwrap_or_default(),
            (depth * REFILL) as usize,
            self.asked_count(),
            depth as usize,
            self.requests.borrow().len(),
            self.downloaded.get() as f64 / interest.as_secs_f64() / 1024.0,
            next.join(" "),
        )
    }

    /// Takes requests back. Returns those that were still open.
    fn forget(&self, ids: impl IntoIterator<Item = BlockId>) -> Vec<BlockId> {
        let mut asked = self.asked.borrow_mut();
        let forgotten: Vec<_> = ids.into_iter().filter(|id| asked.remove(id).is_some()).collect();
        if !forgotten.is_empty() && asked.is_empty() {
            self.waited.update(|waited| waited + self.waits_since.get().elapsed());
            self.was_idle.set(true);
        }
        forgotten
    }

    /// Takes back the requests that are of no use any more.
    pub fn take_back(&self, swarm: &Swarm) {
        let asked: Vec<_> = self.asked.borrow().keys().copied().collect();
        if asked.is_empty() {
            return;
        }
        let obsolete = self.forget(swarm.torrent.obsolete(&asked, |piece| self.has(piece), &swarm.pace_of(self)));
        if !obsolete.is_empty() {
            swarm.torrent.release(obsolete.iter().copied());
            self.cancelled.borrow_mut().extend(&obsolete);
            self.cancelled_at.set(Instant::now());
            self.cancels.borrow_mut().extend(obsolete);
        }
    }

    pub fn asked_count(&self) -> usize {
        self.asked.borrow().len()
    }

    /// How many blocks it is going to send before the next one it is asked for
    pub fn queue(&self) -> usize {
        self.asked_count() + if self.ignores_cancel.get() { self.cancelled.borrow().len() } else { 0 }
    }

    pub fn is_choked(&self) -> bool {
        self.choked.get()
    }

    /// Bytes per second to expect. A peer that is silent gets slower by the second.
    pub fn rate(&self) -> f64 {
        let waits = if self.asked.borrow().is_empty() { Duration::ZERO } else { self.waits_since.get().elapsed() };
        let silence = (self.waited.get() + waits).as_secs_f64();
        let rate = f64::from(BLOCK) / silence.max(0.25);
        match self.speed.get() {
            0.0 => rate,
            speed if silence > self.latency() + 1.0 => speed.min(rate),
            speed => speed,
        }
    }

    pub fn latency(&self) -> f64 {
        self.latency.get().unwrap_or(FIRST_LATENCY)
    }

    /// Talks to the peer until the connection ends.
    pub async fn run(self: Rc<Self>, swarm: Rc<Swarm>, channels: Channels) {
        let (DownloadChannels(download_tx, download_rx), UploadChannels(mut upload_tx, upload_rx), extended) = channels;
        // the bitfield has to be the first message
        if swarm.shared.config.uploads()
            && let Some(info) = swarm.torrent.info()
        {
            let pieces = swarm.torrent.complete_pieces();
            if !pieces.is_empty() && info.piece_count() <= MAX_BITFIELD {
                let mut bits = BitVec::repeat(false, (info.piece_count() as usize).next_multiple_of(8));
                pieces.iter().for_each(|piece| bits.set(*piece as usize, true));
                if upload_tx.send_message(UploaderMessage::Bitfield(bits)).await.is_err() {
                    return;
                }
            }
        }
        let extended = async {
            match extended {
                Some(ExtendedChannels(tx, rx)) => self.extended(&swarm, tx, rx).await,
                None => std::future::pending().await,
            }
        };
        // each of these ends only with an error
        let _ = tokio::try_join!(
            self.receive_blocks(&swarm, download_rx),
            self.request_blocks(&swarm, download_tx),
            self.receive_requests(&swarm, upload_rx),
            self.send_blocks(&swarm, upload_tx),
            extended,
            self.keep_time(&swarm),
        );
    }

    pub fn release_all(&self, swarm: &Swarm) {
        let asked: Vec<_> = self.asked.borrow().keys().copied().collect();
        swarm.torrent.release(self.forget(asked));
    }

    // ---- download ----

    async fn receive_blocks(&self, swarm: &Swarm, mut rx: DownloadRxChannel) -> Result<()> {
        loop {
            let message = rx.receive_message().await?;
            self.heard.set(Some(Instant::now()));
            match message {
                UploaderMessage::Choke => {
                    self.choked.set(true);
                    self.keep_spans();
                    self.release_all(swarm);
                    // it forgets all requests
                    self.cancels.borrow_mut().clear();
                    self.cancelled.borrow_mut().clear();
                }
                UploaderMessage::Unchoke => {
                    self.choked.set(false);
                    self.keep_spans();
                    self.download_work.notify_one();
                }
                UploaderMessage::Have { piece_index } => {
                    // before the info is known, the number of pieces is not known either
                    let limit = swarm.torrent.info().map_or(1 << 22, |info| info.piece_count() as usize);
                    if piece_index < limit {
                        let mut has = self.has.borrow_mut();
                        if has.len() <= piece_index {
                            has.resize(piece_index + 1, false);
                        }
                        has.set(piece_index, true);
                        self.download_work.notify_one();
                    }
                }
                UploaderMessage::Bitfield(bits) => {
                    *self.has.borrow_mut() = bits;
                    self.download_work.notify_one();
                    swarm.update_counts();
                }
                UploaderMessage::Block(info, data) => self.receive_block(swarm, &info, &data),
            }
        }
    }

    fn receive_block(&self, swarm: &Swarm, info: &BlockInfo, data: &[u8]) {
        let (Ok(piece), Ok(offset)) = (u32::try_from(info.piece_index), u32::try_from(info.in_piece_offset)) else { return };
        if offset % BLOCK != 0 {
            return;
        }
        let id = BlockId { piece, block: offset / BLOCK };
        let is_deep = self.asked.borrow().len() as f64 >= self.depth.get() * REFILL;
        let was_asked = self.asked.borrow_mut().remove(&id).is_some();
        if was_asked {
            // the requests before this one are done with
            self.cancelled.borrow_mut().clear();
        } else if self.cancelled.borrow_mut().remove(&id) && self.cancelled_at.get().elapsed().as_secs_f64() > self.latency() * 2.0 + 0.2 {
            self.ignores_cancel.set(true);
        }
        self.received.update(|bytes| bytes + data.len() as u64);
        self.waits_since.set(Instant::now());
        self.waited.set(Duration::ZERO);
        self.was_idle.update(|was_idle| was_idle || self.asked.borrow().is_empty());
        if let Some((_, at)) = self.probe.get().filter(|(probe, _)| *probe == id) {
            self.probe.set(None);
            let transfer = if self.speed.get() > 0.0 { f64::from(BLOCK) / self.speed.get() } else { 0.0 };
            let latency = (at.elapsed().as_secs_f64() - transfer).max(0.005);
            self.latency.set(Some(self.latency.get().map_or(latency, |old| (old + latency) / 2.0)));
        }
        let is_useful = swarm.torrent.receive(self.key, id, data);
        self.blocks.update(|(all, useful, sent)| (all + 1, useful + u64::from(is_useful), sent));
        if is_useful {
            self.downloaded.update(|bytes| bytes + data.len() as u64);
            self.useful.set(Some(Instant::now()));
        }
        // until the speed is known, find out quickly how much the peer can do
        if was_asked && is_deep && self.depth.get() < MAX_FIRST_REQUESTS {
            self.depth.update(|depth| depth + 1.0);
        }
        // ask in portions rather than for single blocks
        if self.asked.borrow().len() as f64 <= self.depth.get() * REFILL {
            self.download_work.notify_one();
        }
    }

    async fn request_blocks(&self, swarm: &Swarm, mut tx: DownloadTxChannel) -> Result<()> {
        let limiter = &swarm.shared.download_limiter;
        let mut work = swarm.torrent.work();
        loop {
            work.borrow_and_update();
            let is_interested = swarm.torrent.is_interested(|piece| self.has(piece));
            if self.interested.replace(is_interested) != is_interested {
                self.keep_spans();
                let message = if is_interested { DownloaderMessage::Interested } else { DownloaderMessage::NotInterested };
                tx.send_message(message).await?;
            }
            // the reader has moved on, or another peer was faster
            swarm.take_back();
            for id in self.cancels.take() {
                tx.send_message(DownloaderMessage::Cancel(swarm.block_info(id))).await?;
            }
            if is_interested && !self.choked.get() {
                let depth = (self.depth.get() as usize).clamp(1, self.request_limit.get());
                let mut count = depth.saturating_sub(self.asked.borrow().len());
                if !limiter.is_unlimited() && count > 0 {
                    count = count.min(4);
                    limiter.wait_for(count as u64 * u64::from(BLOCK)).await;
                }
                let picked = match count {
                    0 => Vec::new(),
                    _ => {
                        let pace = swarm.pace_of(self);
                        swarm.torrent.pick(|piece| self.has(piece), |id| self.asked.borrow().contains_key(&id), count, &pace)
                    }
                };
                if !limiter.is_unlimited() {
                    limiter.give_back((count - picked.len()) as u64 * u64::from(BLOCK));
                }
                if self.choked.get() {
                    // it happened during the pause
                    swarm.torrent.release(picked);
                    continue;
                }
                let now = Instant::now();
                if let Some(first) = picked.first().filter(|_| self.asked.borrow().is_empty()) {
                    self.waits_since.set(now);
                    self.probe.set(Some((*first, now)));
                }
                self.asked.borrow_mut().extend(picked.iter().map(|id| (*id, now)));
                self.cancels.borrow_mut().retain(|id| !picked.contains(id));
                for id in picked {
                    tx.send_message(DownloaderMessage::Request(swarm.block_info(id))).await?;
                }
            }
            tokio::select! {
                () = self.download_work.notified() => {}
                _ = work.changed() => {}
            }
        }
    }

    /// Measures the speed and takes back requests that are not answered.
    async fn keep_time(&self, swarm: &Swarm) -> Result<()> {
        let mut last = Instant::now();
        loop {
            sleep(TICK).await;
            let now = Instant::now();
            let speed = self.received.take() as f64 / now.duration_since(last).as_secs_f64();
            last = now;
            let was_idle = self.was_idle.replace(self.asked.borrow().is_empty());
            let old = self.speed.get();
            if speed > old || !was_idle {
                self.speed.set(if old == 0.0 { speed } else { (old + speed) / 2.0 });
            }
            if self.speed.get() > 0.0 {
                let limit = self.request_limit.get().min(MAX_REQUESTS) as f64;
                let ahead = (PIPELINE + self.latency() * 2.0).min(MAX_PIPELINE);
                self.depth.set((self.speed.get() * ahead / f64::from(BLOCK) + SPARE_REQUESTS).min(limit));
            }
            let is_snubbed = now.duration_since(self.waits_since.get()) > SNUBBED;
            let lost: Vec<_> = {
                let asked = self.asked.borrow();
                asked.iter().filter(|(_, at)| is_snubbed || now.duration_since(**at) > LOST).map(|(id, _)| *id).collect()
            };
            if !lost.is_empty() {
                swarm.torrent.release(self.forget(lost));
                self.depth.set(1.0);
            }
            self.download_work.notify_one();
            self.upload_work.notify_one();
        }
    }

    // ---- upload ----

    async fn receive_requests(&self, swarm: &Swarm, mut rx: UploadRxChannel) -> Result<()> {
        loop {
            let message = rx.receive_message().await?;
            self.heard.set(Some(Instant::now()));
            match message {
                DownloaderMessage::Interested => self.peer_interested.set(true),
                DownloaderMessage::NotInterested => self.peer_interested.set(false),
                DownloaderMessage::Request(block) => {
                    let mut requests = self.requests.borrow_mut();
                    if swarm.shared.config.uploads() && !self.choking.get() && requests.len() < DEFAULT_REQUEST_LIMIT {
                        requests.push_back(block);
                    }
                }
                DownloaderMessage::Cancel(block) => self.requests.borrow_mut().retain(|other| *other != block),
            }
            self.upload_work.notify_one();
        }
    }

    /// Nobody gets much more than they give, unless an upload limit is set: with one, the user
    /// has decided to share.
    fn may_upload(&self, swarm: &Swarm) -> bool {
        let config = &swarm.shared.config;
        config.uploads()
            && (config.seeds() || (self.interested.get() && self.uploaded.get() < self.downloaded.get() + UPLOAD_CREDIT))
    }

    async fn send_blocks(&self, swarm: &Swarm, mut tx: UploadTxChannel) -> Result<()> {
        if !swarm.shared.config.uploads() {
            return std::future::pending().await;
        }
        let mut work = swarm.torrent.work();
        let mut announced: HashSet<u32> = HashSet::new();
        if swarm.torrent.info().is_some_and(|info| info.piece_count() > MAX_BITFIELD) {
            work.mark_changed();
        } else {
            announced.extend(swarm.torrent.complete_pieces());
        }
        loop {
            let has_changed = work.has_changed().unwrap_or(false);
            work.borrow_and_update();
            if has_changed {
                for piece in swarm.torrent.complete_pieces() {
                    if announced.insert(piece) {
                        tx.send_message(UploaderMessage::Have { piece_index: piece as usize }).await?;
                    }
                }
            }
            let choke = !(self.peer_interested.get() && self.may_upload(swarm));
            if self.choking.replace(choke) != choke {
                self.requests.borrow_mut().clear();
                tx.send_message(if choke { UploaderMessage::Choke } else { UploaderMessage::Unchoke }).await?;
            }
            let request = self.requests.borrow_mut().pop_front();
            if let Some(block) = request {
                self.send_block(swarm, &mut tx, block).await?;
                continue;
            }
            tokio::select! {
                () = self.upload_work.notified() => {}
                _ = work.changed() => work.mark_changed(),
            }
        }
    }

    async fn send_block(&self, swarm: &Swarm, tx: &mut UploadTxChannel, block: BlockInfo) -> Result<()> {
        let length = block.block_length as u64;
        if length > u64::from(BLOCK) {
            return Ok(());
        }
        let start = block.in_piece_offset as u64;
        let Some(info) = swarm.torrent.info() else { return Ok(()) };
        let Some(piece) = u32::try_from(block.piece_index).ok().filter(|piece| *piece < info.piece_count()) else { return Ok(()) };
        // the piece may have been evicted since it was announced
        let Some(data) = swarm.torrent.read_piece(piece, start..start.saturating_add(length)).await else { return Ok(()) };
        swarm.shared.upload_limiter.wait_for(length).await;
        tx.send_message(UploaderMessage::Block(block, data.to_vec())).await?;
        self.uploaded.update(|bytes| bytes + length);
        self.blocks.update(|(all, useful, sent)| (all, useful, sent + 1));
        self.served.set(Some(Instant::now()));
        swarm.torrent.stats.written_data.fetch_add(length, Ordering::Relaxed);
        swarm.torrent.stats.chunks_written.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    // ---- extensions ----

    async fn extended(&self, swarm: &Swarm, mut tx: ExtendedTxChannel, mut rx: ExtendedRxChannel) -> Result<()> {
        let torrent = &swarm.torrent;
        let has_pex = || swarm.shared.config.pex && !torrent.info().is_some_and(|info| info.private);
        let mut extensions = HashMap::from([(Extension::Metadata, Extension::Metadata.local_id())]);
        if has_pex() {
            extensions.insert(Extension::PeerExchange, Extension::PeerExchange.local_id());
        }
        let ips = swarm.shared.public_ips();
        let handshake = ExtendedHandshake {
            extensions,
            listen_port: Some(swarm.shared.port.get()).filter(|port| *port != 0),
            client_type: Some(USER_AGENT.to_owned()),
            yourip: Some(self.addr.ip().to_canonical()),
            request_limit: Some(DEFAULT_REQUEST_LIMIT),
            metadata_size: torrent.info().map(|info| info.raw.len()),
            ipv4: ips.v4,
            ipv6: ips.v6,
        };
        tx.send_message((ExtendedMessage::Handshake(Box::new(handshake)), 0)).await?;

        // answers wait here, so receiving never waits for sending
        let answers: RefCell<VecDeque<(ExtendedMessage, u8)>> = RefCell::default();
        let has_answers = Notify::new();
        let answer = |message, id| {
            if answers.borrow().len() < 200 {
                answers.borrow_mut().push_back((message, id));
                has_answers.notify_one();
            }
        };
        let theirs: Cell<(Option<u8>, Option<u8>)> = Cell::new((None, None));
        let metadata_size = Cell::new(0);

        let mut receive = async || -> Result<()> {
            loop {
                let message = rx.receive_message().await?;
                self.heard.set(Some(Instant::now()));
                match message {
                    ExtendedMessage::Handshake(handshake) => {
                        let id = |extension| handshake.extensions.get(&extension).copied().filter(|id| *id != 0);
                        theirs.set((id(Extension::Metadata), id(Extension::PeerExchange)));
                        if let Some(size) = handshake.metadata_size {
                            metadata_size.set(size);
                        }
                        if let Some(limit) = handshake.request_limit.filter(|limit| *limit > 0) {
                            self.request_limit.set(limit.min(MAX_REQUESTS));
                        }
                        if let (false, Some(port)) = (self.is_outgoing, handshake.listen_port.filter(|port| *port != 0)) {
                            self.listens_at.set(Some(SocketAddr::new(self.addr.ip(), port)));
                        }
                        has_answers.notify_one();
                    }
                    ExtendedMessage::MetadataRequest { piece } => {
                        let Some(id) = theirs.get().0 else { continue };
                        let info = torrent.info();
                        let start = piece.saturating_mul(METADATA_BLOCK);
                        let block = info.as_ref().and_then(|info| {
                            let end = info.raw.len().min(start.saturating_add(METADATA_BLOCK));
                            info.raw.get(start..end).filter(|block| !block.is_empty())
                        });
                        let message = match block {
                            Some(data) => ExtendedMessage::MetadataBlock {
                                piece,
                                total_size: info.as_ref().map_or(0, |info| info.raw.len()),
                                data: data.to_vec(),
                            },
                            None => ExtendedMessage::MetadataReject { piece },
                        };
                        answer(message, id);
                    }
                    ExtendedMessage::MetadataBlock { piece, data, .. } => {
                        swarm.receive_metadata(self.key, metadata_size.get(), piece, data);
                        has_answers.notify_one();
                    }
                    ExtendedMessage::MetadataReject { .. } => metadata_size.set(0),
                    ExtendedMessage::PeerExchange(peers) => {
                        if has_pex() {
                            swarm.add_peers(EXCHANGE, peers.added.into_iter().take(200));
                        }
                    }
                }
            }
        };
        let mut send = async || -> Result<()> {
            let mut told: HashSet<SocketAddr> = HashSet::new();
            let mut next_pex = Instant::now() + Duration::from_secs(5);
            loop {
                let next = answers.borrow_mut().pop_front();
                if let Some(message) = next {
                    tx.send_message(message).await?;
                    continue;
                }
                let (metadata_id, pex_id) = theirs.get();
                if let Some(id) = metadata_id.filter(|_| torrent.info().is_none()) {
                    for piece in swarm.pick_metadata(self.key, metadata_size.get(), METADATA_REQUESTS, METADATA_TIMEOUT) {
                        tx.send_message((ExtendedMessage::MetadataRequest { piece }, id)).await?;
                    }
                }
                if let Some(id) = pex_id.filter(|_| has_pex() && Instant::now() >= next_pex) {
                    next_pex = Instant::now() + PEX_INTERVAL;
                    let peers = swarm.reachable_peers(self.key);
                    let added: HashSet<_> = peers.difference(&told).copied().take(MAX_PEX).collect();
                    let dropped: HashSet<_> = told.difference(&peers).copied().take(MAX_PEX).collect();
                    told.extend(&added);
                    told.retain(|addr| !dropped.contains(addr));
                    if !added.is_empty() || !dropped.is_empty() {
                        tx.send_message((ExtendedMessage::PeerExchange(Box::new(PeerExchangeData { added, dropped })), id)).await?;
                    }
                }
                let _ = tokio::time::timeout(Duration::from_secs(1), has_answers.notified()).await;
            }
        };
        tokio::try_join!(receive(), send()).map(|((), ())| ())
    }

    pub fn ip(&self) -> IpAddr {
        self.addr.ip().to_canonical()
    }
}
