//! Runs `ffprobe`, if there is one, to learn about media files.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Semaphore;
use utoipa::ToSchema;

const TIMEOUT: Duration = Duration::from_secs(60);
/// Every ffprobe reads its film from the network and holds a place in the cache; the others wait.
static PLACES: Semaphore = Semaphore::const_new(4);

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("ffprobe binary not found")]
    Missing,
    #[error("error running ffprobe: {0}")]
    Run(#[from] std::io::Error),
    #[error("error running {} [{}] {}", binary.display(), message, describe(*status))]
    Failed { binary: PathBuf, message: String, status: ExitStatus },
    #[error("ffprobe has taken too long")]
    Timeout,
    #[error("error parsing ffprobe output: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("no format data found in ffprobe output")]
    NoFormat,
}

fn describe(status: ExitStatus) -> String {
    status.code().map_or_else(|| status.to_string(), |code| format!("exit status {code}"))
}

/// From `PATH`, or next to the server.
static BINARY: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let name = format!("ffprobe{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let own_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_owned));
    let found = std::env::split_paths(&path).chain(own_dir).map(|dir| dir.join(&name)).find(|file| is_executable(file));
    match &found {
        Some(path) => tracing::debug!("Found {}", path.display()),
        None => tracing::info!("ffprobe not found"),
    }
    found
});

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

pub fn exists() -> bool {
    BINARY.is_some()
}

/// Asks ffprobe about streams, format and chapters.
pub async fn probe(url: &str) -> Result<ProbeData, ProbeError> {
    run(BINARY.as_ref().ok_or(ProbeError::Missing)?, url).await
}

async fn run(binary: &Path, url: &str) -> Result<ProbeData, ProbeError> {
    // fails only if the semaphore is closed, which nobody does
    let _place = PLACES.acquire().await;
    let mut command = Command::new(binary);
    command
        .args(["-loglevel", "fatal", "-print_format", "json", "-show_format", "-show_streams", "-show_chapters"])
        .arg(url)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(TIMEOUT, command.output()).await.map_err(|_| ProbeError::Timeout)??;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(ProbeError::Failed { binary: binary.to_owned(), message, status: output.status });
    }
    let data: ProbeData = serde_json::from_slice(&output.stdout)?;
    if data.format.is_none() { Err(ProbeError::NoFormat) } else { Ok(data) }
}

// The fields are those of go-ffprobe, which the Go server answers with: some are there even if
// ffprobe knows nothing, others only if they are not empty, and the rest is left out.

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct ProbeData {
    pub streams: Option<Vec<Stream>>,
    pub format: Option<Format>,
    pub chapters: Option<Vec<Chapter>>,
}

#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
#[serde(default)]
pub struct Format {
    pub filename: String,
    pub nb_streams: i64,
    pub nb_programs: i64,
    pub format_name: String,
    pub format_long_name: String,
    #[serde(default = "zero", deserialize_with = "seconds")]
    pub start_time: String,
    #[serde(default = "zero", deserialize_with = "seconds")]
    pub duration: String,
    pub size: String,
    pub bit_rate: String,
    pub probe_score: i64,
    #[schema(value_type = Object)]
    pub tags: Option<Map<String, Value>>,
}

#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
#[serde(default)]
pub struct Stream {
    pub index: i64,
    pub id: String,
    pub codec_name: String,
    pub codec_long_name: String,
    /// video, audio, subtitle, data or attachment
    pub codec_type: String,
    pub codec_time_base: String,
    pub codec_tag_string: String,
    pub codec_tag: String,
    pub r_frame_rate: String,
    pub avg_frame_rate: String,
    pub time_base: String,
    pub start_pts: i64,
    pub start_time: String,
    pub duration_ts: i64,
    pub duration: String,
    pub bit_rate: String,
    pub bits_per_raw_sample: String,
    pub nb_frames: String,
    pub disposition: Disposition,
    #[schema(value_type = Object)]
    pub tags: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "is_empty")]
    pub field_order: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub profile: String,
    pub width: i64,
    pub height: i64,
    #[serde(skip_serializing_if = "is_empty")]
    pub has_b_frames: i64,
    #[serde(skip_serializing_if = "is_empty")]
    pub sample_aspect_ratio: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub display_aspect_ratio: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub pix_fmt: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub level: i64,
    #[serde(skip_serializing_if = "is_empty")]
    pub color_range: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub color_space: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub color_transfer: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub color_primaries: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub sample_fmt: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub sample_rate: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub channels: i64,
    #[serde(skip_serializing_if = "is_empty")]
    pub channel_layout: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub bits_per_sample: i64,
    #[serde(skip_serializing_if = "is_empty", deserialize_with = "side_data")]
    #[schema(value_type = Vec<Object>)]
    pub side_data_list: Vec<Value>,
}

#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
#[serde(default)]
pub struct Disposition {
    pub default: i64,
    pub dub: i64,
    pub original: i64,
    pub comment: i64,
    pub lyrics: i64,
    pub karaoke: i64,
    pub forced: i64,
    pub hearing_impaired: i64,
    pub visual_impaired: i64,
    pub clean_effects: i64,
    pub attached_pic: i64,
}

#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
#[serde(default)]
pub struct Chapter {
    pub id: i64,
    pub time_base: String,
    #[serde(default = "zero", deserialize_with = "seconds")]
    pub start_time: String,
    #[serde(default = "zero", deserialize_with = "seconds")]
    pub end_time: String,
    #[schema(value_type = Object)]
    pub tags: Option<Map<String, Value>>,
}

fn is_empty<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn zero() -> String {
    "0".to_owned()
}

/// A number in a string without zeros at the end: `20.023000` becomes `20.023`.
fn seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let text = String::deserialize(deserializer)?;
    text.parse::<f64>().map(|number| number.to_string()).map_err(serde::de::Error::custom)
}

fn side_data<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Value>, D::Error> {
    let list: Vec<Map<String, Value>> = Vec::deserialize(deserializer)?;
    Ok(list.into_iter().map(|data| Value::Object(known_side_data(data))).collect())
}

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Integer,
    Flag,
    /// Left out if it is 0
    MaybeInteger,
    /// A fraction such as `34000/50000`, left out if it is 0
    MaybeFraction,
}

/// Keeps the fields the Go server knows for this type of data; unknown types stay as they are.
fn known_side_data(data: Map<String, Value>) -> Map<String, Value> {
    use Kind::*;
    let kind = data.get("side_data_type").and_then(Value::as_str).unwrap_or_default();
    let fields: &[(&str, Kind)] = match kind {
        "Display Matrix" => &[("displaymatrix", Text), ("rotation", Integer)],
        "Stereo 3D" => &[("type", Text), ("inverted", Flag)],
        "Spherical Mapping" => &[
            ("projection", Text),
            ("padding", MaybeInteger),
            ("bound_left", MaybeInteger),
            ("bound_top", MaybeInteger),
            ("bound_right", MaybeInteger),
            ("bound_bottom", MaybeInteger),
            ("yaw", MaybeInteger),
            ("pitch", MaybeInteger),
            ("roll", MaybeInteger),
        ],
        "Skip Samples" => &[("skip_samples", Integer), ("discard_padding", Integer), ("skip_reason", Integer), ("discard_reason", Integer)],
        "Mastering display metadata" => &[
            ("red_x", MaybeFraction),
            ("red_y", MaybeFraction),
            ("green_x", MaybeFraction),
            ("green_y", MaybeFraction),
            ("blue_x", MaybeFraction),
            ("blue_y", MaybeFraction),
            ("white_point_x", MaybeFraction),
            ("white_point_y", MaybeFraction),
            ("min_luminance", MaybeFraction),
            ("max_luminance", MaybeFraction),
        ],
        "Content light level metadata" => &[("max_content", MaybeInteger), ("max_average", MaybeInteger)],
        _ => return data,
    };
    let mut known = Map::from_iter([("side_data_type".to_owned(), kind.into())]);
    for (name, kind) in fields {
        let value = data.get(*name).unwrap_or(&Value::Null);
        let value: Value = match kind {
            Text => value.as_str().unwrap_or_default().into(),
            Integer | MaybeInteger => (number(value) as i64).into(),
            Flag => (value.as_bool() == Some(true) || matches!(value.as_str(), Some("yes" | "true" | "1")) || number(value) != 0.0).into(),
            MaybeFraction => match number(value) {
                whole if whole.fract() == 0.0 => (whole as i64).into(),
                number => number.into(),
            },
        };
        if !(matches!(kind, MaybeInteger | MaybeFraction) && value.as_i64() == Some(0)) {
            known.insert((*name).to_owned(), value);
        }
    }
    known
}

fn number(value: &Value) -> f64 {
    let parse = |text: &str| text.trim().parse::<f64>().unwrap_or(0.0);
    match value {
        Value::String(text) => match text.split_once('/') {
            Some((above, below)) if parse(below) != 0.0 => parse(above) / parse(below),
            _ => parse(text),
        },
        other => other.as_f64().unwrap_or(0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[tokio::test]
    async fn only_four_run_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (binary, log) = (dir.path().join("probe"), dir.path().join("log"));
        let script = format!("#!/bin/sh\necho 1 >> '{0}'\nsleep 0.2\necho -1 >> '{0}'\necho '{{\"format\":{{}}}}'\n", log.display());
        // written by another program: this one may be starting programs in other tests, which hold the file open
        let write = ["-c", "printf %s \"$1\" > \"$2\" && chmod +x \"$2\"", "sh", &script, binary.to_str().unwrap()];
        assert!(std::process::Command::new("sh").args(write).status().unwrap().success());
        let all = futures_util::future::join_all((0..10).map(|_| run(&binary, "http://127.0.0.1/"))).await;
        all.into_iter().for_each(|result| assert!(result.unwrap().format.is_some()));
        let changes = std::fs::read_to_string(&log).unwrap();
        let running = changes.lines().scan(0, |running, line| {
            *running += line.parse::<i32>().unwrap();
            Some(*running)
        });
        assert_eq!(running.max(), Some(4));
    }

    #[test]
    fn answers_have_the_fields_of_the_go_server() {
        let printed = json!({
            "streams": [{
                "index": 0, "codec_name": "hevc", "codec_type": "video", "width": 3840, "has_b_frames": 0, "is_avc": "false", "level": -99,
                "disposition": {"default": 1, "captions": 0},
                "side_data_list": [
                    {"side_data_type": "Mastering display metadata", "red_x": "34000/50000", "min_luminance": "0/1", "max_luminance": "10000000/10000"},
                    {"side_data_type": "Content light level metadata", "max_content": 1000, "max_average": 0},
                    {"side_data_type": "DOVI configuration record", "dv_profile": 8},
                    {"side_data_type": "Stereo 3D", "type": "side by side", "inverted": 1, "view": "packed"},
                ],
            }],
            "chapters": [],
            "format": {"filename": "f", "duration": "20.023000", "start_time": "-0.007000", "nb_stream_groups": 0},
        });
        let data: ProbeData = serde_json::from_value(printed).unwrap();
        let expected = json!({
            "streams": [{
                "index": 0, "id": "", "codec_name": "hevc", "codec_long_name": "", "codec_type": "video", "codec_time_base": "",
                "codec_tag_string": "", "codec_tag": "", "r_frame_rate": "", "avg_frame_rate": "", "time_base": "", "start_pts": 0,
                "start_time": "", "duration_ts": 0, "duration": "", "bit_rate": "", "bits_per_raw_sample": "", "nb_frames": "",
                "disposition": {
                    "default": 1, "dub": 0, "original": 0, "comment": 0, "lyrics": 0, "karaoke": 0, "forced": 0, "hearing_impaired": 0,
                    "visual_impaired": 0, "clean_effects": 0, "attached_pic": 0,
                },
                "tags": null, "width": 3840, "height": 0, "level": -99,
                "side_data_list": [
                    {"side_data_type": "Mastering display metadata", "red_x": 0.68, "max_luminance": 1000},
                    {"side_data_type": "Content light level metadata", "max_content": 1000},
                    {"side_data_type": "DOVI configuration record", "dv_profile": 8},
                    {"side_data_type": "Stereo 3D", "type": "side by side", "inverted": true},
                ],
            }],
            "format": {
                "filename": "f", "nb_streams": 0, "nb_programs": 0, "format_name": "", "format_long_name": "", "start_time": "-0.007",
                "duration": "20.023", "size": "", "bit_rate": "", "probe_score": 0, "tags": null,
            },
            "chapters": [],
        });
        assert_eq!(serde_json::to_value(data).unwrap(), expected);
    }
}
