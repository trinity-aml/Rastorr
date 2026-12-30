//! Subtitles: what comes from GStreamer or from a file, and segments of WebVTT made of it.

use regex::Regex;
use std::collections::HashSet;
use std::fmt::Write;
use std::ops::Range;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::watch;

const SECOND: u64 = 1_000_000_000;
/// More than this without a complete entry is not kept.
const MAX_PENDING: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Cue {
    start: u64,
    end: u64,
    text: String,
}

#[derive(Default)]
struct State {
    /// The start of an entry that is not complete yet
    pending: String,
    cues: Vec<Cue>,
    seen: HashSet<Cue>,
    /// Until where in the film all subtitles are known
    known_until: u64,
    is_closed: bool,
}

/// The subtitles of one track
pub struct Store(watch::Sender<State>);

impl Default for Store {
    fn default() -> Self {
        Self(watch::Sender::new(State::default()))
    }
}

impl Store {
    /// The subtitles of a whole file, unless there are none in it.
    pub fn complete(vtt: &str) -> Option<Self> {
        let store = Self::default();
        // the last entry needs an empty line after it as well
        store.add(&format!("{vtt}\n\n"), 0, 0);
        store.0.send_modify(|state| state.known_until = u64::MAX);
        let is_empty = store.0.borrow().cues.is_empty();
        (!is_empty).then_some(store)
    }

    /// Nobody has to wait for more.
    pub fn close(&self) {
        self.0.send_modify(|state| state.is_closed = true);
    }

    /// Sets until where the subtitles are known, after a jump in the film.
    pub fn reset(&self, time: u64) {
        self.0.send_if_modified(|state| std::mem::replace(&mut state.known_until, time) != time);
    }

    /// The same when it goes on.
    pub fn advance(&self, time: u64) {
        self.0.send_if_modified(|state| {
            let is_later = time > state.known_until;
            state.known_until = state.known_until.max(time);
            is_later
        });
    }

    /// Takes WebVTT that may start and end in the middle of an entry. Its times can count from the
    /// last jump, which was to `offset`: then they are more than `max_back` before it.
    pub fn add(&self, vtt: &str, offset: u64, max_back: u64) {
        if vtt.trim().is_empty() {
            return;
        }
        self.0.send_modify(|state| state.add(&vtt.replace("\r\n", "\n").replace('\r', "\n"), offset, max_back));
    }

    /// Waits until the subtitles are known up to a time, but not longer than `limit`. `false` if
    /// there will be no more.
    pub async fn wait(&self, time: u64, limit: Duration) -> bool {
        let mut state = self.0.subscribe();
        let _ = tokio::time::timeout(limit, state.wait_for(|state| state.is_closed || state.known_until >= time)).await;
        !self.0.borrow().is_closed
    }

    /// The segment of WebVTT for a part of the film
    pub fn segment(&self, part: &Range<u64>) -> String {
        let mut text = empty_segment(part.start);
        for cue in &self.0.borrow().cues {
            let (start, end) = (cue.start.max(part.start), cue.end.min(part.end));
            if start < end {
                let _ = write!(text, "{} --> {}\n{}\n\n", clock(start - part.start), clock(end - part.start), cue.text);
            }
        }
        text
    }
}

impl State {
    fn add(&mut self, vtt: &str, offset: u64, max_back: u64) {
        static ENTRY: LazyLock<Regex> = LazyLock::new(|| {
            // the hours may be left out
            let time = r"((?:[0-9]{2,}:)?[0-9]{2}:[0-9]{2}[.,][0-9]{3})";
            let entry = format!(r"(?ms)(?:^|\n)(?:[^\n]*\n)?{time}[ \t]+-->[ \t]+{time}[^\n]*\n(.*?)(?:\n[ \t]*\n)");
            Regex::new(&entry).expect("the pattern is valid")
        });
        let vtt = std::mem::take(&mut self.pending) + vtt;
        let mut used = 0;
        for entry in ENTRY.captures_iter(&vtt) {
            used = entry.get(0).map_or(used, |whole| whole.end());
            let text = entry[3].trim();
            let Some((mut start, mut end)) = parse_clock(&entry[1]).zip(parse_clock(&entry[2])) else { continue };
            if end <= start || text.is_empty() {
                continue;
            }
            if start < offset.saturating_sub(max_back) {
                (start, end) = (start.saturating_add(offset), end.saturating_add(offset));
            }
            let cue = Cue { start, end, text: text.to_owned() };
            if self.seen.insert(cue.clone()) {
                self.cues.push(cue);
            }
        }
        let mut rest = &vtt[used..];
        if rest.len() > MAX_PENDING {
            let excess = rest.len() - MAX_PENDING;
            let line = rest.bytes().skip(excess).position(|byte| byte == b'\n').map(|line| excess + line + 1);
            let start = line.or_else(|| (excess..rest.len()).find(|index| rest.is_char_boundary(*index)));
            rest = &rest[start.unwrap_or(rest.len())..];
        }
        self.pending = rest.to_owned();
    }
}

/// A segment with nothing to show
pub fn empty_segment(start: u64) -> String {
    let ticks = u128::from(start) * 90_000 / u128::from(SECOND);
    format!("WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:{ticks}\n\n")
}

fn parse_clock(text: &str) -> Option<u64> {
    let (time, millis) = text.split_once(['.', ','])?;
    let mut parts = time.rsplit(':').map(str::parse::<u64>);
    let (seconds, minutes, hours) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next().unwrap_or(Ok(0)).ok()?);
    if minutes > 59 || seconds > 59 {
        return None;
    }
    let seconds = hours.checked_mul(3600)?.checked_add(minutes * 60 + seconds)?;
    seconds.checked_mul(SECOND)?.checked_add(millis.parse::<u64>().ok()? * 1_000_000)
}

fn clock(time: u64) -> String {
    let millis = time / 1_000_000;
    let seconds = millis / 1000;
    format!("{:02}:{:02}:{:02}.{:03}", seconds / 3600, seconds / 60 % 60, seconds % 60, millis % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:";

    #[test]
    fn a_segment_has_what_is_shown_in_it() {
        let store = Store::default();
        store.add("WEBVTT\n\n1\n00:00:01.000 --> 00:00:04.500 line:0\nfirst\nline\n\n00:00:05.", 0, 0);
        store.add("000 --> 00:00:07,250\r\nsecond\r\n\r\n00:00:08.000 --> 00:00:09.000\nnot complete", 0, 0);
        let part = |start: u64, end: u64| store.segment(&(start * SECOND..end * SECOND));
        assert_eq!(part(0, 2), format!("{START}0\n\n00:00:01.000 --> 00:00:02.000\nfirst\nline\n\n"));
        assert_eq!(part(4, 6), format!("{START}360000\n\n00:00:00.000 --> 00:00:00.500\nfirst\nline\n\n00:00:01.000 --> 00:00:02.000\nsecond\n\n"));
        assert_eq!(part(8, 10), format!("{START}720000\n\n"));
        store.add("\n\n", 0, 0);
        assert_eq!(part(8, 10), format!("{START}720000\n\n"), "nothing but empty lines is left out");
        store.add("\n\nWEBVTT", 0, 0);
        assert!(part(8, 10).ends_with("not complete\n\n"));
    }

    #[test]
    fn times_after_a_jump() {
        let store = Store::default();
        let entry = "00:00:02.000 --> 00:00:03.000\ntext\n\n";
        store.add(entry, 100 * SECOND, 6 * SECOND);
        // the same again, but with the time of the film
        store.add("00:01:42.000 --> 00:01:43.000\ntext\n\n", 100 * SECOND, 6 * SECOND);
        let text = store.segment(&(100 * SECOND..106 * SECOND));
        assert_eq!(text.matches("00:00:02.000 --> 00:00:03.000\ntext").count(), 1, "{text}");
        // so soon after the start both are the same
        store.add(entry, 5 * SECOND, 6 * SECOND);
        assert!(store.segment(&(0..6 * SECOND)).contains("00:00:02.000"));
    }

    #[test]
    fn endless_text_is_not_kept() {
        let store = Store::default();
        store.add(&"ж".repeat(MAX_PENDING), 0, 0);
        assert_eq!(store.0.borrow().pending.len(), MAX_PENDING);
        store.add(&format!("ы\n{}", "x".repeat(MAX_PENDING - 10)), 0, 0);
        assert!(store.0.borrow().pending.starts_with('x'));
    }

    #[test]
    fn times() {
        assert_eq!(parse_clock("01:02:03.004"), Some(3_723_004_000_000));
        assert_eq!(parse_clock("02:03.004"), Some(123_004_000_000));
        assert_eq!((parse_clock("00:60:00.000"), parse_clock("99999999999999999:00:00.000")), (None, None));
        assert_eq!(clock(360_061_234_999_999), "100:01:01.234");
        assert!(Store::complete("WEBVTT\n\n").is_none());
        let whole = Store::complete("WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nlast").unwrap();
        assert!(whole.segment(&(0..SECOND * 2)).contains("last"));
        let short = Store::complete("WEBVTT\n\n00:01.000 --> 00:02.000\nlast").unwrap();
        assert_eq!(short.segment(&(0..SECOND * 2)), whole.segment(&(0..SECOND * 2)));
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_what_is_not_known_yet() {
        let store = std::sync::Arc::new(Store::default());
        let limit = Duration::from_secs(5);
        let later = std::sync::Arc::clone(&store);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            later.advance(10);
            tokio::time::sleep(Duration::from_secs(1)).await;
            later.close();
        });
        let start = tokio::time::Instant::now();
        assert!(store.wait(10, limit).await);
        assert_eq!(start.elapsed().as_secs(), 1);
        store.advance(5);
        assert!(store.wait(10, limit).await, "it does not go back");
        assert!(!store.wait(20, limit).await);
        assert_eq!(start.elapsed().as_secs(), 2);
        let store = Store::default();
        assert!(store.wait(1, limit).await);
        assert_eq!(start.elapsed().as_secs(), 7);
    }
}
