//! One connection to a peer: what is asked of it, and what it is given.

use super::cache::{BLOCK, BlockId, PeerKey};
use super::swarm::Swarm;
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
/// How much a peer is asked for ahead of time
const PIPELINE: f64 = 2.0;
/// Requests to a peer whose speed is not known yet
const FIRST_REQUESTS: f64 = 4.0;
const MAX_FIRST_REQUESTS: f64 = 64.0;
/// Most clients drop requests beyond this if they do not say otherwise
const DEFAULT_REQUEST_LIMIT: usize = 250;
const MAX_REQUESTS: usize = 500;
/// A peer that sent nothing for this long loses its requests to others
const SNUBBED: Duration = Duration::from_secs(15);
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
    pub client: RefCell<String>,
    pub connected: Instant,
    /// When it last sent something of use
    pub useful: Cell<Option<Instant>>,
    has: RefCell<BitVec<u8, Msb0>>,
    /// It does not let us download
    choked: Cell<bool>,
    /// We told it that we want something
    interested: Cell<bool>,
    peer_interested: Cell<bool>,
    /// We do not let it download
    choking: Cell<bool>,
    asked: RefCell<HashMap<BlockId, Instant>>,
    /// Bytes per second
    pub speed: Cell<f64>,
    /// Bytes since the speed was last computed
    received: Cell<u64>,
    /// How many requests it should have
    depth: Cell<f64>,
    request_limit: Cell<usize>,
    pub downloaded: Cell<u64>,
    pub uploaded: Cell<u64>,
    /// Requests of the peer
    requests: RefCell<VecDeque<BlockInfo>>,
    /// There may be something to request, or to send
    download_work: Notify,
    upload_work: Notify,
    /// The address others can reach it at
    pub listens_at: Cell<Option<SocketAddr>>,
}

impl Peer {
    pub fn new(key: PeerKey, addr: SocketAddr, is_outgoing: bool, channels: &Channels) -> Rc<Self> {
        let channel = &channels.0.0;
        Rc::new(Self {
            key,
            addr,
            id: channel.remote_info().peer_id,
            is_outgoing,
            is_encrypted: channel.is_encrypted(),
            client: RefCell::default(),
            connected: Instant::now(),
            useful: Cell::new(None),
            has: RefCell::default(),
            choked: Cell::new(true),
            interested: Cell::new(false),
            peer_interested: Cell::new(false),
            choking: Cell::new(true),
            asked: RefCell::default(),
            speed: Cell::new(0.0),
            received: Cell::new(0),
            depth: Cell::new(FIRST_REQUESTS),
            request_limit: Cell::new(DEFAULT_REQUEST_LIMIT),
            downloaded: Cell::new(0),
            uploaded: Cell::new(0),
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

    /// Letters in the style of other clients, for the status page.
    pub fn flags(&self) -> String {
        let flags = [
            ('i', self.interested.get()),
            ('c', self.choked.get()),
            ('I', self.peer_interested.get()),
            ('C', self.choking.get()),
            ('E', self.is_encrypted),
            ('>', self.is_outgoing),
        ];
        flags.iter().filter(|(_, is_set)| *is_set).map(|(flag, _)| flag).collect()
    }

    pub fn asked_count(&self) -> usize {
        self.asked.borrow().len()
    }

    /// Talks to the peer until the connection ends.
    pub async fn run(self: Rc<Self>, swarm: Rc<Swarm>, channels: Channels) {
        let (DownloadChannels(download_tx, download_rx), UploadChannels(mut upload_tx, upload_rx), extended) = channels;
        // the bitfield has to be the first message
        if swarm.shared.config.uploads()
            && let Some(info) = swarm.torrent.info()
        {
            let pieces = swarm.torrent.complete_pieces();
            if !pieces.is_empty() {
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
        let asked: Vec<_> = self.asked.borrow_mut().drain().map(|(id, _)| id).collect();
        swarm.torrent.release(asked);
    }

    // ---- download ----

    async fn receive_blocks(&self, swarm: &Swarm, mut rx: DownloadRxChannel) -> Result<()> {
        loop {
            match rx.receive_message().await? {
                UploaderMessage::Choke => {
                    self.choked.set(true);
                    self.release_all(swarm);
                }
                UploaderMessage::Unchoke => {
                    self.choked.set(false);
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
        let was_asked = self.asked.borrow_mut().remove(&id).is_some();
        self.received.update(|bytes| bytes + data.len() as u64);
        if swarm.torrent.receive(self.key, id, data) {
            self.downloaded.update(|bytes| bytes + data.len() as u64);
            self.useful.set(Some(Instant::now()));
        }
        if was_asked && self.connected.elapsed() < Duration::from_secs(5) {
            self.depth.update(|depth| (depth + 1.0).min(MAX_FIRST_REQUESTS));
        }
        // ask in portions rather than for single blocks
        if self.asked.borrow().len() as f64 <= self.depth.get() * 0.75 {
            self.download_work.notify_one();
        }
    }

    async fn request_blocks(&self, swarm: &Swarm, mut tx: DownloadTxChannel) -> Result<()> {
        let limiter = &swarm.shared.download_limiter;
        let mut work = swarm.torrent.work();
        loop {
            work.borrow_and_update();
            let is_wanted = swarm.torrent.wants_from(|piece| self.has(piece));
            if self.interested.replace(is_wanted) != is_wanted {
                let message = if is_wanted { DownloaderMessage::Interested } else { DownloaderMessage::NotInterested };
                tx.send_message(message).await?;
            }
            // the reader has moved on, or another peer was faster
            let asked: Vec<_> = self.asked.borrow().keys().copied().collect();
            for id in swarm.torrent.obsolete(&asked) {
                if self.asked.borrow_mut().remove(&id).is_some() {
                    swarm.torrent.release([id]);
                    tx.send_message(DownloaderMessage::Cancel(swarm.block_info(id))).await?;
                }
            }
            if is_wanted && !self.choked.get() {
                let depth = (self.depth.get() as usize).clamp(1, self.request_limit.get());
                let mut count = depth.saturating_sub(self.asked.borrow().len());
                if !limiter.is_unlimited() && count > 0 {
                    count = count.min(4);
                    limiter.wait_for(count as u64 * u64::from(BLOCK)).await;
                }
                let picked = match count {
                    0 => Vec::new(),
                    _ => swarm.torrent.pick(|piece| self.has(piece), |id| self.asked.borrow().contains_key(&id), count),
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
                self.asked.borrow_mut().extend(picked.iter().map(|id| (*id, now)));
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
            sleep(Duration::from_secs(1)).await;
            let now = Instant::now();
            let speed = self.received.take() as f64 / now.duration_since(last).as_secs_f64();
            last = now;
            let is_loading = !self.asked.borrow().is_empty();
            if is_loading || speed > 0.0 {
                self.speed.update(|old| if old == 0.0 { speed } else { old * 0.6 + speed * 0.4 });
                if self.connected.elapsed() > Duration::from_secs(5) {
                    let limit = self.request_limit.get().min(MAX_REQUESTS) as f64;
                    self.depth.set((self.speed.get() * PIPELINE / f64::from(BLOCK) + 1.0).min(limit));
                }
            }
            let latest = self.asked.borrow().values().max().copied();
            let heard = self.useful.get().max(self.asked.borrow().values().min().copied());
            let is_snubbed = latest.is_some() && heard.is_some_and(|heard| now.duration_since(heard) > SNUBBED);
            let lost: Vec<_> = {
                let asked = self.asked.borrow();
                asked.iter().filter(|(_, at)| is_snubbed || now.duration_since(**at) > LOST).map(|(id, _)| *id).collect()
            };
            if !lost.is_empty() {
                self.asked.borrow_mut().retain(|id, _| !lost.contains(id));
                swarm.torrent.release(lost);
                self.depth.set(1.0);
            }
            self.download_work.notify_one();
            self.upload_work.notify_one();
        }
    }

    // ---- upload ----

    async fn receive_requests(&self, swarm: &Swarm, mut rx: UploadRxChannel) -> Result<()> {
        loop {
            match rx.receive_message().await? {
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
        let mut announced: HashSet<u32> = swarm.torrent.complete_pieces().into_iter().collect();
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
                match rx.receive_message().await? {
                    ExtendedMessage::Handshake(handshake) => {
                        let id = |extension| handshake.extensions.get(&extension).copied().filter(|id| *id != 0);
                        theirs.set((id(Extension::Metadata), id(Extension::PeerExchange)));
                        if let Some(size) = handshake.metadata_size {
                            metadata_size.set(size);
                        }
                        if let Some(limit) = handshake.request_limit.filter(|limit| *limit > 0) {
                            self.request_limit.set(limit.min(MAX_REQUESTS));
                        }
                        if let Some(client) = handshake.client_type {
                            *self.client.borrow_mut() = client.chars().filter(|c| !c.is_control()).take(60).collect();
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
                            swarm.add_peers(peers.added.into_iter().take(200));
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
