//! What the recorded answers cannot cover: HTTPS, certificates, shutdown, logs, the API
//! description, and files shared with the Go server.

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use clap::Parser;
use common::{Answer, TestServer, exchange, request};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use torrserver::cli::Args;
use torrserver::security::crypto_provider;

/// A client that trusts only `certificate`, for the host name `localhost`.
fn tls_client(address: SocketAddr, certificate: &str, alpn: &[&[u8]]) -> std::io::Result<StreamOwned<ClientConnection, TcpStream>> {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(certificate.as_bytes()) {
        roots.add(certificate.unwrap()).unwrap();
    }
    let mut config = ClientConfig::builder_with_provider(Arc::new(crypto_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|name| name.to_vec()).collect();
    let mut connection = ClientConnection::new(Arc::new(config), ServerName::try_from("localhost").unwrap()).unwrap();
    let mut stream = TcpStream::connect(address)?;
    connection.complete_io(&mut stream)?;
    Ok(StreamOwned::new(connection, stream))
}

fn get_https(address: SocketAddr, certificate: &str, path: &str) -> Answer {
    exchange(tls_client(address, certificate, &[]).unwrap(), "GET", path, &[], b"")
}

fn new_pair() -> (String, String) {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap().self_signed(&key).unwrap();
    (cert.pem(), key.serialize_pem())
}

#[test]
fn https_with_the_self_signed_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &["--ssl"]);
    let status = server.get("/ssl/status").json();
    assert_eq!((&status["enabled"], &status["cert"]["source"]), (&true.into(), &"self-signed".into()));
    assert_eq!(status["port"], server.https().port().to_string());

    let answer = server.get("/ssl/cert");
    assert_eq!(answer.header("Content-Type"), Some("application/x-x509-ca-cert"));
    assert_eq!(answer.header("Content-Disposition"), Some("attachment; filename=\"rastorr.crt\""));
    let certificate = answer.text().to_owned();
    assert_eq!(get_https(server.https(), &certificate, "/echo").text(), torrserver::VERSION);
    let other = new_pair().0;
    assert!(tls_client(server.https(), &other, &[]).is_err(), "the check itself works");

    let stream = tls_client(server.https(), &certificate, &[b"h2", b"http/1.1"]).unwrap();
    assert_eq!(stream.conn.alpn_protocol(), Some(&b"h2"[..]));
}

#[test]
fn the_certificate_is_replaced_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &["--ssl"]);
    let own = server.get("/ssl/cert").text().to_owned();
    let (cert, key) = new_pair();
    let form = |cert: &str, key: &str| {
        let part = |name: &str, data: &str| {
            format!("--XX\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{name}.pem\"\r\n\r\n{data}\r\n")
        };
        let body = format!("{}{}--XX--\r\n", part("cert", cert), part("key", key));
        let headers = [("Content-Type", "multipart/form-data; boundary=XX")];
        request(server.http(), "POST", "/ssl/upload", &headers, body.as_bytes())
    };

    let refused = form(&cert, &new_pair().1);
    assert_eq!(refused.status, 400);
    assert!(refused.text().contains("don't form a valid pair"), "{}", refused.text());
    assert_eq!(form(&cert, "").text(), r#"{"error":"both a certificate and a private key are required"}"#);
    assert_eq!(get_https(server.https(), &own, "/echo").status, 200);

    let status = form(&cert, &key);
    assert_eq!((status.status, &status.json()["cert"]["source"]), (200, &"uploaded".into()));
    assert_eq!(get_https(server.https(), &cert, "/echo").status, 200);
    assert!(tls_client(server.https(), &own, &[]).is_err());
    assert_eq!(server.post("/ssl/regenerate", "").status, 409);

    // files of the user, holding certificate and key together
    let combined = dir.path().join("both.pem");
    let (cert, key) = new_pair();
    std::fs::write(&combined, format!("{key}{cert}")).unwrap();
    let body = serde_json::json!({"cert": combined, "key": combined}).to_string();
    assert_eq!(server.post("/ssl/paths", &body).json()["cert"]["source"], "user");
    assert_eq!(get_https(server.https(), &cert, "/echo").status, 200);
    assert!(!server.get("/ssl/cert").text().contains("PRIVATE KEY"));
    assert_eq!(server.post("/ssl/paths", r#"{"cert":"/nope","key":"/nope"}"#).status, 400);
    assert_eq!(server.post("/ssl/paths", "{}").text(), r#"{"error":"cert and key paths are required"}"#);

    assert_eq!(server.post("/ssl/selfsigned", "").status, 200);
    assert_eq!(get_https(server.https(), &own, "/echo").status, 200, "the first certificate is used again");
    assert_eq!(server.post("/ssl/regenerate", "").status, 200);
    assert!(tls_client(server.https(), &own, &[]).is_err());
}

#[test]
fn certificates_in_read_only_mode() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &["--ssl", "--rdb"]);
    let status = server.get("/ssl/status").json();
    assert_eq!((&status["cert"]["source"], &status["read_only"]), (&"self-signed".into(), &true.into()));
    let certificate = server.get("/ssl/cert").text().to_owned();
    assert_eq!(get_https(server.https(), &certificate, "/echo").status, 200);
    assert_eq!(server.post("/ssl/regenerate", "").status, 403);
    drop(server);

    // files given by flags are followed although the settings do not name them
    let (cert_path, key_path) = (dir.path().join("my.crt"), dir.path().join("my.key"));
    let write = || {
        let (cert, key) = new_pair();
        std::fs::write(&key_path, key).unwrap();
        std::fs::write(&cert_path, &cert).unwrap();
        cert
    };
    let old = write();
    let flags = ["--ssl", "--rdb", "--sslcert", cert_path.to_str().unwrap(), "--sslkey", key_path.to_str().unwrap()];
    let server = TestServer::start(dir.path(), &flags);
    assert_eq!(server.get("/ssl/status").json()["cert_from_flags"], true);
    assert_eq!(get_https(server.https(), &old, "/echo").status, 200);
    let new = write();
    let deadline = Instant::now() + Duration::from_secs(8);
    while tls_client(server.https(), &new, &[]).is_err() {
        assert!(Instant::now() < deadline, "the renewed certificate is not used");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The certificate can be repaired later, and players in the home network do not need it.
#[test]
fn a_broken_certificate_leaves_http() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = (dir.path().join("c.pem"), dir.path().join("k.pem"));
    std::fs::write(&cert, new_pair().0).unwrap();
    std::fs::write(&key, new_pair().1).unwrap();
    let flags = ["--ssl", "--force-https", "--sslcert", cert.to_str().unwrap(), "--sslkey", key.to_str().unwrap()];
    let server = TestServer::start(dir.path(), &flags);
    assert_eq!(server.get("/echo").status, 200);
    let status = server.get("/ssl/status").json();
    assert_eq!((&status["enabled"], &status["http_enabled"]), (&false.into(), &true.into()));
    server.stop();

    // but whoever wants no HTTP does not get it
    let args = ["torrserver", "--path", dir.path().to_str().unwrap(), "-p", "0", "--sslport", "0", "--https-only"];
    let error = torrserver::startup::start(Args::parse_from(args.iter().chain(&flags[..1]).chain(&flags[2..])), None, Default::default()).err().unwrap();
    assert!(format!("{error:#}").starts_with("Cannot start HTTPS (fix"), "{error:#}");
}

#[test]
fn https_modes() {
    let start = |args: &[&str]| {
        let dir = tempfile::tempdir().unwrap();
        (TestServer::start(dir.path(), args), dir)
    };
    let (server, _dir) = start(&["--ssl", "--https-only"]);
    let certificate = std::fs::read_to_string(&server.app.store.sets().ssl_cert).unwrap();
    let status = get_https(server.https(), &certificate, "/ssl/status").json();
    assert_eq!((&status["http_enabled"], &status["force_https"]), (&false.into(), &false.into()));
    assert!(TcpStream::connect(server.http()).is_err());
    // the server's own requests still work
    let internal = ([127, 0, 0, 1], server.app.ports.internal.unwrap()).into();
    assert_eq!(request(internal, "GET", "/echo", &[], b"").status, 200);

    let (server, _dir) = start(&["--ssl", "--force-https", "--http-media"]);
    assert_eq!(server.get("/echo").status, 307);
    // media passes the redirect; streaming itself is not there yet
    assert_ne!(server.get("/stream/a.mkv").status, 307);
    assert_ne!(server.get("/play/a/1").status, 307);
}

#[test]
fn silent_and_broken_clients_do_not_block_others() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &["--ssl"]);
    let _silent = [TcpStream::connect(server.https()).unwrap(), TcpStream::connect(server.http()).unwrap()];
    let mut broken = TcpStream::connect(server.https()).unwrap();
    broken.write_all(b"\x16garbage that is no handshake").unwrap();
    let mut answer = Vec::new();
    let _ = broken.read_to_end(&mut answer);
    assert!(!answer.starts_with(b"HTTP"));
    let certificate = server.get("/ssl/cert").text().to_owned();
    assert_eq!(get_https(server.https(), &certificate, "/echo").status, 200);
}

#[test]
fn shutdown_answers_first_and_then_stops() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let _idle = TcpStream::connect(server.http()).unwrap();
    let started = Instant::now();
    assert_eq!(server.get("/shutdown").status, 200);
    assert!(server.stops_within(Duration::from_secs(5)));
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    assert!(TcpStream::connect(server.http()).is_err());
    drop(server);

    let server = TestServer::start(dir.path(), &["--rdb"]);
    assert_eq!(server.get("/shutdown").status, 403);
    assert_eq!(server.get("/shutdown/update").status, 200);
    assert!(server.stops_within(Duration::from_secs(5)));
    drop(server);

    let server = TestServer::start(dir.path(), &["--disable-shutdown"]);
    assert_eq!(server.get("/runtime/status").json()["shutdown_enabled"], false);
    for path in ["/shutdown", "/shutdown/", "/shutdown/update"] {
        assert_eq!(server.get(path).status, 404);
    }
}

#[test]
fn accounts_are_changed_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accs.db");
    let server = TestServer::start(dir.path(), &["--httpauth"]);
    let status = |account: &str| {
        let header = format!("Basic {}", BASE64.encode(account));
        request(server.http(), "GET", "/tmdb/settings", &[("Authorization", &header)], b"").status
    };
    let becomes = |account: &str, want: u16| {
        let started = Instant::now();
        while status(account) != want {
            assert!(started.elapsed() < Duration::from_secs(10), "{account} does not get {want}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    assert_eq!(status("User:Pass"), 401);
    std::fs::write(&path, r#"{"User":"Pass"}"#).unwrap();
    becomes("User:Pass", 200);
    std::fs::write(&path, r#"{"User":"Pass","Guest":"12345"}"#).unwrap();
    becomes("Guest:12345", 200);
    std::fs::write(&path, r#"{"Guest":"12345"}"#).unwrap();
    becomes("User:Pass", 401);
    assert_eq!(status("Guest:12345"), 200);
}

#[test]
fn accounts_apply_on_every_port() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("accs.db"), r#"{"User":"Pass"}"#).unwrap();
    let server = TestServer::start(dir.path(), &["--httpauth", "--ssl"]);
    let certificate = std::fs::read_to_string(&server.app.store.sets().ssl_cert).unwrap();
    let internal = ([127, 0, 0, 1], server.app.ports.internal.unwrap()).into();
    assert_eq!(get_https(server.https(), &certificate, "/tmdb/settings").status, 401);
    for address in [server.http(), internal] {
        assert_eq!(request(address, "GET", "/tmdb/settings", &[], b"").status, 401);
        let account = [("Authorization", "Basic VXNlcjpQYXNz")];
        assert_eq!(request(address, "GET", "/tmdb/settings", &account, b"").status, 200);
    }
}

#[test]
fn every_documented_address_exists() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let doc = server.get("/swagger/doc.json").json();
    let paths = doc["paths"].as_object().unwrap();
    assert!(paths.len() >= 15);
    for (path, methods) in paths {
        for method in methods.as_object().unwrap().keys().filter(|_| path != "/shutdown") {
            let answer = request(server.http(), &method.to_uppercase(), path, &[], b"");
            assert_ne!(answer.text(), "404 page not found", "{method} {path}");
        }
    }
    let page = server.get("/swagger/index.html");
    assert_eq!((page.status, page.header("Content-Type")), (200, Some("text/html")));
    assert!(server.get("/swagger/swagger-initializer.js").text().contains("doc.json"));
    assert_eq!(server.get("/swagger/").header("Location"), Some("/swagger/index.html"));
}

#[test]
fn the_web_ui_is_compressed_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let answer = request(server.http(), "GET", "/", &[("Accept-Encoding", "gzip")], b"");
    assert_eq!(answer.header("Content-Encoding"), Some("gzip"));
    assert_eq!(request(server.http(), "GET", "/echo", &[("Accept-Encoding", "gzip")], b"").header("Content-Encoding"), None);
}

#[test]
fn access_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("web.log");
    let args = ["x", "--path", dir.path().to_str().unwrap(), "-i", "127.0.0.1", "-p", "0", "-w", path.to_str().unwrap()];
    let server = TestServer::start_with(Args::parse_from(args));
    server.post("/viewed", r#"{"action":"list"}"#);
    request(server.http(), "GET", "/echo?a=1", &[("Referer", "https://lampa.land/")], b"");
    server.stop();
    let log = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = log.lines().map(|line| &line[21..]).collect();
    assert_eq!(
        lines,
        [
            r#"200 |    127.0.0.1 | POST    "/viewed" {"action":"list"}"#,
            "Block referer: lampa.land",
            r#"403 |    127.0.0.1 | GET     "/echo?a=1" "#,
        ]
    );
}

#[test]
fn the_log_can_be_read_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let hash = "08ada5a7a6183aae1e09d831df6748d566095a10";
    let added = format!(r#"{{"action":"add","link":"magnet:?xt=urn:btih:{hash}&tr=http%3A%2F%2F127.0.0.1%3A1%2FSECRET"}}"#);
    assert_eq!(server.post("/torrents", &added).status, 200);
    let logs = server.get(&format!("/logs?level=info&sub=web&q=ADD+torrent+magnet:%3Fxt%3Durn:btih:{hash}")).json();
    let entry = &logs["entries"][0];
    assert_eq!((&logs["capacity"], &logs["format"], &entry["level"], &entry["sub"]), (&500.into(), &"text".into(), &"info".into(), &"web".into()));
    assert!(entry["line"].as_str().unwrap().ends_with(entry["msg"].as_str().unwrap()), "{entry}");
    assert!(logs["subsystems"].as_array().unwrap().contains(&"web".into()));
    let all = server.get("/logs/download");
    assert_eq!(all.header("Content-Disposition"), Some("attachment; filename=\"rastorr.log\""));
    assert!(all.text().contains(hash) && !all.text().contains("SECRET"), "{}", all.text());

    for (path, text) in [("level=loud", "level must be debug, info, warn, error or none"), ("limit=0", "limit must be a positive integer")] {
        let answer = server.get(&format!("/logs?{path}"));
        assert_eq!((answer.status, &answer.json()["error"]), (400, &text.into()));
    }
    assert_eq!(server.post("/logs/level", r#"{"level":"DEBUG"}"#).text(), r#"{"level":"debug"}"#);
    assert_eq!(server.get("/logs?limit=1").json()["level"], "debug");
    assert_eq!(server.post("/logs/level", r#"{"level":"info"}"#).status, 200);
    assert_eq!(server.post("/logs/level", "{}").status, 400);
    drop(server);

    // the whole file if there is one
    let file = dir.path().join("server.log");
    std::fs::write(&file, "from the file\n").unwrap();
    let server = TestServer::start(dir.path(), &["--rdb", "--httpauth", "-l", file.to_str().unwrap()]);
    assert_eq!(server.get("/logs").status, 401);
    assert_eq!(server.get("/logs/download").status, 401);
    drop(server);
    let server = TestServer::start(dir.path(), &["--rdb", "-l", file.to_str().unwrap()]);
    assert_eq!(server.get("/logs/download").text(), "from the file\n");
    assert_eq!(server.post("/logs/level", r#"{"level":"debug"}"#).status, 403);
}

#[test]
fn a_taken_port_is_reported() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let dir = tempfile::tempdir().unwrap();
    let start = |args: &[&str]| {
        let base = ["x", "--path", dir.path().to_str().unwrap(), "-i", "127.0.0.1"];
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        torrserver::startup::start(Args::parse_from(base.iter().chain(args)), None, Default::default()).err().unwrap().to_string()
    };
    assert!(start(&["-p", &port]).starts_with(&format!("cannot bind HTTP port {port}: listen tcp 127.0.0.1:{port}:")));
    assert_eq!(
        start(&["-p", "0", "--ssl", "--sslport", &port]),
        format!("port {port} already in use! Please set different ssl port for HTTPS")
    );
    assert_eq!(start(&["--force-https"]), "--force-https requires --ssl");
}

#[test]
fn the_choice_of_storage_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let is_in_json = || std::fs::read_to_string(dir.path().join("settings.json")).is_ok_and(|text| text.contains("BitTorr"));
    let storage = |server: &TestServer| server.get("/storage/settings").json()["settings"].clone();
    let get = |server: &TestServer| server.post("/settings", r#"{"action":"get"}"#).json();
    let set = |server: &TestServer, sets: &serde_json::Value| {
        let body = serde_json::json!({"action": "set", "sets": sets}).to_string();
        assert_eq!(server.post("/settings", &body).status, 200);
    };

    let server = TestServer::start(dir.path(), &[]);
    let mut sets = get(&server);
    assert_eq!((storage(&server), is_in_json()), ("json".into(), true));
    // the web page saves the storage, and then all settings with the same choice
    assert_eq!(server.post("/storage/settings", r#"{"settings":"bbolt","viewed":"bbolt"}"#).status, 200);
    sets["StoreSettingsInJson"] = false.into();
    sets["FriendlyName"] = "TV".into();
    set(&server, &sets);
    server.stop();
    let server = TestServer::start(dir.path(), &[]);
    assert_eq!((storage(&server), is_in_json()), ("bbolt".into(), false));
    assert_eq!(get(&server)["FriendlyName"], "TV");
    // or it saves only all settings
    sets["StoreSettingsInJson"] = true.into();
    set(&server, &sets);
    server.stop();
    let server = TestServer::start(dir.path(), &[]);
    assert_eq!((storage(&server), is_in_json()), ("json".into(), true));
    assert_eq!(get(&server)["FriendlyName"], "TV");
    // or only the storage
    assert_eq!(server.post("/storage/settings", r#"{"settings":"bbolt"}"#).status, 200);
    server.stop();
    let server = TestServer::start(dir.path(), &[]);
    assert_eq!((storage(&server), is_in_json()), ("bbolt".into(), false));
    assert_eq!(get(&server)["FriendlyName"], "TV");
    server.stop();
}

#[test]
fn mcp_refuses_huge_requests() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let headers = [("Host", "localhost"), ("Content-Type", "application/json"), ("Accept", "application/json, text/event-stream")];
    let answer = request(server.http(), "POST", "/mcp", &headers, &vec![b' '; (4 << 20) + 1]);
    assert_eq!((answer.status, answer.text()), (413, "request body exceeds 4194304 bytes\n"));
}

#[test]
fn an_mcp_subscription_stays_open_until_the_server_stops() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"subscriptions/listen","params":{"notifications":{"toolsListChanged":true},
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
    let mut stream = TcpStream::connect(server.http()).unwrap();
    let head = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
         Mcp-Protocol-Version: 2026-07-28\r\nMcp-Method: subscriptions/listen\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all((head + body).as_bytes()).unwrap();
    stream.set_read_timeout(Some(Duration::from_millis(700))).unwrap();
    let mut data = Vec::new();
    let err = stream.read_to_end(&mut data).unwrap_err();
    assert!(matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut), "{err}");
    let text = String::from_utf8(data).unwrap();
    assert!(text.starts_with("HTTP/1.1 200 OK") && text.contains("toolsListChanged"), "{text}");
    server.stop();
}

/// They take up memory until the lock ends.
#[test]
#[cfg(feature = "webdav")]
fn webdav_refuses_long_requests() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &["--webdav"]);
    let lock = |owner: &str| {
        let body = format!(
            "<D:lockinfo xmlns:D='DAV:'><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype><D:owner>{owner}</D:owner></D:lockinfo>"
        );
        request(server.http(), "LOCK", "/dav/", &[], body.as_bytes()).status
    };
    assert_eq!([lock(&"x".repeat(100_000)), lock(&"x".repeat(5000)), lock("me")], [413, 413, 200]);
}

/// Neither a torrent nobody has nor data that does not come may block a listing.
#[test]
#[cfg(feature = "webdav")]
fn webdav_lists_torrents_without_peers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), r#"{"BitTorr":{"TorrentDisconnectTimeout":1,"CacheSize":67108864}}"#).unwrap();
    let server = TestServer::start(dir.path(), &["--webdav"]);
    let list = |path: &str, depth: &str| request(server.http(), "PROPFIND", path, &[("Depth", depth)], b"");
    let magnet = format!(r#"{{"action":"add","link":"magnet:?xt=urn:btih:{}&dn=Nobody","save_to_db":true}}"#, "c".repeat(40));
    assert_eq!(server.post("/torrents", &magnet).status, 200);
    let started = Instant::now();
    let answer = list("/dav", "infinity");
    assert_eq!(answer.status, 207);
    let hrefs: Vec<&str> = answer.text().split("<D:href>").skip(1).map(|rest| rest.split("</D:href>").next().unwrap()).collect();
    assert_eq!(hrefs[..2], ["/dav/", "/dav/other/"]);
    assert_eq!(hrefs.len(), 3, "{hrefs:?}");
    assert_eq!(list(&format!("{}x", hrefs[2]), "0").status, 404);
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());

    let torrent = format!("d4:infod6:lengthi5e4:name5:a.zzz12:piece lengthi16384e6:pieces20:{}ee", "A".repeat(20));
    let form = format!(
        "--X\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nNo data\r\n\
         --X\r\nContent-Disposition: form-data; name=\"file\"; filename=\"t.torrent\"\r\n\r\n{torrent}\r\n--X--\r\n"
    );
    let headers = [("Content-Type", "multipart/form-data; boundary=X")];
    assert_eq!(request(server.http(), "POST", "/torrent/upload", &headers, form.as_bytes()).status, 200);
    let started = Instant::now();
    let answer = list("/dav/other/No%20data", "1");
    let file = answer.text().split("<D:response>").nth(2).unwrap();
    assert!(file.contains("/dav/other/No%20data/a.zzz</D:href>") && file.contains("<D:getcontentlength>5<"), "{file}");
    assert!(file.contains("<D:getcontenttype>application/octet-stream<"), "{file}");
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
}

#[test]
fn the_common_playlist_is_searched_like_the_list_of_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let magnet = format!(r#"{{"action":"add","link":"magnet:?xt=urn:btih:{}&dn=Nobody","title":"Никто","save_to_db":true}}"#, "c".repeat(40));
    assert_eq!(server.post("/torrents", &magnet).status, 200);
    let searches = [("", 1), ("?search=nobody", 1), ("?search=%D0%BD%D0%B8%D0%BA", 1), ("?search=other", 0), ("?category=tv&search=nobody", 0)];
    for (query, count) in searches {
        let list = server.get(&format!("/playlistall/all.m3u{query}"));
        assert_eq!(list.text().matches("#EXTINF").count(), count, "{query}");
    }
}

/// The table of the Go test `TestGetLinkFollowsHTTPSMode`.
#[test]
#[cfg(feature = "dlna")]
fn the_media_server_links_to_a_port_players_can_use() {
    for (args, scheme) in [
        (&[][..], "http"),
        (&["--ssl"], "http"),
        (&["--ssl", "--force-https", "--http-media"], "http"),
        (&["--ssl", "--force-https"], "https"),
        (&["--ssl", "--https-only"], "https"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), r#"{"BitTorr":{"EnableDLNA":true,"FriendlyName":"TV"}}"#).unwrap();
        let server = TestServer::start(dir.path(), args);
        let port = if scheme == "http" { server.http() } else { server.https() }.port();
        let answer = request(server.dlna().unwrap(), "GET", "/", &[("Host", "192.168.1.10:9080")], b"");
        assert_eq!(answer.header("Location"), Some(&*format!("{scheme}://192.168.1.10:{port}/")), "{args:?}");
    }
}

#[test]
#[cfg(feature = "dlna")]
fn the_media_server_follows_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), r#"{"BitTorr":{"EnableDLNA":true,"FriendlyName":"One"}}"#).unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let address = server.dlna().unwrap();
    let name = |address| {
        let answer = request(address, "GET", "/rootDesc.xml", &[], b"");
        answer.text().split_once("<friendlyName>").unwrap().1.split_once('<').unwrap().0.to_owned()
    };
    assert_eq!(name(address), "One");
    let change = |key: &str, value: serde_json::Value| {
        let mut sets = server.post("/settings", r#"{"action":"get"}"#).json();
        sets[key] = value;
        assert_eq!(server.post("/settings", &serde_json::json!({ "action": "set", "sets": sets }).to_string()).status, 200);
    };
    change("FriendlyName", "Two".into());
    wait_for(|| server.dlna().is_some_and(|address| TcpStream::connect(address).is_ok() && name(address) == "Two"));
    change("EnableDLNA", false.into());
    wait_for(|| server.dlna().is_none());
}

#[test]
#[cfg(feature = "dlna")]
fn the_media_server_obeys_the_access_lists() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), r#"{"BitTorr":{"EnableDLNA":true}}"#).unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let address = server.dlna().unwrap();
    let ask = |body: &str| request(address, "POST", "/ctl", &[], body.as_bytes()).status;
    assert_eq!((ask(""), ask(&" ".repeat(100_000))), (400, 413));
    assert_eq!(request(address, "GET", "/rootDesc.xml", &[], b"").status, 200);
    assert_eq!(request(address, "GET", "/rootDesc.xml", &[("Referer", "http://lampa.land/")], b"").status, 403);
    assert_eq!(server.post("/waf", r#"{"whitelist":"","blacklist":"127.0.0.1","referers":""}"#).status, 200);
    assert_eq!((server.get("/echo").status, ask(""), request(address, "GET", "/rootDesc.xml", &[], b"").status), (403, 403, 403));
}

/// <https://kb.cert.org/vuls/id/339275>
#[test]
#[cfg(feature = "dlna")]
fn the_media_server_sends_events_only_to_who_asked() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), r#"{"BitTorr":{"EnableDLNA":true}}"#).unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let [player, stranger] = [(); 2].map(|()| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
    let port = |listener: &std::net::TcpListener| listener.local_addr().unwrap().port();
    let callback = format!("<http://localhost:{}/><http://127.0.0.1:{}/a?b>", port(&stranger), port(&player));
    let answer = request(server.dlna().unwrap(), "SUBSCRIBE", "/evt/ContentDirectory", &[("CALLBACK", &callback), ("NT", "upnp:event")], b"");
    assert_eq!((answer.status, answer.header("Timeout")), (200, Some("Second-1800")));
    let mut start = [0; 21];
    player.accept().unwrap().0.read_exact(&mut start).unwrap();
    assert_eq!(&start, b"NOTIFY /a?b HTTP/1.1\r");
    std::thread::sleep(Duration::from_millis(200));
    stranger.set_nonblocking(true).unwrap();
    assert!(stranger.accept().is_err());
}

#[cfg(feature = "dlna")]
fn wait_for(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(15), "it does not happen");
        std::thread::sleep(Duration::from_millis(50));
    }
}
