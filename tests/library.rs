//! Torrents on a running server: the watched folder, changed settings, clients that leave.

mod common;

use clap::Parser;
use common::{TestServer, request};
use sha1::{Digest, Sha1};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};
use torrserver::cli::Args;

const PIECE: usize = 1 << 16;

fn data(pieces: usize) -> Vec<u8> {
    (0u32..).flat_map(|i| Sha1::digest(i.to_be_bytes())).take(pieces * PIECE).collect()
}

/// A torrent with one file, and its hash.
fn torrent(name: &str, data: &[u8]) -> (Vec<u8>, String) {
    let hashes: Vec<u8> = data.chunks(PIECE).flat_map(Sha1::digest).collect();
    let mut info = format!("d6:lengthi{}e4:name{}:{name}12:piece lengthi{PIECE}e6:pieces{}:", data.len(), name.len(), hashes.len()).into_bytes();
    info.extend(hashes);
    info.push(b'e');
    let hash = hex::encode(Sha1::digest(&info));
    ([b"d4:info", &info[..], b"e"].concat(), hash)
}

fn write_cache(dir: &Path, hash: &str, data: &[u8]) {
    let dir = dir.join("cache").join(hash);
    std::fs::create_dir_all(&dir).unwrap();
    for (i, piece) in data.chunks(PIECE).enumerate() {
        std::fs::write(dir.join(i.to_string()), piece).unwrap();
    }
}

fn write_settings(dir: &Path, more: &str) {
    let cache = dir.join("cache");
    let sets = format!(
        r#"{{"BitTorr":{{"CacheSize":67108864,"UseDisk":true,"TorrentsSavePath":{cache:?},"TorrentDisconnectTimeout":1,"RetrackersMode":0{more}}}}}"#
    );
    std::fs::write(dir.join("settings.json"), sets).unwrap();
}

/// Waits until `done` is true, for as long as a slow computer may need.
fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(15), "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn get(server: &TestServer, hash: &str) -> common::Answer {
    server.post("/torrents", &format!(r#"{{"action":"get","hash":"{hash}"}}"#))
}

fn stat(server: &TestServer, hash: &str) -> i64 {
    let answer = get(server, hash);
    if answer.status == 200 { answer.json()["stat"].as_i64().unwrap() } else { -1 }
}

fn upload(server: &TestServer, torrent: &[u8]) {
    let head = "--X\r\nContent-Disposition: form-data; name=\"save\"\r\n\r\n1\r\n--X\r\nContent-Disposition: form-data; name=\"f\"; filename=\"f\"\r\n\r\n";
    let form = [head.as_bytes(), torrent, b"\r\n--X--\r\n"].concat();
    let answer = request(server.http(), "POST", "/torrent/upload", &[("Content-Type", "multipart/form-data; boundary=X")], &form);
    assert_eq!(answer.status, 200);
}

/// Starts a tracker that knows everybody who has asked it, and returns its address.
fn start_tracker() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/announce", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut peers = Vec::new();
        for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                stream.read_line(&mut request).unwrap();
            }
            let port: u16 = request.split("&port=").nth(1).unwrap().split(['&', ' ']).next().unwrap().parse().unwrap();
            peers.extend([&[127, 0, 0, 1][..], &port.to_be_bytes()].concat());
            let body = [format!("d8:intervali60e5:peers{}:", peers.len()).as_bytes(), &peers, b"e"].concat();
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            stream.get_mut().write_all(&[head.as_bytes(), &body].concat()).unwrap();
        }
    });
    url
}

/// Players jump to the end of a film first, where its index is.
#[test]
fn a_film_is_watched_while_it_is_downloaded() {
    let (seeder_dir, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let data = data(64);
    let (file, hash) = torrent("Film.mkv", &data);
    let url = start_tracker();
    write_settings(seeder_dir.path(), r#","UploadRateLimit":2048,"TorrentDisconnectTimeout":60"#);
    let seeder = TestServer::start(seeder_dir.path(), &[]);
    // the cache of torrents that are not saved is deleted at the start
    std::thread::sleep(Duration::from_secs(1));
    write_cache(seeder_dir.path(), &hash, &data);
    let announce = format!("d8:announce{}:{url}4:info", url.len());
    upload(&seeder, &[announce.as_bytes(), file.strip_prefix(b"d4:info").unwrap()].concat());
    wait_for("the torrent works", || stat(&seeder, &hash) == 3);

    // nothing but the hash is known, and only a quarter of the film fits into the memory
    let sets = r#"{"BitTorr":{"CacheSize":1048576,"PreloadCache":0,"TorrentDisconnectTimeout":60,"RetrackersMode":0}}"#;
    std::fs::write(dir.path().join("settings.json"), sets).unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let tracker = url.replace(':', "%3A").replace('/', "%2F");
    let magnet = format!(r#"{{"action":"add","link":"magnet:?xt=urn:btih:{hash}&tr={tracker}"}}"#);
    assert_eq!(server.post("/torrents", &magnet).status, 200);
    let path = format!("/stream/Film.mkv?link={hash}&index=1&play");
    let address = server.http();
    let part = |range: &str| request(address, "GET", &path, &[("Range", range)], b"");
    let check = |range: &str, from: usize, to: usize| {
        let answer = part(range);
        assert_eq!((answer.status, answer.header("Accept-Ranges")), (206, Some("bytes")), "{range}");
        assert_eq!(answer.header("Content-Range"), Some(format!("bytes {from}-{}/{}", to - 1, data.len()).as_str()));
        assert_eq!(answer.header("Content-Length"), Some((to - from).to_string().as_str()), "{range}");
        assert!(answer.body == data[from..to], "{range} has wrong data");
    };
    let len = data.len();
    check("bytes=0-99", 0, 100);
    check("bytes=-1000", len - 1000, len);
    check(&format!("bytes={}-{}", 30 * PIECE - 7, 32 * PIECE + 6), 30 * PIECE - 7, 32 * PIECE + 7);
    check(&format!("bytes={}-", len - 1), len - 1, len);
    let state = server.post("/cache", &format!(r#"{{"action":"get","hash":"{hash}"}}"#)).json();
    let loaded = state["Torrent"]["bytes_read_useful_data"].as_u64().unwrap();
    assert!(loaded < len as u64, "{loaded} bytes were loaded for a few");
    assert_eq!(part(&format!("bytes={len}-")).status, 416);
    let head = request(address, "HEAD", &path, &[("Range", "bytes=5-9")], b"");
    assert_eq!((head.status, head.header("Content-Length"), head.body.len()), (206, Some("5"), 0));

    // two viewers in different places, who need more than fits
    std::thread::scope(|scope| {
        scope.spawn(|| check(&format!("bytes={}-", 40 * PIECE), 40 * PIECE, len));
        let whole = server.get(&path);
        assert_eq!((whole.status, whole.header("Content-Length")), (200, Some(len.to_string().as_str())));
        assert!(whole.body == data, "the film has wrong data");
    });
    assert!(!dir.path().join("cache").exists() && !dir.path().join(&hash).exists(), "the disk is not used");
    server.stop();
    seeder.stop();
}

#[test]
fn torrents_from_the_watched_folder() {
    let dir = tempfile::tempdir().unwrap();
    let watched = dir.path().join("watched");
    std::fs::create_dir(&watched).unwrap();
    let (first, first_hash) = torrent("First.mkv", &data(2));
    let (second, second_hash) = torrent("Second.mkv", &data(3));
    std::fs::write(watched.join("a.torrent"), &first).unwrap();
    let args = ["torrserver", "--path", dir.path().to_str().unwrap(), "--ip", "127.0.0.1", "--port", "0", "--torrentsdir", watched.to_str().unwrap()];
    let server = TestServer::start_with(Args::parse_from(args));
    wait_for("a file that was there before", || stat(&server, &first_hash) >= 0);

    // written slowly, as by a browser
    let (start, end) = second.split_at(30);
    let mut file = std::fs::File::create(watched.join("b.torrent")).unwrap();
    file.write_all(start).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    file.write_all(end).unwrap();
    drop(file);
    std::fs::write(watched.join("c.torrent"), "not a torrent").unwrap();
    std::fs::write(watched.join("notes.txt"), "text").unwrap();
    wait_for("a new file", || stat(&server, &second_hash) >= 0);
    assert_eq!(get(&server, &second_hash).json()["title"], "Second.mkv");
    wait_for("added files are deleted", || !watched.join("a.torrent").exists() && !watched.join("b.torrent").exists());
    assert!(watched.join("c.torrent").exists() && watched.join("notes.txt").exists());
    server.stop();
}

#[test]
fn streams_end_with_their_client_and_with_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = data(40);
    let (file, hash) = torrent("Film.mkv", &data);
    write_settings(dir.path(), "");
    let server = TestServer::start(dir.path(), &[]);
    std::thread::sleep(Duration::from_secs(1));
    // the end of the file is missing, and there are no peers to get it from
    data.truncate(30 * PIECE);
    write_cache(dir.path(), &hash, &data);
    upload(&server, &file);
    wait_for("the torrent works", || stat(&server, &hash) == 3);

    let open = |from: usize| {
        let mut stream = TcpStream::connect(server.http()).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(stream, "GET /play/{hash}/1 HTTP/1.1\r\nHost: x\r\nRange: bytes={from}-\r\n\r\n").unwrap();
        stream
    };
    let read_to = |stream: &mut TcpStream, want: &[u8]| {
        let mut got = Vec::new();
        let mut buffer = [0; 4096];
        while !got.ends_with(want) {
            let count = stream.read(&mut buffer).unwrap();
            assert!(count > 0, "the stream ended early");
            got.extend_from_slice(&buffer[..count]);
        }
    };
    let look = |peek: bool| server.post("/cache", &format!(r#"{{"action":"get","hash":"{hash}","peek":{peek}}}"#)).json();
    let readers = || look(true)["Readers"].as_array().map_or(0, Vec::len);

    // clients that wait for data which does not come, and then leave
    let mut waiting: Vec<_> = (0..3).map(|i| open((29 - i) * PIECE)).collect();
    for stream in &mut waiting {
        read_to(stream, &data[30 * PIECE - 100..]);
    }
    assert_eq!(readers(), 3);
    drop(waiting);
    wait_for("readers go with their clients", || readers() == 0);
    // asking for the torrent itself would keep it
    let listed = || server.post("/torrents", r#"{"action":"list"}"#).json()[0]["stat"].as_i64();
    // the page asks for the cache twice a second as long as it is open
    wait_for("a torrent nobody uses is closed, also when its cache is looked at", || {
        assert_eq!(readers(), 0);
        listed() == Some(5)
    });
    for _ in 0..10 {
        assert_eq!(readers(), 0);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(listed(), Some(5), "looking at the cache does not start a torrent");

    // other clients ask for the cache to start a torrent and to keep it while a player is paused
    look(false);
    wait_for("the torrent is started", || listed() != Some(5));
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(4) {
        look(false);
        assert_ne!(listed(), Some(5), "after {:?}", start.elapsed());
        std::thread::sleep(Duration::from_millis(200));
    }
    wait_for("it is closed when nobody asks any more", || listed() == Some(5));

    // playing a saved torrent starts it again; new settings end the stream
    let mut stream = open(29 * PIECE);
    read_to(&mut stream, &data[30 * PIECE - 100..]);
    assert_eq!(stat(&server, &hash), 3);
    let port = server.app.library.engine_port();
    let sets = server.post("/settings", r#"{"action":"get"}"#).json();
    let start = Instant::now();
    assert_eq!(server.post("/settings", &format!(r#"{{"action":"set","sets":{sets}}}"#)).status, 200);
    let mut rest = Vec::new();
    let _ = stream.read_to_end(&mut rest);
    assert!(rest.is_empty() && start.elapsed() < Duration::from_secs(5), "the stream goes on");
    assert_ne!(server.app.library.engine_port(), port, "the engine was started again");
    read_to(&mut open(29 * PIECE), &data[30 * PIECE - 100..]);
    server.stop();
}

#[test]
fn a_stop_is_not_held_up_by_streams() {
    let dir = tempfile::tempdir().unwrap();
    let (file, hash) = torrent("Film.mkv", &data(4));
    let watched = dir.path().join("watched");
    std::fs::create_dir(&watched).unwrap();
    std::fs::write(watched.join("a.torrent"), &file).unwrap();
    let args = ["torrserver", "--path", dir.path().to_str().unwrap(), "--ip", "127.0.0.1", "--port", "0", "--torrentsdir", watched.to_str().unwrap()];
    let server = TestServer::start_with(Args::parse_from(args));
    wait_for("the torrent works", || stat(&server, &hash) >= 0);
    let mut stream = TcpStream::connect(server.http()).unwrap();
    write!(stream, "GET /play/{hash}/1 HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    // panics if it takes more than 5 seconds
    server.stop();
}
