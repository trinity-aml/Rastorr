//! Guesses the type of a file from its first bytes, by the table of Go's `http.DetectContentType`.

/// How much of a file counts
pub const LENGTH: usize = 512;

const HTML: [&str; 17] = [
    "<!DOCTYPE HTML", "<HTML", "<HEAD", "<SCRIPT", "<IFRAME", "<H1", "<DIV", "<FONT", "<TABLE", "<A", "<STYLE", "<TITLE", "<B", "<BODY", "<BR", "<P", "<!--",
];

const STARTS: [(&[u8], &str); 12] = [
    (b"%PDF-", "application/pdf"),
    (b"%!PS-Adobe-", "application/postscript"),
    (b"\x00\x00\x01\x00", "image/x-icon"),
    (b"\x00\x00\x02\x00", "image/x-icon"),
    (b"BM", "image/bmp"),
    (b"GIF87a", "image/gif"),
    (b"GIF89a", "image/gif"),
    (b"\x89PNG\r\n\x1a\n", "image/png"),
    (b"\xff\xd8\xff", "image/jpeg"),
    (b"ID3", "audio/mpeg"),
    (b"OggS\0", "application/ogg"),
    (b"MThd\0\0\0\x06", "audio/midi"),
];

/// These say what they are after their size
const CONTAINERS: [(&[u8], &[u8], &str); 4] = [
    (b"RIFF", b"WEBPVP", "image/webp"),
    (b"FORM", b"AIFF", "audio/aiff"),
    (b"RIFF", b"AVI ", "video/avi"),
    (b"RIFF", b"WAVE", "audio/wave"),
];

const LATER_STARTS: [(&[u8], &str); 11] = [
    (b"\x1a\x45\xdf\xa3", "video/webm"),
    (b"\0\x01\0\0", "font/ttf"),
    (b"OTTO", "font/otf"),
    (b"ttcf", "font/collection"),
    (b"wOFF", "font/woff"),
    (b"wOF2", "font/woff2"),
    (b"\x1f\x8b\x08", "application/x-gzip"),
    (b"PK\x03\x04", "application/zip"),
    (b"Rar!\x1a\x07\0", "application/x-rar-compressed"),
    (b"Rar!\x1a\x07\x01\0", "application/x-rar-compressed"),
    (b"\0asm", "application/wasm"),
];

pub fn content_type(data: &[u8]) -> &'static str {
    let data = &data[..data.len().min(LENGTH)];
    let blank = data.iter().take_while(|byte| matches!(byte, b'\t' | b'\n' | 0x0c | b'\r' | b' ')).count();
    let text = &data[blank..];
    let known = |table: &[(&'static [u8], &'static str)]| {
        table.iter().find(|(start, _)| data.starts_with(start)).map(|(_, kind)| *kind)
    };
    if HTML.iter().any(|tag| is_tag(text, tag.as_bytes())) {
        return "text/html; charset=utf-8";
    }
    if text.starts_with(b"<?xml") {
        return "text/xml; charset=utf-8";
    }
    // Go wants two more bytes after the mark of UTF-16 and one after that of UTF-8
    match data {
        [0xfe, 0xff, _, _, ..] => return "text/plain; charset=utf-16be",
        [0xff, 0xfe, _, _, ..] => return "text/plain; charset=utf-16le",
        [0xef, 0xbb, 0xbf, _, ..] => return "text/plain; charset=utf-8",
        _ => {}
    }
    let contained = || {
        let is_it = |(start, name, _): &&(&[u8], &[u8], &str)| data.starts_with(start) && data.get(8..).is_some_and(|rest| rest.starts_with(name));
        CONTAINERS.iter().find(is_it).map(|(_, _, kind)| *kind)
    };
    let mp4 = || is_mp4(data).then_some("video/mp4");
    let font = || (data.get(34..36) == Some(b"LP")).then_some("application/vnd.ms-fontobject");
    let webm = || known(&LATER_STARTS[..1]);
    let is_binary = |byte: &u8| matches!(byte, 0..=0x08 | 0x0b | 0x0e..=0x1a | 0x1c..=0x1f);
    known(&STARTS).or_else(contained).or_else(mp4).or_else(webm).or_else(font).or_else(|| known(&LATER_STARTS)).unwrap_or(
        if text.iter().any(is_binary) { "application/octet-stream" } else { "text/plain; charset=utf-8" },
    )
}

fn is_tag(text: &[u8], tag: &[u8]) -> bool {
    text.get(..tag.len()).is_some_and(|start| start.eq_ignore_ascii_case(tag)) && matches!(text.get(tag.len()), Some(b' ' | b'>'))
}

/// The first box lists the brands of the file.
fn is_mp4(data: &[u8]) -> bool {
    let Some((size, rest)) = data.split_first_chunk::<4>() else { return false };
    let size = u32::from_be_bytes(*size) as usize;
    if data.len() < 12 || data.len() < size || !size.is_multiple_of(4) || !rest.starts_with(b"ftyp") {
        return false;
    }
    // the second one is a version
    (8..size).step_by(4).filter(|at| *at != 12).any(|at| data[at..].starts_with(b"mp4"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_are_guessed_as_go_does() {
        for (data, kind) in [
            (&b""[..], "text/plain; charset=utf-8"),
            (b"text", "text/plain; charset=utf-8"),
            (b"te\x01xt", "application/octet-stream"),
            (b" \n<html>", "text/html; charset=utf-8"),
            (b"<!doctype html>", "text/html; charset=utf-8"),
            (b"<htmlx>", "text/plain; charset=utf-8"),
            (b"<p", "text/plain; charset=utf-8"),
            (b"  <?xml version", "text/xml; charset=utf-8"),
            (b"\xff\xfea\0", "text/plain; charset=utf-16le"),
            (b"\xef\xbb\xbf1", "text/plain; charset=utf-8"),
            (b"RIFF\x01\x02\x03\x04AVI LIST", "video/avi"),
            (b"RIFF\x01\x02\x03\x04WEBPVP8 ", "image/webp"),
            (b"RIFF\x01\x02\x03\x04????", "application/octet-stream"),
            (b"\0\0\0\x18ftypmp42\0\0\0\0isommp42", "video/mp4"),
            (b"\0\0\0\x18ftypisom\0\0\0\0iso2avc1", "application/octet-stream"),
            (b"\0\0\0\xffftypmp42\0\0\0\0", "application/octet-stream"),
            (b"\x1a\x45\xdf\xa3\x01", "video/webm"),
            (b"ID3\x04", "audio/mpeg"),
            (b"Rar!\x1a\x07\x01\0", "application/x-rar-compressed"),
        ] {
            assert_eq!(content_type(data), kind, "{}", data.escape_ascii());
        }
    }
}
