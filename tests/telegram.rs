//! Replays updates from a pretended Telegram and compares what the bot sends with the Go server.
//! `telegram/record.py` recorded what that one sends.
#![cfg(feature = "telegram")]

mod common;

use common::{TestServer, in_settings};
use md5::{Digest, Md5};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const HASH: &str = "28396299131f8250d7d48f7b971a840b658da769";

#[derive(Deserialize)]
struct Scenario {
    name: String,
    config: Map<String, Value>,
    settings: Value,
    /// One character for every byte
    torrent: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    name: String,
    #[serde(default)]
    update: Value,
    requests: Vec<Value>,
}

/// The pretended Telegram, which also is a Torznab indexer.
#[derive(Default)]
struct Telegram {
    state: Mutex<State>,
    changed: Condvar,
    torrent: Vec<u8>,
}

#[derive(Default)]
struct State {
    updates: Vec<Value>,
    requests: Vec<Value>,
    next_message: i64,
    last_message: i64,
}

impl Telegram {
    /// Starts it and returns its port.
    fn start(torrent: Vec<u8>) -> (Arc<Self>, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let telegram = Arc::new(Self { torrent, ..Self::default() });
        let server = Arc::clone(&telegram);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let server = Arc::clone(&server);
                std::thread::spawn(move || while server.answer(stream.as_ref().unwrap()).is_some() {});
            }
        });
        (telegram, port)
    }

    /// Answers one request. `None` if there are no more.
    fn answer(&self, mut stream: &TcpStream) -> Option<()> {
        let mut reader = BufReader::with_capacity(1 << 16, stream);
        let mut head = Vec::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            match line.trim_end() {
                "" => break,
                line => head.push(line.to_owned()),
            }
        }
        let header = |name: &str| head.iter().find_map(|line| line.split_once(": ").filter(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value));
        let mut body = vec![0; header("content-length").map_or(0, |length| length.parse().unwrap())];
        reader.read_exact(&mut body).ok()?;
        assert!(reader.buffer().is_empty(), "one request after another");
        let path = head[0].split(' ').nth(1).unwrap();
        let answer = if path.starts_with("/ok/api") {
            let kind = path.split(['?', '&']).find_map(|parameter| parameter.strip_prefix("t=")).unwrap();
            std::fs::read(tests().join(format!("compat/indexer/ok.{kind}.xml"))).unwrap()
        } else if path == "/file/botT:K/documents/f1.torrent" {
            self.torrent.clone()
        } else {
            let parameters = match header("content-type").unwrap().split_once("boundary=") {
                Some((_, boundary)) => read_form(&body, boundary),
                None => serde_json::from_slice(&body).unwrap(),
            };
            let result = self.call(path.strip_prefix("/botT:K/").unwrap(), parameters);
            serde_json::to_vec(&json!({"ok": true, "result": result})).unwrap()
        };
        stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", answer.len()).as_bytes()).ok()?;
        stream.write_all(&answer).ok()
    }

    fn call(&self, method: &str, parameters: Map<String, Value>) -> Value {
        let mut state = self.state.lock().unwrap();
        if method == "getUpdates" {
            let (mut state, _) = self.changed.wait_timeout_while(state, Duration::from_secs(5), |state| state.updates.is_empty()).unwrap();
            return std::mem::take(&mut state.updates).into();
        }
        let result = match method {
            "getMe" => json!({"id": 1, "is_bot": true, "first_name": "Bot", "username": "test_bot"}),
            "getFile" => json!({"file_id": "f1", "file_path": "documents/f1.torrent"}),
            "sendMessage" | "sendDocument" => {
                let chat = parameters["chat_id"].as_i64().unwrap();
                state.last_message = state.next_message;
                state.next_message += 1;
                json!({"message_id": state.last_message, "date": 1, "chat": {"id": chat, "type": "private"}})
            }
            _ => true.into(),
        };
        // the Go server sends numbers as text, but not in answers to inline queries
        let as_text = |(name, value): (String, Value)| {
            let value = if name.ends_with("_id") || method == "answerInlineQuery" || value.is_object() || value.is_array() || value.is_string() { value } else { value.to_string().into() };
            (name, value)
        };
        let mut request = clean(parameters.into_iter().map(as_text).collect::<Map<_, _>>().into());
        request["method"] = method.into();
        state.requests.push(request);
        self.changed.notify_all();
        result
    }

    /// Sends an update and waits for the reaction, and then until nothing comes any more.
    fn step(&self, number: usize, update: Value, is_complete: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let mut state = self.state.lock().unwrap();
        if !update.is_null() {
            let text = update.to_string().replace("\"LAST\"", &state.last_message.to_string());
            let mut update: Value = serde_json::from_str(&text).unwrap();
            update["update_id"] = number.into();
            state.requests.clear();
            state.next_message = number as i64 * 100;
            state.updates.push(update);
            self.changed.notify_all();
        }
        // so long only if something is wrong, or if the computer has much to do
        let (mut state, _) = self.changed.wait_timeout_while(state, Duration::from_secs(20), |state| !is_complete(&state.requests)).unwrap();
        // is there more than expected?
        loop {
            let count = state.requests.len();
            let (next, timeout) = self.changed.wait_timeout_while(state, Duration::from_millis(100), |state| state.requests.len() == count).unwrap();
            state = next;
            if timeout.timed_out() {
                return std::mem::take(&mut state.requests);
            }
        }
    }
}

fn tests() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests"))
}

/// A request without what means nothing.
fn clean(value: Value) -> Value {
    let is_empty = |value: &Value| match value {
        Value::Null => true,
        Value::String(text) => text.is_empty() || text == "false",
        Value::Array(values) => values.is_empty(),
        Value::Object(values) => values.is_empty(),
        _ => false,
    };
    match value {
        Value::Object(values) => values.into_iter().map(|(name, value)| (name, clean(value))).filter(|(_, value)| !is_empty(value)).collect(),
        Value::Array(values) => values.into_iter().map(clean).collect(),
        // Telegram cuts it off
        Value::String(text) => text.trim_end().into(),
        other => other,
    }
}

fn read_form(body: &[u8], boundary: &str) -> Map<String, Value> {
    let find = |data: &[u8], text: &str| data.windows(text.len()).position(|part| part == text.as_bytes());
    let boundary = format!("--{boundary}");
    let mut form = Map::new();
    let mut rest = &body[boundary.len()..];
    while let Some(end) = find(rest, &boundary) {
        let (part, next) = rest.split_at(end);
        rest = &next[boundary.len()..];
        let head_end = find(part, "\r\n\r\n").unwrap();
        let head = std::str::from_utf8(&part[..head_end]).unwrap();
        let data = &part[head_end + 4..part.len() - 2];
        let parameter = |name: &str| head.split_once(&format!("{name}=\"")).map(|(_, rest)| rest.split('"').next().unwrap());
        let name = head.split_once("; name=\"").unwrap().1.split('"').next().unwrap();
        let text = || String::from_utf8(data.to_vec()).unwrap();
        let value = match parameter("filename") {
            Some(file) if data.len() < 4000 => json!({"name": file, "text": text()}),
            Some(file) => json!({"name": file, "length": data.len(), "md5": hex::encode(Md5::digest(data))}),
            None if name.ends_with("_id") => text().parse::<i64>().unwrap().into(),
            None => text().into(),
        };
        form.insert(name.to_owned(), value);
    }
    form
}

/// Where the bot is meant to do something else than that of the Go server, with the reason and what
/// it sends instead.
const DIFFERENT: &[(&str, &str, &[&str])] = &[
    ("nothing to offer", "Telegram refuses a result without text", &["\"message_text\":\"📭 Нет торрентов\""]),
    ("help", "Telegram refuses a name with `<`", &["Ann, B&lt;c"]),
    ("help as text", "as above", &["Ann, B&lt;c"]),
    ("command in a group", "Telegram knows no thread of a mere answer", &["\"chat_id\":-100,\"method\":\"sendMessage\""]),
    ("add a file", "the size is shown, and what is known needs no waiting", &["<b>Show</b> <i>448 KiB</i>"]),
    ("list", "the size is shown", &["<b>Show</b> <i>448 KiB</i>"]),
    ("compact list", "as above", &["<b>Show</b> <i>448 KiB</i>"]),
    ("turn the list", "Go forgets that the list is compact", &["frefresh|0|1", "<b>Show</b> <i>448 KiB</i>"]),
    ("files", "Go leaves the button waiting", &["answerCallbackQuery", "To download multiple files"]),
    ("files of nothing", "as above", &["answerCallbackQuery"]),
    ("files with a viewed one", "as above", &["answerCallbackQuery", "✓ #2: 29 KiB"]),
    ("update files", "addresses are encoded", &["/stream/%D0%A2%D0%B5%D1%81%D1%82%20&.zzz?link="]),
    ("link by answer", "Go finds the torrent only behind some buttons", &["/play/28396299131f8250d7d48f7b971a840b658da769/1<"]),
    ("pressed link to a file", "Go forgets the file", &["/play/28396299131f8250d7d48f7b971a840b658da769/2<"]),
    ("playlist", "addresses are escaped", &["&amp;fromlast=1</code>"]),
    ("inline list", "Go puts the text where Telegram does not look for it", &["\"input_message_content\":{\"message_text\":\"http", "&amp;dn=x+y"]),
    ("inline search", "as above", &["\"input_message_content\":{\"message_text\":\"magnet", "&amp;dn=x+y"]),
    // Go sends whole pieces, which can be more than the file, and a name with a folder
    ("send a file", "files are sent as they are", &["\"length\":130072,\"md5\"", "\"name\":\"Show.S01E2.mkv\"", "answerCallbackQuery"]),
    ("range", "as above", &["\"length\":197608,\"md5\"", "\"length\":30000,\"md5\""]),
    ("wrong range", "Go says it only in its log", &["use numbers, e.g. 2-12"]),
    ("no indexers", "Telegram refuses a name with `<`", &["My &lt;TV&gt;", "Torznab: 0", "✅ Saved"]),
    ("apply preset", "Go does not answer the button", &["✅ Preset applied: cache 64 conn 30 retr add", "answerCallbackQuery"]),
    ("settings page 3", "Telegram refuses a name with `<`", &["TV &amp; more"]),
    ("name", "as above", &["My &lt;TV&gt;"]),
    ("viewed in the database", "Go does not know its own button", &["✅ Saved", "Viewed: bbolt"]),
    ("no reset", "as above", &["👌 Canceled", "editMessageText"]),
    ("reset", "as above", &["✅ Settings reset", "editMessageText"]),
];

/// Takes away what this bot has in addition to the recorded one: JacRed, another name and the number of the search in
/// the buttons of its results.
fn without_jacred(value: Value) -> Value {
    let is_added = |value: &Value| {
        let text = |name: &str| value.get(name).and_then(Value::as_str).unwrap_or_default();
        text("command") == "jacred" || text("callback_data").contains("jacred")
    };
    match value {
        Value::Array(items) => {
            let items: Vec<Value> = items.into_iter().filter(|item| !is_added(item)).map(without_jacred).collect();
            items.into_iter().filter(|item| *item != json!([])).collect()
        }
        Value::Object(fields) => fields.into_iter().map(|(name, value)| (name, without_jacred(value))).collect(),
        Value::String(text) if ["\x0cfadd|", "\x0cfmore|"].iter().any(|start| text.starts_with(start)) => {
            let (button, number) = text.rsplit_once('|').unwrap();
            assert!(number.len() == 8 && button.contains('|'), "{text}");
            button.into()
        }
        Value::String(text) => {
            let exported = "  \"EnableJacRedSearch\": false,\n  \"JacRedUrl\": \"\",\n  \"JacRedKey\": \"\",\n";
            ["+JacRed", " · JacRed ❌", ", /jacred", exported, "  \"RutorListURL\": \"\",\n", "  \"PreloadOnPlay\": false,\n", "  \"HalfOpenLimit\": 500,\n"].iter().fold(text, |text, added| text.replace(added, "")).replace(torrserver::NAME, "TorrServer").replace("rastorr_settings", "torrserver_settings").into()
        }
        value => value,
    }
}

fn replay(name: &str) {
    let scenarios: Vec<Scenario> = serde_json::from_slice(&std::fs::read(tests().join("telegram/golden.json")).unwrap()).unwrap();
    let scenario = scenarios.into_iter().find(|scenario| scenario.name == name).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (telegram, port) = Telegram::start(scenario.torrent.chars().map(|c| u8::try_from(c).unwrap()).collect());
    let places = [("INDEXER_PORT", port.to_string()), ("DIR", in_settings(dir.path()))];
    let with_places = |value: &Value| -> Value {
        serde_json::from_str(&places.iter().fold(value.to_string(), |text, (place, known)| text.replace(place, known))).unwrap()
    };
    let mut config = scenario.config.clone();
    config.insert("HostTG".to_owned(), format!("http://127.0.0.1:{port}").into());
    config.insert("HostWeb".to_owned(), "http://ts.local:8090".into());
    std::fs::write(dir.path().join("tg.cfg"), Value::from(config).to_string()).unwrap();
    std::fs::write(dir.path().join("settings.json"), json!({"BitTorr": with_places(&scenario.settings)}).to_string()).unwrap();
    let server = TestServer::start(dir.path(), &["--tgtoken", "T:K"]);

    let port = server.http().port().to_string();
    let mut report = String::new();
    for (number, step) in scenario.steps.iter().enumerate() {
        if number == 1 {
            common::write_cache(&dir.path().join("cache"), HASH, &common::show_data());
        }
        let sorted = |requests: &[Value]| {
            let mut lines: Vec<String> = requests.iter().map(|request| clean(with_places(request)).to_string().replace("HTTP_PORT", &port)).collect();
            lines.sort();
            lines
        };
        let difference = DIFFERENT.iter().find(|(different, ..)| *different == step.name);
        let requests = telegram.step(number, with_places(&step.update), |requests| match difference {
            None => requests.len() >= step.requests.len(),
            Some((_, _, must_have)) => {
                let text = Value::from(requests.to_vec()).to_string().replace("HTTP_PORT", &port);
                must_have.iter().all(|part| text.contains(part))
            }
        });
        let requests = sorted(&requests.into_iter().map(without_jacred).collect::<Vec<_>>());
        let expected = sorted(&step.requests);
        if let Some((_, _, must_have)) = difference {
            let is_missing = |text: &&str| !requests.iter().any(|request| request.contains(text));
            if requests == expected || must_have.iter().any(is_missing) {
                let _ = writeln!(report, "\n{}\n  must have {must_have:?}, sent {requests:#?}", step.name);
            }
        } else if requests != expected {
            let _ = writeln!(report, "\n{}", step.name);
            expected.iter().filter(|line| !requests.contains(line)).for_each(|line| report += &format!("  Go   {line}\n"));
            requests.iter().filter(|line| !expected.contains(line)).for_each(|line| report += &format!("  Rust {line}\n"));
        }
    }
    server.stop();
    assert!(report.is_empty(), "{report}");
}

#[test]
fn an_admin_gets_the_same_answers() {
    replay("admin");
}

#[test]
fn others_cannot_change_the_server() {
    replay("open");
}
