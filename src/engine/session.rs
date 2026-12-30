//! The network side of the engine: one thread with all sockets and connections.

use super::blocklist::Blocklist;
use super::cache::Limits;
use super::limiter::Limiter;
use super::lpd::Lpd;
use super::metainfo::Spec;
use super::proxy::Proxy;
use super::public_ip::{self, PublicIps, is_public};
use super::status::{self, quote};
use super::stream::{Route, Stream};
use super::swarm::{LOCAL, Swarm, identify};
use super::torrent::{CacheSettings, Counts, DataEvent, Torrent};
use crate::cli::{Args, ProxyMode};
use crate::config::{BtSets, InfoHash, Store};
use crate::net;
use futures_util::StreamExt;
use futures_util::future::join_all;
use mtorrent_base::utp;
use mtorrent_dht as dht;
use mtorrent_utils::net::bound_udp_socket;
use mtorrent_utils::upnp::{self, PortMappingProtocol};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinSet, LocalSet};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

const PEER_ID: &[u8; 9] = b"-qB4390-A";
const HTTP_USER_AGENT: &str = "qBittorrent/4.3.9";
/// Incoming connections whose torrent is not known yet
const MAX_UNIDENTIFIED: usize = 100;
const LPD_INTERVAL: Duration = Duration::from_secs(300);

/// Everything the engine needs to know from the settings and the command line.
pub struct Config {
    pub cache: CacheSettings,
    pub listen_ip: Option<IpAddr>,
    /// 0 for a random one
    pub port: u16,
    pub ipv6: bool,
    pub tcp: bool,
    pub utp: bool,
    pub upnp: bool,
    pub dht: bool,
    pub pex: bool,
    pub upload: bool,
    pub lpd: bool,
    pub lpd_ipv6: bool,
    pub force_encrypt: bool,
    /// In KB/s, 0 for no limit
    pub download_limit: i64,
    pub upload_limit: i64,
    /// Per torrent
    pub connections: usize,
    /// Connection attempts at the same time, per torrent
    pub half_open: usize,
    pub public_ipv4: Option<Ipv4Addr>,
    pub public_ipv6: Option<Ipv6Addr>,
    /// Whether to look up the addresses that are not given
    pub finds_public_ip: bool,
    pub blocklist: Blocklist,
    pub proxy: Option<Proxy>,
    /// Where the DHT nodes are saved; `None` if nothing may be written
    pub dir: Option<PathBuf>,
}

impl Config {
    pub fn new(args: &Args, sets: &BtSets, store: &Store) -> Self {
        let positive = |number: i64| u64::try_from(number).unwrap_or(0);
        let connections = usize::try_from(sets.connections_limit).ok().filter(|limit| *limit > 0).unwrap_or(25);
        let half_open = usize::try_from(sets.half_open_limit).unwrap_or(0);
        let on_disk = sets.use_disk && !sets.torrents_save_path.is_empty();
        let limits = Limits { capacity: positive(sets.cache_size), ahead: positive(sets.reader_read_a_head), connections, on_disk };
        let mut listen = (None, u16::try_from(sets.peers_listen_port).unwrap_or(0));
        if let Some(address) = args.torrent_addr.as_deref().filter(|address| !address.is_empty()) {
            match parse_listen_address(address) {
                Some(address) => {
                    tracing::info!("Set listen addr {address:?}");
                    listen = address;
                }
                None => tracing::error!("--torrentaddr {address:?} is not an address like \":5555\" or \"1.2.3.4:5555\""),
            }
        }
        let proxy = args.proxy_url.as_deref().filter(|url| !url.is_empty()).and_then(|url| {
            let proxy = Proxy::parse(url, args.proxy_mode());
            proxy.inspect_err(|err| tracing::error!("Proxy configuration error: {err}")).ok()
        });
        if let Some(proxy) = &proxy {
            // nothing is turned off: what cannot go through a proxy goes directly, as in the Go server
            let used_for = match proxy.mode {
                ProxyMode::Tracker => "HTTP trackers",
                ProxyMode::Peers | ProxyMode::Full => "outgoing connections to peers and HTTP trackers",
            };
            tracing::info!("Proxy {} is used for {used_for}", proxy.name());
        }
        Self {
            cache: CacheSettings {
                limits,
                path: on_disk.then(|| PathBuf::from(&sets.torrents_save_path)),
                remove_on_drop: sets.remove_cache_on_drop,
            },
            listen_ip: listen.0,
            port: listen.1,
            ipv6: sets.enable_ipv6,
            tcp: !sets.disable_tcp,
            utp: !sets.disable_utp,
            upnp: !sets.disable_upnp && !args.offline,
            dht: !sets.disable_dht && !args.offline,
            pex: !sets.disable_pex,
            upload: !sets.disable_upload,
            lpd: sets.enable_lpd && !args.offline,
            lpd_ipv6: sets.lpd_ipv6 && sets.enable_ipv6,
            force_encrypt: sets.force_encrypt,
            download_limit: sets.download_rate_limit,
            upload_limit: sets.upload_rate_limit,
            connections,
            half_open,
            public_ipv4: args.pub_ipv4.as_deref().and_then(|ip| ip.parse().ok()).filter(|ip: &Ipv4Addr| is_public((*ip).into())),
            public_ipv6: args.pub_ipv6.as_deref().and_then(|ip| ip.parse().ok()).filter(|ip: &Ipv6Addr| is_public((*ip).into())),
            finds_public_ip: !args.offline,
            blocklist: Blocklist::load(store.dir()),
            proxy,
            dir: (!store.read_only()).then(|| store.dir().to_owned()),
        }
    }

    /// The proxy for outgoing connections to peers
    pub fn peer_proxy(&self) -> Option<&Proxy> {
        self.proxy.as_ref().filter(|proxy| proxy.mode != ProxyMode::Tracker)
    }

    pub fn uploads(&self) -> bool {
        self.upload
    }

    pub fn seeds(&self) -> bool {
        self.upload && self.upload_limit > 0
    }
}

/// `:5555`, `1.2.3.4:5555` or `[::1]:5555`
fn parse_listen_address(address: &str) -> Option<(Option<IpAddr>, u16)> {
    if let Some(port) = address.strip_prefix(':') {
        return Some((None, port.parse().ok()?));
    }
    let address: SocketAddr = address.parse().ok()?;
    Some((Some(address.ip()).filter(|ip| !ip.is_unspecified()), address.port()))
}

/// What all torrents have in common on the network thread.
pub struct Shared {
    pub config: Config,
    pub peer_id: [u8; 20],
    pub key: i32,
    /// Where peers can connect to
    pub port: Cell<u16>,
    pub download_limiter: Limiter,
    pub upload_limiter: Limiter,
    pub tracker_client: Option<reqwest::Client>,
    /// One for each version of IP
    pub dht: Vec<DhtNode>,
    known_ips: public_ip::Receiver,
    pub half_open: Cell<usize>,
    pub banned: RefCell<HashSet<IpAddr>>,
    /// Traffic of torrents that are closed
    past: Cell<Counts>,
    utp_v4: Option<utp::EndpointHandle>,
    utp_v6: Option<utp::EndpointHandle>,
}

impl Shared {
    /// For tests without a network
    #[cfg(test)]
    pub fn offline(half_open: usize) -> Rc<Self> {
        let config = Config { half_open, ..super::tests::config(super::torrent::tests::settings(64 << 20, None)) };
        Rc::new(Self {
            known_ips: public_ip::channel(&config).1,
            config,
            peer_id: [0; 20],
            key: 1,
            port: Cell::new(0),
            download_limiter: Limiter::new(0),
            upload_limiter: Limiter::new(0),
            tracker_client: None,
            dht: Vec::new(),
            half_open: Cell::new(0),
            banned: RefCell::default(),
            past: Cell::default(),
            utp_v4: None,
            utp_v6: None,
        })
    }

    pub fn is_blocked(&self, ip: IpAddr) -> bool {
        self.config.blocklist.contains(ip) || self.banned.borrow().contains(&ip)
    }

    /// Own addresses on the Internet, as far as they are known
    pub fn public_ips(&self) -> PublicIps {
        self.known_ips.borrow().unwrap_or_default()
    }

    /// Waits a little for the first lookup, which goes on while the server starts.
    pub async fn wait_for_public_ips(&self) {
        let mut known_ips = self.known_ips.clone();
        let _ = timeout(Duration::from_secs(1), known_ips.wait_for(Option::is_some)).await;
    }

    pub fn utp_for(&self, addr: SocketAddr) -> Option<&utp::EndpointHandle> {
        if addr.is_ipv4() { self.utp_v4.as_ref() } else { self.utp_v6.as_ref() }
    }

    /// All connections over uTP share one socket for each version of IP.
    pub fn utp_route(&self, addr: SocketAddr) -> Route {
        let any: IpAddr = if addr.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
        Route { local: Some(SocketAddr::new(self.config.listen_ip.unwrap_or(any), self.port.get())), is_utp: true }
    }

    /// Keeps the traffic of a torrent that is closed.
    pub fn add_past(&self, counts: &Counts) {
        self.past.update(|past| add(past, counts));
    }
}

fn add(mut sum: Counts, counts: &Counts) -> Counts {
    sum.iter_mut().zip(counts).for_each(|(sum, count)| *sum += count);
    sum
}

enum Command {
    Add(Arc<Torrent>, mpsc::UnboundedReceiver<DataEvent>),
    AddTrackers(InfoHash, Vec<String>),
    Status(oneshot::Sender<String>),
}

/// The running engine. Dropping it closes all connections.
pub struct Engine {
    commands: mpsc::UnboundedSender<Command>,
    cache: CacheSettings,
    /// The port peers connect to
    pub port: u16,
    known_ips: public_ip::Receiver,
    stop: CancellationToken,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Engine {
    /// Opens the sockets and starts the network thread.
    pub fn start(config: Config) -> io::Result<Self> {
        let (commands, receiver) = mpsc::unbounded_channel();
        let (ready, is_ready) = std::sync::mpsc::channel();
        let (cache, stop) = (config.cache.clone(), CancellationToken::new());
        let (ip_sender, known_ips) = public_ip::channel(&config);
        let thread = std::thread::Builder::new().name("torrents".to_owned()).stack_size(4 << 20).spawn({
            let (stop, ips) = (stop.clone(), (ip_sender, known_ips.clone()));
            move || {
                let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(runtime) => runtime,
                    Err(err) => return drop(ready.send(Err(err))),
                };
                LocalSet::new().block_on(&runtime, run(config, receiver, ips, stop, ready));
                // name lookups may still be going on
                runtime.shutdown_timeout(Duration::from_millis(100));
            }
        })?;
        let port = is_ready.recv().map_err(|_| io::Error::other("the network thread has ended"))??;
        Ok(Self { commands, cache, port, known_ips, stop, thread: Mutex::new(Some(thread)) })
    }

    /// Own addresses on the Internet, as far as they are known
    pub fn public_ips(&self) -> PublicIps {
        self.known_ips.borrow().unwrap_or_default()
    }

    /// Starts looking for peers. The torrent ends with [`Torrent::close`].
    pub fn add(&self, spec: Spec, runtime: tokio::runtime::Handle) -> Arc<Torrent> {
        let (torrent, events) = Torrent::new(spec, self.cache.clone(), runtime);
        let _ = self.commands.send(Command::Add(Arc::clone(&torrent), events));
        torrent
    }

    /// Asks more trackers about a torrent that is running.
    pub fn add_trackers(&self, hash: InfoHash, urls: Vec<String>) {
        let _ = self.commands.send(Command::AddTrackers(hash, urls));
    }

    /// Describes the state of all connections for people.
    pub async fn status(&self) -> String {
        let (answer, status) = oneshot::channel();
        let _ = self.commands.send(Command::Status(answer));
        status.await.unwrap_or_else(|_| "Torrent client is not connected\n".to_owned())
    }

    /// Closes all connections and frees the ports. Blocks until that is done.
    pub fn shutdown(&self) {
        self.stop.cancel();
        if let Some(thread) = self.thread.lock().unwrap().take()
            && thread.join().is_err()
        {
            tracing::error!("The network thread has crashed");
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn listen_addresses(config: &Config) -> Vec<IpAddr> {
    match config.listen_ip {
        Some(ip) => vec![ip],
        None if config.ipv6 => vec![Ipv4Addr::UNSPECIFIED.into(), Ipv6Addr::UNSPECIFIED.into()],
        None => vec![Ipv4Addr::UNSPECIFIED.into()],
    }
}

fn listen_tcp(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = if address.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    if address.is_ipv6() {
        socket2::SockRef::from(&socket).set_only_v6(true)?;
    }
    socket.bind(address)?;
    socket.listen(128)
}

struct Sockets {
    port: u16,
    tcp: Vec<TcpListener>,
    utp: Vec<tokio::net::UdpSocket>,
}

/// TCP and uTP share the number of the port.
fn open_sockets(config: &Config, port: u16) -> io::Result<Sockets> {
    let mut sockets = Sockets { port, tcp: Vec::new(), utp: Vec::new() };
    for ip in listen_addresses(config) {
        let result = (|| {
            if config.tcp {
                let listener = listen_tcp(SocketAddr::new(ip, sockets.port))?;
                sockets.port = listener.local_addr()?.port();
                sockets.tcp.push(listener);
            }
            if config.utp {
                let socket = bound_udp_socket(SocketAddr::new(ip, sockets.port), None)?;
                sockets.port = socket.local_addr()?.port();
                sockets.utp.push(socket);
            }
            Ok::<_, io::Error>(())
        })();
        match result {
            Err(err) if ip.is_ipv6() && config.listen_ip.is_none() => tracing::warn!("Peers cannot connect over IPv6: {err}"),
            other => other?,
        }
    }
    Ok(sockets)
}

fn open_any_sockets(config: &Config) -> io::Result<Sockets> {
    if config.port != 0 {
        match open_sockets(config, config.port) {
            Ok(sockets) => return Ok(sockets),
            Err(err) => tracing::error!("Cannot use port {} for peers, taking a random one: {err}", config.port),
        }
    }
    // a random TCP port may be taken for UDP
    (0..5).find_map(|_| open_sockets(config, 0).ok()).map_or_else(|| open_sockets(config, 0), Ok)
}

type Swarms = Rc<RefCell<BTreeMap<InfoHash, Weak<Swarm>>>>;

async fn run(
    config: Config,
    mut commands: mpsc::UnboundedReceiver<Command>,
    (ip_sender, known_ips): (public_ip::Sender, public_ip::Receiver),
    stop: CancellationToken,
    ready: std::sync::mpsc::Sender<io::Result<u16>>,
) {
    let sockets = match open_any_sockets(&config) {
        Ok(sockets) => sockets,
        Err(err) => return drop(ready.send(Err(err))),
    };
    let mut tasks = JoinSet::new();
    let swarms: Swarms = Rc::default();
    let (mut utp_v4, mut utp_v6, mut utp_listeners) = (None, None, Vec::new());
    let mut mapped = Vec::new();
    if !sockets.tcp.is_empty() {
        mapped.push((PortMappingProtocol::TCP, sockets.port));
    }
    if !sockets.utp.is_empty() {
        mapped.push((PortMappingProtocol::UDP, sockets.port));
    }
    for socket in sockets.utp {
        let is_ipv4 = socket.local_addr().is_ok_and(|address| address.is_ipv4());
        let (endpoint, listener, driver) = utp::new_endpoint(socket);
        tasks.spawn_local(async move {
            driver.run().await;
            tracing::debug!("uTP has ended");
        });
        *(if is_ipv4 { &mut utp_v4 } else { &mut utp_v6 }) = Some(endpoint.clone());
        utp_listeners.push((endpoint, listener));
    }

    if config.finds_public_ip {
        let given = PublicIps { v4: config.public_ipv4, v6: config.public_ipv6 };
        tasks.spawn_local(public_ip::watch(ip_sender, given, config.ipv6));
    }
    let mut dht_nodes = None;
    if config.dht {
        match start_dht(&config, known_ips.clone()) {
            Ok(nodes) => {
                // routers map ports only for IPv4
                mapped.extend(nodes.ipv4_port.map(|port| (PortMappingProtocol::UDP, port)));
                dht_nodes = Some(nodes);
            }
            Err(err) => tracing::error!("DHT is off: {err}"),
        }
    }
    let shared = Rc::new(Shared {
        peer_id: random_peer_id(),
        key: rand::random(),
        // trackers do not like 0, even if nobody can connect
        port: Cell::new(if sockets.port == 0 { 6881 } else { sockets.port }),
        download_limiter: Limiter::new(config.download_limit),
        upload_limiter: Limiter::new(config.upload_limit),
        tracker_client: tracker_client(&config),
        dht: dht_nodes.as_ref().map(|nodes| nodes.nodes.clone()).unwrap_or_default(),
        known_ips,
        half_open: Cell::new(0),
        banned: RefCell::default(),
        past: Cell::default(),
        utp_v4,
        utp_v6,
        config,
    });

    let unidentified = Rc::new(tokio::sync::Semaphore::new(MAX_UNIDENTIFIED));
    for listener in sockets.tcp {
        tasks.spawn_local(accept_tcp(listener, Rc::clone(&shared), Rc::clone(&swarms), Rc::clone(&unidentified)));
    }
    for (endpoint, mut listener) in utp_listeners {
        let (shared, swarms, unidentified) = (Rc::clone(&shared), Rc::clone(&swarms), Rc::clone(&unidentified));
        tasks.spawn_local(async move {
            while let Some((addr, data)) = listener.next().await {
                let (endpoint, route) = (endpoint.clone(), shared.utp_route(addr));
                let connect = async move { Ok(Stream::new(endpoint.add_inbound_connection(addr, data).await?).over(route)) };
                accept(connect, addr, &shared, &swarms, &unidentified);
            }
        });
    }
    let mappings: Vec<_> = match shared.config.upnp {
        true => mapped.into_iter().map(|(protocol, port)| map_port(protocol, port, stop.clone())).map(tokio::task::spawn_local).collect(),
        false => Vec::new(),
    };
    let lpd = open_lpd(&shared.config);
    for lpd in &lpd {
        tasks.spawn_local(receive_lpd(Rc::clone(lpd), Rc::clone(&swarms)));
    }
    tracing::info!("Listening for peers on port {}", sockets.port);
    let _ = ready.send(Ok(sockets.port));

    let mut torrents = JoinSet::new();
    let handle = async {
        while let Some(command) = commands.recv().await {
            while torrents.try_join_next().is_some() || tasks.try_join_next().is_some() {}
            match command {
                Command::Add(torrent, events) => {
                    let swarm = Swarm::new(Arc::clone(&torrent), Rc::clone(&shared));
                    let mut known = swarms.borrow_mut();
                    known.retain(|_, swarm| swarm.strong_count() > 0);
                    known.insert(torrent.hash, Rc::downgrade(&swarm));
                    drop(known);
                    if !lpd.is_empty() {
                        tasks.spawn_local(announce_lpd(lpd.clone(), torrent, shared.port.get()));
                    }
                    torrents.spawn_local(swarm.run(events));
                }
                Command::AddTrackers(hash, urls) => {
                    let swarm = swarms.borrow().get(&hash).and_then(Weak::upgrade);
                    if let Some(swarm) = swarm {
                        swarm.ask_trackers(urls);
                    }
                }
                Command::Status(answer) => drop(answer.send(status(&shared, &swarms))),
            }
        }
    };
    stop.run_until_cancelled(handle).await;
    torrents.shutdown().await;
    tasks.shutdown().await;
    for mapping in mappings {
        let _ = timeout(Duration::from_secs(2), mapping).await;
    }
    drop(shared);
    drop(dht_nodes);
}

/// The ID says it is qBittorrent, as that of the Go server does: some trackers and peers accept
/// only clients they know.
fn random_peer_id() -> [u8; 20] {
    const CHARACTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut id: [u8; 20] = rand::random();
    id.iter_mut().for_each(|byte| *byte = CHARACTERS[usize::from(*byte % 32)]);
    id[..8].copy_from_slice(&PEER_ID[..8]);
    id
}

fn tracker_client(config: &Config) -> Option<reqwest::Client> {
    let mut builder = crate::http_client::tracker_builder().user_agent(HTTP_USER_AGENT).pool_max_idle_per_host(0);
    if let Some(proxy) = &config.proxy {
        match proxy.for_http() {
            Ok(proxy) => builder = builder.proxy(proxy),
            Err(err) => {
                // going around the proxy would reveal the address
                tracing::error!("HTTP trackers are off: {err}");
                return None;
            }
        }
    }
    builder.build().inspect_err(|err| tracing::error!("HTTP trackers are off: {err}")).ok()
}

fn accept(
    connect: impl Future<Output = io::Result<Stream>> + 'static,
    addr: SocketAddr,
    shared: &Rc<Shared>,
    swarms: &Swarms,
    unidentified: &Rc<tokio::sync::Semaphore>,
) {
    if unidentified.available_permits() == 0 || shared.is_blocked(addr.ip().to_canonical()) {
        return;
    }
    let (shared, swarms, unidentified) = (Rc::clone(shared), Rc::clone(swarms), Rc::clone(unidentified));
    tokio::task::spawn_local(async move {
        let Ok(_permit) = unidentified.try_acquire() else { return };
        let find = async {
            let stream = connect.await?;
            let hashes: Vec<_> = swarms.borrow().iter().filter(|(_, swarm)| swarm.strong_count() > 0).map(|(hash, _)| *hash).collect();
            identify(stream, &hashes, shared.config.force_encrypt).await
        };
        if let Ok(Ok((stream, hash))) = timeout(Duration::from_secs(10), find).await {
            let swarm = swarms.borrow().get(&hash).and_then(Weak::upgrade);
            if let Some(swarm) = swarm.filter(|swarm| !swarm.torrent.is_closed()) {
                swarm.accept(stream, addr).await;
            }
        }
    });
}

async fn accept_tcp(listener: TcpListener, shared: Rc<Shared>, swarms: Swarms, unidentified: Rc<tokio::sync::Semaphore>) {
    loop {
        match listener.accept().await {
            Ok((stream, addr)) => {
                accept(async { Ok(Stream::tcp(stream)) }, addr, &shared, &swarms, &unidentified);
            }
            Err(err) => {
                tracing::debug!("Cannot accept a peer: {err}");
                sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Opens a port on the router while the engine runs.
async fn map_port(protocol: PortMappingProtocol, port: u16, stop: CancellationToken) {
    // the router may be in any of the networks: a phone also has a mobile one, others have those of containers
    let interfaces = net::ipv4_interfaces();
    let mut mappings: Vec<_> = match interfaces.is_empty() {
        true => vec![upnp::launch(protocol, port, Some(port), None)],
        false => interfaces.into_iter().map(|name| upnp::launch(protocol, port, Some(port), Some(name))).collect(),
    };
    let results = join_all(mappings.iter_mut().map(|mapping| mapping.get_external_addr()));
    if let Some(results) = stop.run_until_cancelled(results).await {
        let is_open = results.iter().any(Result::is_ok);
        for result in results {
            match result {
                Ok(address) => tracing::info!("UPnP: {protocol} port {port} is open as {address}"),
                Err(err) if !is_open => tracing::info!("UPnP: {protocol} port {port} is not open: {err}"),
                Err(_) => {}
            }
        }
    }
    stop.cancelled().await;
    join_all(mappings.into_iter().map(|mapping| mapping.shutdown())).await;
}

// ---- local peers ----

fn open_lpd(config: &Config) -> Vec<Rc<Lpd>> {
    let versions = [config.lpd.then_some(false), (config.lpd && config.lpd_ipv6).then_some(true)];
    let open = |ipv6: bool| Lpd::open(ipv6).inspect_err(|err| tracing::warn!("Local peer discovery is off: {err}")).ok();
    versions.into_iter().flatten().filter_map(open).map(Rc::new).collect()
}

async fn receive_lpd(lpd: Rc<Lpd>, swarms: Swarms) {
    loop {
        match lpd.receive().await {
            Ok((addr, hashes)) => {
                for hash in hashes {
                    let swarm = swarms.borrow().get(&hash).and_then(Weak::upgrade);
                    if let Some(swarm) = swarm.filter(|swarm| !swarm.torrent.info().is_some_and(|info| info.private)) {
                        swarm.add_peers(LOCAL, [addr]);
                    }
                }
            }
            Err(_) => sleep(Duration::from_secs(1)).await,
        }
    }
}

async fn announce_lpd(lpd: Vec<Rc<Lpd>>, torrent: Arc<Torrent>, port: u16) {
    while !torrent.is_closed() && !torrent.info().is_some_and(|info| info.private) {
        for lpd in &lpd {
            lpd.announce(torrent.hash, port).await;
        }
        let _ = timeout(LPD_INTERVAL, torrent.closed()).await;
    }
}

// ---- DHT ----

#[derive(Clone)]
pub struct DhtNode {
    pub address: SocketAddr,
    pub commands: dht::CommandSink,
    pub stats: Arc<dht::Stats>,
}

/// DHT nodes on a thread of their own, one for each version of IP.
struct DhtNodes {
    nodes: Vec<DhtNode>,
    ipv4_port: Option<u16>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for DhtNodes {
    /// Waits until the nodes have saved their state, as the process may end right after.
    fn drop(&mut self) {
        drop(self.stop.take());
        if self.thread.take().is_some_and(|thread| thread.join().is_err()) {
            tracing::error!("The DHT thread has crashed");
        }
    }
}

fn start_dht(config: &Config, known_ips: public_ip::Receiver) -> io::Result<DhtNodes> {
    // the port next to that for peers, or any other
    let wanted = config.port.checked_add(1).filter(|_| config.port != 0).unwrap_or(0);
    let mut sockets = Vec::new();
    for ip in listen_addresses(config) {
        let bind = |port| bound_udp_socket(SocketAddr::new(ip, port), None)?.into_std();
        match bind(wanted).or_else(|_| bind(0)) {
            Ok(socket) => sockets.push(socket),
            Err(err) if ip.is_ipv6() && !sockets.is_empty() => tracing::warn!("DHT has only IPv4: {err}"),
            Err(err) => return Err(err),
        }
    }
    let addresses: Vec<_> = sockets.iter().filter_map(|socket| socket.local_addr().ok()).collect();
    let ipv4_port = addresses.iter().find(|address| address.is_ipv4()).map(SocketAddr::port);
    // Saving fails quietly in a directory that does not exist, which is what read-only mode needs
    let dir = config.dir.clone().unwrap_or_else(|| PathBuf::from("/nonexistent/torrserver"));
    let (mut nodes, mut parts) = (Vec::new(), Vec::new());
    for socket in sockets {
        let ((commands, source), stats) = (dht::setup_commands(), Arc::<dht::Stats>::default());
        nodes.push(DhtNode { address: socket.local_addr()?, commands, stats: Arc::clone(&stats) });
        parts.push((socket, source, stats));
    }
    let (stop, stopped) = oneshot::channel::<()>();
    let run = move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        LocalSet::new().block_on(&runtime, async move {
            tokio::select! {
                result = run_dht(parts, dir, known_ips) => {
                    result.unwrap_or_else(|err| tracing::error!("DHT is off: {err}"));
                }
                _ = stopped => {}
            }
        });
        // name lookups may still be going on
        runtime.shutdown_background();
    };
    let thread = std::thread::Builder::new().name("dht".to_owned()).spawn(run)?;
    Ok(DhtNodes { nodes, ipv4_port, stop: Some(stop), thread: Some(thread) })
}

async fn run_dht(
    parts: Vec<(std::net::UdpSocket, dht::CommandSource, Arc<dht::Stats>)>,
    dir: PathBuf,
    mut known_ips: public_ip::Receiver,
) -> io::Result<()> {
    // other nodes trust this one only if its ID fits its address
    let ips = timeout(Duration::from_secs(4), known_ips.wait_for(Option::is_some)).await;
    let ips = ips.ok().and_then(|ips| *ips.ok()?).unwrap_or_default();
    let mut tasks = JoinSet::new();
    let mut nodes: Vec<(dht::Processor, _, _)> = Vec::new();
    for (socket, source, stats) in parts {
        let own_ip = match socket.local_addr()?.is_ipv6() {
            false => ips.v4.unwrap_or(Ipv4Addr::UNSPECIFIED).into(),
            true => ips.v6.unwrap_or(Ipv6Addr::UNSPECIFIED).into(),
        };
        let (outgoing, incoming, io) = dht::setup_udp(tokio::net::UdpSocket::from_std(socket)?);
        let (outbound, inbound, router) = dht::setup_queries(outgoing, incoming, None);
        let mut node = dht::Processor::new(dir.clone(), outbound.counted_in(stats), Some(100), own_ip);
        node.set_lookup(|node| Box::pin(async move { crate::dns::lookup_with_port(&node).await }));
        nodes.iter().for_each(|(other, ..)| node.introduce(other));
        nodes.push((node, inbound, source));
        tasks.spawn_local(io.run());
        tasks.spawn_local(router.run());
    }
    for (node, inbound, source) in nodes {
        tasks.spawn_local(node.run(inbound, source));
    }
    while tasks.join_next().await.is_some() {}
    Ok(())
}

fn status(shared: &Shared, swarms: &Swarms) -> String {
    let sign = if shared.key < 0 { "-" } else { "" };
    let mut text = format!(
        "Listen port: {}\nPeer ID: {}\nAnnounce key: {sign}{:x}\nBanned IPs: {}\n",
        shared.port.get(),
        quote(&shared.peer_id),
        shared.key.unsigned_abs(),
        shared.banned.borrow().len(),
    );
    shared.dht.iter().for_each(|node| status::dht_node(&mut text, node));
    let swarms: Vec<_> = swarms.borrow().values().filter_map(Weak::upgrade).filter(|swarm| !swarm.is_over()).collect();
    let totals = swarms.iter().fold(shared.past.get(), |sum, swarm| add(sum, &swarm.torrent.stats.counts()));
    status::totals(&mut text, &totals);
    text += &format!("# Torrents: {}\n\n", swarms.len());
    swarms.iter().for_each(|swarm| swarm.write_status(&mut text));
    text
}
