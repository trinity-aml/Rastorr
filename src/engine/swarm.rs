//! The peers of one torrent: where they are found, whom to connect to, and the info they send.

use super::cache::{BLOCK, Pace, PeerKey};
use super::encryption;
use super::metainfo::Info;
use super::peer::{Channels, Peer};
use super::session::Shared;
use super::status::{self, LastAnnounce};
use super::stream::{Route, Stream};
use super::torrent::{DataEvent, PeerCounts, Torrent};
use super::tracker::{self, Announce, TrackerError};
use crate::config::InfoHash;
use mtorrent_base::pwp::{self, BlockInfo};
use mtorrent_base::pe;
use mtorrent_dht as dht;
use mtorrent_utils::net::is_allowed_remote_ip;
use sha1::{Digest, Sha1};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{Instant, sleep, timeout, timeout_at};

/// Connection attempts of all torrents together, unless a single one may make more
const MAX_HALF_OPEN: usize = 500;
/// A torrent may make this many also if others use up all of them
const MIN_HALF_OPEN: usize = 50;
const MAX_KNOWN_PEERS: usize = 3000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
/// The same if more peers wait for their turn than can be tried at once
const SHORT_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// TCP is tried first, uTP joins in if that takes longer
const UTP_DELAY: Duration = Duration::from_millis(500);
/// A useless peer may stay this long if others wait for its place
const PATIENCE: Duration = Duration::from_secs(30);
const REPLACE_INTERVAL: Duration = Duration::from_secs(5);
const RETRY_AFTER: Duration = Duration::from_secs(60);
const MAX_FAILURES: u32 = 5;
const MAX_INFO: usize = 32 << 20;
/// All unfinished copies of the info together
const MAX_INFO_COPIES: usize = 64 << 20;
/// Bad pieces a peer may have taken part in
const MAX_STRIKES: u32 = 3;

struct Known {
    failures: u32,
    next_try: Instant,
    /// Connected or being connected
    is_busy: bool,
    /// It did not understand encryption
    prefers_plain: bool,
    source: Source,
}

/// Who has told us about a peer, in the letters of the Go server
pub type Source = &'static str;
pub const TRACKER: Source = "Tr";
pub const DHT: Source = "Hg";
pub const EXCHANGE: Source = "X";
pub const LOCAL: Source = "L";
/// It has connected to us
const INCOMING: Source = "I";

impl Known {
    fn is_ready(&self, now: Instant) -> bool {
        !self.is_busy && self.next_try <= now && !self.is_given_up()
    }

    /// It is not tried any more.
    fn is_given_up(&self) -> bool {
        self.failures >= MAX_FAILURES
    }
}

/// Parts of the info received so far
struct Collection {
    blocks: Vec<Option<Vec<u8>>>,
    requested: Vec<Option<(Instant, PeerKey)>>,
}

impl Collection {
    fn size(&self) -> usize {
        self.blocks.iter().flatten().map(Vec::len).sum()
    }
}

#[derive(Default)]
struct Metadata {
    /// By the size the peers claim, or by the peer after it turned out that somebody lies
    collections: HashMap<(usize, Option<PeerKey>), Collection>,
    is_exclusive: bool,
}

impl Metadata {
    /// Peers that lie about the size must not fill the memory: the largest other copies go first.
    fn limit(&mut self, current: (usize, Option<PeerKey>)) {
        while self.collections.values().map(Collection::size).sum::<usize>() > MAX_INFO_COPIES {
            let others = self.collections.iter().filter(|(key, _)| **key != current);
            let Some(largest) = others.max_by_key(|(_, collection)| collection.size()).map(|(key, _)| *key) else { return };
            self.collections.remove(&largest);
        }
    }
}

/// How to ask a tracker
#[derive(Clone, Copy)]
enum Ask {
    Http,
    Udp { ipv6: bool },
    /// Nobody knows how
    Other,
}

pub struct Swarm {
    pub torrent: Arc<Torrent>,
    pub shared: Rc<Shared>,
    known: RefCell<HashMap<SocketAddr, Known>>,
    connected: RefCell<BTreeMap<PeerKey, (Rc<Peer>, AbortHandle)>>,
    /// Addresses of recent peers, whose data may still turn out to be bad
    recent: RefCell<BTreeMap<PeerKey, IpAddr>>,
    strikes: RefCell<HashMap<IpAddr, u32>>,
    next_key: Cell<PeerKey>,
    half_open: Cell<usize>,
    metadata: RefCell<Metadata>,
    tasks: RefCell<JoinSet<()>>,
    /// The trackers being asked
    trackers: RefCell<HashSet<String>>,
    /// What they have said last
    announces: RefCell<BTreeMap<String, Option<LastAnnounce>>>,
    /// How many times nodes of the DHT were asked for peers
    dht_searches: Cell<usize>,
    is_over: Cell<bool>,
    /// New peers are known or a place has become free
    wake: Notify,
    /// Tells whether requests may have become useless
    work: RefCell<watch::Receiver<()>>,
}

impl Swarm {
    pub fn new(torrent: Arc<Torrent>, shared: Rc<Shared>) -> Rc<Self> {
        Rc::new(Self {
            work: RefCell::new(torrent.work()),
            torrent,
            shared,
            known: RefCell::default(),
            connected: RefCell::default(),
            recent: RefCell::default(),
            strikes: RefCell::default(),
            next_key: Cell::new(1),
            half_open: Cell::new(0),
            metadata: RefCell::default(),
            tasks: RefCell::default(),
            trackers: RefCell::default(),
            announces: RefCell::default(),
            dht_searches: Cell::new(0),
            is_over: Cell::new(false),
            wake: Notify::new(),
        })
    }

    /// Runs until the torrent is closed.
    pub async fn run(self: Rc<Self>, events: mpsc::UnboundedReceiver<DataEvent>) {
        self.ask_trackers(self.torrent.trackers.concat());
        for node in self.shared.dht.clone() {
            self.spawn(Rc::clone(&self).ask_dht(node.commands));
        }
        let torrent = Arc::clone(&self.torrent);
        tokio::select! {
            () = torrent.closed() => {}
            () = self.connect_to_peers() => {}
            () = self.judge_peers(events) => {}
        }
        // ends all tasks and with them the connections
        let mut tasks = self.tasks.take();
        tasks.shutdown().await;
        self.update_counts();
        self.shared.add_past(&self.torrent.stats.counts());
        self.is_over.set(true);
    }

    pub fn is_over(&self) -> bool {
        self.is_over.get()
    }

    /// Starts asking those that are not asked yet.
    pub fn ask_trackers(self: &Rc<Self>, urls: Vec<String>) {
        for url in urls {
            if self.trackers.borrow_mut().insert(url.clone()) {
                // a UDP tracker knows only peers of the version of IP it is asked over
                let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme).to_ascii_lowercase();
                let kinds: &[Ask] = match &*scheme {
                    "http" | "https" => &[Ask::Http],
                    "udp" => &[Ask::Udp { ipv6: false }, Ask::Udp { ipv6: true }],
                    "udp4" => &[Ask::Udp { ipv6: false }],
                    "udp6" => &[Ask::Udp { ipv6: true }],
                    _ => &[Ask::Other],
                };
                for kind in kinds.iter().filter(|kind| self.shared.config.ipv6 || !matches!(kind, Ask::Udp { ipv6: true })) {
                    self.spawn(Rc::clone(self).ask_tracker(url.clone(), *kind));
                }
            }
        }
    }

    /// Starts a task that ends with the torrent.
    fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        // one that starts after the end of the others would stay with the swarm for good
        if self.torrent.is_closed() {
            return;
        }
        let mut tasks = self.tasks.borrow_mut();
        while tasks.try_join_next().is_some() {}
        tasks.spawn_local(task);
    }

    pub fn block_info(&self, id: super::cache::BlockId) -> BlockInfo {
        let offset = id.block * BLOCK;
        let size = self.torrent.info().map_or(0, |info| info.piece_size(id.piece));
        BlockInfo {
            piece_index: id.piece as usize,
            in_piece_offset: offset as usize,
            block_length: size.saturating_sub(offset).min(BLOCK) as usize,
        }
    }

    /// What to expect from a peer, compared with the others.
    pub fn pace_of(&self, peer: &Peer) -> Pace {
        let block = f64::from(BLOCK);
        let (mut total, mut best) = (0.0, f64::INFINITY);
        for (other, _) in self.connected.borrow().values().filter(|(other, _)| !other.is_choked()) {
            total += other.rate();
            best = best.min(other.latency() + (other.queue() + 1) as f64 * block / other.rate());
        }
        let per_block = block / peer.rate();
        Pace { latency: peer.latency(), delay: peer.latency() + peer.queue() as f64 * per_block, per_block, best, total }
    }

    /// Takes back useless requests from all peers at once when something has changed. Otherwise the
    /// first ones to look for work would think that the others are still busy.
    pub fn take_back(&self) {
        let mut work = self.work.borrow_mut();
        if work.has_changed().unwrap_or(false) {
            work.borrow_and_update();
            self.connected.borrow().values().for_each(|(peer, _)| peer.take_back(self));
        }
    }

    pub fn update_counts(&self) {
        let connected = self.connected.borrow();
        let pieces = self.torrent.info().map(|info| info.piece_count());
        let known = self.known.borrow();
        let pending = known.values().filter(|known| !known.is_busy && !known.is_given_up()).count();
        *self.torrent.stats.peers.lock().unwrap() = PeerCounts {
            total: connected.len() + self.half_open.get() + pending,
            pending,
            active: connected.len(),
            seeders: connected.values().filter(|(peer, _)| pieces.is_some_and(|pieces| peer.is_seeder(pieces))).count(),
            half_open: self.half_open.get(),
        };
    }

    // ---- finding peers ----

    /// Whether more peers are of use: without readers nothing is downloaded.
    fn wants_peers(&self) -> bool {
        self.torrent.info().is_none() || self.torrent.is_interested(|_| true)
    }

    fn is_private(&self) -> bool {
        self.torrent.info().is_some_and(|info| info.private)
    }

    fn is_allowed(&self, addr: SocketAddr) -> bool {
        let ip = addr.ip().to_canonical();
        addr.port() != 0
            && is_allowed_remote_ip(ip)
            && !ip.is_multicast()
            && (ip.is_ipv4() || self.shared.config.ipv6)
            && !self.shared.is_blocked(ip)
            && !(addr.port() == self.shared.port.get() && self.shared.public_ips().contains(ip))
    }

    pub fn add_peers(&self, source: Source, addrs: impl IntoIterator<Item = SocketAddr>) {
        let mut known = self.known.borrow_mut();
        let now = Instant::now();
        let mut is_tidy = false;
        for addr in addrs {
            // some send IPv4 addresses as `::ffff:1.2.3.4`
            let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
            if known.contains_key(&addr) || !self.is_allowed(addr) {
                continue;
            }
            // those that never answered must not keep new ones out
            if known.len() >= MAX_KNOWN_PEERS && !std::mem::replace(&mut is_tidy, true) {
                known.retain(|_, known| known.is_busy || !known.is_given_up());
            }
            if known.len() < MAX_KNOWN_PEERS {
                known.insert(addr, Known { failures: 0, next_try: now, is_busy: false, prefers_plain: false, source });
            }
        }
        drop(known);
        self.update_counts();
        self.wake.notify_one();
    }

    /// Addresses of connected peers for another one
    pub fn reachable_peers(&self, except: PeerKey) -> HashSet<SocketAddr> {
        let connected = self.connected.borrow();
        connected.values().filter(|(peer, _)| peer.key != except).filter_map(|(peer, _)| peer.listens_at.get()).collect()
    }

    fn announce_data(&self) -> Announce {
        let stats = &self.torrent.stats;
        let info = self.torrent.info();
        let ips = self.shared.public_ips();
        Announce {
            hash: self.torrent.hash,
            peer_id: self.shared.peer_id,
            key: self.shared.key,
            port: self.shared.port.get(),
            uploaded: stats.written_data.load(Ordering::Relaxed),
            downloaded: stats.read_useful.load(Ordering::Relaxed),
            left: info.map_or(i64::MAX as u64, |info| info.length.saturating_sub(self.torrent.downloaded())),
            ipv4: ips.v4,
            ipv6: ips.v6,
        }
    }

    async fn ask_tracker(self: Rc<Self>, url: String, kind: Ask) {
        let name = match kind {
            Ask::Udp { ipv6 } => {
                let address = url.split_once(':').map_or("", |(_, address)| address);
                format!("udp{}:{address}", if ipv6 { 6 } else { 4 })
            }
            Ask::Http | Ask::Other => url.clone(),
        };
        self.announces.borrow_mut().entry(name.clone()).or_default();
        self.shared.wait_for_public_ips().await;
        loop {
            let asked = Instant::now();
            let result = match kind {
                Ask::Http => {
                    let Some(client) = &self.shared.tracker_client else { return };
                    tracker::announce(client, &url, &self.announce_data()).await
                }
                Ask::Udp { ipv6 } => {
                    let is_allowed = |ip| is_allowed_remote_ip(ip) && !self.shared.is_blocked(ip);
                    tracker::announce_udp(&url, ipv6, &self.announce_data(), is_allowed).await
                }
                Ask::Other => Err(TrackerError::Scheme),
            };
            let mut last = LastAnnounce { completed: Instant::now(), interval: Duration::from_secs(300), result: Ok(0) };
            match result {
                Ok(answer) => {
                    tracing::debug!("Tracker {url}: {} peers", answer.peers.len());
                    (last.interval, last.result) = (answer.interval, Ok(answer.peers.len()));
                    self.add_peers(TRACKER, answer.peers);
                }
                Err(err) => {
                    tracing::debug!("Tracker {url}: {err}");
                    last.result = Err(err.to_string());
                }
            }
            let interval = last.interval;
            self.announces.borrow_mut().insert(name.clone(), Some(last));
            // ask again sooner if peers are needed, but not more often than once a minute
            loop {
                sleep(Duration::from_secs(5)).await;
                let limit = if self.wants_peers() { Duration::from_secs(60) } else { interval };
                if asked.elapsed() >= interval.min(limit).max(Duration::from_secs(60)) {
                    break;
                }
            }
        }
    }

    async fn ask_dht(self: Rc<Self>, commands: dht::CommandSink) {
        loop {
            if !self.wants_peers() {
                sleep(Duration::from_secs(1)).await;
                continue;
            }
            if self.is_private() {
                return;
            }
            let (callback, mut peers) = mpsc::channel(64);
            let port = self.shared.port.get();
            self.dht_searches.update(|count| count + 1);
            if commands.send(dht::Command::FindPeers { info_hash: self.torrent.hash.0, callback, local_peer_port: port }).await.is_err() {
                return;
            }
            let end = Instant::now() + Duration::from_secs(300);
            while let Ok(Some(addr)) = timeout_at(end, peers.recv()).await {
                self.add_peers(DHT, [addr]);
            }
            drop(peers);
            sleep(Duration::from_secs(60)).await;
        }
    }

    // ---- connecting ----

    async fn connect_to_peers(self: &Rc<Self>) {
        let mut work = self.torrent.work();
        let mut replaced = Instant::now();
        loop {
            work.borrow_and_update();
            if self.wants_peers() {
                while self.connected.borrow().len() < self.shared.config.connections
                    && self.may_dial()
                    && let Some((addr, prefers_plain, source)) = self.next_candidate()
                {
                    // it counts from now on: the task starts only after this loop
                    let half_open = HalfOpen::new(Rc::clone(self));
                    self.spawn(Rc::clone(self).connect(addr, prefers_plain, source, half_open));
                }
                if replaced.elapsed() > REPLACE_INTERVAL {
                    replaced = Instant::now();
                    self.drop_useless_peer();
                }
            }
            self.update_counts();
            if self.torrent.info().is_some() {
                self.metadata.take();
            }
            tokio::select! {
                () = self.wake.notified() => {}
                _ = work.changed() => {}
                () = sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    fn may_dial(&self) -> bool {
        let (own, all, limit) = (self.half_open.get(), self.shared.half_open.get(), self.shared.config.half_open);
        own < limit && (own < MIN_HALF_OPEN || all < MAX_HALF_OPEN.max(limit))
    }

    /// The peer to try next: those that never failed first.
    fn next_candidate(&self) -> Option<(SocketAddr, bool, Source)> {
        let connected = self.connected_addresses();
        let mut known = self.known.borrow_mut();
        let now = Instant::now();
        let ready = known.iter_mut().filter(|(addr, known)| known.is_ready(now) && !connected.contains(addr));
        let (addr, known) = ready.min_by_key(|(_, known)| (known.failures, known.next_try))?;
        known.is_busy = true;
        Some((*addr, known.prefers_plain, known.source))
    }

    /// Where the connected peers are and listen. Those that have connected to us may be known from
    /// others too: over uTP the address is the same.
    fn connected_addresses(&self) -> HashSet<SocketAddr> {
        let connected = self.connected.borrow();
        let addrs = connected.values().flat_map(|(peer, _)| [Some(peer.addr), peer.listens_at.get()]).flatten();
        addrs.map(|addr| SocketAddr::new(addr.ip().to_canonical(), addr.port())).collect()
    }

    /// Makes room for another peer if all places are taken.
    fn drop_useless_peer(&self) {
        let connected = self.connected.borrow();
        let has_candidates = || {
            let (now, connected) = (Instant::now(), self.connected_addresses());
            self.known.borrow().iter().any(|(addr, known)| known.is_ready(now) && !connected.contains(addr))
        };
        if connected.len() < self.shared.config.connections || !has_candidates() {
            return;
        }
        // one that was not asked for anything may be good when it is
        let is_useless = |peer: &Peer| {
            let had_a_chance = peer.is_choked() || peer.asked_count() > 0;
            had_a_chance && peer.connected.elapsed() > PATIENCE && peer.useful.get().is_none_or(|at| at.elapsed() > PATIENCE)
        };
        let useless = connected.values().filter(|(peer, _)| is_useless(peer));
        if let Some((_, task)) = useless.min_by_key(|(peer, _)| peer.useful.get()) {
            task.abort();
        }
    }

    async fn connect(self: Rc<Self>, addr: SocketAddr, prefers_plain: bool, source: Source, half_open: HalfOpen) {
        let result = self.dial(addr, prefers_plain).await;
        drop(half_open);
        // a place has become free
        self.wake.notify_one();
        let is_plain = matches!(&result, Ok((_, _, is_plain)) if *is_plain);
        if let Some(known) = self.known.borrow_mut().get_mut(&addr) {
            known.prefers_plain = is_plain;
            known.failures = if result.is_ok() { 0 } else { known.failures + 1 };
        }
        match result {
            Ok((channels, route, _)) => self.talk(addr, source, route, channels).await,
            Err(err) => tracing::trace!("Peer {addr}: {err}"),
        }
        if let Some(known) = self.known.borrow_mut().get_mut(&addr) {
            known.is_busy = false;
            known.next_try = Instant::now() + RETRY_AFTER * (known.failures + 1);
        }
        self.wake.notify_one();
    }

    /// Connects and does the handshakes. Encryption is tried first, as the Go server does.
    async fn dial(&self, addr: SocketAddr, prefers_plain: bool) -> io::Result<(Channels, Route, bool)> {
        let only_encrypted = self.shared.config.force_encrypt;
        let mut result = Err(io::Error::from(io::ErrorKind::ConnectionRefused));
        let mut route = Route::default();
        for is_plain in [prefers_plain, !prefers_plain] {
            if is_plain && only_encrypted {
                continue;
            }
            // if there is no connection at all, the other way does not help either
            let patience = if self.half_open.get() < self.shared.config.half_open { CONNECT_TIMEOUT } else { SHORT_CONNECT_TIMEOUT };
            let mut stream = timeout(patience, self.open(addr)).await??;
            stream.count_for(&self.torrent);
            route = stream.route;
            result = timeout(HANDSHAKE_TIMEOUT, self.greet(stream, addr, is_plain)).await.unwrap_or_else(|err| Err(err.into()));
            match &result {
                Ok(_) => break,
                Err(err) => tracing::trace!("No {} handshake with {addr}: {err}", if is_plain { "plain" } else { "encrypted" }),
            }
        }
        result.map(|channels| {
            let is_plain = !channels.0.0.is_encrypted();
            (channels, route, is_plain)
        })
    }

    async fn open(&self, addr: SocketAddr) -> io::Result<Stream> {
        let config = &self.shared.config;
        if let Some(proxy) = config.peer_proxy() {
            return proxy.connect(addr).await;
        }
        let tcp = async {
            if !config.tcp {
                return Err(io::Error::from(io::ErrorKind::Unsupported));
            }
            Ok(Stream::tcp(TcpStream::connect(addr).await?))
        };
        let utp = async {
            let endpoint = self.shared.utp_for(addr).ok_or(io::ErrorKind::Unsupported)?;
            if config.tcp {
                sleep(UTP_DELAY).await;
            }
            Ok::<_, io::Error>(Stream::new(endpoint.add_outbound_connection(addr).await?).over(self.shared.utp_route(addr)))
        };
        // whichever is first; an error counts only if the other one fails too
        tokio::pin!(tcp, utp);
        tokio::select! {
            result = &mut tcp => match result {
                Ok(stream) => Ok(stream),
                Err(err) => utp.await.map_err(|_| err),
            },
            result = &mut utp => match result {
                Ok(stream) => Ok(stream),
                Err(_) => tcp.await,
            },
        }
    }

    async fn greet(&self, mut stream: Stream, addr: SocketAddr, is_plain: bool) -> io::Result<Channels> {
        let hash = &self.torrent.hash.0;
        let crypto = if is_plain { None } else { pe::outbound_handshake(&mut stream, hash, &[][..]).await? };
        if crypto.is_none() && self.shared.config.force_encrypt {
            return Err(io::Error::other("the peer does not encrypt"));
        }
        pwp::channels_for_outbound_connection(&self.shared.peer_id, hash, true, addr, stream, None, crypto).await
    }

    /// Takes a connection a peer has opened; the handshake is already identified as ours.
    pub async fn accept(self: Rc<Self>, mut stream: Stream, addr: SocketAddr) {
        if self.connected.borrow().len() >= self.shared.config.connections || !self.is_allowed(addr) {
            return;
        }
        stream.count_for(&self.torrent);
        let (hash, route) = (self.torrent.hash.0, stream.route);
        let greeting = pwp::channels_for_inbound_connection(&self.shared.peer_id, &hash, true, addr, stream, None);
        if let Ok(channels) = greeting.await {
            let swarm = Rc::clone(&self);
            self.spawn(async move { swarm.talk(addr, INCOMING, route, channels).await });
        }
    }

    async fn talk(self: &Rc<Self>, addr: SocketAddr, source: Source, route: Route, channels: Channels) {
        let key = self.next_key.replace(self.next_key.get() + 1);
        let peer = Peer::new(key, addr, (source, source != INCOMING), route, &channels);
        if peer.id == self.shared.peer_id {
            // it is ourselves
            if let Some(known) = self.known.borrow_mut().get_mut(&addr) {
                known.failures = MAX_FAILURES;
            }
            return;
        }
        let is_known = self.connected.borrow().values().any(|(other, _)| other.id == peer.id);
        if is_known || self.connected.borrow().len() >= self.shared.config.connections || self.shared.is_blocked(peer.ip()) {
            return;
        }
        // The connection runs in its own task, so that it can be ended by others
        let task = tokio::task::spawn_local({
            let (peer, swarm) = (Rc::clone(&peer), Rc::clone(self));
            async move {
                let _connection = Connection { swarm: Rc::clone(&swarm), peer: Rc::clone(&peer) };
                peer.run(swarm, channels).await;
            }
        });
        self.recent.borrow_mut().insert(key, peer.ip());
        while self.recent.borrow().len() > 1000 {
            self.recent.borrow_mut().pop_first();
        }
        self.connected.borrow_mut().insert(key, (peer, task.abort_handle()));
        self.update_counts();
        let _abort = AbortOnDrop(task.abort_handle());
        let _ = task.await;
    }

    /// Punishes peers that send damaged data.
    async fn judge_peers(&self, mut events: mpsc::UnboundedReceiver<DataEvent>) {
        while let Some(event) = events.recv().await {
            let ip_of = |key: &PeerKey| self.recent.borrow().get(key).copied();
            match event {
                DataEvent::GoodPiece(peers) => {
                    let mut strikes = self.strikes.borrow_mut();
                    peers.iter().filter_map(ip_of).for_each(|ip| {
                        strikes.remove(&ip);
                    });
                }
                DataEvent::BadPiece(peers) => {
                    // with several peers a good copy of the piece shows who it was
                    let is_only_one = peers.len() == 1;
                    for ip in peers.iter().filter_map(ip_of) {
                        let strikes = {
                            let mut strikes = self.strikes.borrow_mut();
                            let count = strikes.entry(ip).or_default();
                            *count += 1;
                            *count
                        };
                        if is_only_one || strikes >= MAX_STRIKES {
                            self.ban(ip);
                        }
                    }
                }
                DataEvent::Liars { liars, honest } => {
                    liars.iter().filter_map(ip_of).for_each(|ip| self.ban(ip));
                    honest.iter().filter_map(ip_of).for_each(|ip| {
                        self.strikes.borrow_mut().remove(&ip);
                    });
                }
            }
        }
        std::future::pending().await
    }

    fn ban(&self, ip: IpAddr) {
        if !self.shared.banned.borrow_mut().insert(ip) {
            return;
        }
        tracing::info!("Peer {ip} is banned: it sent damaged data for {}", self.torrent.hash);
        self.known.borrow_mut().retain(|addr, known| known.is_busy || addr.ip().to_canonical() != ip);
        self.connected.borrow().values().filter(|(peer, _)| peer.ip() == ip).for_each(|(_, task)| task.abort());
    }

    // ---- the info ----

    /// Chooses parts of the info to request from a peer that says it has `size` bytes.
    pub fn pick_metadata(&self, key: PeerKey, size: usize, count: usize, patience: Duration) -> Vec<usize> {
        if size == 0 || size > MAX_INFO || self.torrent.info().is_some() {
            return Vec::new();
        }
        let mut metadata = self.metadata.borrow_mut();
        let owner = metadata.is_exclusive.then_some(key);
        let blocks = size.div_ceil(16 << 10);
        let new = || Collection { blocks: vec![None; blocks], requested: vec![None; blocks] };
        let collection = metadata.collections.entry((size, owner)).or_insert_with(new);
        let now = Instant::now();
        let is_open = |request: &Option<(Instant, PeerKey)>| request.is_some_and(|(at, _)| now.duration_since(at) < patience);
        let mut open = collection.requested.iter().filter(|request| is_open(request) && request.is_some_and(|(_, peer)| peer == key)).count();
        let mut picked = Vec::new();
        for (i, block) in collection.blocks.iter().enumerate() {
            if open >= count {
                break;
            }
            if block.is_none() && !is_open(&collection.requested[i]) {
                collection.requested[i] = Some((now, key));
                picked.push(i);
                open += 1;
            }
        }
        picked
    }

    pub fn receive_metadata(&self, key: PeerKey, size: usize, piece: usize, data: Vec<u8>) {
        if self.torrent.info().is_some() {
            return;
        }
        let mut metadata = self.metadata.borrow_mut();
        let owner = metadata.is_exclusive.then_some(key);
        let Some(collection) = metadata.collections.get_mut(&(size, owner)) else { return };
        let expected = size.saturating_sub(piece.saturating_mul(16 << 10)).min(16 << 10);
        let Some(block) = collection.blocks.get_mut(piece).filter(|_| data.len() == expected) else { return };
        *block = Some(data);
        collection.requested[piece] = None;
        self.torrent.stats.info_chunks.fetch_add(1, Ordering::Relaxed);
        if collection.blocks.iter().any(Option::is_none) {
            metadata.limit((size, owner));
            return;
        }
        let raw: Vec<u8> = collection.blocks.iter().flatten().flatten().copied().collect();
        metadata.collections.remove(&(size, owner));
        if InfoHash(Sha1::digest(&raw).into()) != self.torrent.hash {
            tracing::debug!("The info of {} from peers is damaged", self.torrent.hash);
            metadata.is_exclusive = true;
            drop(metadata);
            if let Some(ip) = owner.and_then(|key| self.recent.borrow().get(&key).copied()) {
                self.ban(ip);
            }
            return;
        }
        drop(metadata);
        match Info::parse(raw.into()) {
            Ok(info) => {
                self.torrent.set_info(Arc::new(info));
                self.metadata.take();
            }
            Err(err) => {
                tracing::error!("Torrent {} cannot be used: {err}", self.torrent.hash);
                self.torrent.close();
            }
        }
    }

    // ---- status ----

    pub fn write_status(&self, text: &mut String) {
        let torrent = &self.torrent;
        let (info, overview) = (torrent.info(), torrent.overview());
        *text += &match &info {
            Some(info) => {
                let percent = overview.loaded as f64 * 100.0 / info.length as f64;
                let length = format!("Metadata length: {}\nPiece length: {}", info.raw.len(), info.piece_length);
                format!("{}\n{percent:.6}% of {} bytes ({})\nInfohash: {}\n{length}\n", info.name, info.length, status::size(info.length), torrent.hash)
            }
            None => {
                let name = if torrent.name.is_empty() { format!("infohash:{}", torrent.hash) } else { torrent.name.clone() };
                // peers may claim different sizes
                let metadata = self.metadata.borrow();
                let furthest = metadata.collections.iter().max_by_key(|(_, collection)| collection.blocks.iter().flatten().count());
                let size = furthest.map_or(0, |((size, _), _)| *size);
                let blocks = furthest.into_iter().flat_map(|(_, collection)| &collection.blocks);
                let have: String = blocks.map(|block| if block.is_some() { 'H' } else { '.' }).collect();
                format!("{name}\n<missing metainfo>\nInfohash: {}\nMetadata length: {size}\nMetadata have: {have}\nPiece length: ?\n", torrent.hash)
            }
        };
        if info.is_some() {
            status::pieces(text, &overview);
        }
        let readers: String = overview.readers.iter().map(|(start, end)| format!(" {start}:{end}")).collect();
        *text += &format!("Reader Pieces:{readers}\n");
        status::trackers(text, self.announces.borrow().iter());
        *text += &format!("DHT Announces: {}\n", self.dht_searches.get());
        status::torrent_stats(text, &torrent.stats.counts(), &torrent.stats.peers.lock().unwrap());
        let connected = self.connected.borrow();
        let mut peers: Vec<_> = connected.values().map(|(peer, _)| peer).collect();
        // those of the least use first
        peers.sort_by_key(|peer| peer.usefulness(self));
        for (i, peer) in peers.into_iter().enumerate() {
            *text += &format!("{:2}. {}\n", i + 1, peer.describe(self, &overview));
        }
        text.push('\n');
    }
}

/// Finds out which torrent an incoming connection is for.
pub async fn identify(mut stream: Stream, hashes: &[InfoHash], only_encrypted: bool) -> io::Result<(Stream, InfoHash)> {
    const PROTOCOL: &[u8; 20] = b"\x13BitTorrent protocol";
    if stream.peek::<20>().await? != *PROTOCOL {
        return encryption::accept(stream, hashes, only_encrypted).await;
    }
    if only_encrypted {
        return Err(io::Error::other("not encrypted"));
    }
    let head = stream.peek::<48>().await?;
    let hash = head.last_chunk::<20>().map(|hash| InfoHash(*hash)).unwrap_or_default();
    Ok((stream, hash))
}

struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A connection attempt, from the decision to make it
struct HalfOpen(Rc<Swarm>);

impl HalfOpen {
    fn new(swarm: Rc<Swarm>) -> Self {
        swarm.half_open.update(|count| count + 1);
        swarm.shared.half_open.update(|count| count + 1);
        Self(swarm)
    }
}

impl Drop for HalfOpen {
    fn drop(&mut self) {
        self.0.half_open.update(|count| count - 1);
        self.0.shared.half_open.update(|count| count - 1);
    }
}

/// Cleans up when a connection ends, however that happens.
struct Connection {
    swarm: Rc<Swarm>,
    peer: Rc<Peer>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.peer.release_all(&self.swarm);
        self.swarm.connected.borrow_mut().remove(&self.peer.key);
        self.swarm.metadata.borrow_mut().collections.retain(|(_, owner), _| *owner != Some(self.peer.key));
        self.swarm.update_counts();
        self.swarm.wake.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::super::metainfo::{Spec, tests::info};
    use super::*;
    use mtorrent_base::pwp::UploaderMessage;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
    use tokio::runtime::{Builder, Handle};
    use tokio::task::LocalSet;

    fn run(test: impl Future<Output = ()>) {
        let runtime = Builder::new_current_thread().enable_time().start_paused(true).build().unwrap();
        LocalSet::new().block_on(&runtime, test);
    }

    fn swarm(spec: Spec, shared: &Rc<Shared>) -> (Rc<Swarm>, mpsc::UnboundedReceiver<DataEvent>) {
        let (torrent, events) = Torrent::new(spec, shared.config.cache.clone(), Handle::current());
        (Swarm::new(torrent, Rc::clone(shared)), events)
    }

    fn addresses(count: usize) -> impl Iterator<Item = SocketAddr> {
        (1..=count).map(|port| SocketAddr::from(([192, 0, 2, 1], port as u16)))
    }

    /// How many peers it wants to try, without trying them
    async fn dials(swarm: &Rc<Swarm>) -> usize {
        assert!(futures_util::poll!(std::pin::pin!(swarm.connect_to_peers())).is_pending());
        swarm.tasks.borrow().len()
    }

    #[test]
    fn as_many_peers_are_tried_at_once_as_the_settings_allow() {
        run(async {
            let shared = Shared::offline(80);
            let (swarm, _) = swarm(Spec::default(), &shared);
            swarm.add_peers(TRACKER, addresses(1000));
            assert_eq!((dials(&swarm).await, swarm.half_open.get(), shared.half_open.get()), (80, 80, 80));
            let mut tasks = swarm.tasks.take();
            tasks.shutdown().await;
            assert_eq!((swarm.half_open.get(), shared.half_open.get()), (0, 0));
        });
    }

    #[test]
    fn a_torrent_finds_peers_also_while_another_one_tries_many() {
        run(async {
            let shared = Shared::offline(MAX_HALF_OPEN);
            let [first, second] = [(); 2].map(|()| swarm(Spec::default(), &shared).0);
            [&first, &second].iter().for_each(|swarm| swarm.add_peers(TRACKER, addresses(1000)));
            assert_eq!((dials(&first).await, dials(&second).await), (MAX_HALF_OPEN, MIN_HALF_OPEN));
        });
    }

    #[test]
    fn peers_that_never_answered_make_room_for_new_ones() {
        run(async {
            let (swarm, _) = swarm(Spec::default(), &Shared::offline(25));
            swarm.add_peers(TRACKER, addresses(MAX_KNOWN_PEERS));
            let new = SocketAddr::from(([192, 0, 2, 2], 6881));
            swarm.add_peers(DHT, [new]);
            assert!(!swarm.known.borrow().contains_key(&new));
            swarm.known.borrow_mut().values_mut().for_each(|known| known.failures = MAX_FAILURES);
            swarm.add_peers(DHT, [new]);
            assert_eq!(swarm.next_candidate().map(|(addr, ..)| addr), Some(new));
        });
    }

    #[test]
    fn a_swarm_ends_although_trackers_are_added_at_the_last_moment() {
        run(async {
            // nobody can be asked over such an address
            let spec = Spec { trackers: vec![vec!["unused:first".to_owned()]], ..Spec::default() };
            let (swarm, events) = swarm(spec, &Shared::offline(25));
            let mut end = std::pin::pin!(Rc::clone(&swarm).run(events));
            assert!(futures_util::poll!(&mut end).is_pending());
            swarm.torrent.close();
            swarm.ask_trackers(vec!["unused:second".to_owned()]);
            assert!(futures_util::poll!(&mut end).is_pending());
            swarm.ask_trackers(vec!["unused:third".to_owned()]);
            end.await;
            let left = Rc::downgrade(&swarm);
            drop(swarm);
            tokio::task::yield_now().await;
            assert_eq!(left.strong_count(), 0);
        });
    }

    #[test]
    fn parts_of_the_info_do_not_outlive_their_use() {
        run(async {
            let raw = info("x", 4, &[("video", 4)], b"1234");
            let spec = Spec { hash: InfoHash(Sha1::digest(&raw).into()), ..Spec::default() };
            let (swarm, _) = swarm(spec, &Shared::offline(25));
            let patience = Duration::from_secs(5);
            // a peer with a wrong size
            assert_eq!(swarm.pick_metadata(1, 32_768, 4, patience), [0, 1]);
            swarm.receive_metadata(1, 32_768, 0, vec![0; 16_384]);
            assert_eq!(swarm.pick_metadata(2, raw.len(), 4, patience), [0]);
            swarm.receive_metadata(2, raw.len(), 0, raw.to_vec());
            assert!(swarm.torrent.info().is_some());
            assert!(swarm.metadata.borrow().collections.is_empty());
        });
    }

    #[test]
    fn peers_that_lie_about_the_size_do_not_fill_the_memory() {
        run(async {
            let (swarm, _) = swarm(Spec::default(), &Shared::offline(25));
            for peer in 0..5 {
                let size = MAX_INFO - peer as usize;
                for block in 0..MAX_INFO / 16_384 - 1 {
                    swarm.pick_metadata(peer, size, usize::MAX, Duration::ZERO);
                    swarm.receive_metadata(peer, size, block, vec![0; 16_384]);
                }
            }
            let held: usize = swarm.metadata.borrow().collections.values().map(Collection::size).sum();
            assert!((MAX_INFO / 2..=MAX_INFO_COPIES).contains(&held), "{held}");
        });
    }

    /// A connection in memory, and what the peer sees of it
    async fn connection(torrent: &Arc<Torrent>, size: usize) -> (Channels, DuplexStream) {
        let (ours, mut theirs) = duplex(size);
        let mut stream = Stream::new(ours);
        stream.count_for(torrent);
        let addr = SocketAddr::from(([192, 0, 2, 1], 6881));
        let greet = async {
            let mut hello = [0; 68];
            theirs.read_exact(&mut hello).await.unwrap();
            hello[48..].fill(2);
            theirs.write_all(&hello).await.unwrap();
        };
        let connect = pwp::channels_for_outbound_connection(&[1; 20], &torrent.hash.0, true, addr, stream, None, None);
        (tokio::join!(connect, greet).0.unwrap(), theirs)
    }

    #[test]
    fn a_peer_can_have_a_great_many_pieces() {
        run(async {
            let (swarm, _) = swarm(Spec::default(), &Shared::offline(25));
            let ((mut download, _upload, _extended), mut peer) = connection(&swarm.torrent, 64 << 10).await;
            let size = 200_000;
            peer.write_u32(1 + size).await.unwrap();
            peer.write_u8(5).await.unwrap();
            let bits = vec![255; size as usize];
            let (message, sent) = tokio::join!(download.1.receive_message(), peer.write_all(&bits));
            sent.unwrap();
            assert!(matches!(message.unwrap(), UploaderMessage::Bitfield(bits) if bits.count_ones() == 8 * size as usize));
        });
    }

    #[test]
    fn a_peer_that_does_not_read_does_not_keep_a_closed_torrent() {
        run(async {
            let (torrent, _) = Torrent::new(Spec::default(), Shared::offline(25).config.cache.clone(), Handle::current());
            let left = Arc::downgrade(&torrent);
            let (mut channels, mut peer) = connection(&torrent, 128).await;
            let send = tokio::task::spawn_local(async move {
                let _ = channels.1.0.send_message(UploaderMessage::Bitfield(pwp::Bitfield::repeat(true, 8192))).await;
            });
            peer.read_u8().await.unwrap();
            torrent.close();
            send.abort();
            drop(torrent);
            sleep(Duration::from_secs(150)).await;
            Handle::current().spawn_blocking(|| {}).await.unwrap();
            assert_eq!(left.strong_count(), 0);
        });
    }
}
