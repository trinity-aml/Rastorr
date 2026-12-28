//! Starts servers inside the test process and talks to them over real sockets.
#![allow(dead_code)] // every test file uses only a part of it

use clap::Parser;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use torrserver::app::App;
use torrserver::cli::Args;
use torrserver::startup;

pub struct TestServer {
    pub app: Arc<App>,
    runtime: Option<tokio::runtime::Runtime>,
    done: std::sync::mpsc::Receiver<()>,
}

impl TestServer {
    /// Starts a server on free ports of 127.0.0.1.
    pub fn start(dir: &Path, args: &[&str]) -> Self {
        let dir = dir.to_str().unwrap();
        let given = ["torrserver", "--path", dir, "--ip", "127.0.0.1", "--port", "0"];
        let mut args = Args::parse_from(given.iter().chain(args));
        if args.ssl {
            args.ssl_port = Some("0".to_owned());
        }
        Self::start_with(args)
    }

    pub fn start_with(mut args: Args) -> Self {
        args.offline = true;
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let guard = runtime.enter();
        let web_log = torrserver::logging::init(None, args.web_log_path.as_deref(), args.logging());
        let (app, server) = startup::start(args, web_log, Default::default()).unwrap();
        drop(guard);
        let running = Arc::clone(&app);
        let (finished, done) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            server.wait().await;
            running.shutdown().await;
            let _ = finished.send(());
        });
        Self { app, runtime: Some(runtime), done }
    }

    pub fn http(&self) -> SocketAddr {
        ([127, 0, 0, 1], self.app.ports.http).into()
    }

    pub fn https(&self) -> SocketAddr {
        ([127, 0, 0, 1], self.app.ports.https).into()
    }

    /// The media server, if the settings switch it on.
    #[cfg(feature = "dlna")]
    pub fn dlna(&self) -> Option<SocketAddr> {
        let address = || self.runtime.as_ref().unwrap().block_on(self.app.dlna.address());
        // it is started in the background
        (0..100).find_map(|_| {
            let address = address();
            if address.is_none() && self.app.store.sets().enable_dlna {
                std::thread::sleep(Duration::from_millis(50));
            }
            address
        })
    }

    #[cfg(not(feature = "dlna"))]
    pub fn dlna(&self) -> Option<SocketAddr> {
        None
    }

    pub fn get(&self, path: &str) -> Answer {
        request(self.http(), "GET", path, &[], b"")
    }

    pub fn post(&self, path: &str, body: &str) -> Answer {
        request(self.http(), "POST", path, &[], body.as_bytes())
    }

    /// Whether the server has finished by itself.
    pub fn stops_within(&self, limit: Duration) -> bool {
        self.done.recv_timeout(limit).is_ok()
    }

    pub fn stop(mut self) {
        self.app.stop.cancel();
        assert!(self.stops_within(Duration::from_secs(5)), "the server does not stop");
        self.runtime.take().unwrap().shutdown_timeout(Duration::from_secs(5));
    }
}

/// A path as it is written in settings: Windows knows both slashes, JSON does not like its own.
#[allow(dead_code)] // not every test program needs it
pub fn in_settings(path: &Path) -> String {
    let path = path.to_str().unwrap();
    if cfg!(windows) { path.replace('\\', "/") } else { path.to_owned() }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.app.stop.cancel();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    /// As sent, without `Date` and `Connection`, sorted. An answer in chunks looks like one with
    /// a known length
    pub headers: Vec<String>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().filter_map(|header| header.split_once(": ")).find(|(key, _)| *key == name).map(|(_, value)| value)
    }

    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap()
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

pub fn request(address: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
    let stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    exchange(stream, method, path, headers, body)
}

pub fn exchange(mut stream: impl Read + Write, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
    let mut head = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(name, _)| *name == "Host") {
        head += "Host: ts.local:8090\r\n";
    }
    for (name, value) in headers {
        head += &format!("{name}: {value}\r\n");
    }
    if method == "POST" || !body.is_empty() {
        head += &format!("Content-Length: {}\r\n", body.len());
    }
    stream.write_all(&[head.as_bytes(), b"\r\n", body].concat()).unwrap();
    let mut data = Vec::new();
    stream.read_to_end(&mut data).unwrap_or_else(|err| panic!("{method} {path}: {err}"));
    let end = data.windows(4).position(|bytes| bytes == b"\r\n\r\n").expect("no complete answer");
    let head = String::from_utf8(data[..end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let mut headers: Vec<String> =
        lines.filter(|line| !line.starts_with("Date:") && !line.starts_with("Connection:")).map(str::to_owned).collect();
    let mut body = data.split_off(end + 4);
    if let Some(at) = headers.iter().position(|header| header.eq_ignore_ascii_case("transfer-encoding: chunked")) {
        body = join_chunks(&body);
        headers[at] = format!("Content-Length: {}", body.len());
    }
    headers.sort();
    Answer { status, headers, body }
}

fn join_chunks(mut data: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let end = data.windows(2).position(|bytes| bytes == b"\r\n").expect("an incomplete answer");
        let size = usize::from_str_radix(std::str::from_utf8(&data[..end]).unwrap(), 16).unwrap();
        if size == 0 {
            return body;
        }
        body.extend_from_slice(&data[end + 2..][..size]);
        data = &data[end + 2 + size + 2..];
    }
}

/// The data of the torrent `Show` in `compat/torrents.py`.
pub fn show_data() -> Vec<u8> {
    use sha1::{Digest, Sha1};
    (0u32..).flat_map(|i| Sha1::digest(i.to_string())).take(7 << 16).collect()
}

/// Puts the data of a torrent with pieces of 64 KB into the cache on disk.
pub fn write_cache(cache: &Path, hash: &str, data: &[u8]) {
    let dir = cache.join(hash);
    std::fs::create_dir_all(&dir).unwrap();
    for (i, piece) in data.chunks(1 << 16).enumerate() {
        std::fs::write(dir.join(i.to_string()), piece).unwrap();
    }
}
