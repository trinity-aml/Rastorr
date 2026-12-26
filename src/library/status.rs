//! What clients are told about a torrent. Names, order and presence of the fields are those of
//! the Go server.

use crate::config::TorrentRecord;
use crate::engine::cache::{PieceState, ReaderState};
use crate::engine::metainfo::{Info, Spec};
use serde::{Deserialize, Serialize, Serializer};
use std::collections::BTreeMap;
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stat {
    #[default]
    Added,
    GettingInfo,
    Preload,
    Working,
    Closed,
    /// Only saved, not running
    InDb,
}

impl Stat {
    fn text(self) -> &'static str {
        match self {
            Self::Added => "Torrent added",
            Self::GettingInfo => "Torrent getting info",
            Self::Preload => "Torrent preload",
            Self::Working => "Torrent working",
            Self::Closed => "Torrent closed",
            Self::InDb => "Torrent in db",
        }
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// The state of a torrent. Except for the first ones, fields that are zero are left out.
#[derive(Clone, Debug, Default, Serialize, ToSchema)]
pub struct TorrentStatus {
    pub title: String,
    pub category: String,
    pub poster: String,
    #[serde(skip_serializing_if = "is_default")]
    pub data: String,
    /// Unix time when it was added
    pub timestamp: i64,
    #[serde(skip_serializing_if = "is_default")]
    pub name: String,
    #[serde(skip_serializing_if = "is_default")]
    pub hash: String,
    /// A `torrs://` link without the scheme
    #[serde(skip_serializing_if = "is_default")]
    pub torrs_hash: String,
    /// 0 - added, 1 - getting info, 2 - preload, 3 - working, 4 - closed, 5 - in db
    #[serde(serialize_with = "as_number")]
    #[schema(value_type = u8)]
    pub stat: Stat,
    pub stat_string: &'static str,
    #[serde(skip_serializing_if = "is_default")]
    pub loaded_size: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub torrent_size: i64,
    #[serde(skip_serializing_if = "is_default")]
    pub preloaded_bytes: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub preload_size: u64,
    /// Bytes per second
    #[serde(skip_serializing_if = "is_default")]
    pub download_speed: f64,
    /// Bytes per second
    #[serde(skip_serializing_if = "is_default")]
    pub upload_speed: f64,
    #[serde(skip_serializing_if = "is_default")]
    pub total_peers: usize,
    #[serde(skip_serializing_if = "is_default")]
    pub pending_peers: usize,
    #[serde(skip_serializing_if = "is_default")]
    pub active_peers: usize,
    #[serde(skip_serializing_if = "is_default")]
    pub connected_seeders: usize,
    #[serde(skip_serializing_if = "is_default")]
    pub half_open_peers: usize,
    #[serde(skip_serializing_if = "is_default")]
    pub bytes_written: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub bytes_written_data: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub bytes_read: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub bytes_read_data: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub bytes_read_useful_data: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub chunks_written: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub chunks_read: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub chunks_read_useful: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub chunks_read_wasted: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub pieces_dirtied_good: u64,
    #[serde(skip_serializing_if = "is_default")]
    pub pieces_dirtied_bad: u64,
    /// Known only during preload and if ffprobe is there
    #[serde(skip_serializing_if = "is_default")]
    pub duration_seconds: f64,
    #[serde(skip_serializing_if = "is_default")]
    pub bit_rate: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub file_stats: Vec<FileStat>,
}

fn as_number<S: Serializer>(stat: &Stat, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_u8(*stat as u8)
}

impl TorrentStatus {
    pub fn with_stat(stat: Stat) -> Self {
        Self { stat, stat_string: stat.text(), ..Self::default() }
    }

    pub fn of_record(record: &TorrentRecord) -> Self {
        Self {
            title: record.title.clone(),
            category: record.category.clone(),
            poster: record.poster.clone(),
            data: record.data.clone(),
            timestamp: record.timestamp,
            hash: record.info_hash.to_string(),
            torrent_size: record.size,
            ..Self::with_stat(Stat::InDb)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FileStat {
    /// Starts at 1
    #[serde(default, skip_serializing_if = "is_default")]
    pub id: usize,
    #[serde(default, skip_serializing_if = "is_default")]
    pub path: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub length: u64,
}

pub fn file_stats(info: &Info) -> Vec<FileStat> {
    let stat = |(i, file): (usize, &crate::engine::metainfo::TorrentFile)| FileStat {
        id: i + 1,
        path: file.path.clone(),
        length: file.length,
    };
    info.files.iter().enumerate().map(stat).collect()
}

/// The files of a saved torrent, if they are known: from its info or from `data`.
pub fn saved_files(record: &TorrentRecord) -> Option<Vec<FileStat>> {
    if let Some(info) = Spec::from_record(record).info {
        return Some(file_stats(&info));
    }
    let files = serde_json::from_str::<SavedFiles>(&record.data).ok()?.torrserver.files?;
    Some(files).filter(|files| !files.is_empty() && files.iter().all(|file| file.id > 0))
}

/// What the web UI draws the cache from.
#[derive(Clone, Debug, Serialize, ToSchema)]
#[serde(rename_all = "PascalCase")]
pub struct CacheState {
    pub hash: String,
    pub capacity: u64,
    pub filled: u64,
    pub pieces_length: u64,
    pub pieces_count: u32,
    pub torrent: TorrentStatus,
    #[schema(value_type = Object)]
    pub pieces: BTreeMap<u32, PieceState>,
    #[schema(value_type = Vec<Object>)]
    pub readers: Vec<ReaderState>,
}

/// The files of a torrent as they are saved in `data` if a client has not set its own.
#[derive(Serialize, Deserialize)]
pub struct SavedFiles {
    #[serde(rename = "TorrServer")]
    torrserver: Files,
}

#[derive(Serialize, Deserialize)]
struct Files {
    #[serde(rename = "Files")]
    files: Option<Vec<FileStat>>,
}

impl SavedFiles {
    pub fn new(info: Option<&Info>) -> Self {
        Self { torrserver: Files { files: info.map(file_stats) } }
    }
}

/// A number of bytes for people, as Go's `utils.Format` writes it.
pub fn format_bytes(bytes: f64) -> String {
    const UNITS: [&str; 6] = ["KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes == 0.0 {
        return "0".to_owned();
    }
    if bytes < 1024.0 {
        return format!("{bytes:.0}B");
    }
    let (mut value, mut unit) = (bytes / 1024.0, 0);
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.2}{}", UNITS[unit])
}
