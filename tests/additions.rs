//! What the recorded Go server does not have: JacRed, more of Torznab, streams of unknown
//! torrents without an account, the state of the server, lists of saved torrents.

mod common;

use common::{TestServer, request, show_data, write_cache};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use torrserver::config::TorrentRecord;
use torrserver::engine::metainfo::Spec;

const HASH: &str = "28396299131f8250d7d48f7b971a840b658da769";
const UNKNOWN: &str = "cccccccccccccccccccccccccccccccccccccccc";

/// Answers every request with the text that belongs to the start of its path. Returns the port
/// and the paths that were asked for.
fn start_site(pages: Vec<(&'static str, &'static str)>) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (port, asked) = (listener.local_addr().unwrap().port(), Arc::new(Mutex::new(Vec::new())));
    let paths = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                stream.read_line(&mut head).unwrap();
            }
            let path = head.split(' ').nth(1).unwrap().to_owned();
            let page = pages.iter().find(|(start, _)| path.starts_with(start));
            let (status, text) = page.map_or(("404 Not Found", ""), |(_, text)| ("200 OK", text));
            paths.lock().unwrap().push(path);
            let answer = format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}", text.len());
            stream.get_mut().write_all(answer.as_bytes()).unwrap();
        }
    });
    (port, asked)
}

fn write_settings(dir: &Path, mut sets: Value) {
    // otherwise a second start would use what the first has moved to `config.db`
    sets["StoreSettingsInJson"] = json!(true);
    std::fs::write(dir.join("settings.json"), json!({"BitTorr": sets}).to_string()).unwrap();
}

/// A server that has the torrent `Show` of `compat/torrents.py` with all its data.
fn start_with_show(dir: &Path, args: &[&str], more: &[(&str, Value)]) -> TestServer {
    let cache = dir.join("cache");
    let mut sets = json!({"CacheSize": 67108864, "PreloadCache": 50, "UseDisk": true, "TorrentsSavePath": cache, "TorrentDisconnectTimeout": 30});
    more.iter().for_each(|(name, value)| sets[*name] = value.clone());
    write_settings(dir, sets);
    let torrent = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/compat/show.torrent"));
    let server = TestServer::start(dir, args);
    // the cache of torrents that are not saved is deleted at the start
    std::thread::sleep(Duration::from_secs(1));
    write_cache(&cache, HASH, &show_data());
    let head = "--X\r\nContent-Disposition: form-data; name=\"save\"\r\n\r\n1\r\n--X\r\nContent-Disposition: form-data; name=\"f\"; filename=\"f\"\r\n\r\n";
    let form = [head.as_bytes(), &std::fs::read(torrent).unwrap(), b"\r\n--X--\r\n"].concat();
    let headers = [("Content-Type", "multipart/form-data; boundary=X"), ("Authorization", "Basic dTpw")];
    assert_eq!(request(server.http(), "POST", "/torrent/upload", &headers, &form).status, 200);
    // it is saved in the background, and some tests stop the server at once
    let start = Instant::now();
    while server.app.store.torrents().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10), "the torrent is not saved");
        std::thread::sleep(Duration::from_millis(10));
    }
    server
}

#[test]
fn jacred_is_searched() {
    let found = r#"[{"tracker":"rutor","url":"http://t/1","title":"Film / Кино","size":2147483648,"createTime":"2024-05-06 07:08:09","sid":5,"pir":"2",
        "magnet":"magnet:?xt=urn:btih:28396299131F8250D7D48F7B971A840B658DA769&tr=x","name":"Кино","originalname":"Film","relased":2024},{"title":"no link"}]"#;
    let (port, asked) = start_site(vec![("/api/v1.0/torrents", found), ("/other/", "<html>")]);
    let dir = tempfile::tempdir().unwrap();
    let url = format!("127.0.0.1:{port}");
    write_settings(dir.path(), json!({"EnableJacRedSearch": true, "JacRedUrl": url, "JacRedKey": "k&"}));
    std::fs::write(dir.path().join("accs.db"), r#"{"u":"p"}"#).unwrap();
    let server = TestServer::start(dir.path(), &["--httpauth", "--searchwa"]);
    let answer = server.get("/jacred/search/x?query=a%20b");
    let result = &answer.json()[0];
    assert_eq!((&result["Title"], &result["Size"], &result["Hash"]), (&json!("Film / Кино"), &json!("2.0 GiB"), &json!(HASH)));
    assert_eq!((&result["Seed"], &result["Peer"], &result["CreateDate"]), (&json!(5), &json!(2), &json!("2024-05-06T07:08:09Z")));
    assert_eq!(answer.json().as_array().unwrap().len(), 1);
    assert_eq!(*asked.lock().unwrap(), ["/api/v1.0/torrents?apikey=k%26&search=a+b"]);

    let test = |body: Value| request(server.http(), "POST", "/jacred/test", &[("Authorization", "Basic dTpw")], body.to_string().as_bytes()).json();
    assert_eq!(test(json!({"host": url})), json!({"success": true}));
    assert_eq!(test(json!({"host": ""})), json!({"success": false, "error": "empty host"}));
    let other = test(json!({"host": format!("http://{url}/other")}));
    assert_eq!(other, json!({"success": false, "error": "unexpected response (not a JacRed search endpoint)"}));
    assert_eq!(server.post("/jacred/test", "{}").status, 401);
    server.stop();

    write_settings(dir.path(), json!({"EnableJacRedSearch": false, "JacRedUrl": url}));
    let server = TestServer::start(dir.path(), &["--searchwa"]);
    let answer = server.get("/jacred/search/?query=a");
    assert_eq!((answer.status, answer.text()), (400, "[]"));
}

#[test]
fn the_state_of_the_rutor_list_is_told() {
    let dir = tempfile::tempdir().unwrap();
    write_settings(dir.path(), json!({"EnableRutorSearch": true, "RutorListURL": "127.0.0.1:1//list/"}));
    std::fs::write(dir.path().join("accs.db"), r#"{"u":"p"}"#).unwrap();
    let server = TestServer::start(dir.path(), &["--httpauth", "--searchwa"]);
    let start = Instant::now();
    let status = loop {
        let status = server.get("/rutor/status").json();
        if status["loading"] == json!(false) {
            break status;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{status}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let known = json!([status["enabled"], status["torrents"], status["complete"], status["updated"]]);
    assert_eq!(known, json!([true, 0, false, null]));
    assert_ne!(status["error"], json!(""));
    let sets = |action: Value| request(server.http(), "POST", "/settings", &[("Authorization", "Basic dTpw")], action.to_string().as_bytes());
    // it stays as it was typed
    assert_eq!(sets(json!({"action": "get"})).json()["RutorListURL"], json!("127.0.0.1:1//list/"));
    assert_eq!(sets(json!({"action": "set", "sets": {"EnableRutorSearch": false}})).status, 200);
    let status = server.get("/rutor/status").json();
    assert_eq!(status, json!({"enabled": false, "loading": false, "torrents": 0, "complete": false, "updated": null, "fallback": false, "error": ""}));
    server.stop();
    let server = TestServer::start(dir.path(), &["--httpauth"]);
    assert_eq!(server.get("/rutor/status").status, 401);
}

#[test]
fn torznab_indexers_tell_what_they_can() {
    let caps = r#"<caps><limits max="100" default="50"/><categories><category id="2000" name="Movies"><subcat id="2040" name="HD"/></category></categories></caps>"#;
    let pages = vec![("/a/api?t=caps", caps), ("/a/api?apikey=k&t=caps", caps), ("/a/api", "<rss><channel><item><title>T</title></item></channel></rss>")];
    let (port, asked) = start_site(pages);
    let dir = tempfile::tempdir().unwrap();
    let indexer = |path: &str, key: &str, name: &str| json!({"Host": format!("http://127.0.0.1:{port}/{path}"), "Key": key, "Name": name, "CatType": "default"});
    write_settings(dir.path(), json!({"EnableTorznabSearch": true, "TorznabUrls": [indexer("a", "k", ""), indexer("a", "", "x"), indexer("b", "k", "x")]}));
    let server = TestServer::start(dir.path(), &[]);
    let answer = server.get("/torznab/caps?index=0");
    let want = json!({"limits": {"max": 100, "default": 50}, "categories": [{"id": "2000", "name": "Movies", "subcategories": [{"id": "2040", "name": "HD"}]}]});
    assert_eq!((answer.status, answer.json()), (200, want), "{:?}", asked.lock().unwrap());
    for (query, status, error) in [
        ("", 400, "index required"),
        ("?index=x", 400, "invalid index"),
        ("?index=-1", 400, "invalid index"),
        ("?index=3", 400, "invalid index"),
        ("?index=1", 400, "indexer not configured"),
    ] {
        let answer = server.get(&format!("/torznab/caps{query}"));
        assert_eq!((answer.status, answer.json()), (status, json!({"error": error})), "{query}");
    }
    assert_eq!(server.get("/torznab/caps?index=2").status, 500);

    asked.lock().unwrap().clear();
    // the name of the indexer is missing, so its host says where a result comes from
    assert_eq!(server.get("/torznab/search/?query=q&index=0&cat=&offset=20&limit=999").json()[0]["Tracker"], format!("127.0.0.1:{port}"));
    server.get("/torznab/search/?query=q&index=0&cat=7&limit=x");
    server.get("/torznab/search/?query=q&cat=7&offset=20&limit=5");
    let asked = asked.lock().unwrap().iter().filter(|path| path.starts_with("/a/")).cloned().collect::<Vec<_>>();
    let parameters = ["limit=250&offset=20&q=q&t=search", "cat=7&limit=100&q=q&t=search", "cat=7&limit=5&q=q&t=search"];
    assert_eq!(asked, parameters.map(|text| format!("/a/api?apikey=k&{text}")));
}

#[test]
fn strangers_stream_unknown_torrents_if_allowed() {
    for is_allowed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("accs.db"), r#"{"u":"p"}"#).unwrap();
        let server = start_with_show(dir.path(), if is_allowed { &["--httpauth", "--streamwa"] } else { &["--httpauth"] }, &[]);
        // forgets the torrent, but not its data
        let post = |body: Value| request(server.http(), "POST", "/torrents", &[("Authorization", "Basic dTpw")], body.to_string().as_bytes());
        let refused = [server.get(&format!("/stream/x?link={UNKNOWN}&stat")), server.get("/stream/x?link=http://127.0.0.1:1/x.torrent&play&index=1")];
        assert_eq!(refused.map(|answer| answer.status), [401, 400]);
        if !is_allowed {
            for path in [format!("/stream/x?link={UNKNOWN}&play&index=1"), format!("/stream/x?link={UNKNOWN}&m3u"), format!("/play/{UNKNOWN}/1"), format!("/subs/{UNKNOWN}/1")] {
                assert_eq!(server.get(&path).status, 401, "{path}");
            }
            assert_eq!(post(json!({"action": "get", "hash": UNKNOWN})).status, 404);
            continue;
        }
        // it is added and waits for peers, which the client does not
        let mut stream = std::net::TcpStream::connect(server.http()).unwrap();
        write!(stream, "GET /stream/x?link={UNKNOWN}&play&index=1&title=My+film&category=movie HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let start = Instant::now();
        let status = loop {
            let answer = post(json!({"action": "get", "hash": UNKNOWN}));
            if answer.status == 200 {
                break answer.json();
            }
            assert!(start.elapsed() < Duration::from_secs(10), "the torrent is not added");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!((&status["title"], &status["category"]), (&json!("My film"), &json!("movie")));
    }
}

#[test]
fn the_state_of_the_server_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["--webdav", "--pubipv4", "8.8.4.4"];
    let server = start_with_show(dir.path(), &args, &[("FriendlyName", json!("My TV")), ("PeersListenPort", json!(0))]);
    let status = server.get("/runtime/status").json();
    let services = json!([status["dlna_enabled"], status["friendly_name"], status["webdav_enabled"], status["webdav_path"], status["fuse_enabled"], status["fuse_path"]]);
    assert_eq!(services, json!([false, "My TV", true, "/dav", false, ""]));
    let network = &status["network"];
    assert_eq!((&network["http_port"], &network["https_port"]), (&json!(server.app.ports.http), &json!(0)));
    // the settings leave the port for peers to chance
    assert!(network["peers_port"].as_u64().unwrap() > 0, "{network}");
    assert_eq!(network["public_ips"], json!(["8.8.4.4"]));
    assert!(network["local_ips"].is_array(), "{network}");
    let bt = &status["bt"];
    assert_eq!((&bt["torrent_count"], &bt["total_size"], &bt["listen_port"]), (&json!(1), &json!(458752), &json!(0)));
    // servers of other tests in this process count too
    assert!(bt["active_streams"].is_u64(), "{bt}");
    assert_eq!((&bt["torrents"][0]["hash"], &bt["torrents"][0]["title"]), (&json!(HASH), &json!("Show")));
    assert!(bt["raw_stat"].as_str().unwrap().contains(HASH));
}

#[test]
fn lists_do_not_start_saved_torrents() {
    let dir = tempfile::tempdir().unwrap();
    start_with_show(dir.path(), &[], &[]).stop();
    let server = TestServer::start(dir.path(), &[]);
    let paths = [format!("/playlist?hash={HASH}"), format!("/stream/a.m3u?link={HASH}&m3u"), format!("/playlist/a?hash={HASH}&index=3")];
    let lists = paths.each_ref().map(|path| server.get(path));
    for list in &lists {
        assert_eq!(list.status, 200);
        assert!(list.text().contains(&format!("/stream/Show.S01E10.mkv?link={HASH}&index=3&play")), "{}", list.text());
    }
    assert_eq!(lists[0].header("Content-Disposition"), Some("attachment; filename=\"Show.m3u\""));
    assert!(lists[0].text().contains("S01E2.mkv") && !lists[2].text().contains("S01E2.mkv"));
    assert_eq!(server.get("/runtime/status").json()["bt"]["torrents"][0]["stat"], 5, "the torrent stays in the database");
}

#[test]
fn the_next_episode_is_found_without_starting_torrents() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let save = |title: &str| {
        let name = format!("{title}.S01E01.mkv");
        let torrent = format!("d4:infod6:lengthi4e4:name{}:{name}12:piece lengthi4e6:pieces20:xxxxxxxxxxxxxxxxxxxxee", name.len());
        let spec = Spec::from_torrent(torrent.as_bytes()).unwrap();
        let info_bytes = spec.info.map(|info| info.raw.to_vec());
        let record = TorrentRecord { title: title.to_owned(), category: "tv".to_owned(), info_hash: spec.hash, info_bytes, size: 4, ..Default::default() };
        server.app.store.save_torrent(&record).unwrap();
        spec.hash.to_string()
    };
    let (first, second) = (save("First"), save("Second"));
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_next_unwatched", "arguments": {"query": "second"}}});
    let headers = [("Host", "localhost"), ("Accept", "application/json, text/event-stream"), ("Content-Type", "application/json")];
    let answer = request(server.http(), "POST", "/mcp", &headers, call.to_string().as_bytes());
    assert!(answer.text().contains(&second) && !answer.text().contains(&first), "{}", answer.text());
    let list = server.post("/torrents", r#"{"action":"list"}"#).json();
    let states: Vec<_> = list.as_array().unwrap().iter().map(|torrent| &torrent["stat"]).collect();
    assert_eq!(states, [5, 5], "both stay in the database");
}

#[test]
fn clients_hear_of_settings_that_cannot_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    let server = start_with_show(dir.path(), &[], &[]);
    // in the way of the new file
    let obstacle = dir.path().join("settings.json.tmp");
    std::fs::create_dir(&obstacle).unwrap();
    let settings = |server: &TestServer| server.post("/settings", r#"{"action":"get"}"#).json();
    let mut sets = settings(&server);
    sets["FriendlyName"] = json!("TV");
    let change = json!({"action": "set", "sets": sets}).to_string();
    let answer = server.post("/settings", &change);
    assert_eq!(answer.status, 500);
    assert!(answer.json()["error"].as_str().unwrap().starts_with("the settings are not saved"));
    assert_eq!(settings(&server)["FriendlyName"], "");
    std::fs::remove_dir(&obstacle).unwrap();
    assert_eq!(server.post("/settings", &change).status, 200);
    assert_eq!(settings(&server)["FriendlyName"], "TV");
    server.stop();
}

#[test]
fn the_cache_is_filled_before_the_first_playback_if_that_is_wanted() {
    let dir = tempfile::tempdir().unwrap();
    let status = |server: &TestServer| server.post("/torrents", &json!({"action": "get", "hash": HASH}).to_string()).json();
    let path = format!("/stream/x?link={HASH}&index=1&play");
    // the original has no such setting and does not make players wait
    let server = start_with_show(dir.path(), &[], &[]);
    assert_eq!(server.post("/settings", r#"{"action":"get"}"#).json()["PreloadOnPlay"], false);
    assert_eq!(server.get(&path).body.len(), 130072);
    assert_eq!(status(&server).get("preload_size"), None);
    server.stop();

    let server = start_with_show(dir.path(), &[], &[("PreloadOnPlay", json!(true))]);
    // neither parts of a file nor questions about it count
    let start = 3 * (1 << 16) + 1000;
    assert_eq!(request(server.http(), "GET", &path, &[("Range", "bytes=5-9")], b"").body, show_data()[start + 5..start + 10]);
    assert_eq!(request(server.http(), "HEAD", &path, &[], b"").status, 200);
    assert_eq!(status(&server).get("preload_size"), None);
    assert_eq!(request(server.http(), "GET", &path, &[("Range", "bytes=0-")], b"").body.len(), 130072);
    assert_eq!(status(&server)["preload_size"], 33554432);
    server.stop();

    let server = start_with_show(dir.path(), &[], &[("PreloadOnPlay", json!(true)), ("PreloadCache", json!(0))]);
    assert_eq!(server.get(&path).body.len(), 130072);
    assert_eq!(status(&server).get("preload_size"), None);
}

#[test]
fn known_sites_can_be_let_in() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start(dir.path(), &[]);
    let from = |site: &str| request(server.http(), "GET", "/echo", &[("Referer", site)], b"").status;
    let lists = server.get("/waf").json();
    let site = format!("https://{}/x", lists["default_referers"][0].as_str().unwrap());
    assert_eq!((from(&site), &lists["default_referers_enabled"]), (403, &json!(true)));
    let mut wanted = json!({"whitelist": "", "blacklist": "", "referers": "bad.example", "default_referers_enabled": false});
    assert_eq!(server.post("/waf", &wanted.to_string()).json()["default_referers_enabled"], false);
    assert_eq!((from(&site), from("http://bad.example")), (200, 403));
    // what is not mentioned stays as it is
    wanted.as_object_mut().unwrap().remove("default_referers_enabled");
    assert_eq!(server.post("/waf", &wanted.to_string()).json()["default_referers_enabled"], false);
    let saved: Value = serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["waf"]["disable_default_referers"], true);
    wanted["default_referers_enabled"] = json!(true);
    server.post("/waf", &wanted.to_string());
    assert_eq!(from(&site), 403);
}
