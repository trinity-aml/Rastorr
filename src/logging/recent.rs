//! The last lines of the log, for the web interface.

use super::Level;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Serialize, Serializer};
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use utoipa::ToSchema;

/// How many lines are kept
pub const CAPACITY: usize = 500;
/// Longest line that is kept, in bytes
const MAX_LINE: usize = 4096;

static RECENT: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Entry {
    #[serde(serialize_with = "time")]
    #[schema(value_type = String, format = DateTime)]
    pub time: DateTime<Utc>,
    pub level: Level,
    /// The part of the server it is from, such as `engine` or `web`
    pub sub: String,
    pub msg: String,
    /// As it is in the log
    pub line: String,
}

fn time<S: Serializer>(time: &DateTime<Utc>, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&time.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn recent() -> MutexGuard<'static, VecDeque<Entry>> {
    RECENT.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn add(mut entry: Entry) {
    for text in [&mut entry.msg, &mut entry.line] {
        if text.len() > MAX_LINE {
            text.truncate(text.floor_char_boundary(MAX_LINE));
            text.push('…');
            // or else the whole line stays in memory
            text.shrink_to_fit();
        }
    }
    let mut recent = recent();
    if recent.len() == CAPACITY {
        recent.pop_front();
    }
    recent.push_back(entry);
}

/// Which lines to show.
#[derive(Debug, Default)]
pub struct Filter<'a> {
    /// This level and the more important ones; everything if there is none
    pub level: Option<Level>,
    /// One part of the server; all if empty
    pub sub: &'a str,
    /// Text in the line, in any case
    pub text: &'a str,
    /// Only the newest
    pub limit: usize,
}

/// The lines that fit, oldest first.
pub fn find(filter: &Filter) -> Vec<Entry> {
    select(&recent(), filter)
}

fn select(entries: &VecDeque<Entry>, filter: &Filter) -> Vec<Entry> {
    let text = filter.text.to_lowercase();
    let fits = |entry: &&Entry| {
        filter.level.is_none_or(|level| entry.level <= level)
            && (filter.sub.is_empty() || entry.sub == filter.sub)
            && (text.is_empty() || entry.line.to_lowercase().contains(&text))
    };
    let mut found: Vec<Entry> = entries.iter().rev().filter(fits).take(filter.limit).cloned().collect();
    found.reverse();
    found
}

/// The parts of the server that have written something lately.
pub fn parts() -> BTreeSet<String> {
    recent().iter().map(|entry| entry.sub.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_chosen_by_level_part_and_text() {
        let entry = |(level, sub, msg): (Level, &str, &str)| Entry { time: Utc::now(), level, sub: sub.into(), msg: msg.into(), line: format!("{sub} {msg}") };
        let lines = [
            (Level::Debug, "engine", "Tracker"), (Level::Error, "web", "Ошибка"), (Level::Info, "engine", "torrent added"),
            (Level::Warn, "engine", "no Peers"),
        ];
        let entries = lines.map(entry).into();
        let find = |level, sub, text, limit| -> Vec<String> {
            select(&entries, &Filter { level, sub, text, limit }).into_iter().map(|entry| entry.msg).collect()
        };
        assert_eq!(find(None, "", "", 9), ["Tracker", "Ошибка", "torrent added", "no Peers"]);
        assert_eq!(find(None, "", "", 2), ["torrent added", "no Peers"]);
        assert_eq!(find(Some(Level::Warn), "", "", 9), ["Ошибка", "no Peers"]);
        assert_eq!(find(Some(Level::Info), "engine", "", 9), ["torrent added", "no Peers"]);
        assert_eq!(find(None, "", "ОШИБ", 9), ["Ошибка"]);
        assert_eq!(find(None, "engine", "peers", 9), ["no Peers"]);
        let json = serde_json::to_value(entry(lines[1])).unwrap();
        assert_eq!(json["level"], "error");
        assert!(json["time"].as_str().unwrap().ends_with('Z'), "{json}");
    }

    #[test]
    fn only_the_last_lines_are_kept() {
        let line = |number: usize| Entry { time: Utc::now(), level: Level::Info, sub: "count".into(), msg: number.to_string(), line: "я".repeat(MAX_LINE) };
        (0..CAPACITY + 10).for_each(|number| add(line(number)));
        let found = find(&Filter { sub: "count", limit: usize::MAX, ..Default::default() });
        assert!(recent().len() == CAPACITY && parts().contains("count"));
        assert_eq!(found.last().unwrap().msg, (CAPACITY + 9).to_string());
        assert_eq!(found[0].line.len(), MAX_LINE + "…".len());
        assert!(recent().iter().filter(|entry| entry.sub == "count").all(|entry| entry.line.capacity() < 2 * MAX_LINE));
    }
}
