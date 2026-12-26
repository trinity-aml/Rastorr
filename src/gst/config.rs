//! What a user can set for GStreamer.

use crate::gojson::{self, DecodeError, GoFields};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use utoipa::ToSchema;

const MIN_VERSION: f64 = 1.22;
const SECOND: u64 = 1_000_000_000;

/// How films are converted. Names and order of the fields are those of the Go server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "PascalCase", default)]
pub struct Config {
    /// The version of GStreamer that is assumed until it is loaded, such as `1.22`
    #[serde(rename = "GSTVersion")]
    pub gst_version: f64,
    /// The folder of GStreamer if it is in an unusual place. Takes effect after a restart
    #[serde(rename = "GSTPath")]
    pub gst_path: String,
    /// The address films are read from: `stream` or `play`
    pub source: String,
    /// How many films are converted at once, 0 for any number
    pub max_tasks: i64,
    /// When a film nobody watches is paused
    pub inactive_minutes: i64,
    #[serde(rename = "AACBitrateKbps")]
    pub aac_bitrate_kbps: i64,
    /// 0 for as many as the film has
    #[serde(rename = "AACChannels")]
    pub aac_channels: i64,
    /// 0 for that of the film
    #[serde(rename = "AACSamplerate")]
    pub aac_samplerate: i64,
    pub segment_seconds: i64,
    /// By how many seconds segments may run ahead of their numbers before they are made shorter
    pub segment_diff: i64,
    pub subtitles: bool,
    pub transcode_h264: bool,
    pub transcode_h265: bool,
    #[serde(rename = "TranscodeAV1")]
    pub transcode_av1: bool,
    #[serde(rename = "TranscodeVP9")]
    pub transcode_vp9: bool,
    #[serde(rename = "TranscodeVP8")]
    pub transcode_vp8: bool,
    #[serde(rename = "TranscodeAVI")]
    pub transcode_avi: bool,
    /// Needs the plugin `hdrtonemap`
    #[serde(rename = "HDRToSDR")]
    pub hdr_to_sdr: bool,
    pub hardware_acceleration: bool,
    #[serde(rename = "UseGPU")]
    pub use_gpu: bool,
    pub x264_ultrafast: bool,
    /// Kilobits per second
    pub video_bitrate: i64,
    /// Whether playlists link to the converted film instead of the file
    pub proxy: bool,
    /// The language of the sound if the viewer has not chosen a track, such as `ru`; empty for
    /// the first track
    pub audio_lang: String,
}

impl Default for Config {
    fn default() -> Self {
        let is_windows = cfg!(windows);
        Self {
            gst_version: if is_windows { 1.28 } else { MIN_VERSION },
            gst_path: if is_windows { r"C:\Program Files\gstreamer\1.0\mingw_x86_64".to_owned() } else { String::new() },
            source: "stream".to_owned(),
            max_tasks: 0,
            inactive_minutes: 5,
            aac_bitrate_kbps: 256,
            aac_channels: 0,
            aac_samplerate: 0,
            segment_seconds: 6,
            segment_diff: 20,
            subtitles: true,
            transcode_h264: false,
            transcode_h265: false,
            transcode_av1: false,
            transcode_vp9: false,
            transcode_vp8: false,
            transcode_avi: false,
            hdr_to_sdr: false,
            hardware_acceleration: true,
            use_gpu: true,
            x264_ultrafast: false,
            video_bitrate: 10_000,
            proxy: false,
            audio_lang: String::new(),
        }
    }
}

impl GoFields for Config {
    const FIELDS: &'static [&'static str] = &[
        "GSTVersion", "GSTPath", "Source", "MaxTasks", "InactiveMinutes", "AACBitrateKbps", "AACChannels", "AACSamplerate",
        "SegmentSeconds", "SegmentDiff", "Subtitles", "TranscodeH264", "TranscodeH265", "TranscodeAV1", "TranscodeVP9",
        "TranscodeVP8", "TranscodeAVI", "HDRToSDR", "HardwareAcceleration", "UseGPU", "X264Ultrafast", "VideoBitrate",
        "Proxy", "AudioLang",
    ];
}

impl Config {
    /// Stored settings. What is missing has its default.
    pub fn from_stored(value: Option<Value>) -> Self {
        let value = value.map(|mut value| {
            // its name in earlier versions
            if let (None, Some(proxy)) = (value.get("Proxy"), value.get("PlaylistHLS").cloned()) {
                value["Proxy"] = proxy;
            }
            value
        });
        value.and_then(|value| gojson::from_value::<Self>(value).ok()).unwrap_or_default().normalized()
    }

    /// Settings from a client. What is missing is zero, as everywhere in the API.
    pub fn from_request(value: Value) -> Result<Self, DecodeError> {
        let zeros = Self::FIELDS.iter().map(|name| {
            let zero = match *name {
                "GSTVersion" => Value::from(0.0),
                "GSTPath" | "Source" | "AudioLang" => Value::from(""),
                "Subtitles" | "HDRToSDR" | "HardwareAcceleration" | "UseGPU" | "X264Ultrafast" | "Proxy" => Value::from(false),
                name if name.starts_with("Transcode") => Value::from(false),
                _ => Value::from(0),
            };
            ((*name).to_owned(), zero)
        });
        let mut fields: serde_json::Map<String, Value> = zeros.collect();
        let Value::Object(given) = value else {
            return Err(DecodeError::Type("expected an object for config".to_owned()));
        };
        for (key, value) in given {
            if let (Some(name), false) = (Self::FIELDS.iter().find(|name| name.eq_ignore_ascii_case(&key)), value.is_null()) {
                fields.insert((*name).to_owned(), value);
            }
        }
        Ok(gojson::from_value::<Self>(Value::Object(fields))?.normalized())
    }

    /// Replaces values that make no sense.
    pub fn normalized(mut self) -> Self {
        let at_least_one = |value: &mut i64, default: i64| {
            if *value <= 0 {
                *value = default;
            }
        };
        at_least_one(&mut self.inactive_minutes, 5);
        at_least_one(&mut self.aac_bitrate_kbps, 256);
        at_least_one(&mut self.segment_seconds, 6);
        at_least_one(&mut self.video_bitrate, 10_000);
        for value in [&mut self.aac_channels, &mut self.aac_samplerate, &mut self.max_tasks, &mut self.segment_diff] {
            *value = (*value).max(0);
        }
        self.gst_version = self.gst_version.max(MIN_VERSION);
        self.source = self.source.trim().to_lowercase();
        if self.source != "play" {
            self.source = "stream".to_owned();
        }
        self.audio_lang = language(&self.audio_lang).unwrap_or_default().to_owned();
        self
    }

    /// Extensions of the files that playlists link to in converted form
    pub fn proxied(&self) -> &'static [&'static str] {
        match (self.proxy, self.transcode_avi) {
            (false, _) => &[],
            (true, false) => &[".mkv", ".webm"],
            (true, true) => &[".mkv", ".webm", ".avi"],
        }
    }

    pub fn inactive_time(&self) -> Duration {
        Duration::from_secs(self.inactive_minutes.unsigned_abs().saturating_mul(60))
    }

    /// The length of a segment in nanoseconds
    pub fn segment_ns(&self) -> u64 {
        self.segment_seconds.max(1).unsigned_abs().saturating_mul(SECOND)
    }
}

/// The two letters for a language that films call by a code or by its name, maybe with a region.
pub fn language(name: &str) -> Option<&'static str> {
    const NAMES: [(&str, &[&str]); 7] = [
        ("ru", &["ru", "rus", "russian", "русский"]),
        ("en", &["en", "eng", "english"]),
        ("uk", &["uk", "ukr", "ukrainian", "ua", "українська"]),
        ("bg", &["bg", "bul", "bulgarian", "български"]),
        ("zh", &["zh", "chi", "zho", "cmn", "chinese"]),
        ("fr", &["fr", "fra", "fre", "french", "français"]),
        ("ro", &["ro", "ron", "rum", "romanian", "română"]),
    ];
    let name = name.trim().to_lowercase();
    let name = name.split(['-', '_']).next().unwrap_or_default();
    NAMES.iter().find(|(_, names)| names.contains(&name)).map(|(code, _)| *code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stored_settings_replace_the_defaults() {
        let stored = json!({"MaxTasks": 3, "subtitles": false, "Source": " PLAY ", "GSTVersion": 1.1, "VideoBitrate": -1, "TempFS": true});
        let config = Config::from_stored(Some(stored));
        let want = Config { max_tasks: 3, subtitles: false, source: "play".into(), ..Config::default() };
        assert_eq!(config, Config { gst_version: MIN_VERSION, ..want });
        assert_eq!(Config::from_stored(Some(json!({"MaxTasks": "three"}))), Config::default(), "damaged");
        assert_eq!(Config::from_stored(None), Config::default());
    }

    #[test]
    fn playlists_through_gstreamer() {
        let stored = |value| Config::from_stored(Some(value));
        assert!(stored(json!({"PlaylistHLS": true})).proxy && stored(json!({"Proxy": true, "PlaylistHLS": false})).proxy);
        assert!(!stored(json!({"Proxy": false, "PlaylistHLS": true})).proxy);
        assert_eq!(Config::default().proxied(), [""; 0]);
        assert_eq!(stored(json!({"Proxy": true})).proxied(), [".mkv", ".webm"]);
        assert_eq!(stored(json!({"Proxy": true, "TranscodeAVI": true})).proxied(), [".mkv", ".webm", ".avi"]);
        assert_eq!(stored(json!({"AudioLang": " Russian "})).audio_lang, "ru");
        for (name, code) in [("rus", Some("ru")), ("ru-RU", Some("ru")), ("en_US", Some("en")), ("Українська", Some("uk")), ("xx", None), ("", None)] {
            assert_eq!(language(name), code, "{name}");
        }
    }

    #[test]
    fn what_a_client_leaves_out_is_zero() {
        let config = Config::from_request(json!({"usegpu": true, "SegmentDiff": null})).unwrap();
        assert!(config.use_gpu && !config.subtitles && !config.hardware_acceleration);
        assert_eq!((config.segment_seconds, config.segment_diff, config.source.as_str()), (6, 0, "stream"));
        assert!(Config::from_request(json!({"MaxTasks": 1.5})).is_err());
        assert!(Config::from_request(json!([])).is_err());
    }

    #[test]
    fn is_written_like_go() {
        let text = String::from_utf8(gojson::to_vec(&Config { gst_version: 1.24, gst_path: String::new(), ..Config::default() }).unwrap()).unwrap();
        let want = concat!(
            r#"{"GSTVersion":1.24,"GSTPath":"","Source":"stream","MaxTasks":0,"InactiveMinutes":5,"AACBitrateKbps":256,"#,
            r#""AACChannels":0,"AACSamplerate":0,"SegmentSeconds":6,"SegmentDiff":20,"Subtitles":true,"TranscodeH264":false,"#,
            r#""TranscodeH265":false,"TranscodeAV1":false,"TranscodeVP9":false,"TranscodeVP8":false,"TranscodeAVI":false,"#,
            r#""HDRToSDR":false,"HardwareAcceleration":true,"UseGPU":true,"X264Ultrafast":false,"VideoBitrate":10000,"Proxy":false,"AudioLang":""}"#
        );
        assert_eq!(text, want);
        for name in Config::FIELDS {
            assert!(want.contains(&format!("\"{name}\":")), "{name}");
        }
    }
}
