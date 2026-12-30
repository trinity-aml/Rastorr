//! Whole engines that find each other through a tracker and exchange data over real sockets.

use super::blocklist::Blocklist;
use super::cache::ReaderKind;
use super::disk::PieceDir;
use super::metainfo::{Info, Spec, tests::info};
use super::proxy::Proxy;
use super::session::{Config, Engine};
use super::torrent::{Torrent, tests::settings};
use crate::cli::{Args, ProxyMode};
use crate::config::{BtSets, InfoHash, Store, StoreOptions};
use regex::Regex;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader, SeekFrom};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio::time::{sleep, timeout};

const PIECE: usize = 256 << 10;
const SIZE: usize = 40 * PIECE + 1000;
const FIRST_FILE: usize = 3 * PIECE + 5;

pub fn config(cache: super::torrent::CacheSettings) -> Config {
    Config {
        cache,
        listen_ip: Some([127, 0, 0, 1].into()),
        port: 0,
        ipv6: false,
        tcp: true,
        utp: false,
        upnp: false,
        dht: false,
        pex: true,
        upload: true,
        lpd: false,
        lpd_ipv6: false,
        force_encrypt: false,
        download_limit: 0,
        upload_limit: 0,
        connections: 25,
        half_open: 500,
        public_ipv4: None,
        public_ipv6: None,
        finds_public_ip: false,
        blocklist: Blocklist::default(),
        proxy: None,
        dir: None,
    }
}

fn data() -> Vec<u8> {
    (0..SIZE.div_ceil(20) as u32).flat_map(|i| Sha1::digest(i.to_be_bytes())).take(SIZE).collect()
}

fn torrent_info(data: &[u8]) -> Info {
    Info::parse(info("Show", PIECE, &[("a.mkv", FIRST_FILE), ("b.mkv", SIZE - FIRST_FILE)], data)).unwrap()
}

/// A tracker that knows everybody who has asked it.
struct Tracker {
    url: String,
    ports: Arc<Mutex<Vec<u16>>>,
}

impl Tracker {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/announce", listener.local_addr().unwrap());
        let ports: Arc<Mutex<Vec<u16>>> = Arc::default();
        let known = Arc::clone(&ports);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut stream = BufReader::new(stream);
                let (mut request, mut line) = (String::new(), String::new());
                stream.read_line(&mut request).await.unwrap();
                while stream.read_line(&mut line).await.unwrap() > 2 {
                    line.clear();
                }
                let port = request.split("&port=").nth(1).unwrap().split('&').next().unwrap().parse().unwrap();
                let peers: Vec<u8> = {
                    let mut known = known.lock().unwrap();
                    known.push(port);
                    known.iter().flat_map(|port: &u16| [&[127, 0, 0, 1][..], &port.to_be_bytes()].concat()).collect()
                };
                let body = [format!("d8:intervali60e5:peers{}:", peers.len()).as_bytes(), &peers, b"e"].concat();
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                stream.write_all(&[head.as_bytes(), &body].concat()).await.unwrap();
            }
        });
        Self { url, ports }
    }

    async fn wait_for(&self, count: usize) {
        while self.ports.lock().unwrap().len() < count {
            sleep(Duration::from_millis(5)).await;
        }
    }

    fn spec(&self, hash: InfoHash, info: Option<Info>) -> Spec {
        Spec { hash, info: info.map(Arc::new), trackers: vec![vec![self.url.clone()]], name: String::new() }
    }

    /// Starts an engine that has all of the data.
    async fn seeder(&self, dir: &Path, data: &[u8], hash: InfoHash, change: impl FnOnce(&mut Config)) -> (Engine, Arc<Torrent>) {
        let (pieces, _) = PieceDir::open(dir, hash).unwrap();
        data.chunks(PIECE).enumerate().for_each(|(i, piece)| pieces.save(i as u32, piece).unwrap());
        let mut config = config(settings(100 << 20, Some(dir.to_owned())));
        config.upload_limit = 1 << 20;
        change(&mut config);
        let engine = Engine::start(config).unwrap();
        let mut info = torrent_info(data);
        info.hash = hash;
        let count = self.ports.lock().unwrap().len();
        let torrent = engine.add(self.spec(hash, Some(info)), Handle::current());
        self.wait_for(count + 1).await;
        (engine, torrent)
    }
}

async fn read_all(torrent: &Arc<Torrent>, file: usize, responsive: bool) -> Vec<u8> {
    let info = torrent.wait_info().await.unwrap();
    let mut reader = torrent.reader(&info.files[file], ReaderKind::Stream { responsive }).unwrap();
    let mut received = Vec::new();
    timeout(Duration::from_secs(30), reader.read_to_end(&mut received)).await.expect("the download hangs").unwrap();
    received
}

/// Downloads by the hash alone with a cache much smaller than the torrent.
async fn download(change: fn(&mut Config)) -> String {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let (seeder, _seed) = tracker.seeder(dir.path(), &data, hash, change).await;
    let mut config = config(settings(8 * PIECE as u64, None));
    change(&mut config);
    let engine = Engine::start(config).unwrap();
    let torrent = engine.add(tracker.spec(hash, None), Handle::current());
    let info = timeout(Duration::from_secs(20), torrent.wait_info()).await.expect("no info").unwrap();
    assert_eq!((info.name.as_str(), info.files.len()), ("Show", 2));
    assert!(read_all(&torrent, 0, true).await == data[..FIRST_FILE]);
    let file = &data[FIRST_FILE..];
    let mut reader = torrent.reader(&info.files[1], ReaderKind::Stream { responsive: true }).unwrap();
    for position in [file.len() - 10, 0, 20 * PIECE + 7, 5 * PIECE, 5 * PIECE + 1] {
        reader.seek(SeekFrom::Start(position as u64)).await.unwrap();
        let mut part = vec![0; 300_000.min(file.len() - position)];
        timeout(Duration::from_secs(20), reader.read_exact(&mut part)).await.expect("a seek hangs").unwrap();
        assert!(part == file[position..][..part.len()], "wrong data at {position}");
    }
    reader.seek(SeekFrom::Start(0)).await.unwrap();
    let mut received = Vec::new();
    timeout(Duration::from_secs(30), reader.read_to_end(&mut received)).await.expect("the download hangs").unwrap();
    assert!(received == file);
    let stats = &torrent.stats;
    assert!(stats.read.load(Relaxed) > stats.read_data.load(Relaxed) && stats.read_data.load(Relaxed) >= SIZE as u64);
    assert_eq!(stats.pieces_bad.load(Relaxed), 0);
    let peers = *stats.peers.lock().unwrap();
    assert_eq!((peers.active, peers.seeders), (1, 1));
    let status = engine.status().await;
    assert!(status.contains(&hash.to_string()) && status.contains(" 1. \"-qB4390-"), "{status}");
    drop(reader);
    torrent.close();
    tokio::task::spawn_blocking(move || (engine.shutdown(), seeder.shutdown())).await.unwrap();
    status
}

fn flags(status: &str) -> &str {
    status.split_once("flags: ").unwrap().1.split(',').next().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_over_tcp() {
    let status = download(|_| {}).await;
    assert_eq!(flags(&status), "ic-ETr-", "{status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_with_forced_encryption() {
    let status = download(|config| config.force_encrypt = true).await;
    assert!(flags(&status).contains('E'), "{status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_over_utp() {
    let status = download(|config| (config.tcp, config.utp) = (false, true)).await;
    assert_eq!(flags(&status), "ic-ETrU-", "{status}");
}

/// The text of `/stat` with signs instead of everything that changes
fn shape(status: &str) -> String {
    let rules = [
        // tests must not ask the DHT
        (r"udp DHT server at [^}]*\}\n", ""),
        (r#""[^"]*""#, "TEXT"),
        (r"(?m)^(Piece States|Reader Pieces):.+$", "$1: LIST"),
        (r"flags: \S+,", "flags: LETTERS,"),
        (r"next pieces: \[[0-9 ]*\]", "next pieces: [LIST]"),
        (r"Announce key: \S+", "Announce key: KEY"),
        (r"\b[0-9a-f]{40}\b", "HASH"),
        (r"\b[0-9a-f]{16}\b", "BITS"),
        (r"\b(\d+[hm])*[\d.]+[mµ]?s\b", "TIME"),
        (r"\b\d+(\.\d+)?\b", "0"),
        (r"\(0 [kMG]?B\)", "(SIZE)"),
        // columns
        (r"(\S) {2,}", "$1  "),
    ];
    rules.iter().fold(status.to_owned(), |text, (find, replace)| Regex::new(find).unwrap().replace_all(&text, *replace).into_owned())
}

/// People have scripts that read this page.
#[tokio::test(flavor = "multi_thread")]
async fn the_status_looks_as_in_go() {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let (seeder, _seed) = tracker.seeder(dir.path(), &data, hash, |_| {}).await;
    let engine = Engine::start(config(settings(8 * PIECE as u64, None))).unwrap();
    let ready = engine.add(tracker.spec(hash, Some(torrent_info(&data))), Handle::current());
    let nobody = Tracker::start().await;
    let waiting = engine.add(Spec { name: "waiting".to_owned(), ..nobody.spec(InfoHash([0; 20]), None) }, Handle::current());
    let mut reader = ready.reader(&ready.info().unwrap().files[1], ReaderKind::Stream { responsive: true }).unwrap();
    timeout(Duration::from_secs(20), reader.read_exact(&mut vec![0; 2 * PIECE])).await.expect("the download hangs").unwrap();
    let go = include_str!("../../tests/compat/stat.txt").replace("ready.mkv", "Show");
    // the trackers may not have answered yet
    let mut status = String::new();
    let is_same = async {
        while shape(&status) != shape(&go) {
            sleep(Duration::from_millis(50)).await;
            status = engine.status().await;
        }
    };
    if timeout(Duration::from_secs(10), is_same).await.is_err() {
        assert_eq!(shape(&status), shape(&go), "{status}");
    }
    let total = ready.stats.counts();
    assert!(total[4] >= 2 * PIECE as u64 && status.contains("Num Pieces: 41 (") && status.contains(" 1. \"-qB4390-"), "{status}");

    // the traffic of closed torrents still counts
    drop(reader);
    ready.close();
    waiting.close();
    let is_gone = async {
        while !status.contains("# Torrents: 0\n") {
            sleep(Duration::from_millis(10)).await;
            status = engine.status().await;
        }
    };
    timeout(Duration::from_secs(10), is_gone).await.expect("closed torrents are still listed");
    assert!(status.contains(&format!(" ChunksReadUseful: (torrent.Count) {},\n", ready.stats.counts()[7])), "{status}");
    tokio::task::spawn_blocking(move || (engine.shutdown(), seeder.shutdown())).await.unwrap();
}

/// Over uTP a peer connects from the port it listens on, so we may hear of its address again.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_has_connected_to_us_is_not_dialled() {
    let (data, tracker) = (data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let start = |change: &dyn Fn(&mut Config)| {
        let mut config = config(settings(100 << 20, None));
        config.utp = true;
        change(&mut config);
        let engine = Engine::start(config).unwrap();
        let torrent = engine.add(tracker.spec(hash, Some(torrent_info(&data))), Handle::current());
        let reader = torrent.reader(&torrent.info().unwrap().files[1], ReaderKind::Stream { responsive: true }).unwrap();
        (engine, torrent, reader)
    };
    let (engine, torrent, _reader) = start(&|_| {});
    tracker.wait_for(1).await;
    // the peer has only uTP, so that this gets whoever dials it: TCP is tried first
    let dialled = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = dialled.local_addr().unwrap().port();
    let (peer, _torrent, _other_reader) = start(&|config| (config.port, config.tcp) = (port, false));
    assert_eq!(peer.port, port);
    let is_connected = async {
        while torrent.stats.peers.lock().unwrap().active == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(10), is_connected).await.expect("the peer does not connect");
    let more = Tracker::start().await;
    more.ports.lock().unwrap().push(port);
    engine.add_trackers(hash, vec![more.url.clone()]);
    more.wait_for(2).await;
    assert!(timeout(Duration::from_secs(2), dialled.accept()).await.is_err(), "it is dialled again");
    assert_eq!(torrent.stats.peers.lock().unwrap().active, 1);
}

/// A second connection between the same ports must not harm the first one.
#[tokio::test(flavor = "multi_thread")]
async fn two_torrents_come_from_one_peer_over_utp() {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let more: Vec<u8> = data.iter().map(|byte| !byte).collect();
    let (hash, more_hash) = (torrent_info(&data).hash, torrent_info(&more).hash);
    let (seeder, _seed) = tracker.seeder(dir.path(), &data, hash, |config| (config.tcp, config.utp) = (false, true)).await;
    let (pieces, _) = PieceDir::open(dir.path(), more_hash).unwrap();
    more.chunks(PIECE).enumerate().for_each(|(i, piece)| pieces.save(i as u32, piece).unwrap());
    let _more_seed = seeder.add(tracker.spec(more_hash, Some(torrent_info(&more))), Handle::current());
    tracker.wait_for(2).await;

    let mut config = config(settings(100 << 20, None));
    (config.tcp, config.utp) = (false, true);
    let engine = Engine::start(config).unwrap();
    let (first, second) = (engine.add(tracker.spec(hash, None), Handle::current()), engine.add(tracker.spec(more_hash, None), Handle::current()));
    let both = async { tokio::join!(read_all(&first, 1, true), read_all(&second, 1, true)) };
    let (one, other) = timeout(Duration::from_secs(40), both).await.expect("one of them gets nothing");
    assert!(one == data[FIRST_FILE..] && other == more[FIRST_FILE..]);
}

/// A SOCKS5 proxy that remembers the ports it was asked to connect to.
async fn start_proxy(mode: ProxyMode) -> (Proxy, Arc<Mutex<Vec<u16>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("socks5://{}", listener.local_addr().unwrap());
    let ports: Arc<Mutex<Vec<u16>>> = Arc::default();
    let seen = Arc::clone(&ports);
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let seen = Arc::clone(&seen);
            tokio::spawn(async move {
                let (mut greeting, mut request) = ([0; 3], [0; 4]);
                client.read_exact(&mut greeting).await?;
                client.write_all(&[5, 0]).await?;
                client.read_exact(&mut request).await?;
                // peers are given by address, trackers may be given by name
                let length = if request[3] == 3 { client.read_u8().await? } else { 4 };
                let mut host = vec![0; length.into()];
                client.read_exact(&mut host).await?;
                assert!(host == [127, 0, 0, 1] || host == b"127.0.0.1", "{host:?}");
                let port = client.read_u16().await?;
                seen.lock().unwrap().push(port);
                let mut server = TcpStream::connect(("127.0.0.1", port)).await?;
                client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                tokio::io::copy_bidirectional(&mut client, &mut server).await
            });
        }
    });
    (Proxy::parse(&url, mode).unwrap(), ports)
}

/// What a proxy cannot carry goes on without it, as in the Go server.
#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_turns_nothing_off() {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let tracker_port: u16 = tracker.url.split([':', '/']).nth(4).unwrap().parse().unwrap();
    for mode in [ProxyMode::Tracker, ProxyMode::Peers, ProxyMode::Full] {
        tracker.ports.lock().unwrap().clear();
        let (proxy, seen) = start_proxy(mode).await;
        let (seeder, _seed) = tracker
            .seeder(&dir.path().join(format!("{mode:?}")), &data, hash, |config| (config.proxy, config.utp) = (Some(proxy.clone()), true))
            .await;
        assert_eq!(*seen.lock().unwrap(), [tracker_port], "{mode:?}: the seeder asks the tracker through the proxy");
        // others can connect to it over TCP and uTP
        for utp in [false, true] {
            let mut config = config(settings(100 << 20, None));
            (config.tcp, config.utp) = (!utp, utp);
            let leecher = Engine::start(config).unwrap();
            let torrent = leecher.add(tracker.spec(hash, None), Handle::current());
            assert!(read_all(&torrent, 0, false).await == data[..FIRST_FILE], "{mode:?}, uTP: {utp}");
            torrent.close();
            tokio::task::spawn_blocking(move || leecher.shutdown()).await.unwrap();
        }
        // it connects to others through the proxy only if that is for peers
        seen.lock().unwrap().clear();
        *tracker.ports.lock().unwrap() = vec![seeder.port];
        let mut config = config(settings(100 << 20, None));
        (config.proxy, config.utp) = (Some(proxy), true);
        let leecher = Engine::start(config).unwrap();
        let torrent = leecher.add(tracker.spec(hash, None), Handle::current());
        assert!(read_all(&torrent, 0, false).await == data[..FIRST_FILE], "{mode:?}");
        assert_eq!(seen.lock().unwrap().contains(&seeder.port), mode != ProxyMode::Tracker, "{mode:?}");
        assert!(seen.lock().unwrap().contains(&tracker_port), "{mode:?}");
        torrent.close();
        tokio::task::spawn_blocking(move || (leecher.shutdown(), seeder.shutdown())).await.unwrap();
    }
}

fn files_below(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().map(|entry| entry.unwrap().path());
    entries.flat_map(|path| if path.is_dir() { files_below(&path) } else { vec![path] }).collect()
}

/// The disk is used only if the settings say so and tell where.
#[tokio::test(flavor = "multi_thread")]
async fn the_cache_is_in_memory_unless_the_settings_say_otherwise() {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let (seeder, _seed) = tracker.seeder(&dir.path().join("seed"), &data, hash, |_| {}).await;
    for (use_disk, has_path) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let (config_dir, cache_dir) = (dir.path().join("config"), dir.path().join("cache"));
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&cache_dir).unwrap();
        let store = Store::open(StoreOptions { dir: config_dir.clone(), ..Default::default() }).unwrap();
        store.set_default_sets().unwrap();
        let defaults = BtSets::clone(&store.sets());
        assert!(!defaults.use_disk && defaults.torrents_save_path.is_empty());
        let path = if has_path { cache_dir.to_str().unwrap() } else { "" };
        store.set_sets(BtSets { use_disk, torrents_save_path: path.to_owned(), ..defaults }).unwrap();
        let args = Args { torrent_addr: Some("127.0.0.1:0".to_owned()), offline: true, ..Default::default() };

        let before = files_below(&config_dir);
        let engine = Engine::start(Config::new(&args, &store.sets(), &store)).unwrap();
        let torrent = engine.add(tracker.spec(hash, None), Handle::current());
        assert!(read_all(&torrent, 1, false).await == data[FIRST_FILE..]);
        torrent.close();
        tokio::task::spawn_blocking(move || engine.shutdown()).await.unwrap();
        let on_disk = files_below(&cache_dir);
        assert_eq!(!on_disk.is_empty(), use_disk && has_path, "UseDisk: {use_disk}, a path: {has_path}, files: {on_disk:?}");
        assert_eq!(files_below(&config_dir), before);
    }
    tokio::task::spawn_blocking(move || seeder.shutdown()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn peers_with_damaged_data_are_banned() {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let bad_data: Vec<u8> = data.iter().map(|byte| !byte).collect();
    let (_bad, _seed) = tracker.seeder(&dir.path().join("bad"), &bad_data, hash, |_| {}).await;
    let engine = Engine::start(config(settings(100 << 20, None))).unwrap();
    let torrent = engine.add(tracker.spec(hash, Some(torrent_info(&data))), Handle::current());
    let info = torrent.info().unwrap();
    let mut reader = torrent.reader(&info.files[0], ReaderKind::Stream { responsive: false }).unwrap();
    assert!(timeout(Duration::from_secs(3), reader.next_chunk(1)).await.is_err(), "bad data got through");
    assert!(torrent.stats.pieces_bad.load(Relaxed) > 0);
    let status = engine.status().await;
    assert!(status.contains("Banned IPs: 1"), "{status}");
    assert_eq!(torrent.stats.peers.lock().unwrap().active, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_without_the_source_gets_data_from_others() {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let (seeder, _seed) = tracker.seeder(dir.path(), &data, hash, |_| {}).await;
    let mut settings = config(settings(100 << 20, None));
    settings.upload_limit = 1 << 20;
    let middle = Engine::start(settings).unwrap();
    let first = middle.add(tracker.spec(hash, None), Handle::current());
    assert!(read_all(&first, 1, false).await == data[FIRST_FILE..] && read_all(&first, 0, false).await == data[..FIRST_FILE]);
    tokio::task::spawn_blocking(move || seeder.shutdown()).await.unwrap();

    let engine = Engine::start(config(super::torrent::tests::settings(100 << 20, None))).unwrap();
    let second = engine.add(tracker.spec(hash, None), Handle::current());
    assert!(read_all(&second, 1, false).await == data[FIRST_FILE..]);
    assert!(first.stats.written_data.load(Relaxed) >= (SIZE - FIRST_FILE) as u64);
}

#[tokio::test(flavor = "multi_thread")]
async fn peers_that_send_nothing_do_not_hold_up_a_reader() {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let mut seeders = Vec::new();
    for i in 0..4 {
        // three of them take requests and forget about them
        let limit = if i == 0 { 4 << 20 } else { 1 };
        let dir = dir.path().join(i.to_string());
        std::fs::create_dir(&dir).unwrap();
        seeders.push(tracker.seeder(&dir, &data, hash, |config| config.upload_limit = limit).await);
    }
    let engine = Engine::start(config(settings(12 * PIECE as u64, None))).unwrap();
    let torrent = engine.add(tracker.spec(hash, Some(torrent_info(&data))), Handle::current());
    let info = torrent.info().unwrap();
    let mut reader = torrent.reader(&info.files[1], ReaderKind::Stream { responsive: true }).unwrap();
    let mut part = vec![0; 2 * PIECE];
    for (i, position) in [0, 30 * PIECE, 12 * PIECE + 100, 21 * PIECE].into_iter().enumerate() {
        let start = std::time::Instant::now();
        reader.seek(SeekFrom::Start(position as u64)).await.unwrap();
        timeout(Duration::from_secs(20), reader.read_exact(&mut part)).await.expect("the reader is stuck").unwrap();
        assert!(part == data[FIRST_FILE + position..][..part.len()]);
        // connecting takes a while; later it would be 10 s if it had to wait for the silent peers
        assert!(i == 0 || start.elapsed() < Duration::from_secs(5), "seek {i} took {:?}", start.elapsed());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_speed_limit_is_kept() {
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    let (_seeder, _seed) = tracker.seeder(dir.path(), &data, hash, |_| {}).await;
    let mut config = config(settings(100 << 20, None));
    config.download_limit = 1 << 10;
    let engine = Engine::start(config).unwrap();
    let torrent = engine.add(tracker.spec(hash, None), Handle::current());
    let info = torrent.wait_info().await.unwrap();
    let _reader = torrent.reader(&info.files[1], ReaderKind::Stream { responsive: true }).unwrap();
    sleep(Duration::from_secs(1)).await;
    let before = torrent.stats.read_data.load(Relaxed);
    sleep(Duration::from_secs(3)).await;
    let speed = (torrent.stats.read_data.load(Relaxed) - before) / 3 / 1024;
    assert!((700..1400).contains(&speed), "{speed} KB/s instead of 1024");
}

/// Prints the speed of a download from one peer on this computer.
#[test]
#[ignore = "a measurement"]
fn speed() {
    const BIG_PIECE: usize = 4 << 20;
    let data: Vec<u8> = (0..80 * BIG_PIECE).map(|i| (i % 251) as u8).collect();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for utp in [false, true] {
        runtime.block_on(async {
            let (dir, tracker) = (tempfile::tempdir().unwrap(), Tracker::start().await);
            let raw = info("Big", BIG_PIECE, &[("a", data.len())], &data);
            let hash = Info::parse(raw.clone()).unwrap().hash;
            let (pieces, _) = PieceDir::open(dir.path(), hash).unwrap();
            data.chunks(BIG_PIECE).enumerate().for_each(|(i, piece)| pieces.save(i as u32, piece).unwrap());
            let start = |path| {
                let mut config = config(settings(1 << 30, path));
                (config.tcp, config.utp, config.upload_limit) = (!utp, utp, 1 << 30);
                let engine = Engine::start(config).unwrap();
                let info = Info::parse(raw.clone()).unwrap();
                let torrent = engine.add(tracker.spec(hash, Some(info)), Handle::current());
                (engine, torrent)
            };
            let (_seeder, _seed) = start(Some(dir.path().to_owned()));
            tracker.wait_for(1).await;
            let (_engine, torrent) = start(None);
            let started = std::time::Instant::now();
            let info = torrent.info().unwrap();
            let mut reader = torrent.reader(&info.files[0], ReaderKind::Stream { responsive: true }).unwrap();
            let (mut received, mut next) = (0, 0);
            while received < data.len() {
                received += reader.next_chunk(1 << 20).await.unwrap().len();
                if received >= next {
                    println!("utp: {utp}, {:3} MB after {:.2} s", received >> 20, started.elapsed().as_secs_f64());
                    next = (next * 2).max(5 << 20);
                }
            }
            println!("{} MB/s", (received >> 20) as f64 / started.elapsed().as_secs_f64());
        });
    }
}

#[tokio::test]
async fn plain_connections_are_accepted_unless_encryption_is_forced() {
    use mtorrent_base::pwp::{UploaderMessage, channels_for_outbound_connection};
    let (dir, data, tracker) = (tempfile::tempdir().unwrap(), data(), Tracker::start().await);
    let hash = torrent_info(&data).hash;
    for is_forced in [false, true] {
        let change = |config: &mut Config| config.force_encrypt = is_forced;
        let (engine, _seed) = tracker.seeder(dir.path(), &data, hash, change).await;
        let address = ([127, 0, 0, 1], engine.port).into();
        let connect = async {
            let socket = tokio::net::TcpStream::connect(address).await.unwrap();
            let mut channels = channels_for_outbound_connection(&[7; 20], &hash.0, true, address, socket, None, None).await?;
            assert!(!channels.0.0.is_encrypted());
            channels.0.1.receive_message().await.map_err(std::io::Error::other)
        };
        let first = timeout(Duration::from_secs(5), tokio::task::LocalSet::new().run_until(connect)).await.unwrap();
        match first {
            Ok(UploaderMessage::Bitfield(bits)) => assert!(!is_forced && bits.count_ones() == 41 && bits.len() == 48),
            other => assert!(is_forced && other.is_err(), "{other:?}"),
        }
    }
}
