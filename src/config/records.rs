//! Records of `config.db`: saved torrents and viewed files.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use utoipa::ToSchema;

/// A v1 info hash, written as 40 lowercase hex digits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InfoHash(pub [u8; 20]);

impl std::fmt::Display for InfoHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl std::str::FromStr for InfoHash {
    type Err = hex::FromHexError;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut hash = [0; 20];
        hex::decode_to_slice(text, &mut hash)?;
        Ok(Self(hash))
    }
}

impl Serialize for InfoHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for InfoHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(serde::de::Error::custom)
    }
}

/// A saved torrent, in the layout Go gives an embedded `torrent.TorrentSpec`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentRecord {
    #[serde(rename = "Trackers")]
    pub trackers: Option<Vec<Option<Vec<String>>>>,
    #[serde(rename = "InfoHash")]
    pub info_hash: InfoHash,
    /// The bencoded info dictionary, `None` until it is known
    #[serde(rename = "InfoBytes", with = "optional_base64")]
    pub info_bytes: Option<Vec<u8>>,
    #[serde(rename = "DisplayName")]
    pub display_name: String,
    #[serde(rename = "ChunkSize")]
    pub chunk_size: i64,
    /// Always null; Go writes the field, so it is kept
    #[serde(rename = "Storage", deserialize_with = "ignore")]
    pub storage: (),

    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub category: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub poster: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub data: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub timestamp: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub size: i64,
}

impl TorrentRecord {
    pub fn trackers(&self) -> impl Iterator<Item = &str> {
        self.trackers.iter().flatten().flatten().flatten().map(String::as_str)
    }

    /// The magnet link with parameters encoded and ordered as Go's `url.Values.Encode` does.
    pub fn magnet(&self) -> String {
        let mut link = format!("magnet:?xt=urn:btih:{}", self.info_hash);
        if !self.display_name.is_empty() {
            link += &format!("&dn={}", query_escape(&self.display_name));
        }
        let mut seen = std::collections::HashSet::new();
        for tracker in self.trackers().filter(|tracker| seen.insert(*tracker)) {
            link += &format!("&tr={}", query_escape(tracker));
        }
        link
    }
}

/// Go's `url.QueryEscape`.
pub fn query_escape(text: &str) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const SET: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~').remove(b' ');
    utf8_percent_encode(text, SET).to_string().replace(' ', "+")
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

fn ignore<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(drop)
}

mod optional_base64 {
    use super::*;

    pub fn serialize<S: Serializer>(value: &Option<Vec<u8>>, serializer: S) -> Result<S::Ok, S::Error> {
        value.as_ref().map(|data| BASE64.encode(data)).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<u8>>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        text.map(|text| BASE64.decode(text)).transpose().map_err(serde::de::Error::custom)
    }
}

/// A viewed file. File indexes start at 1.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Viewed {
    pub hash: String,
    pub file_index: i64,
    /// Playback position in seconds, 0 unless `TrackTimecode` is on
    pub timecode: f64,
}

/// The stored form of one torrent's viewed files: `{"2": 0}`, or `{"2": {}}` in old versions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewedFiles(pub BTreeMap<i64, f64>);

impl ViewedFiles {
    pub fn parse(value: &serde_json::Value) -> Self {
        let entries = value.as_object().into_iter().flatten();
        Self(entries.filter_map(|(index, time)| Some((index.parse().ok()?, time.as_f64().unwrap_or(0.0)))).collect())
    }

    pub fn to_json(&self) -> serde_json::Value {
        self.0.iter().map(|(index, time)| (index.to_string(), serde_json::json!(time))).collect::<serde_json::Map<_, _>>().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gojson;

    /// A record written by the Go server.
    const GO_RECORD: &str = r#"{"Trackers":[["http://127.0.0.1:1/ann"],null],"InfoHash":"18b51b5fb4c93a24861820fefc1d6b274fa849b9","InfoBytes":"ZDQ6bmFtZTQ6U2hvd2U=","DisplayName":"Show \u0026 Tell","ChunkSize":0,"Storage":null,"title":"Show","data":"{}","timestamp":1798234595,"size":1572864}"#;

    #[test]
    fn torrent_record_round_trips() {
        let record: TorrentRecord = serde_json::from_str(GO_RECORD).unwrap();
        assert_eq!(record.info_bytes.as_deref(), Some(&b"d4:name4:Showe"[..]));
        assert_eq!(String::from_utf8(gojson::to_vec(&record).unwrap()).unwrap(), GO_RECORD);
        assert_eq!(
            record.magnet(),
            "magnet:?xt=urn:btih:18b51b5fb4c93a24861820fefc1d6b274fa849b9&dn=Show+%26+Tell&tr=http%3A%2F%2F127.0.0.1%3A1%2Fann"
        );
        assert!(serde_json::from_str::<TorrentRecord>(r#"{"InfoHash":"zz"}"#).is_err());
    }

    #[test]
    fn viewed_reads_both_formats() {
        let parse = |text| ViewedFiles::parse(&serde_json::from_str(text).unwrap());
        assert_eq!(parse(r#"{"2":{},"10":{}}"#), ViewedFiles([(2, 0.0), (10, 0.0)].into()));
        let files = parse(r#"{"2":12.5,"10":0,"1":0}"#);
        // Go orders map keys as strings
        assert_eq!(String::from_utf8(gojson::to_vec(&files.to_json()).unwrap()).unwrap(), r#"{"1":0,"10":0,"2":12.5}"#);
    }
}
