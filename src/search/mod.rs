//! Search for torrents: the RuTor database, Torznab indexers and JacRed.

pub mod jacred;
pub mod rutor;
pub mod torznab;

use crate::app::App;
use crate::config::BtSets;
use crate::web::query::Query;
use chrono::{DateTime, FixedOffset, SecondsFormat};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use utoipa::ToSchema;

/// A torrent that was found. The RuTor database has the same layout.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct TorrentDetails {
    pub title: String,
    pub name: String,
    pub names: Option<Vec<String>>,
    pub categories: String,
    /// For people, such as `1.4 GiB`
    pub size: String,
    #[schema(value_type = String, format = DateTime)]
    #[serde(serialize_with = "as_go_time", deserialize_with = "from_go_time")]
    pub create_date: DateTime<FixedOffset>,
    pub tracker: String,
    pub link: String,
    pub year: i64,
    pub peer: i64,
    pub seed: i64,
    pub magnet: String,
    pub hash: String,
    #[serde(rename = "IMDBID")]
    pub imdb_id: String,
    pub video_quality: i64,
    pub audio_quality: i64,
}

/// The list of RuTor has no pages: a short word would bring tens of thousands of torrents
const MAX_OF_RUTOR: usize = 1000;

/// Where to search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sources {
    pub rutor: bool,
    pub torznab: bool,
    pub jacred: bool,
}

impl Sources {
    /// All that are switched on.
    pub fn enabled(sets: &BtSets) -> Self {
        Self { rutor: sets.enable_rutor_search, torznab: sets.enable_torznab_search, jacred: sets.enable_jacred_search }
    }

    pub fn names(self) -> Vec<&'static str> {
        let names = [(self.rutor, "RuTor"), (self.torznab, "Torznab"), (self.jacred, "JacRed")];
        names.into_iter().filter(|(is_used, _)| *is_used).map(|(_, name)| name).collect()
    }

    /// Asks all of them at once. `options` are for the Torznab indexers.
    pub async fn search(self, app: &App, query: &str, options: torznab::Options<'_>) -> Vec<TorrentDetails> {
        let sets = app.store.sets();
        let indexers = sets.torznab_urls.as_deref().unwrap_or_default();
        let rutor = async { if self.rutor { app.rutor.search(query, MAX_OF_RUTOR).await } else { Vec::new() } };
        let torznab = async { if self.torznab { torznab::search(indexers, query, options).await } else { Vec::new() } };
        let jacred = async { if self.jacred { jacred::search(&sets, query).await } else { Vec::new() } };
        <[_; 3]>::from(futures_util::join!(rutor, torznab, jacred)).concat()
    }
}

fn format_size(bytes: i64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let (mut size, mut unit) = (bytes as f64 / 1024.0, 0);
    while size >= 1024.0 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

fn magnet_hash(magnet: &str) -> Option<String> {
    let query = Query::new(Some(magnet.strip_prefix("magnet:?")?));
    query.all("xt").find_map(|topic| topic.strip_prefix("urn:btih:")).map(str::to_owned)
}

/// RFC 3339 without zeros at the end of the fraction.
fn as_go_time<S: Serializer>(time: &DateTime<FixedOffset>, serializer: S) -> Result<S::Ok, S::Error> {
    let text = time.to_rfc3339_opts(SecondsFormat::Nanos, true);
    let (seconds, rest) = text.split_once('.').unwrap_or((&text, ""));
    let zone = rest.trim_start_matches(|char: char| char.is_ascii_digit());
    let fraction = rest[..rest.len() - zone.len()].trim_end_matches('0');
    let point = if fraction.is_empty() { "" } else { "." };
    serializer.collect_str(&format_args!("{seconds}{point}{fraction}{zone}"))
}

fn from_go_time<'de, D: Deserializer<'de>>(deserializer: D) -> Result<DateTime<FixedOffset>, D::Error> {
    let text = String::deserialize(deserializer)?;
    DateTime::parse_from_rfc3339(&text).map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_as_go_does() {
        for time in ["2024-01-02T03:04:05Z", "2024-01-02T03:04:05.12Z", "2024-01-02T03:04:05.000000001+03:00"] {
            let json = format!(r#"{{"CreateDate":"{time}","IMDBID":"tt1"}}"#);
            let details: TorrentDetails = serde_json::from_str(&json).unwrap();
            let written = serde_json::to_value(&details).unwrap();
            assert_eq!((written["CreateDate"].as_str(), written["IMDBID"].as_str()), (Some(time), Some("tt1")));
        }
    }
}
