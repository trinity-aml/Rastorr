//! `/ffp`: what ffprobe knows about a file.

use super::api::Result;
use super::talk::Talk;
use super::texts::{Language, cut, cut_lines, escape, size};
use crate::ffprobe::{self, Format, ProbeData, Stream};
use crate::gojson;
use serde_json::{Map, Value};

/// Telegram takes 4096 characters
const MAX_TEXT: usize = 4000;

/// `/ffp <torrent> <file> [json]`
pub async fn describe(talk: &Talk, words: &[&str]) -> Result {
    let [torrent, file, more @ ..] = words else { return talk.say(talk.text("ffp_usage")).await };
    let Some(hash) = talk.torrent(Some(torrent)).await else { return talk.say(talk.text("invalid_hash")).await };
    let Some(file) = file.parse::<usize>().ok().filter(|file| *file > 0) else {
        return talk.say(talk.text("ffp_file_index")).await;
    };
    if !talk.bot.app.library.contains(hash).await {
        return talk.say(&talk.not_found(hash)).await;
    }
    let data = match ffprobe::probe(&format!("{}/play/{hash}/{file}", talk.bot.app.own_url())).await {
        Ok(data) => data,
        Err(err) => return talk.say(&talk.fill("ffp_error", &[&escape(&err.to_string())])).await,
    };
    let is_json = more.last().is_some_and(|word| matches!(&*word.to_lowercase(), "json" | "--json" | "-j"));
    if !is_json {
        return talk.say(&cut_lines(&for_people(talk.language(), &data), MAX_TEXT)).await;
    }
    let json = String::from_utf8(gojson::to_vec_indent(&data).unwrap_or_default()).unwrap_or_default();
    let dots = if json.len() > MAX_TEXT { "\n..." } else { "" };
    talk.say(&format!("<pre>{}{dots}</pre>", escape(cut(&json, MAX_TEXT)))).await
}

fn for_people(language: Language, data: &ProbeData) -> String {
    let mut parts = Vec::new();
    if let Some(format) = &data.format {
        parts.push(describe_format(language, format));
    }
    parts.push(format!("<b>🎬 {}</b>", language.text("ffp_streams")));
    let streams = data.streams.as_deref().unwrap_or_default();
    parts.extend(streams.iter().enumerate().map(|(number, stream)| describe_stream(language, number, stream)));
    parts.join("\n\n")
}

/// Lines with a name and a value.
struct Lines {
    language: Language,
    text: String,
}

impl Lines {
    fn add(&mut self, name: &'static str, value: &str) {
        if !value.is_empty() {
            self.text += &format!("\n  {}: {}", self.language.text(name), escape(value));
        }
    }

    /// Adds a number of bytes, or what is there instead.
    fn add_size(&mut self, name: &'static str, value: &str, unit: &str) {
        match value.parse() {
            Ok(bytes) => self.add(name, &format!("{}{unit}", size(bytes))),
            Err(_) => self.add(name, value),
        }
    }
}

fn describe_format(language: Language, format: &Format) -> String {
    let mut lines = Lines { language, text: format!("<b>📁 {}</b>", language.text("ffp_format")) };
    lines.add("ffp_container", &format.format_long_name);
    let seconds = format.duration.parse::<f64>().unwrap_or(0.0) as u64;
    if seconds > 0 {
        lines.add("ffp_duration", &format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60));
    }
    lines.add_size("ffp_size", &format.size, "");
    lines.add_size("ffp_bitrate", &format.bit_rate, "/s");
    lines.text
}

fn describe_stream(language: Language, number: usize, stream: &Stream) -> String {
    let kind = match &*stream.codec_type {
        "video" => language.text("ffp_video"),
        "audio" => language.text("ffp_audio"),
        "subtitle" => language.text("ffp_subtitle"),
        other => other,
    };
    let in_brackets = |text: &str| if text.is_empty() { String::new() } else { format!(" ({text})") };
    let mut head = format!("<b>#{number} {}</b>", escape(kind));
    if let Some(name) = tag(stream.tags.as_ref(), "language") {
        head += &format!(" [{}]", escape(&name));
    }
    let mut lines = Lines { language, text: head };
    let is_audio = stream.codec_type == "audio";
    let is_video = stream.codec_type == "video";
    lines.add("ffp_codec", &format!("{}{}", stream.codec_long_name, in_brackets(&stream.profile)));
    if is_video {
        if stream.width > 0 && stream.height > 0 {
            let aspect = Some(&*stream.display_aspect_ratio).filter(|ratio| *ratio != "0:0").unwrap_or_default();
            lines.add("ffp_resolution", &format!("{}×{}{}", stream.width, stream.height, in_brackets(aspect)));
        }
        lines.add("ffp_pixel", &stream.pix_fmt);
        lines.add("ffp_fps", Some(&*stream.r_frame_rate).filter(|rate| *rate != "0/0").unwrap_or_default());
    }
    if is_audio {
        if !stream.sample_rate.is_empty() {
            lines.add("ffp_samplerate", &format!("{} Hz", stream.sample_rate));
        }
        if !stream.channel_layout.is_empty() {
            lines.add("ffp_channels", &stream.channel_layout);
        } else if stream.channels > 0 {
            lines.add("ffp_channels", &format!("{} ch", stream.channels));
        }
    }
    if is_audio || is_video {
        lines.add_size("ffp_bitrate", &stream.bit_rate, "/s");
    }
    if is_video && !(stream.color_space.is_empty() && stream.color_transfer.is_empty()) {
        lines.add("ffp_color", &format!("{} / {} / {}", stream.color_space, stream.color_transfer, stream.color_primaries));
    }
    lines.add("ffp_title", &tag(stream.tags.as_ref(), "title").unwrap_or_default());
    lines.text
}

/// A tag, whose name may have a language after it: `title-eng`.
fn tag(tags: Option<&Map<String, Value>>, name: &str) -> Option<String> {
    let tags = tags?;
    let has_language = |key: &str| key.strip_prefix(name).is_some_and(|rest| rest.starts_with('-'));
    let value = tags.get(name).or_else(|| tags.iter().find(|(key, _)| has_language(key)).map(|(_, value)| value))?;
    Some(value.as_str().map_or_else(|| value.to_string(), str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn streams_are_described_for_people() {
        let data = json!({
            "format": {"format_long_name": "Matroska / WebM", "duration": "3725.500", "size": "1536", "bit_rate": "N/A"},
            "streams": [
                {"codec_type": "video", "codec_long_name": "H.264", "profile": "High", "width": 1920, "height": 1080,
                    "display_aspect_ratio": "16:9", "pix_fmt": "yuv420p", "r_frame_rate": "25/1", "bit_rate": "2048"},
                {"codec_type": "audio", "codec_long_name": "AAC", "sample_rate": "48000", "channels": 2,
                    "tags": {"language": "rus", "title-eng": "A<B"}},
                {"codec_type": "data", "codec_long_name": "unknown"},
            ],
        });
        let expected = "<b>📁 Format</b>\n  Container: Matroska / WebM\n  Duration: 01:02:05\n  Size: 1.5 KiB\n  Bitrate: N/A\n\n\
            <b>🎬 Streams</b>\n\n\
            <b>#0 Video</b>\n  Codec: H.264 (High)\n  Resolution: 1920×1080 (16:9)\n  Pixel format: yuv420p\n  FPS: 25/1\n  Bitrate: 2.0 KiB/s\n\n\
            <b>#1 Audio</b> [rus]\n  Codec: AAC\n  Sample rate: 48000 Hz\n  Channels: 2 ch\n  Title: A&lt;B\n\n\
            <b>#2 data</b>\n  Codec: unknown";
        assert_eq!(for_people(Language::English, &serde_json::from_value(data).unwrap()), expected);
    }
}
