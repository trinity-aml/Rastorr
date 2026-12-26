//! What the bot says, in the language of the user.

use super::config::write_private;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{Display, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// The key and the text in English and Russian
static TEXTS: LazyLock<HashMap<String, [String; 2]>> =
    LazyLock::new(|| serde_json::from_str(include_str!("texts.json")).expect("texts.json is valid"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    English,
    #[default]
    Russian,
}

impl Language {
    pub fn text(self, key: &'static str) -> &'static str {
        TEXTS.get(key).map_or(key, |texts| &texts[self as usize])
    }

    /// The text with values in place of `%s`, `%d` and `%v`.
    pub fn fill(self, key: &'static str, values: &[&(dyn Display + Sync)]) -> String {
        let mut filled = String::new();
        let mut parts = self.text(key).split('%');
        filled += parts.next().unwrap_or_default();
        let mut values = values.iter();
        for part in parts {
            match values.next().filter(|_| part.starts_with(['s', 'd', 'v'])) {
                Some(value) => {
                    let _ = write!(filled, "{value}{}", &part[1..]);
                }
                None => {
                    filled.push('%');
                    filled += part;
                }
            }
        }
        filled
    }
}

/// The languages users have chosen, kept in `tg_langs.json`.
pub struct Languages {
    path: PathBuf,
    chosen: Mutex<BTreeMap<i64, Language>>,
}

impl Languages {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("tg_langs.json");
        let saved = std::fs::read(&path).ok().and_then(|data| serde_json::from_slice::<HashMap<String, String>>(&data).ok());
        let language = |name: &str| match name {
            "en" => Some(Language::English),
            "ru" => Some(Language::Russian),
            _ => None,
        };
        let chosen = saved.unwrap_or_default().iter().filter_map(|(user, name)| Some((user.parse().ok()?, language(name)?))).collect();
        Self { path, chosen: Mutex::new(chosen) }
    }

    fn chosen(&self) -> MutexGuard<'_, BTreeMap<i64, Language>> {
        self.chosen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn of(&self, user: i64) -> Language {
        self.chosen().get(&user).copied().unwrap_or_default()
    }

    /// Remembers a choice. Writes a file.
    pub fn choose(&self, user: i64, language: Language) {
        let mut chosen = self.chosen();
        chosen.insert(user, language);
        let name = |language: &Language| if *language == Language::English { "en" } else { "ru" };
        let names: BTreeMap<String, &str> = chosen.iter().map(|(user, language)| (user.to_string(), name(language))).collect();
        let saved = serde_json::to_vec(&names).map_err(std::io::Error::from).and_then(|data| write_private(&self.path, &data));
        if let Err(err) = saved {
            tracing::warn!("Cannot write {}: {err}", self.path.display());
        }
    }
}

/// Text for a message, which is HTML.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The beginning of a text, at most `max` bytes.
pub fn cut(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

/// A text of at most `max` bytes, which ends with dots if something is missing.
pub fn shorten(text: &str, max: usize) -> String {
    if text.len() <= max { text.to_owned() } else { format!("{}...", cut(text, max - 3)) }
}

/// The first lines of a text, at most `max` bytes of them.
pub fn cut_lines(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let start = cut(text, max);
    format!("{}\n...", start.rsplit_once('\n').map_or(start, |(lines, _)| lines))
}

/// A size such as `1.5 GiB`, with two digits at least.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if bytes < 10 {
        return format!("{bytes} B");
    }
    let unit = bytes.ilog2() as usize / 10;
    let value = bytes as f64 / 1024_f64.powi(unit as i32);
    let tenths = (value * 10.0 + 0.5).floor() / 10.0;
    let value = if tenths < 10.0 { format!("{tenths:.1}") } else { format!("{:.0}", (value + 0.5).floor()) };
    format!("{value} {}", UNITS[unit])
}

/// The size of a torrent, which may be unknown.
pub fn signed_size(bytes: i64) -> String {
    size(u64::try_from(bytes).unwrap_or(0))
}

/// A speed in bits per second, as the web UI shows it.
pub fn speed(language: Language, bytes: f64) -> String {
    const UNITS: [&str; 5] = ["speed_bps", "speed_kbps", "speed_Mbps", "speed_Gbps", "speed_Tbps"];
    let (mut value, mut unit) = (bytes * 8.0, 0);
    if bytes <= 0.0 {
        value = 0.0;
    }
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.0} {}", language.text(UNITS[unit]))
}

/// A time such as `1h2m3s`.
pub fn duration(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, _) => format!("{minutes}m{seconds}s"),
        _ => format!("{hours}h{minutes}m{seconds}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;

    #[test]
    fn values_are_put_into_texts() {
        let fill = |values: &[&(dyn Display + Sync)]| Language::English.fill("search_more_hint", values);
        assert_eq!(fill(&[&10, &"25"]), "ℹ️ Showing 10 of 25. Click for more results");
        assert_eq!(fill(&[&10]), "ℹ️ Showing 10 of %d. Click for more results");
        assert_eq!(Language::Russian.text("btn_yes"), "Да");
        assert_eq!(Language::Russian.text("no such text"), "no such text");
    }

    #[test]
    fn all_texts_exist_and_fit_in_both_languages() {
        let placeholders = |text: &str| Regex::new("%.").unwrap().find_iter(text).map(|found| found.as_str().to_owned()).collect::<Vec<_>>();
        for (key, [english, russian]) in &*TEXTS {
            assert_eq!(placeholders(english), placeholders(russian), "{key}");
        }
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/telegram");
        let sources = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
        let source: String = sources.filter(|path| path.extension() == Some("rs".as_ref()) && !path.ends_with("api.rs")).map(|path| std::fs::read_to_string(path).unwrap()).collect();
        let used = Regex::new(r#"\b(?:text|fill|note|say|speed)\(\s*"([a-zA-Z0-9_]+)""#).unwrap();
        let unknown: Vec<&str> = used.captures_iter(&source).map(|found| found.get(1).unwrap().as_str()).filter(|key| !TEXTS.contains_key(*key)).collect();
        assert_eq!(unknown, Vec::<&str>::new());
        let unused: Vec<&String> = TEXTS.keys().filter(|key| !source.contains(&format!("\"{key}\""))).collect();
        assert_eq!(unused, Vec::<&String>::new());
    }

    #[test]
    fn sizes_and_times_look_as_in_the_go_server() {
        let sizes = [0, 9, 10, 1023, 1024, 1536, 10_188, 10_189, 10 << 10, 1 << 30, 2_147_483_647, u64::MAX].map(size);
        assert_eq!(sizes, ["0 B", "9 B", "10 B", "1023 B", "1.0 KiB", "1.5 KiB", "9.9 KiB", "10 KiB", "10 KiB", "1.0 GiB", "2.0 GiB", "16 EiB"]);
        assert_eq!([0, 59, 60, 3725].map(duration), ["0s", "59s", "1m0s", "1h2m5s"]);
        let speeds = [-1.0, 100.0, 125_000.0, 1_250_000.0].map(|bytes| speed(Language::English, bytes));
        assert_eq!(speeds, ["0 bps", "800 bps", "1 Mbps", "10 Mbps"]);
        assert_eq!([cut_lines("a\nb", 3), cut_lines("a\nb\nc", 4), cut_lines("a\nbcd", 4)], ["a\nb", "a\nb\n...", "a\n..."]);
        assert_eq!((shorten("абв", 6), shorten("абвг", 7), cut("абв", 3)), ("абв".to_owned(), "аб...".to_owned(), "а"));
    }

    #[test]
    fn languages_are_remembered() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tg_langs.json"), r#"{"1":"en","x":"en","2":"de"}"#).unwrap();
        let languages = Languages::load(dir.path());
        assert_eq!([1, 2].map(|user| languages.of(user)), [Language::English, Language::Russian]);
        languages.choose(5, Language::English);
        assert_eq!(Languages::load(dir.path()).of(5), Language::English);
        assert_eq!(std::fs::read_to_string(dir.path().join("tg_langs.json")).unwrap(), r#"{"1":"en","5":"en"}"#);
    }
}
