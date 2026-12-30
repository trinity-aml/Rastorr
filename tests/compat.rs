//! Replays requests recorded with the Go server (see `compat/record.py`) and compares the
//! answers: status, headers and body, byte for byte, and the settings file left behind.

mod common;

use common::{TestServer, in_settings, request};
use flate2::Compression;
use flate2::write::DeflateEncoder;
use md5::{Digest, Md5};
use regex::Regex;
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::Duration;
use torrserver::engine::torrshash::TorrsHash;

#[derive(Deserialize)]
struct Scenario {
    name: String,
    args: Vec<String>,
    files: BTreeMap<String, String>,
    exchanges: Vec<Exchange>,
    #[serde(rename = "settings.json")]
    settings: Option<String>,
}

#[derive(Deserialize)]
struct Exchange {
    port: String,
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: String,
    /// The body has one character for every byte
    #[serde(default)]
    binary: bool,
    /// Seconds to wait before
    #[serde(default)]
    sleep: f64,
    /// Only the status is always the same
    #[serde(default)]
    unstable: bool,
    answer: Expected,
}

#[derive(Deserialize)]
struct Expected {
    status: u16,
    headers: Vec<String>,
    body: Option<String>,
    md5: Option<String>,
}

fn compat_dir() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/compat"))
}

/// The web UI is compressed on request, which the Go server cannot do.
fn comparable_headers(headers: &[String]) -> String {
    headers.iter().filter(|header| *header != "Vary: accept-encoding").map(String::as_str).collect::<Vec<_>>().join(" | ")
}

/// Pieces of the torrents in `record.py`: their data needs no peers.
fn write_cache(dir: &Path, torrent: &str, hash: &str) {
    let data: Vec<u8> = match torrent {
        "show" => common::show_data(),
        folder => {
            let files = read_folder(&compat_dir().join(folder));
            files.into_values().flatten().chain(std::iter::repeat(0)).take(1 << 16).collect()
        }
    };
    common::write_cache(dir, hash, &data);
}

fn read_folder(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { files.extend(read_folder(&path)) } else { files.insert(path.clone(), std::fs::read(path).unwrap()); }
    }
    files
}

/// Answers `/name/api?t=x` with the file `name.x.xml` of the folder `indexer`, `/echo` with the
/// request and `/notified` with the last event of the media server, as `record.py` does.
fn start_indexer() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut notified = String::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(&stream);
            let lines: Vec<String> = reader.by_ref().lines().map(Result::unwrap).take_while(|line| !line.is_empty()).collect();
            let path = lines[0].split(' ').nth(1).unwrap();
            let length = lines.iter().find_map(|line| line.to_lowercase().strip_prefix("content-length: ")?.parse().ok()).unwrap_or(0);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            if lines[0].starts_with("NOTIFY ") {
                let mut headers: Vec<&String> =
                    lines.iter().filter(|line| ["NT:", "NTS:", "SEQ:", "SID:", "CONTENT-TYPE:"].iter().any(|name| line.starts_with(name))).collect();
                headers.sort();
                notified = headers.iter().fold(format!("{path}\n"), |text, line| text + line + "\n") + "\n" + std::str::from_utf8(&body).unwrap();
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").unwrap();
                continue;
            }
            if path == "/notified" {
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{notified}", notified.len()).as_bytes()).unwrap();
                continue;
            }
            if path.starts_with("/echo") || path == "/redirect" {
                stream.write_all(&echo(&lines, &body)).unwrap();
                continue;
            }
            let agent = lines.iter().find_map(|line| line.strip_prefix("user-agent: ")).unwrap();
            let (name, kind) = (path.split('/').nth(1).unwrap(), path.rsplit("t=").next().unwrap());
            let answer = match std::fs::read_to_string(compat_dir().join(format!("indexer/{name}.{kind}.xml"))) {
                Ok(xml) => {
                    let xml = xml.replace("REQUEST", &format!("{path} {agent}").replace('&', "&amp;"));
                    format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{xml}", xml.len())
                }
                Err(_) => "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
            };
            stream.write_all(answer.as_bytes()).unwrap();
        }
    });
    port
}

/// The date, the process id and the number of a subscription change.
fn with_known_values(text: &str) -> String {
    let text = text.replace(&chrono::Local::now().format("%Y-%m-%d").to_string(), "TODAY");
    let text = Regex::new("Second-[0-9]+").unwrap().replace_all(&text, "Second-N").into_owned();
    let text = Regex::new("uuid:[0-9a-f-]{36}(\n|$)").unwrap().replace_all(&text, "uuid:NEW$1").into_owned();
    Regex::new("<(Id|UpdateID)>[0-9]+<").unwrap().replace_all(&text, "<$1>PID<").into_owned()
}

/// The type and the status of the answer are in the request.
fn echo(lines: &[String], body: &[u8]) -> Vec<u8> {
    let (request, headers) = lines.split_first().unwrap();
    let request = request.strip_suffix(" HTTP/1.1").unwrap();
    if request.ends_with("/redirect") {
        return b"HTTP/1.1 302 Found\r\nConnection: close\r\nLocation: /echo?type=a/b\r\n\r\n".into();
    }
    let given = |name: &str| request.split(['?', '&']).find_map(|pair| pair.strip_prefix(name));
    let mut headers: Vec<&String> = headers.iter().filter(|line| line.starts_with("x-") || line.ends_with("my agent")).collect();
    headers.sort();
    let headers: String = headers.into_iter().map(|line| format!("{line}\n")).collect();
    let mut answer = format!("{request}\n{headers}\n").into_bytes();
    answer.extend(body);
    let head = format!(
        "HTTP/1.1 {} X\r\nConnection: close\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Other: not passed on\r\n\r\n",
        given("status=").unwrap_or("200"),
        given("type=").unwrap_or("text/x"),
        answer.len()
    );
    if request.starts_with("HEAD ") { head.into() } else { [head.into_bytes(), answer].concat() }
}

/// Replaces what follows `start` up to the next of the characters in `end`.
fn mask(text: &str, start: &str, end: &[char]) -> String {
    let mut parts = text.split(start);
    let mut masked = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        masked += start;
        masked += "?";
        masked += part.find(end).map_or("", |at| &part[at..]);
    }
    masked
}

/// The time when a torrent was added differs, and so does the version of GStreamer.
fn without_times(text: &str) -> String {
    let text = mask(&mask(text, "\"timestamp\":", &[',']), "Last-Modified: ", &['|']);
    mask(&text, "\"built_in\":true,\"config\":{\"GSTVersion\":", &[','])
}

/// JSON of a wrong type is refused with the names of Go's types.
fn is_type_error(body: &str) -> bool {
    body.starts_with(r#"{"error":"json: cannot unmarshal"#) || body.contains(r#""message":"json: cannot unmarshal"#)
}

/// Go packs tokens better or worse, so what is in them counts.
fn with_open_tokens(text: &str) -> String {
    let start = "\"torrs_hash\":\"";
    let mut parts = text.split(start);
    let mut open = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (token, rest) = part.split_once('"').unwrap();
        open += &format!("{start}{:?}\"{rest}", TorrsHash::unpack(token).unwrap());
    }
    open
}

/// The boundary of several ranges is random.
fn with_known_boundary(headers: String, body: Vec<u8>) -> (String, Vec<u8>) {
    let Some((_, rest)) = headers.split_once("boundary=") else { return (headers, body) };
    let boundary = rest.split(' ').next().unwrap().to_owned();
    let mut parts = Vec::new();
    let mut rest = &body[..];
    while let Some(at) = rest.windows(boundary.len()).position(|bytes| bytes == boundary.as_bytes()) {
        parts.extend_from_slice(&rest[..at]);
        parts.extend_from_slice(b"BOUNDARY");
        rest = &rest[at + boundary.len()..];
    }
    parts.extend_from_slice(rest);
    (headers.replace(&boundary, "BOUNDARY"), parts)
}

/// Go lists folders and properties in random order. The times of torrents differ.
fn sorted_xml(text: &str) -> String {
    fn element(reader: &mut Reader<&[u8]>, tag: &str) -> String {
        let (mut children, mut value) = (Vec::new(), String::new());
        loop {
            match reader.read_event().unwrap() {
                Event::Start(tag) => children.push(element(reader, &tag)),
                Event::Empty(tag) => children.push(format!("<{}/>", &*tag)),
                Event::Text(text) => value += &text,
                Event::GeneralRef(name) => write!(value, "&{};", &*name).unwrap(),
                Event::End(_) | Event::Eof => break,
                other => panic!("{other:?}"),
            }
        }
        children.sort();
        let is_own_time = tag == "D:getetag" || (tag == "D:getlastmodified" && !value.contains("1985"));
        format!("<{tag}>{}{}", if is_own_time { "?" } else { &value }, children.concat())
    }
    let start = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><D:multistatus xmlns:D=\"DAV:\">";
    let inner = text.strip_prefix(start).and_then(|rest| rest.strip_suffix("</D:multistatus>"));
    inner.map_or_else(|| text.to_owned(), |inner| element(&mut Reader::from_str(&format!("<x>{inner}</x>")), ""))
}

/// Go lists viewed files in random order.
fn sorted_list(body: &[u8]) -> String {
    let Ok(Value::Array(items)) = serde_json::from_slice(body) else { return String::from_utf8_lossy(body).into_owned() };
    let mut items: Vec<String> = items.iter().map(Value::to_string).collect();
    items.sort();
    items.join(",")
}

/// The web interface is another one than that of the Go server if it has been built. Returns the
/// path of a file in it, and the content of both.
fn web_file(path: &str) -> Option<(String, Vec<u8>, Vec<u8>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let built = root.join("web/build");
    // the media server hands out two of the pictures under other addresses
    let page = match path {
        "/" => "/index.html",
        "/deviceIcon/0" | "/icon?path=x" => "/dlnaicon-48.png",
        "/deviceIcon/1" => "/dlnaicon-120.png",
        _ => path,
    };
    let go = std::fs::read(root.join("original-pages").join(&page[1..])).ok()?;
    let mut file = page.to_owned();
    if is_script_of_go(path) {
        let mut names = std::fs::read_dir(built.join("static")).ok()?.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        file = format!("/static/{}", names.find(|name| name.starts_with("index-") && name.ends_with(".js"))?);
    }
    let ours = std::fs::read(built.join(&file[1..])).ok()?;
    Some((if is_script_of_go(path) { file } else { path.to_owned() }, ours, go))
}

fn is_script_of_go(path: &str) -> bool {
    path.starts_with("/static/js/main.") && path.ends_with(".js")
}

/// Files that the page of Go needs and a page that was built here does not have.
fn is_only_of_go(path: &str) -> bool {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    root.join("web/build").exists() && !path.contains("..") && path.len() > 1 && root.join("original-pages").join(&path[1..]).is_file()
}

/// Takes away what this server has in addition to the recorded one: JacRed, limits of Torznab
/// searches, the switch for known sites, preloading at the start of a film, the number of peers that are
/// tried at once. `additions.rs` tests it.
///
/// And one default that is another on purpose, as the README says: 50 peers per torrent instead of 25.
fn without_additions(text: &str, go: &str) -> String {
    let jacred = r#""EnableJacRedSearch":false,"JacRedUrl":"","JacRedKey":"","#;
    // the name that people see is another one
    let mut text = text.replace(torrserver::NAME, "TorrServer").replace(jacred, "").replace(r#""RutorListURL":"","#, "").replace(r#""PreloadOnPlay":false,"#, "").replace(r#""HalfOpenLimit":500,"#, "").replace(r#""jacred_search":false,"#, "").replace(r#"\"jacred_search\":false,"#, "");
    // the names in MCP
    text = text.replace(r#""name":"rastorr""#, r#""name":"torrserver""#).replace(r#"\"name\":\"rastorr\""#, r#"\"name\":\"torrserver\""#);
    text = text.replace("(RuTor/Torznab/JacRed)", "(RuTor/Torznab)").replace("rutor, torznab, or jacred", "rutor, or torznab");
    text = Regex::new(r"limit=(50|100)\\{1,2}u0026").unwrap().replace_all(&text, "").into_owned();
    text = text.replace("Search RuTor, Torznab indexers and/or JacRed (whichever are enabled in settings).", "Search RuTor and/or Torznab indexers (if enabled in settings).");
    text = text.replace(r#","Proxy":false,"AudioLang":"""#, "").replace(r#""jacred_search":{"type":"boolean"},"#, "").replace(r#""jacred_search","#, "");
    if let Some((start, rest)) = text.split_once(r#""default_referers":["#) {
        text = start.to_owned() + rest.split_once(r#""default_referers_enabled":true,"#).unwrap().1;
    }
    if go.contains(r#""ConnectionsLimit":25,"#) {
        text = text.replace(r#""ConnectionsLimit":50,"#, r#""ConnectionsLimit":25,"#);
    }
    if go.contains(r#""stat":3,"#) {
        // lists do not start torrents any more, so one may be starting only now
        text = text.replace(r#""stat":0,"stat_string":"Torrent added""#, r#""stat":3,"stat_string":"Torrent working""#);
    }
    if !go.contains(r#""preload_size""#) {
        text = text.replace(r#""preload_size":33554432,"#, "");
    }
    if !go.contains(r#""preloaded_bytes""#) {
        // it is measured every second, which may come before the answer on a busy computer
        text = text.replace(r#""preloaded_bytes":458752,"#, "");
    }
    text
}

fn replay(scenario: &Scenario) -> String {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in &scenario.files {
        match text.strip_prefix('@') {
            Some(cache) if cache.starts_with("cache:") => {}
            Some(file) if file.starts_with("deflate:") => {
                let json = std::fs::read(compat_dir().join(&file[8..])).unwrap();
                let mut packer = DeflateEncoder::new(File::create(dir.path().join(name)).unwrap(), Compression::fast());
                packer.write_all(&json).unwrap();
                packer.finish().unwrap();
            }
            Some(file) => drop(std::fs::copy(compat_dir().join(file), dir.path().join(name)).unwrap()),
            None => {
                let path = dir.path().join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text.replace("DIR", &in_settings(dir.path()))).unwrap();
            }
        }
    }
    let args: Vec<&str> = scenario.args.iter().map(String::as_str).collect();
    let server = TestServer::start(dir.path(), &args);
    if let Some((torrent, hash)) = scenario.files.get("cache").and_then(|text| text.strip_prefix("@cache:")?.split_once(':')) {
        // at the start unknown torrents are deleted from the cache
        std::thread::sleep(Duration::from_secs(1));
        write_cache(&dir.path().join("cache"), torrent, hash);
    }
    let (http, https, indexer) = (server.http(), server.https(), start_indexer().to_string());
    let dlna = server.dlna();
    let places = [
        ("HTTPS_PORT", https.port().to_string()),
        ("INDEXER_PORT", indexer.clone()),
        ("HTTP_PORT", http.port().to_string()),
        ("DLNA_PORT", dlna.map(|address| address.port().to_string()).unwrap_or_default()),
        ("DIR", in_settings(dir.path())),
    ];
    let with_places = |text: &str| {
        places.iter().fold(text.to_owned(), |text, (name, place)| text.replace(name, place))
    };

    let mut report = String::new();
    let mut tokens: Vec<String> = Vec::new();
    for exchange in &scenario.exchanges {
        let address = match &*exchange.port {
            "https" => https,
            "dlna" => dlna.unwrap(),
            "indexer" => ([127, 0, 0, 1], indexer.parse().unwrap()).into(),
            _ => http,
        };
        let with_tokens = |text: &str| (1..).zip(&tokens).fold(text.to_owned(), |text, (i, token)| text.replace(&format!("TOKEN{i}"), token));
        let headers: Vec<(&str, String)> = exchange.headers.iter().map(|(k, v)| (k.as_str(), with_places(&with_tokens(v)))).collect();
        let headers: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let body = if exchange.binary {
            exchange.body.chars().map(|char| u8::try_from(char).unwrap()).collect()
        } else {
            with_places(&exchange.body).into_bytes()
        };
        std::thread::sleep(Duration::from_secs_f64(exchange.sleep));
        let web_file = web_file(&exchange.path);
        if web_file.is_none() && is_only_of_go(&exchange.path) {
            continue;
        }
        let path = web_file.as_ref().map_or_else(|| with_places(&exchange.path), |(path, ..)| path.clone());
        let mut answer = request(address, &exchange.method, &path, &headers, &body);
        if let Some((_, ours, go)) = web_file {
            let facts = |data: &[u8]| (format!("Content-Length: {}", data.len()), format!("Etag: \"{}\"", hex::encode(Md5::digest(data))));
            let (ours_facts, of_go) = (facts(&ours), facts(&go));
            for line in &mut answer.headers {
                if *line == ours_facts.0 {
                    line.clone_from(&of_go.0);
                } else if *line == ours_facts.1 {
                    line.clone_from(&of_go.1);
                } else if let Some(range) = line.strip_suffix(&format!("/{}", ours.len())) {
                    *line = format!("{range}/{}", go.len());
                }
            }
            if answer.body == ours {
                answer.body = go;
            }
        }
        tokens.extend(answer.headers.iter().filter_map(|line| Some(line.strip_prefix("Lock-Token: <")?.strip_suffix('>')?.to_owned())));
        let with_tokens = |text: &str| (1..).zip(&tokens).fold(text.to_owned(), |text, (i, token)| text.replace(&format!("TOKEN{i}"), token));
        let has_known_values = matches!(&*exchange.port, "dlna" | "indexer");
        if has_known_values {
            // Go writes these two in capitals
            let names = [("Sid: ", "SID: "), ("Timeout: ", "TIMEOUT: ")];
            let rename = |line: &String| with_known_values(&names.iter().fold(line.clone(), |line, (from, to)| line.replace(from, to)));
            answer.headers = answer.headers.iter().map(rename).collect();
            answer.headers.sort();
            if let Ok(text) = std::str::from_utf8(&answer.body) {
                answer.body = with_known_values(text).into_bytes();
            }
        }
        let go = exchange.answer.body.as_deref().unwrap_or_default();
        if let Ok(text) = std::str::from_utf8(&answer.body) {
            let is_reason = go.is_empty() && exchange.answer.status >= 400 && text.starts_with(r#"{"error":""#);
            let text = match text {
                // Go does not say what is wrong
                _ if is_reason => String::new(),
                "[]" if go == "null" => go.to_owned(),
                text => without_additions(text, go),
            };
            let (from, to) = (answer.body.len(), text.len());
            if is_reason {
                answer.headers.retain(|line| !line.starts_with("Content-Type: "));
            }
            answer.headers.iter_mut().for_each(|line| {
                if *line == format!("Content-Length: {from}") {
                    *line = format!("Content-Length: {to}");
                }
            });
            answer.body = text.into_bytes();
        }
        if answer.status == 401 && exchange.headers.iter().any(|(name, value)| name == "Accept" && value.contains("json")) {
            // scripts are not asked for a password
            answer.headers.push("Www-Authenticate: Basic realm=Authorization Required".to_owned());
        }
        let (answer_headers, body) = with_known_boundary(comparable_headers(&answer.headers), answer.body);
        let mut differences = String::new();
        let mut compare = |what: &str, go: String, rust: String| {
            if go != rust {
                writeln!(differences, "  {what}\n    Go:   {go}\n    Rust: {rust}").unwrap();
            }
        };
        let want = &exchange.answer;
        compare("status", want.status.to_string(), answer.status.to_string());
        let has_other_length = has_known_values || want.body.as_ref().is_some_and(|body| body.contains("torrs_hash") || body.contains("DIR"));
        let comparable = |headers: &str| {
            let mut headers = without_times(headers);
            if exchange.path.starts_with("/dav/") {
                headers = mask(&headers, "Etag: ", &[' ']);
            }
            if has_other_length { mask(&headers, "Content-Length: ", &[' ']) } else { headers }
        };
        // Go does not tell the length of an empty answer to HEAD
        let answer_headers = match exchange.method == "HEAD" && !want.headers.iter().any(|line| line.starts_with("Content-Length")) {
            true => answer_headers.replace("Content-Length: 0 | ", ""),
            false => answer_headers,
        };
        if exchange.unstable {
            continue;
        }
        let is_type_error = want.body.as_deref().is_some_and(is_type_error) && is_type_error(&String::from_utf8_lossy(&body));
        if !is_type_error {
            compare("headers", comparable(&with_tokens(&with_places(&want.headers.join(" | ")))), comparable(&answer_headers.replace("Server: Rastorr (", "Server: TorrServer (")));
        }
        match (&want.body, &want.md5) {
            _ if is_type_error => {}
            (Some(want), _) if exchange.path == "/viewed" => {
                compare("list", sorted_list(want.as_bytes()), sorted_list(&body));
            }
            (Some(want), _) if want.starts_with("<?xml") => {
                compare("body", sorted_xml(&with_places(&with_tokens(want))), sorted_xml(&String::from_utf8_lossy(&body)));
            }
            (Some(want), _) => {
                let comparable = |text: &str| with_open_tokens(&without_times(text));
                compare("body", comparable(&with_places(want)), comparable(&String::from_utf8_lossy(&body)));
            }
            (_, Some(md5)) => compare("md5", md5.clone(), hex::encode(Md5::digest(&body))),
            _ => unreachable!("an answer has a body or its hash"),
        }
        if !differences.is_empty() {
            writeln!(report, "[{}] {} {} {}\n{differences}", scenario.name, exchange.method, exchange.path, exchange.body).unwrap();
        }
    }
    server.stop();
    if let Some(want) = &scenario.settings {
        let saved = std::fs::read_to_string(dir.path().join("settings.json")).unwrap_or_default();
        let saved = saved.replace(&in_settings(dir.path()), "DIR").replace(&format!(":{indexer}/"), ":INDEXER_PORT/");
        let mut json: Option<Value> = serde_json::from_str(&saved).ok();
        let want_json: Option<Value> = serde_json::from_str(want).ok();
        let limit = |json: &Option<Value>| json.as_ref().and_then(|json| json["BitTorr"]["ConnectionsLimit"].as_i64());
        let has_new_default = (limit(&json), limit(&want_json)) == (Some(50), Some(25));
        if let Some(sets) = json.as_mut().and_then(|json| json.get_mut("BitTorr")?.as_object_mut()) {
            ["EnableJacRedSearch", "JacRedUrl", "JacRedKey", "RutorListURL", "PreloadOnPlay", "HalfOpenLimit"].iter().for_each(|name| drop(sets.remove(*name)));
            if has_new_default {
                sets["ConnectionsLimit"] = 25.into();
            }
        }
        if let Some(sets) = json.as_mut().and_then(|json| json.get_mut("gstreamer")?.as_object_mut()) {
            ["Proxy", "AudioLang"].iter().for_each(|name| drop(sets.remove(*name)));
        }
        if json != want_json {
            writeln!(report, "[{}] settings.json\n--- Go\n{want}\n--- Rust\n{saved}", scenario.name).unwrap();
        }
    }
    report
}

#[test]
fn answers_match_the_go_server() {
    let read = |name| -> Vec<Scenario> { serde_json::from_slice(&std::fs::read(compat_dir().join(name)).unwrap()).unwrap() };
    let mut scenarios = read("golden.json");
    if cfg!(feature = "gst") {
        // these say that there is no GStreamer
        scenarios.iter_mut().for_each(|scenario| scenario.exchanges.retain(|exchange| exchange.path != "/gst/settings" || exchange.answer.status == 307));
        scenarios.extend(read("golden-gst.json"));
    }
    scenarios.retain(|scenario| cfg!(feature = "dlna") || scenario.name != "dlna");
    scenarios.retain(|scenario| cfg!(feature = "webdav") || !scenario.args.iter().any(|arg| arg == "--webdav"));
    // Windows writes paths another way, and some of the names are not possible there
    scenarios.retain(|scenario| !cfg!(windows) || !scenario.name.starts_with("files"));
    let report: String = std::thread::scope(|scope| {
        let jobs: Vec<_> = scenarios.iter().map(|scenario| scope.spawn(|| replay(scenario))).collect();
        jobs.into_iter().map(|job| job.join().unwrap()).collect()
    });
    assert!(report.is_empty(), "\n{report}");
}
