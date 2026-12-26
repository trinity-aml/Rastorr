//! What is in a film, as told by the program `gst-discoverer-1.0`.

use super::config::{Config, language};
use super::{Error, runtime};
use regex::Regex;
use serde::Serialize;
use std::borrow::Cow;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use utoipa::ToSchema;

pub const PROGRAM: &str = "gst-discoverer-1.0";
/// The program stops by itself after this time; it gets a little more to print what it has.
const TIMEOUT: Duration = Duration::from_secs(30);
const GRACE: Duration = Duration::from_secs(3);
const HELP_TIMEOUT: Duration = Duration::from_secs(3);

/// A film
#[derive(Clone, Debug, Default, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "PascalCase")]
pub struct Probe {
    /// Nanoseconds
    #[serde(rename = "DurationNS")]
    pub duration_ns: i64,
    pub file_size: i64,
    pub container: String,
    pub container_caps_name: &'static str,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Video,
    Audio,
    Subtitle,
}

/// A part of a film
#[derive(Clone, Debug, Default, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "PascalCase")]
pub struct Track {
    /// Counts from 0 for each kind
    pub index: usize,
    /// The name of its pad at the demuxer
    pub pad_name: String,
    #[serde(rename = "Type")]
    pub kind: Kind,
    pub codec: String,
    /// The format as GStreamer calls it, empty if it is not known here
    pub caps_name: &'static str,
    pub title: String,
    pub language: String,
    pub width: i64,
    pub height: i64,
    pub channels: i64,
    pub rate: i64,
    pub frame_rate_num: i64,
    pub frame_rate_den: i64,
    pub colorimetry: String,
    pub transfer: String,
    pub primaries: String,
    pub matrix: String,
    pub bit_depth: i64,
    pub has_mastering_display_info: bool,
    pub has_content_light_level: bool,
    pub is_dolby_vision: bool,
    pub dolby_vision_profile: i64,
    /// `pq` or `hlg` for HDR
    pub video_transfer: &'static str,
}

/// The formats of video that can be handled
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
    Vp9,
    Vp8,
}

impl VideoCodec {
    fn from_caps(name: &str) -> Option<Self> {
        Some(match name {
            "video/x-h264" => Self::H264,
            "video/x-h265" => Self::H265,
            "video/x-av1" => Self::Av1,
            "video/x-vp9" => Self::Vp9,
            "video/x-vp8" => Self::Vp8,
            _ => return None,
        })
    }
}

impl Probe {
    pub fn seconds(&self) -> i64 {
        self.duration_ns.max(0) / 1_000_000_000
    }

    fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(move |track| track.kind == kind)
    }

    pub fn video(&self) -> Option<&Track> {
        self.of_kind(Kind::Video).next()
    }

    pub fn video_codec(&self) -> Option<VideoCodec> {
        VideoCodec::from_caps(self.video()?.caps_name)
    }

    /// The audio track with this number, or the first one.
    pub fn audio(&self, index: i64) -> Option<&Track> {
        let chosen = self.audios().find(|track| i64::try_from(track.index) == Ok(index));
        chosen.or_else(|| self.audios().next())
    }

    /// The number of the audio track to play: the wanted one if it is there, or else the first in
    /// the language from the settings, or else the first.
    pub fn choose_audio(&self, wanted: i64, preferred: &str) -> i64 {
        let number = |track: &Track| i64::try_from(track.index).unwrap_or(0);
        let is_preferred = |track: &&Track| !preferred.is_empty() && language(&track.language) == Some(preferred);
        let chosen = self.audios().find(|track| number(track) == wanted).or_else(|| self.audios().find(is_preferred));
        chosen.or_else(|| self.audios().next()).map_or(0, number)
    }

    pub fn audios(&self) -> impl Iterator<Item = &Track> {
        self.of_kind(Kind::Audio)
    }

    pub fn subtitles(&self) -> impl Iterator<Item = &Track> {
        self.of_kind(Kind::Subtitle)
    }

    fn container_has(&self, name: &str) -> bool {
        self.container.to_lowercase().contains(name) || self.container_caps_name.contains(name)
    }

    pub fn is_matroska(&self) -> bool {
        self.container_has("matroska") || self.container_has("webm")
    }

    pub fn is_avi(&self) -> bool {
        self.container_has("video/x-msvideo") || self.container_has("avi")
    }
}

impl Track {
    /// Whether browsers can play this audio track as it is. AAC they can, but only LC and HE:
    /// with a track in AAC Main, SSR or LTP hls.js refuses the whole film.
    pub fn is_browser_aac(&self) -> bool {
        let codec = self.codec.to_lowercase();
        let name = without_data(&codec);
        let is_aac = ["aac", "mp4a", "mpeg-4", "mpegversion=(int)4", "mpegversion=4"].iter().any(|aac| name.contains(aac));
        self.kind == Kind::Audio && is_aac && !matches!(aac_profile(&codec), "main" | "ssr" | "ltp")
    }

    pub fn is_hdr(&self) -> bool {
        self.kind == Kind::Video && (self.is_dolby_vision || !self.video_transfer.is_empty())
    }
}

/// Removes binary data from caps. The long headers of Vorbis nearly always have an `aac` in their
/// hexadecimal digits, and the Go server takes that for the format.
fn without_data(caps: &str) -> Cow<'_, str> {
    static DATA: LazyLock<Regex> = LazyLock::new(|| pattern(r"\(buffer\)\s*(?:<[^>]*>?|[0-9a-fA-F]+)"));
    DATA.replace_all(caps, "")
}

/// The profile in the caps of an AAC track: by name, or else by the first five bits of its
/// configuration.
fn aac_profile(codec: &str) -> &str {
    static PROFILE: LazyLock<Regex> = LazyLock::new(|| pattern(r#"(?:^|[\s,;])profile=(?:\(string\))?"?([a-z0-9-]+)"#));
    static CONFIG: LazyLock<Regex> = LazyLock::new(|| pattern(r"codec_data=(?:\(buffer\))?([0-9a-f]{2})"));
    if let Some(found) = PROFILE.captures(codec) {
        return found.get(1).map_or("", |name| name.as_str());
    }
    let first = CONFIG.captures(codec).and_then(|found| u8::from_str_radix(&found[1], 16).ok());
    match first.map(|byte| byte >> 3) {
        Some(1) => "main",
        Some(3) => "ssr",
        Some(4) => "ltp",
        _ => "",
    }
}

// ----- the program

fn command(config: &Config) -> Result<Command, Error> {
    let (path, folder) = runtime::program(PROGRAM, config).ok_or(Error::NoDiscoverer)?;
    let mut command = Command::new(path);
    // what it prints is parsed, so it must be in English
    command.envs([("LANG", "C.UTF-8"), ("LC_ALL", "C.UTF-8"), ("LANGUAGE", "en"), ("GST_DEBUG_NO_COLOR", "1")]);
    command.envs(runtime::without_desktop());
    if folder.is_some() {
        command.envs(runtime::environment(folder.as_deref(), &[]));
    }
    command.stdin(Stdio::null()).kill_on_drop(true);
    Ok(command)
}

pub fn is_found(config: &Config) -> bool {
    runtime::program(PROGRAM, config).is_some()
}

/// Checks that the program can be started.
pub async fn check(config: &Config) -> Result<(), Error> {
    let mut command = command(config)?;
    let output = tokio::time::timeout(HELP_TIMEOUT, command.arg("-h").output()).await.map_err(|_| Error::Deadline)??;
    if output.status.success() { Ok(()) } else { Err(Error::Discoverer(output.status)) }
}

/// Looks into a film.
pub async fn discover(url: &str, config: &Config) -> Result<Probe, Error> {
    let mut command = command(config)?;
    command.arg("-v").arg("-t").arg(TIMEOUT.as_secs().to_string()).arg(url);
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (mut stdout, mut stderr) = (child.stdout.take(), child.stderr.take());
    let (mut output, mut errors) = (Vec::new(), Vec::new());
    let finished = tokio::time::timeout(TIMEOUT + GRACE, async {
        // both have to be read, or it would wait for us; if that fails, what it has said counts
        let read_output = async { if let Some(pipe) = &mut stdout { drop(pipe.read_to_end(&mut output).await) } };
        let read_errors = async { if let Some(pipe) = &mut stderr { drop(pipe.read_to_end(&mut errors).await) } };
        tokio::join!(read_output, read_errors);
        child.wait().await
    });
    let failure = match finished.await {
        Err(_) => Some(Error::Deadline),
        Ok(Err(err)) => Some(err.into()),
        Ok(Ok(status)) if !status.success() => Some(Error::Discoverer(status)),
        Ok(Ok(_)) => None,
    };
    let errors = String::from_utf8_lossy(&errors);
    if !errors.trim().is_empty() {
        tracing::debug!("[GStreamer] {PROGRAM}: {}", errors.trim());
    }
    let probe = parse(&String::from_utf8_lossy(&output));
    match failure {
        _ if !probe.tracks.is_empty() => Ok(probe),
        Some(Error::Deadline) => Err(Error::Deadline),
        Some(err) => Err(err),
        None => Err(Error::NoStreams),
    }
}

// ----- its output

/// For patterns that are part of the program.
fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("the pattern is valid")
}

static DURATION: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)Duration:\s*([0-9]+):([0-9]+):([0-9]+)(?:\.([0-9]+))?"));
static CONTAINER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^(?:container(?:\s+#[0-9]+)?|container[\s-]+format)\s*:\s*(.+)$"));
static STREAM: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^(video|audio|subtitle|subtitles)(?:\s+#[0-9]+)?:\s*(.+)$"));
static INTEGER: LazyLock<Regex> = LazyLock::new(|| pattern(r"-?[0-9]+"));
static FRACTION: LazyLock<Regex> = LazyLock::new(|| pattern(r"([0-9]+)\s*/\s*([0-9]+)"));

fn parse(text: &str) -> Probe {
    let mut probe = Probe { duration_ns: duration(text), ..Probe::default() };
    // whether the line belongs to the last track
    let mut in_track = false;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(found) = CONTAINER.captures(line) {
            let container = found[1].trim();
            if probe.container.is_empty() {
                container.clone_into(&mut probe.container);
                probe.container_caps_name = container_caps(container);
            }
            in_track = false;
        } else if let Some(caps) = known_container(line) {
            caps.clone_into(&mut probe.container);
            probe.container_caps_name = caps;
            in_track = false;
        } else if starts_with(line, "properties:") {
            in_track = false;
        } else if let Some(found) = STREAM.captures(line) {
            let kind = match found[1].to_ascii_lowercase().as_str() {
                "video" => Kind::Video,
                "audio" => Kind::Audio,
                _ => Kind::Subtitle,
            };
            let codec = found[2].trim();
            let codec = if kind == Kind::Subtitle { subtitle_codec(codec) } else { codec.to_owned() };
            let index = probe.of_kind(kind).count();
            let name = match kind {
                Kind::Video => "video",
                Kind::Audio => "audio",
                Kind::Subtitle => "subtitle",
            };
            let caps_name = codec_caps(kind, &codec);
            probe.tracks.push(Track { index, pad_name: format!("{name}_{index}"), kind, codec, caps_name, ..Track::default() });
            in_track = true;
        } else if let (true, Some(track)) = (in_track, probe.tracks.last_mut()) {
            add_line(track, line);
        }
    }
    probe
}

fn starts_with(line: &str, prefix: &str) -> bool {
    line.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

fn add_line(track: &mut Track, line: &str) {
    if track.kind == Kind::Video {
        add_colors(track, line);
    }
    let (name, value) = line.split_once(':').unwrap_or((line, ""));
    let value = Some(value.trim()).filter(|value| *value != "<unknown>").unwrap_or_default();
    match name.to_ascii_lowercase().as_str() {
        "width" => track.width = integer(value),
        "height" => track.height = integer(value),
        "channels" => track.channels = integer(value),
        "sample rate" => track.rate = integer(value),
        "language code" => value.clone_into(&mut track.language),
        "language name" if track.language.is_empty() => value.clone_into(&mut track.language),
        "title" => value.clone_into(&mut track.title),
        "audio codec" | "video codec" if track.caps_name.is_empty() => track.caps_name = codec_caps(track.kind, &track.codec),
        "subtitle codec" => {
            track.codec = subtitle_codec(value);
            track.caps_name = codec_caps(track.kind, &track.codec);
        }
        "frame rate" => (track.frame_rate_num, track.frame_rate_den) = fraction(value),
        _ => {}
    }
}

/// What tells apart HDR and SDR.
fn add_colors(track: &mut Track, line: &str) {
    let fill = |field: &mut String, names: &[&str]| {
        if field.is_empty() {
            *field = names.iter().map(|name| value_of(line, name)).find(|value| !value.is_empty()).unwrap_or_default().to_owned();
        }
    };
    fill(&mut track.colorimetry, &["colorimetry"]);
    fill(&mut track.transfer, &["transfer", "transfer-characteristics", "transfer-function"]);
    fill(&mut track.primaries, &["primaries", "color-primaries"]);
    fill(&mut track.matrix, &["matrix", "matrix-coefficients"]);

    let lower = line.to_lowercase();
    let has = |names: &[&str]| names.iter().any(|name| lower.contains(name));
    if track.bit_depth == 0 {
        let depths = ["bit-depth-luma", "bit-depth", "bits-per-component"].map(|name| integer(value_of(line, name)));
        track.bit_depth = match depths.into_iter().find(|depth| *depth > 0) {
            Some(depth) => depth,
            None if has(&["p010", "10le", "10be"]) => 10,
            None if has(&["p012", "12le", "12be"]) => 12,
            None => 0,
        };
    }
    track.has_mastering_display_info |= has(&["mastering-display-info"]);
    track.has_content_light_level |= has(&["content-light-level", "max-cll"]);
    track.is_dolby_vision |= has(&["dolby vision", "video/x-dolby-vision", "dovi"]);
    if track.is_dolby_vision && track.dolby_vision_profile == 0 {
        track.dolby_vision_profile = integer(value_of(line, "profile"));
    }
    let transfer = format!("{} {} {lower}", track.transfer, track.colorimetry).to_lowercase();
    if ["smpte2084", "st2084", "pq"].iter().any(|name| transfer.contains(name)) {
        track.video_transfer = "pq";
    } else if ["arib-std-b67", "hlg"].iter().any(|name| transfer.contains(name)) {
        track.video_transfer = "hlg";
    }
}

/// The value after a name in caps such as `width=(int)640, height=(int)360`.
fn value_of<'a>(line: &'a str, name: &str) -> &'a str {
    let Some(start) = line.to_ascii_lowercase().find(name) else { return "" };
    let mut rest = line[start + name.len()..].trim().trim_start_matches([' ', '=', ':']);
    if let Some((_, value)) = rest.strip_prefix('(').and_then(|rest| rest.split_once(')')) {
        rest = value.trim();
    }
    rest.split(',').next().unwrap_or_default().trim().trim_matches(['"', '\''])
}

/// The first number in a text, or 0.
fn integer(text: &str) -> i64 {
    INTEGER.find(text).map_or(0, |found| {
        let digits = found.as_str();
        digits.parse().unwrap_or(if digits.starts_with('-') { i64::MIN } else { i64::MAX })
    })
}

fn fraction(text: &str) -> (i64, i64) {
    let found = FRACTION.captures(text);
    let parts = found.and_then(|found| Some((found[1].parse().ok()?, found[2].parse().ok()?)));
    parts.filter(|(num, den)| *num > 0 && *den > 0).unwrap_or_default()
}

fn duration(text: &str) -> i64 {
    let Some(found) = DURATION.captures(text) else { return 0 };
    let part = |index: usize| found[index].parse::<i64>().unwrap_or(0);
    let digits = found.get(4).map_or("", |digits| digits.as_str());
    let nanos: i64 = format!("{digits:0<9}")[..9].parse().unwrap_or(0);
    let seconds = part(1).saturating_mul(3600).saturating_add(part(2).saturating_mul(60)).saturating_add(part(3));
    seconds.saturating_mul(1_000_000_000).saturating_add(nanos)
}

fn first_match(text: &str, table: &[(&[&str], &'static str)]) -> &'static str {
    table.iter().find(|(names, _)| names.iter().any(|name| text.contains(name))).map_or("", |(_, caps)| caps)
}

fn codec_caps(kind: Kind, codec: &str) -> &'static str {
    let codec = without_data(codec).to_lowercase();
    match kind {
        _ if codec.is_empty() => "",
        Kind::Video => first_match(&codec, &[
            (&["h264", "h.264", "avc"], "video/x-h264"),
            (&["hevc", "h265", "h.265"], "video/x-h265"),
            (&["av1"], "video/x-av1"),
            (&["vp9"], "video/x-vp9"),
            (&["vp8"], "video/x-vp8"),
        ]),
        Kind::Audio => first_match(&codec, &[
            (&["eac3", "e-ac-3", "e-ac3"], "audio/x-eac3"),
            (&["ac3", "ac-3", "a/52"], "audio/x-ac3"),
            (&["aac"], "audio/mpeg"),
            (&["opus"], "audio/x-opus"),
            (&["vorbis"], "audio/x-vorbis"),
            (&["flac"], "audio/x-flac"),
            (&["mpeg", "mp3"], "audio/mpeg"),
        ]),
        Kind::Subtitle => match subtitle_codec(&codec).as_str() {
            "text" | "subrip" | "utf8" => "text/x-raw",
            "ass" => "application/x-ass",
            "ssa" => "application/x-ssa",
            "pgs" => "subpicture/x-pgs",
            "dvd" => "subpicture/x-dvd",
            "kate" => "subtitle/x-kate",
            _ => "application/x-subtitle-unknown",
        },
    }
}

fn subtitle_codec(codec: &str) -> String {
    let codec = codec.trim().to_lowercase();
    let known = first_match(&codec, &[
        (&["subrip", "srt"], "subrip"),
        (&["utf8", "utf-8"], "utf8"),
        (&["ass"], "ass"),
        (&["ssa"], "ssa"),
        (&["pgs"], "pgs"),
        (&["dvd"], "dvd"),
        (&["kate"], "kate"),
        (&["text"], "text"),
    ]);
    if known.is_empty() { codec } else { known.to_owned() }
}

fn container_caps(name: &str) -> &'static str {
    known_container(name).unwrap_or_else(|| {
        first_match(&name.to_lowercase(), &[
            (&["webm"], "video/webm"),
            (&["matroska"], "video/x-matroska"),
            (&["avi"], "video/x-msvideo"),
            (&["quicktime", "mp4"], "video/quicktime"),
        ])
    })
}

fn known_container(line: &str) -> Option<&'static str> {
    const KNOWN: [&str; 11] = [
        "audio/x-matroska", "video/x-matroska", "video/x-matroska-3d", "audio/webm", "video/webm", "video/x-msvideo",
        "video/quicktime", "video/mp4", "video/mpegts", "application/ogg", "video/x-flv",
    ];
    let name = line.split(',').next().unwrap_or_default().trim_matches(['"', '\'']);
    KNOWN.into_iter().find(|known| known.eq_ignore_ascii_case(name))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A film as the program describes it, for the tests of other modules.
    pub fn film(text: &str) -> Probe {
        parse(text)
    }

    #[test]
    fn the_sound_is_chosen() {
        let track = |index, language: &str| Track { kind: Kind::Audio, index, language: language.to_owned(), ..Track::default() };
        let probe = Probe { tracks: vec![track(0, "eng"), track(1, "ru-RU"), track(2, "Ukrainian")], ..Probe::default() };
        for (wanted, preferred, number) in [(-1, "", 0), (2, "ru", 2), (-1, "ru", 1), (-1, "uk", 2), (-1, "fr", 0), (9, "ru", 1), (0, "ru", 0)] {
            assert_eq!(probe.choose_audio(wanted, preferred), number, "{wanted} {preferred}");
        }
        assert_eq!(Probe::default().choose_audio(-1, "ru"), 0);
    }

    #[test]
    fn tracks_of_a_film() {
        let probe = parse(
            "
Properties:
  Duration: 1:34:09.920000000
  Seekable: yes
  container: Matroska
    video #1: H.264 (High Profile)
      Width: 1920
      Height: 800
      Frame rate: 24000/1001
      language code: und
    audio #2: AC-3 (ATSC A/52)
      Sample rate: 48000
      Channels: 6
      language code: ru
      title: DUB
    audio #3: E-AC-3 (ATSC A/52B)
      Sample rate: 48000
      Channels: 6
      language name: English
      title: <unknown>
    subtitles #4: SubRip
",
        );
        assert_eq!((probe.duration_ns, probe.seconds(), probe.container.as_str()), (5_649_920_000_000, 5649, "Matroska"));
        assert!(probe.is_matroska() && !probe.is_avi());
        let [video, first, second, subtitles] = probe.tracks.as_slice() else { panic!("{:?}", probe.tracks) };
        assert_eq!((video.kind, video.pad_name.as_str(), video.caps_name), (Kind::Video, "video_0", "video/x-h264"));
        assert_eq!((video.width, video.height, video.frame_rate_num, video.frame_rate_den), (1920, 800, 24000, 1001));
        assert_eq!((first.index, first.pad_name.as_str(), first.caps_name), (0, "audio_0", "audio/x-ac3"));
        assert_eq!((first.rate, first.channels, first.language.as_str(), first.title.as_str()), (48000, 6, "ru", "DUB"));
        assert_eq!((second.index, second.pad_name.as_str(), second.caps_name), (1, "audio_1", "audio/x-eac3"));
        assert_eq!((second.language.as_str(), second.title.as_str()), ("English", ""));
        assert_eq!((subtitles.codec.as_str(), subtitles.caps_name, subtitles.pad_name.as_str()), ("subrip", "text/x-raw", "subtitle_0"));
        assert_eq!(probe.audio(1), Some(second));
        assert_eq!((probe.audio(7), probe.audio(-1)), (Some(first), Some(first)));
        assert_eq!(probe.video_codec(), Some(VideoCodec::H264));
    }

    #[test]
    fn containers() {
        let container = |text: &str| {
            let probe = parse(text);
            (probe.container.clone(), probe.container_caps_name, probe.is_matroska())
        };
        assert_eq!(container("container #0: WebM"), ("WebM".to_owned(), "video/webm", true));
        assert_eq!(container("container #0: video/x-matroska\n container format: other"), ("video/x-matroska".to_owned(), "video/x-matroska", true));
        assert_eq!(container("Properties:\n Video/X-MsVideo, a=1"), ("video/x-msvideo".to_owned(), "video/x-msvideo", false));
        assert_eq!(container("container: Quicktime"), ("Quicktime".to_owned(), "video/quicktime", false));
        assert_eq!(parse("Duration: 0:00:01.5").duration_ns, 1_500_000_000);
        assert_eq!(parse("Duration: 99999999999999:00:00").duration_ns, i64::MAX);
        assert_eq!(parse(""), Probe::default());
    }

    #[test]
    fn audio_that_browsers_play() {
        let plays = |codec: &str| Track { kind: Kind::Audio, codec: codec.to_owned(), ..Track::default() }.is_browser_aac();
        assert!(plays("MPEG-4 AAC") && plays("audio/mpeg, mpegversion=(int)4, stream-format=(string)raw"));
        assert!(plays("audio/mpeg, mpegversion=(int)4, codec_data=(buffer)1190, base-profile=(string)lc, profile=(string)lc"));
        assert!(!plays("audio/mpeg, mpegversion=(int)4, base-profile=(string)lc, profile=(string)main"));
        assert!(!plays("audio/mpeg, mpegversion=(int)4, codec_data=(buffer)0990"), "AAC Main by its configuration");
        assert!(!plays("audio/mpeg, mpegversion=(int)1, layer=(int)3") && !plays("AC-3"));
    }

    #[test]
    fn binary_data_says_nothing_about_the_format() {
        let vorbis = "audio/x-vorbis, rate=(int)44100, streamheader=(buffer)< 01aac0, 05ac3f >, channels=(int)1";
        let track = &parse(&format!("audio #2: {vorbis}")).tracks[0];
        assert_eq!((track.caps_name, track.is_browser_aac()), ("audio/x-vorbis", false));
        assert_eq!(without_data(vorbis), "audio/x-vorbis, rate=(int)44100, streamheader=, channels=(int)1");
        assert_eq!(codec_caps(Kind::Audio, "audio/x-opus, streamheader=(buffer)< 4f70aac3"), "audio/x-opus", "cut off");
        assert_eq!(codec_caps(Kind::Audio, "audio/x-flac, codec_data=(buffer)0aac"), "audio/x-flac");
    }

    #[test]
    fn hdr() {
        let video = |line: &str| parse(&format!("video #1: {line}\n  Width: 3840\n  Codec:\n    {line}")).tracks.remove(0);
        let pq = video("video/x-h265, profile=(string)main-10, colorimetry=(string)bt2100-pq, bit-depth-luma=(uint)10, mastering-display-info=(string)1:2, content-light-level=(string)1000:400");
        assert_eq!((pq.colorimetry.as_str(), pq.bit_depth, pq.video_transfer, pq.is_hdr()), ("bt2100-pq", 10, "pq", true));
        assert!(pq.has_mastering_display_info && pq.has_content_light_level && !pq.is_dolby_vision);
        assert_eq!(video("video/x-h265, colorimetry=(string)2:0:0:0, transfer=arib-std-b67").video_transfer, "hlg");
        let dolby = video("video/x-dolby-vision, codec=dovi, profile=(int)5, format=P010_10LE");
        assert_eq!((dolby.dolby_vision_profile, dolby.bit_depth, dolby.is_hdr()), (5, 10, true));
        assert!(!video("video/x-h264, colorimetry=(string)bt709").is_hdr());
    }

    #[test]
    fn is_written_like_go() {
        let probe = Probe { tracks: vec![Track { index: 1, kind: Kind::Audio, ..Track::default() }], file_size: 5, ..Probe::default() };
        let text = serde_json::to_string(&probe).unwrap();
        let want = concat!(
            r#"{"DurationNS":0,"FileSize":5,"Container":"","ContainerCapsName":"","Tracks":[{"Index":1,"PadName":"","#,
            r#""Type":"audio","Codec":"","CapsName":"","Title":"","Language":"","Width":0,"Height":0,"Channels":0,"Rate":0,"#,
            r#""FrameRateNum":0,"FrameRateDen":0,"Colorimetry":"","Transfer":"","Primaries":"","Matrix":"","BitDepth":0,"#,
            r#""HasMasteringDisplayInfo":false,"HasContentLightLevel":false,"IsDolbyVision":false,"DolbyVisionProfile":0,"#,
            r#""VideoTransfer":""}]}"#
        );
        assert_eq!(text, want);
    }
}
