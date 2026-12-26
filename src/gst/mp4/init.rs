//! The start of an MP4: which tracks there are, and what a playlist says about them.

use super::boxes::{Atom, atoms, be16, be32, find};
use super::{Mp4Error, Result};
use std::fmt::Write;

/// What a master playlist says about a stream
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Variant {
    pub codecs: String,
    /// `SDR`, `PQ` or `HLG`, empty if it is not known
    pub video_range: &'static str,
    pub width: i64,
    pub height: i64,
}

enum Format {
    Video { codec: String, range: &'static str, width: u16, height: u16 },
    Audio { codec: String },
}

impl Variant {
    pub fn read(init: &[u8]) -> Option<Self> {
        let mut variant = Self::default();
        for track in atoms(find(init, b"moov")?).filter(|atom| atom.kind == *b"trak") {
            match format(track.body) {
                Some(Format::Video { codec, range, width, height }) if variant.codecs.is_empty() => {
                    variant.codecs = codec;
                    variant.video_range = range;
                    (variant.width, variant.height) = (width.into(), height.into());
                }
                Some(Format::Audio { codec }) if variant.codecs.is_empty() => variant.codecs = codec,
                Some(Format::Audio { codec }) if !variant.codecs.contains("mp4a.") => {
                    variant.codecs.push(',');
                    variant.codecs += &codec;
                }
                _ => {}
            }
        }
        (!variant.codecs.is_empty()).then_some(variant)
    }
}

fn format(track: &[u8]) -> Option<Format> {
    let media = find(track, b"mdia")?;
    let handler = find(media, b"hdlr")?.get(8..12)?;
    let descriptions = find(find(find(media, b"minf")?, b"stbl")?, b"stsd")?;
    let count = usize::try_from(be32(descriptions, 4)?).ok()?;
    let mut entries = atoms(&descriptions[8..]).take(count);
    match handler {
        b"vide" => entries.find_map(|entry| video(&entry)),
        b"soun" => entries.find_map(|entry| audio(&entry)),
        _ => None,
    }
}

fn video(entry: &Atom<'_>) -> Option<Format> {
    let name = entry.kind.as_slice();
    let details = entry.body.get(78..)?;
    let codec = match name {
        b"avc1" | b"avc3" => match find(details, b"avcC")? {
            [_, profile, flags, level, ..] => format!("{}.{profile:02X}{flags:02X}{level:02X}", name.escape_ascii()),
            _ => return None,
        },
        b"hvc1" | b"hev1" => hevc_codec(&name.escape_ascii().to_string(), find(details, b"hvcC")?)?,
        b"av01" => av1_codec(find(details, b"av1C")?)?,
        b"vp09" => vp9_codec(find(details, b"vpcC")?)?,
        _ => return None,
    };
    let range = find(details, b"colr").map_or("", video_range);
    Some(Format::Video { codec, range, width: be16(entry.body, 24)?, height: be16(entry.body, 26)? })
}

fn audio(entry: &Atom<'_>) -> Option<Format> {
    if entry.kind != *b"mp4a" {
        return None;
    }
    let start = match be16(entry.body, 8)? {
        1 => 44,
        2 => 64,
        _ => 28,
    };
    Some(Format::Audio { codec: aac_codec(find(entry.body.get(start..)?, b"esds")?)? })
}

fn hevc_codec(name: &str, config: &[u8]) -> Option<String> {
    let (profile, level) = (*config.get(1)?, *config.get(12)?);
    let space = ["", "A", "B", "C"][usize::from(profile >> 6)];
    let tier = if profile & 0x20 == 0 { "L" } else { "H" };
    let mut codec = format!("{name}.{space}{}.{}.{tier}{level}", profile & 0x1f, be32(config, 2)?.reverse_bits());
    let constraints = &config[6..12];
    let used = constraints.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
    for byte in &constraints[..used] {
        let _ = write!(codec, ".{byte:02X}");
    }
    Some(codec)
}

fn av1_codec(config: &[u8]) -> Option<String> {
    let [marker, profile_level, flags, ..] = *config else { return None };
    if marker & 0x80 == 0 {
        return None;
    }
    let (profile, level) = (profile_level >> 5, profile_level & 0x1f);
    let tier = if flags & 0x80 == 0 { 'M' } else { 'H' };
    let depth = match flags & 0x60 {
        0x60 if profile == 2 => 12,
        0x40 | 0x60 => 10,
        _ => 8,
    };
    Some(format!("av01.{profile}.{level:02}{tier}.{depth:02}"))
}

fn vp9_codec(config: &[u8]) -> Option<String> {
    // usually there is a version with flags first
    let is_full = config.len() >= 7 && config[0] <= 1 && config[1..4] == [0; 3];
    let [profile, level, depth, ..] = *config.get(if is_full { 4 } else { 0 }..)? else { return None };
    let depth = if depth > 16 { depth >> 4 } else { depth };
    Some(format!("vp09.{profile:02}.{level:02}.{depth:02}"))
}

/// Looks for the configuration of the decoder among the descriptors.
fn aac_codec(descriptors: &[u8]) -> Option<String> {
    const DECODER_CONFIG: u8 = 5;
    let starts = (4..descriptors.len()).filter(|at| descriptors[*at] == DECODER_CONFIG);
    starts.into_iter().find_map(|at| {
        let mut rest = &descriptors[at + 1..];
        let mut length = 0;
        for index in 0.. {
            let (byte, after) = rest.split_first()?;
            rest = after;
            length = length << 7 | usize::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                break;
            }
            if index == 3 {
                return None;
            }
        }
        let [first, second, ..] = *rest.get(..length)? else { return None };
        let object = match first >> 3 {
            31 => 32 + ((first & 7) << 3) + (second >> 5),
            object => object,
        };
        Some(format!("mp4a.40.{object}"))
    })
}

fn video_range(color: &[u8]) -> &'static str {
    if !matches!(color.get(..4), Some(b"nclx" | b"nclc")) || color.len() < 10 {
        return "";
    }
    match be16(color, 6) {
        Some(16) => "PQ",
        Some(18) => "HLG",
        Some(1 | 4..=8 | 13..=15) => "SDR",
        _ => "",
    }
}

// ----- for reading fragments

/// What fragments of a track leave out
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Defaults {
    pub description: u32,
    pub duration: u32,
    pub size: u32,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackInfo {
    pub id: u32,
    /// Units per second, never 0
    pub timescale: u32,
    pub defaults: Defaults,
}

/// The video track, and the audio track if there is one.
pub fn tracks(init: &[u8]) -> Result<(TrackInfo, Option<TrackInfo>)> {
    let moov = find(init, b"moov").ok_or_else(|| Mp4Error::invalid("moov was not found"))?;
    let (mut video, mut audio) = (None, None);
    let mut defaults = Vec::new();
    for atom in atoms(moov) {
        match &atom.kind {
            b"trak" => {
                let (id, timescale, handler) = track(atom.body);
                let (place, name) = match handler {
                    Some(b"vide") => (&mut video, "video"),
                    Some(b"soun") => (&mut audio, "audio"),
                    _ => continue,
                };
                if place.replace((id, timescale)).is_some() {
                    return Err(Mp4Error::invalid(format!("multiple {name} tracks in mp4mux output")));
                }
            }
            b"mvex" => {
                for extends in atoms(atom.body).filter(|atom| atom.kind == *b"trex") {
                    defaults.push(track_defaults(extends.body).ok_or_else(|| Mp4Error::invalid("invalid trex"))?);
                }
            }
            _ => {}
        }
    }
    let info = |(id, timescale): (u32, u32)| {
        let defaults = defaults.iter().find(|(track, _)| *track == id).map(|(_, defaults)| *defaults).unwrap_or_default();
        (id != 0 && timescale != 0).then_some(TrackInfo { id, timescale, defaults })
    };
    let video = video.and_then(info).ok_or_else(|| Mp4Error::invalid("video track was not found through hdlr=vide"))?;
    match audio {
        Some(audio) if audio.0 != 0 => {
            let audio = info(audio).ok_or_else(|| Mp4Error::invalid("audio timescale is zero"))?;
            Ok((video, Some(audio)))
        }
        _ => Ok((video, None)),
    }
}

/// Number, timescale and handler of a track, 0 if they are not there.
fn track(track: &[u8]) -> (u32, u32, Option<&[u8; 4]>) {
    // both boxes start with a version, which decides how long the times before the field are
    let field = |data: &[u8]| match data.first()? {
        0 => be32(data, 12),
        1 => be32(data, 20),
        _ => None,
    };
    let id = find(track, b"tkhd").and_then(field).unwrap_or(0);
    let media = find(track, b"mdia").unwrap_or_default();
    let timescale = find(media, b"mdhd").and_then(field).unwrap_or(0);
    let handler = find(media, b"hdlr").and_then(|data| data.get(8..)?.first_chunk());
    (id, timescale, handler)
}

fn track_defaults(data: &[u8]) -> Option<(u32, Defaults)> {
    let value = |index: usize| be32(data, 4 + 4 * index);
    let defaults = Defaults { description: value(1)?, duration: value(2)?, size: value(3)?, flags: value(4)? };
    Some((value(0)?, defaults)).filter(|(id, defaults)| *id != 0 && defaults.description != 0)
}

#[cfg(test)]
pub mod tests {
    use super::super::boxes::tests::{atom, full};
    use super::*;

    fn media(id: u32, timescale: u32, handler: &[u8; 4], entry: &[u8]) -> Vec<u8> {
        let descriptions = atom(b"stsd", &[&[0; 4], &1_u32.to_be_bytes(), entry]);
        let hdlr = atom(b"hdlr", &[&[0; 8], handler, &[0; 12]]);
        let media = [full(b"mdhd", 0, &[0, 0, timescale, 0]), hdlr, atom(b"minf", &[&atom(b"stbl", &[&descriptions])])].concat();
        atom(b"trak", &[&full(b"tkhd", 7, &[0, 0, id, 0]), &atom(b"mdia", &[&media])])
    }

    fn video_entry(kind: &[u8; 4], details: &[u8]) -> Vec<u8> {
        let mut fixed = [0; 78];
        fixed[24..28].copy_from_slice(&[0x07, 0x80, 0x04, 0x38]);
        atom(kind, &[&fixed, details])
    }

    fn audio_entry(config: &[u8]) -> Vec<u8> {
        let length = u8::try_from(config.len()).unwrap();
        let esds = atom(b"esds", &[&[0; 4], &[3, 0x80, 0x80, 0x22, 0, 0, 0, 4, 0x11, 0x40], &[5, 0x80, 0x80, length], config]);
        atom(b"mp4a", &[&[0; 28], &esds])
    }

    /// The start of an MP4 with a video track of 1000 units per second and maybe an audio track
    /// of 48000, numbered 1 and 2.
    pub fn init(with_audio: bool) -> Vec<u8> {
        let mut moov = media(1, 1000, b"vide", &video_entry(b"avc1", &atom(b"avcC", &[&[1, 0x64, 0, 0x28]])));
        let mut extends = full(b"trex", 0, &[1, 1, 0, 0, 0]);
        if with_audio {
            moov.extend(media(2, 48000, b"soun", &audio_entry(&[0x11, 0x90])));
            extends.extend(full(b"trex", 0, &[2, 1, 0, 0, 0]));
        }
        [atom(b"ftyp", &[b"iso6"]), atom(b"moov", &[&moov, &atom(b"mvex", &[&extends])])].concat()
    }

    #[test]
    fn reads_what_a_playlist_needs() {
        let variant = Variant { codecs: "avc1.640028,mp4a.40.2".to_owned(), width: 1920, height: 1080, ..Variant::default() };
        assert_eq!(Variant::read(&init(true)), Some(variant.clone()));
        assert_eq!(Variant::read(&init(false)), Some(Variant { codecs: "avc1.640028".to_owned(), ..variant }));
        assert_eq!(Variant::read(b"junk"), None);

        // a colour box with the transfer characteristics of PQ
        let details = [atom(b"hvcC", &[&[1, 0x22, 0x20, 0, 0, 0, 0xb0, 0, 0, 0, 0, 0, 153]]), atom(b"colr", &[b"nclx", &[0, 9, 0, 16, 0, 9, 0]])];
        let hevc = atom(b"moov", &[&media(1, 1, b"vide", &video_entry(b"hvc1", &details.concat()))]);
        let variant = Variant::read(&hevc).unwrap();
        assert_eq!((variant.codecs.as_str(), variant.video_range), ("hvc1.2.4.H153.B0", "PQ"));
    }

    #[test]
    fn names_of_formats() {
        assert_eq!(av1_codec(&[0x81, 0x08, 0x4c, 0]).as_deref(), Some("av01.0.08M.10"));
        assert_eq!(av1_codec(&[0x81, 0x4d, 0xe0, 0]).as_deref(), Some("av01.2.13H.12"));
        assert_eq!(av1_codec(&[0x01, 0x08, 0x4c]), None);
        assert_eq!(vp9_codec(&[1, 0, 0, 0, 0, 41, 0x82, 1]).as_deref(), Some("vp09.00.41.08"));
        assert_eq!(vp9_codec(&[2, 51, 10]).as_deref(), Some("vp09.02.51.10"));
        assert_eq!(aac_codec(&[0, 0, 0, 0, 5, 2, 0x2b, 0x92]).as_deref(), Some("mp4a.40.5"));
        assert_eq!(aac_codec(&[0, 0, 0, 0, 5, 2, 0xf9, 0x40]).as_deref(), Some("mp4a.40.42"), "a long number");
        assert_eq!(aac_codec(&[0, 0, 0, 0, 5, 9, 0x11]), None);
        assert_eq!(hevc_codec("hev1", &[0; 12]), None);
    }

    #[test]
    fn finds_the_tracks() {
        let video = TrackInfo { id: 1, timescale: 1000, defaults: Defaults { description: 1, ..Defaults::default() } };
        assert_eq!(tracks(&init(false)).unwrap(), (video, None));
        assert_eq!(tracks(&init(true)).unwrap(), (video, Some(TrackInfo { id: 2, timescale: 48000, ..video })));

        let failure = |parts: &[&[u8]]| tracks(&atom(b"moov", parts)).unwrap_err().to_string();
        let audio = media(2, 48000, b"soun", &[]);
        assert_eq!(failure(&[&audio]), "video track was not found through hdlr=vide");
        assert_eq!(failure(&[&audio, &audio]), "multiple audio tracks in mp4mux output");
        assert_eq!(tracks(b"").unwrap_err().to_string(), "moov was not found");
    }
}
