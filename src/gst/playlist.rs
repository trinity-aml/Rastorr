//! The playlists of HLS.

use super::discover::VideoCodec;
use super::film::Film;
use super::mp4::Variant;
use super::pipeline::audio_channels;
use crate::web::api::playlist::path_escape;
use std::fmt::Write;

const SECOND: f64 = 1e9;
const MIN_BANDWIDTH: i64 = 4_000_000;

/// A subtitle track in the list
pub struct Subtitles<'a> {
    pub index: usize,
    pub name: &'a str,
    pub language: &'a str,
}

impl<'a> From<&'a super::external::Track> for Subtitles<'a> {
    fn from(track: &'a super::external::Track) -> Self {
        Self { index: track.index, name: &track.name, language: &track.language }
    }
}

/// The name of an embedded subtitle track
pub fn subtitle_name(track: &super::discover::Track) -> String {
    if track.title.is_empty() { format!("Subtitle {}", track.index) } else { track.title.clone() }
}

/// The first playlist: which video and subtitles there are. `variant` is what the start of the
/// output says about it.
pub fn master(film: &Film, variant: Option<&Variant>, external: &[Subtitles<'_>], audio: i64, seconds: i64) -> String {
    let mut text = "#EXTM3U\n#EXT-X-VERSION:7\n\n".to_owned();
    let id = path_escape(&film.id);
    let mut add_subtitles = |index: usize, name: &str, language: &str| {
        let language = if language.is_empty() { "und" } else { language };
        let _ = writeln!(
            text,
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"{}\",LANGUAGE=\"{}\",DEFAULT=NO,AUTOSELECT=YES,FORCED=NO,\
             URI=\"/gst/{id}/subs/{index}.m3u8\"",
            quoted(name),
            quoted(language)
        );
    };
    let mut has_subtitles = false;
    for track in film.subtitles() {
        add_subtitles(track.index, &subtitle_name(track), &track.language);
        has_subtitles = true;
    }
    for track in external.iter().filter(|_| film.config.subtitles) {
        add_subtitles(track.index, track.name, track.language);
        has_subtitles = true;
    }
    if has_subtitles {
        text.push('\n');
    }

    let (bandwidth, average) = bandwidth(film);
    let _ = write!(text, "#EXT-X-STREAM-INF:BANDWIDTH={bandwidth}");
    if average > 0 {
        let _ = write!(text, ",AVERAGE-BANDWIDTH={average}");
    }
    if let Some(video) = film.probe.video() {
        let of_film = Variant {
            codecs: codecs(film),
            video_range: upper(video.video_transfer),
            width: video.width,
            height: video.height,
        };
        let variant = variant.unwrap_or(&of_film);
        let either = |value: i64, other: i64| if value > 0 { value } else { other };
        let (width, height) = (either(variant.width, of_film.width), either(variant.height, of_film.height));
        if width > 0 && height > 0 {
            let _ = write!(text, ",RESOLUTION={width}x{height}");
        }
        if video.frame_rate_num > 0 && video.frame_rate_den > 0 {
            let _ = write!(text, ",FRAME-RATE={}", short(video.frame_rate_num as f64 / video.frame_rate_den as f64, 3));
        }
        let codecs = if variant.codecs.is_empty() { &of_film.codecs } else { &variant.codecs };
        if !codecs.is_empty() {
            let _ = write!(text, ",CODECS=\"{codecs}\"");
        }
        let range = if variant.video_range.is_empty() { of_film.video_range } else { variant.video_range };
        let range = if film.is_tone_mapped() { "SDR" } else { range };
        if !range.is_empty() {
            let _ = write!(text, ",VIDEO-RANGE={range}");
        }
    }
    if has_subtitles {
        text += ",SUBTITLES=\"subs\"";
    }
    let _ = write!(text, "\n/gst/{id}/video.m3u8?audio={audio}");
    if seconds > 0 {
        let _ = write!(text, "&seconds={seconds}");
    }
    text.push('\n');
    text
}

fn upper(transfer: &str) -> &'static str {
    match transfer {
        "pq" => "PQ",
        "hlg" => "HLG",
        _ => "",
    }
}

/// A number without zeros at its end
fn short(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// A text for an attribute in quotes
fn quoted(text: &str) -> String {
    text.replace(|char: char| char.is_ascii_control(), " ").replace('\\', "\\\\").replace('"', "\\\"")
}

/// The highest bandwidth and the average, 0 if that is not known
fn bandwidth(film: &Film) -> (i64, i64) {
    let config = &film.config;
    let mut audio = config.aac_bitrate_kbps.max(1).saturating_mul(1000);
    if audio_channels(config, film.probe.audio(film.audio)) > 2 {
        audio = audio.saturating_mul(2);
    }
    let encoded = config.video_bitrate.max(1).saturating_mul(1000).saturating_add(audio);
    if film.is_transcoded() {
        return (encoded.saturating_mul(125) / 100, encoded);
    }
    if film.probe.file_size > 0 && film.probe.duration_ns > 0 {
        let average = film.probe.file_size as f64 * 8.0 / (film.probe.duration_ns as f64 / SECOND);
        let average = average.ceil() as i64;
        return (average.saturating_mul(150) / 100, average);
    }
    ((encoded.saturating_mul(150) / 100).max(MIN_BANDWIDTH), 0)
}

/// Codecs as long as the output does not tell them exactly
fn codecs(film: &Film) -> String {
    let video = match film.probe.video_codec() {
        _ if film.is_transcoded() => "avc1.4d401f",
        Some(VideoCodec::H264) => "avc1.4d401f",
        Some(VideoCodec::H265) => "hvc1",
        Some(VideoCodec::Av1) => "av01.0.08M.08",
        Some(VideoCodec::Vp9) => "vp09.00.10.08",
        Some(VideoCodec::Vp8) | None => "",
    };
    let audio = film.probe.audios().next().map(|_| "mp4a.40.2");
    [Some(video).filter(|name| !name.is_empty()), audio].into_iter().flatten().collect::<Vec<_>>().join(",")
}

/// The segments of the video from one of them on
pub fn video(film: &Film, start: usize, audio: i64) -> String {
    let start = start.min(film.count());
    let mut text = head(film, start);
    let _ = write!(text, "#EXT-X-MAP:URI=\"init.mp4?audio={audio}");
    if start > 0 {
        let _ = write!(text, "&seconds={}", film.start_of(start) / SECOND as u64);
    }
    text += "\"\n";
    add_segments(&mut text, film, start, |index| format!("seg/{index}.m4s"));
    text
}

/// The segments of a subtitle track
pub fn subtitles(film: &Film, track: usize) -> String {
    let mut text = head(film, 0);
    add_segments(&mut text, film, 0, |index| format!("{track}/{index}.vtt"));
    // the Go server makes this list from the lines of the other, and gets one more
    text.push('\n');
    text
}

fn head(film: &Film, start: usize) -> String {
    let target = film.longest_segment().div_ceil(SECOND as u64).max(1);
    format!("#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:{start}\n")
}

fn add_segments(text: &mut String, film: &Film, start: usize, name: impl Fn(usize) -> String) {
    for index in start..film.count() {
        let part = film.range_of(index);
        let duration = short((part.end - part.start) as f64 / SECOND, 6);
        let _ = writeln!(text, "#EXTINF:{duration},\n{}", name(index));
    }
    *text += "#EXT-X-ENDLIST\n";
}

#[cfg(test)]
mod tests {
    use super::super::config::Config;
    use super::super::film::tests::{film, with_cues};
    use super::*;

    #[test]
    fn master_playlist() {
        let mut film = film("H.264");
        film.probe.file_size = 100_500_000;
        let variant = Variant { codecs: "avc1.640028,mp4a.40.2".to_owned(), width: 1920, height: 808, ..Variant::default() };
        let external = [Subtitles { index: 1000, name: "Line\nbreak", language: "" }];
        let want = "#EXTM3U\n#EXT-X-VERSION:7\n\n\
            #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"Full \\\"text\\\"\",LANGUAGE=\"en\",DEFAULT=NO,AUTOSELECT=YES,FORCED=NO,URI=\"/gst/abc.viewer/subs/0.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"Subtitle 2\",LANGUAGE=\"und\",DEFAULT=NO,AUTOSELECT=YES,FORCED=NO,URI=\"/gst/abc.viewer/subs/2.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"Line break\",LANGUAGE=\"und\",DEFAULT=NO,AUTOSELECT=YES,FORCED=NO,URI=\"/gst/abc.viewer/subs/1000.m3u8\"\n\n\
            #EXT-X-STREAM-INF:BANDWIDTH=12000000,AVERAGE-BANDWIDTH=8000000,RESOLUTION=1920x808,FRAME-RATE=23.976,CODECS=\"avc1.640028,mp4a.40.2\",SUBTITLES=\"subs\"\n\
            /gst/abc.viewer/video.m3u8?audio=1&seconds=30\n";
        assert_eq!(master(&film, Some(&variant), &external, 1, 30), want);
    }

    #[test]
    fn master_playlist_without_details() {
        let config = Config { subtitles: false, ..Config::default() };
        let line = |film: &Film| master(film, None, &[], 0, 0).lines().nth(3).unwrap().to_owned();
        // 10000 kbit/s for the video and twice 256 for six channels
        let mut film = Film { config: config.clone(), ..film("HEVC\n colorimetry=bt2100-pq") };
        assert_eq!(line(&film), "#EXT-X-STREAM-INF:BANDWIDTH=15768000,RESOLUTION=1920x800,FRAME-RATE=23.976,CODECS=\"hvc1,mp4a.40.2\",VIDEO-RANGE=PQ");
        film.config = Config { hdr_to_sdr: true, ..config };
        assert_eq!(
            line(&film),
            "#EXT-X-STREAM-INF:BANDWIDTH=13140000,AVERAGE-BANDWIDTH=10512000,RESOLUTION=1920x800,FRAME-RATE=23.976,CODECS=\"avc1.4d401f,mp4a.40.2\",VIDEO-RANGE=SDR"
        );
    }

    #[test]
    fn segments_of_equal_length() {
        let text = video(&film("H.264"), 15, 1);
        let want = "#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:15\n\
            #EXT-X-MAP:URI=\"init.mp4?audio=1&seconds=90\"\n#EXTINF:6,\nseg/15.m4s\n#EXTINF:4.5,\nseg/16.m4s\n#EXT-X-ENDLIST\n";
        assert_eq!(text, want);
        assert_eq!(video(&film("H.264"), 0, 0).matches("#EXTINF").count(), 17);
        assert_eq!(video(&film("H.264"), 99, 0).matches("#EXTINF").count(), 0);
    }

    #[test]
    fn segments_by_the_index() {
        let film = with_cues(film("H.264"), &[0, 4, 13]);
        let want = "#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:9\n#EXT-X-MEDIA-SEQUENCE:0\n\
            #EXTINF:4,\n1000/0.vtt\n#EXTINF:9,\n1000/1.vtt\n#EXT-X-ENDLIST\n\n";
        assert_eq!(subtitles(&film, 1000), want);
    }
}
