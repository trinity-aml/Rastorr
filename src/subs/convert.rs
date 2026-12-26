//! SRT, ASS and SSA to WebVTT. Of styles, colours and positions nothing is kept.

use super::decode;
use regex::Regex;
use std::fmt::Write;
use std::sync::LazyLock;

static SRT_TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new("([0-9]{2}:[0-9]{2}:[0-9]{2}),([0-9]{3})").expect("a valid pattern"));

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConvertError {
    #[error("unsupported subtitle format {0:?}")]
    Format(String),
    #[error("no dialogue lines found")]
    Empty,
}

/// `format` is the file extension without its dot.
pub fn to_vtt(data: &[u8], format: &str) -> Result<String, ConvertError> {
    let text = decode(data).replace("\r\n", "\n").replace('\r', "\n");
    match format {
        "vtt" if text.starts_with("WEBVTT") => Ok(text),
        "vtt" => Ok(format!("WEBVTT\n\n{text}")),
        "srt" => Ok(format!("WEBVTT\n\n{}", SRT_TIME.replace_all(&text, "$1.$2"))),
        "ass" | "ssa" => ass_to_vtt(&text).ok_or(ConvertError::Empty),
        _ => Err(ConvertError::Format(format.to_owned())),
    }
}

struct Cue {
    /// In milliseconds
    start: u64,
    end: u64,
    text: String,
}

/// Where the needed values are in a line, as its `Format:` line says.
struct Columns {
    count: usize,
    start: usize,
    end: usize,
    text: usize,
}

impl Columns {
    fn parse(line: &str) -> Option<Self> {
        let names: Vec<String> = line.split(',').map(|name| name.trim().to_lowercase()).collect();
        let find = |name: &str| names.iter().rposition(|other| other == name);
        Some(Self { count: names.len(), start: find("start")?, end: find("end")?, text: find("text")? })
    }

    fn cue(&self, line: &str) -> Option<Cue> {
        // the text comes last and may have commas
        let values: Vec<&str> = line.splitn(self.count, ',').collect();
        let time = |at: usize| ass_time(values.get(at)?);
        let cue = Cue { start: time(self.start)?, end: time(self.end)?, text: ass_text(values.get(self.text)?) };
        (cue.end > cue.start && !cue.text.is_empty() && values.len() == self.count).then_some(cue)
    }
}

fn ass_to_vtt(text: &str) -> Option<String> {
    let (mut in_events, mut columns, mut cues) = (false, None, Vec::new());
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_events = line.eq_ignore_ascii_case("[Events]");
        } else if !in_events {
            continue;
        } else if let Some(names) = line.strip_prefix("Format:") {
            columns = Columns::parse(names);
        } else if let Some(values) = line.strip_prefix("Dialogue:") {
            cues.extend(columns.as_ref().and_then(|columns: &Columns| columns.cue(values)));
        }
    }
    if cues.is_empty() {
        return None;
    }
    cues.sort_by_key(|cue| cue.start);
    let mut vtt = "WEBVTT\n\n".to_owned();
    for Cue { start, end, text } in cues {
        let _ = write!(vtt, "{} --> {}\n{text}\n\n", vtt_time(start), vtt_time(end));
    }
    Some(vtt)
}

/// `0:01:23.45` in milliseconds
fn ass_time(text: &str) -> Option<u64> {
    let (time, hundredths) = text.trim().split_once('.')?;
    let mut parts = time.split(':').map(|part| part.parse::<u32>().ok().map(u64::from));
    let (hours, minutes, seconds) = (parts.next()??, parts.next()??, parts.next()??);
    let hundredths = u64::from(hundredths.parse::<u32>().ok()?);
    parts.next().is_none().then_some(((hours * 60 + minutes) * 60 + seconds) * 1000 + hundredths * 10)
}

fn vtt_time(ms: u64) -> String {
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn ass_text(text: &str) -> String {
    // a drawing, not text
    if text.contains(r"\p1") {
        return String::new();
    }
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let Some(length) = rest[start..].find('}') else { break };
        plain += &rest[..start];
        rest = &rest[start + length + 1..];
    }
    plain += rest;
    let plain = plain.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let plain = plain.replace(r"\N", "\n").replace(r"\n", "\n").replace(r"\h", " ");
    // an empty line would end the cue
    let lines: Vec<&str> = plain.split('\n').filter(|line| !line.is_empty()).collect();
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_and_vtt() {
        let srt = "1\r\n00:00:01,500 --> 00:00:02,000\r\nHi, 10,000\r\n";
        assert_eq!(to_vtt(srt.as_bytes(), "srt").unwrap(), "WEBVTT\n\n1\n00:00:01.500 --> 00:00:02.000\nHi, 10,000\n");
        assert_eq!(to_vtt(b"\xEF\xBB\xBFWEBVTT\r\rx", "vtt").unwrap(), "WEBVTT\n\nx");
        assert_eq!(to_vtt(b"00:01", "vtt").unwrap(), "WEBVTT\n\n00:01");
        assert_eq!(to_vtt(b"", "sub"), Err(ConvertError::Format("sub".into())));
    }

    #[test]
    fn ass_keeps_only_the_text() {
        let ass = r"[Script Info]
Dialogue: 0,0:00:09.00,0:00:10.00,x,outside
[V4+ Styles]
Format: Name, Fontname
[events]
Dialogue: 0,0:00:09.00,0:00:10.00,x,before the format
Format: Layer, Start, End, Style, Text
Dialogue: 0,0:00:05.00,0:00:06.50,Main,{\i1}Второй{\i0}, a < b & c\N\Nnext\hline
Dialogue: 0,0:00:01.05,1:00:02.00,Main,Первый
Dialogue: 0,0:00:07.00,0:00:08.00,Sign,{\p1}m 0 0 l 1 1{\p0}
Dialogue: 0,0:00:08.00,0:00:07.00,Main,backwards
Dialogue: 0,junk,0:00:07.00,Main,no time
Dialogue: 0,0:00:07.00
Comment: 0,0:00:09.00,0:00:10.00,Main,no
";
        let want = "WEBVTT\n\n00:00:01.050 --> 01:00:02.000\nПервый\n\n\
                    00:00:05.000 --> 00:00:06.500\nВторой, a &lt; b &amp; c\nnext line\n\n";
        assert_eq!(to_vtt(ass.as_bytes(), "ass").unwrap(), want);
        assert_eq!(to_vtt(b"[Events]\nFormat: Start, End, Text\n", "ssa"), Err(ConvertError::Empty));
        assert_eq!(ass_text("a {b"), "a {b");
    }
}
