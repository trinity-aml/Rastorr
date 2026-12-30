//! Describes the state of all connections as text, in the words of the Go server: some people have
//! scripts that read `/stat`.

use super::cache::Overview;
use super::session::DhtNode;
use super::torrent::Counts;
use std::fmt::Write;
use std::time::Duration;
use tokio::time::Instant;

/// How long something was so, all in all.
#[derive(Debug, Default)]
pub struct Span {
    past: Duration,
    since: Option<Instant>,
}

impl Span {
    pub fn set(&mut self, is_so: bool) {
        match self.since {
            None if is_so => self.since = Some(Instant::now()),
            Some(since) if !is_so => {
                self.past += since.elapsed();
                self.since = None;
            }
            _ => {}
        }
    }

    pub fn total(&self) -> Duration {
        self.past + self.since.map_or(Duration::ZERO, |since| since.elapsed())
    }
}

/// The names of the counters in the order of [`Counts`]
const COUNTERS: [&str; 12] = [
    "BytesWritten",
    "BytesWrittenData",
    "BytesRead",
    "BytesReadData",
    "BytesReadUsefulData",
    "ChunksWritten",
    "ChunksRead",
    "ChunksReadUseful",
    "ChunksReadWasted",
    "MetadataChunksRead",
    "PiecesDirtiedGood",
    "PiecesDirtiedBad",
];

/// Lines between braces, as Go prints a structure. `indent` is that of the closing brace.
fn structure(name: &str, indent: &str, fields: impl IntoIterator<Item = String>) -> String {
    let fields: Vec<_> = fields.into_iter().map(|field| format!("{indent} {field}")).collect();
    format!("({name}) {{\n{}\n{indent}}}", fields.join(",\n"))
}

fn conn_stats(counts: &Counts, indent: &str) -> String {
    structure("torrent.ConnStats", indent, COUNTERS.iter().zip(counts).map(|(name, count)| format!("{name}: (torrent.Count) {count}")))
}

/// Traffic of all torrents together
pub fn totals(text: &mut String, counts: &Counts) {
    let _ = writeln!(text, "{}", conn_stats(counts, ""));
}

/// Traffic and peers of a torrent
pub fn torrent_stats(text: &mut String, counts: &Counts, peers: &super::torrent::PeerCounts) {
    let numbers = [
        ("TotalPeers", peers.total),
        ("PendingPeers", peers.pending),
        ("ActivePeers", peers.active),
        ("ConnectedSeeders", peers.seeders),
        ("HalfOpenPeers", peers.half_open),
    ];
    let numbers = numbers.map(|(name, number)| format!("{name}: (int) {number}"));
    let fields = std::iter::once(format!("ConnStats: {}", conn_stats(counts, " "))).chain(numbers);
    let _ = writeln!(text, "{}", structure("torrent.TorrentStats", "", fields));
}

pub fn dht_node(text: &mut String, node: &DhtNode) {
    let stats = &node.stats;
    let _ = writeln!(text, "udp DHT server at {}:\n ID: {}", node.address, hex::encode(stats.id()));
    let fields = [
        // nodes that do not answer leave the table at once
        format!("GoodNodes: (int) {}", stats.nodes()),
        format!("Nodes: (int) {}", stats.nodes()),
        format!("OutstandingTransactions: (int) {}", stats.outstanding()),
        format!("SuccessfulOutboundAnnouncePeerQueries: (int64) {}", stats.announced()),
        "BadNodes: (uint) 0".to_owned(),
        format!("OutboundQueriesAttempted: (int64) {}", stats.attempted()),
    ];
    let _ = writeln!(text, "{}", structure("dht.ServerStats", "", fields));
}

pub fn pieces(text: &mut String, overview: &Overview) {
    let runs: String = overview.runs.iter().map(|(count, state)| format!(" {count}{state}")).collect();
    let _ = writeln!(text, "Num Pieces: {} ({} completed)\nPiece States:{runs}", overview.count, overview.complete);
}

/// The last answer of a tracker
#[derive(Clone, Debug)]
pub struct LastAnnounce {
    pub completed: Instant,
    pub interval: Duration,
    /// The number of peers, or what went wrong
    pub result: Result<usize, String>,
}

/// A table with a line for each tracker
pub fn trackers<'a>(text: &mut String, trackers: impl IntoIterator<Item = (&'a String, &'a Option<LastAnnounce>)>) {
    let mut lines = vec![["    URL".to_owned(), "Next announce".to_owned(), "Last announce".to_owned()]];
    for (url, last) in trackers {
        let left = last.as_ref().map_or(Duration::ZERO, |last| last.interval.saturating_sub(last.completed.elapsed()));
        let next = if left.is_zero() { "anytime".to_owned() } else { duration(Duration::from_secs(left.as_secs())) };
        let result = match last.as_ref().map(|last| &last.result) {
            None => "never".to_owned(),
            Some(Ok(peers)) => format!("{peers} peers"),
            Some(Err(err)) => format!("error announcing: {err}"),
        };
        lines.push([format!("    {url:?}"), next, result]);
    }
    text.push_str("Enabled trackers:\n");
    let width = |column: usize| lines.iter().map(|line| line[column].chars().count()).max().unwrap_or_default() + 2;
    let (first, second) = (width(0), width(1));
    for [url, next, last] in &lines {
        let _ = writeln!(text, "{url:<first$}{next:<second$}{last}");
    }
}

pub fn age(at: Option<Instant>) -> String {
    at.map_or_else(|| "never".to_owned(), |at| format!("{:.2}s ago", at.elapsed().as_secs_f64()))
}

/// `1h2m3.5s`, `4.25ms` or `0s`
pub fn duration(duration: Duration) -> String {
    const SECOND: u128 = 1_000_000_000;
    let nanos = duration.as_nanos();
    let (unit, digits, name) = match nanos {
        0 => return "0s".to_owned(),
        1..1_000 => (1, 0, "ns"),
        1_000..1_000_000 => (1_000, 3, "µs"),
        1_000_000..SECOND => (1_000_000, 6, "ms"),
        _ => (SECOND, 9, "s"),
    };
    let (hours, minutes) = (nanos / (3600 * SECOND), nanos / (60 * SECOND) % 60);
    let rest = nanos % (60 * SECOND);
    let start = match (hours, minutes) {
        (0, 0) => String::new(),
        (0, _) => format!("{minutes}m"),
        _ => format!("{hours}h{minutes}m"),
    };
    let fraction = if digits > 0 { format!(".{:0digits$}", rest % unit) } else { String::new() };
    format!("{start}{}{}{name}", rest / unit, fraction.trim_end_matches('0').trim_end_matches('.'))
}

/// `21 MB` or `1.5 GB`
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 7] = ["B", "kB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < 10 {
        return format!("{bytes} B");
    }
    let power = bytes.ilog(1000);
    let value = (bytes as f64 / 1000_f64.powi(power as i32) * 10.0 + 0.5).floor() / 10.0;
    let digits = usize::from(value < 10.0);
    format!("{value:.digits$} {}", UNITS[power as usize])
}

/// Bytes that are mostly text, in quotes and with nothing but ASCII
pub fn quote(bytes: &[u8]) -> String {
    let mut text = String::from("\"");
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            let _ = match c {
                '"' | '\\' => write!(text, "\\{c}"),
                ' '..='~' => write!(text, "{c}"),
                '\x07' => write!(text, "\\a"),
                '\x08' => write!(text, "\\b"),
                '\x0c' => write!(text, "\\f"),
                '\n' => write!(text, "\\n"),
                '\r' => write!(text, "\\r"),
                '\t' => write!(text, "\\t"),
                '\x0b' => write!(text, "\\v"),
                ..'\u{80}' => write!(text, "\\x{:02x}", u32::from(c)),
                ..'\u{10000}' => write!(text, "\\u{:04x}", u32::from(c)),
                _ => write!(text, "\\U{:08x}", u32::from(c)),
            };
        }
        chunk.invalid().iter().for_each(|byte| text += &format!("\\x{byte:02x}"));
    }
    text + "\""
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected texts are printed by the libraries that the Go server uses.
    #[test]
    fn numbers_look_as_in_go() {
        let durations = [
            (0, "0s"),
            (999, "999ns"),
            (1_500, "1.5µs"),
            (507_330_424, "507.330424ms"),
            (1_000_000_000, "1s"),
            (61_020_000_000, "1m1.02s"),
            (3_600_000_000_000, "1h0m0s"),
        ];
        durations.iter().for_each(|(nanos, text)| assert_eq!(duration(Duration::from_nanos(*nanos)), *text));
        let sizes = [(9, "9 B"), (10, "10 B"), (999, "999 B"), (1000, "1.0 kB"), (20_971_520, "21 MB"), (1_550_000_000, "1.6 GB"), (u64::MAX, "18 EB")];
        sizes.iter().for_each(|(bytes, text)| assert_eq!(size(*bytes), *text));
        assert_eq!(quote("-qB\"\\\n\0é😀".as_bytes()), r#""-qB\"\\\n\x00\u00e9\U0001f600""#);
        assert_eq!(quote(b"\xff\xe2\x82a\x7f"), r#""\xff\xe2\x82a\x7f""#);
    }
    /// A recording of the Go server
    const GO: &str = include_str!("../../tests/compat/stat.txt");

    #[test]
    fn parts_of_the_page_are_as_in_go() {
        let mut text = String::new();
        dht_node(&mut text, &DhtNode {
            address: "0.0.0.0:21100".parse().unwrap(),
            commands: mtorrent_dht::setup_commands().0,
            stats: std::sync::Arc::default(),
        });
        let id = GO.split("\n ID: ").nth(1).unwrap().lines().next().unwrap();
        let text = text.replace(&"0".repeat(40), id);
        assert!(GO.contains(&text), "{text}");

        let mut text = String::new();
        let counts = [7702, 0, 3_148_821, 3_145_728, 3_145_728, 0, 192, 192, 0, 0, 2, 0];
        totals(&mut text, &counts);
        assert!(GO.contains(&text), "{text}");
        text.clear();
        torrent_stats(&mut text, &counts, &super::super::torrent::PeerCounts { total: 1, pending: 0, active: 1, seeders: 1, half_open: 0 });
        assert!(GO.contains(&text), "{text}");
        text.clear();
        let last = LastAnnounce { completed: Instant::now(), interval: Duration::from_millis(1900), result: Ok(1) };
        trackers(&mut text, &std::collections::BTreeMap::from([("http://127.0.0.1:23000/announce".to_owned(), Some(last))]));
        assert!(GO.contains(&text), "{text}");
        text.clear();
        let runs = [(2, "C"), (1, "H"), (5, "R"), (12, "")].map(|(count, state)| (count, state.to_owned())).into();
        pieces(&mut text, &Overview { count: 20, complete: 2, runs, ..Overview::default() });
        assert!(GO.contains(&text), "{text}");
    }

    #[test]
    fn trackers_that_do_not_answer_are_listed() {
        let mut text = String::new();
        let last = LastAnnounce { completed: Instant::now(), interval: Duration::from_millis(299_900), result: Err("no answer".to_owned()) };
        let known = [("http://a/announce".to_owned(), Some(last)), ("udp4://b:1".to_owned(), None)];
        trackers(&mut text, known.iter().map(|(url, last)| (url, last)));
        let want = "Enabled trackers:\n    URL                  Next announce  Last announce\n    \"http://a/announce\"  4m59s          error announcing: no answer\n    \"udp4://b:1\"         anytime        never\n";
        assert_eq!(text, want);
    }

    #[test]
    fn a_span_adds_up() {
        let mut span = Span::default();
        span.set(false);
        assert_eq!(span.total(), Duration::ZERO);
        span.set(true);
        std::thread::sleep(Duration::from_millis(5));
        span.set(true);
        span.set(false);
        let total = span.total();
        assert!(total >= Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(span.total(), total);
    }
}
