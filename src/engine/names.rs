//! File names: their order in lists and what kind of file they say it is.

use std::cmp::Ordering;

/// Natural order: `S01E2` comes before `S01E10`. File ids depend on it, so it has to match the
/// Go server: numbers come first, even before the end of the name.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut start = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    // back to the first digit of a number both names share the beginning of
    while start > 0 && a[start - 1].is_ascii_digit() {
        start -= 1;
    }
    let (a, b) = (&a[start..], &b[start..]);
    match (number(a), number(b)) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(|| a.cmp(b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.cmp(b),
    }
}

/// The number a text starts with. One that does not fit into 64 bits is not a number.
fn number(text: &[u8]) -> Option<i64> {
    let end = text.iter().take_while(|byte| byte.is_ascii_digit()).count();
    std::str::from_utf8(&text[..end]).ok()?.parse().ok()
}

/// Go's `filepath.Base`.
pub fn base(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// The extension with its dot, as Go's `filepath.Ext`: `.gitignore` is all extension.
pub fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rfind('.').map_or("", |dot| &name[dot..])
}

const VIDEO: &[&str] = &[
    ".3g2", ".3gp", ".aaf", ".asf", ".avchd", ".avi", ".drc", ".dv", ".flv", ".iso", ".m2ts", ".m2v", ".m4p", ".m4v",
    ".mkv", ".mng", ".mov", ".mp2", ".mp4", ".mpe", ".mpeg", ".mpg", ".mpv", ".mts", ".mxf", ".nsv", ".ogv", ".qt",
    ".rm", ".rmvb", ".roq", ".svi", ".ts", ".vob", ".webm", ".wmv", ".yuv",
];
const AUDIO: &[&str] = &[
    ".aac", ".ac3", ".aiff", ".ape", ".au", ".dff", ".dsf", ".flac", ".gsm", ".it", ".m3u", ".m4a", ".mid", ".mod",
    ".mp3", ".mpa", ".mpga", ".oga", ".ogg", ".opus", ".pls", ".ra", ".s3m", ".sid", ".spx", ".wav", ".weba", ".wma",
    ".wv", ".wvc", ".xm",
];
const SUBTITLES: &[&str] = &[".ass", ".idx", ".mks", ".smi", ".srt", ".ssa", ".sub", ".sup", ".ttml", ".vtt"];
/// Audio that comes next to a video. Not in `AUDIO`, which would make each file a playlist item.
const AUDIO_TRACKS: &[&str] = &[".dts", ".dtshd", ".ec3", ".eac3", ".mka", ".mlp", ".mp2", ".thd", ".truehd"];

/// `video/*`, `audio/*` or `*/*`
pub fn media_type(path: &str) -> &'static str {
    let extension = extension(path).to_lowercase();
    match &*extension {
        extension if VIDEO.contains(&extension) => "video/*",
        extension if AUDIO.contains(&extension) => "audio/*",
        _ => "*/*",
    }
}

/// Whether a playlist lists the file.
pub fn is_playable(path: &str) -> bool {
    media_type(path) != "*/*"
}

/// Whether a player can add the file to a video as an audio or subtitle track.
pub fn is_external_track(path: &str) -> bool {
    let extension = extension(path).to_lowercase();
    !matches!(&*extension, ".m3u" | ".pls") && [AUDIO, AUDIO_TRACKS, SUBTITLES].iter().any(|list| list.contains(&&*extension))
}

/// The media type for a file extension. Go also looks into `/etc/mime.types`; the types here are
/// its built-in ones and those the server adds.
pub fn mime_type(path: &str) -> Option<&'static str> {
    let path = path.strip_suffix(".part").unwrap_or(path);
    Some(match &*extension(path).to_lowercase() {
        ".bmp" => "image/bmp",
        ".gif" => "image/gif",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".png" => "image/png",
        ".svg" => "image/svg+xml",
        ".tif" | ".tiff" => "image/tiff",
        ".webp" => "image/webp",
        ".avif" => "image/avif",
        ".aac" => "audio/x-aac",
        ".dsd" | ".dsf" | ".dff" => "audio/dsd",
        ".flac" => "audio/flac",
        ".mpga" | ".mpega" | ".mp2" | ".mp3" | ".m4a" => "audio/mpeg",
        ".oga" | ".ogg" | ".spx" => "audio/ogg",
        ".opus" => "audio/opus",
        ".weba" => "audio/weba",
        ".ape" => "audio/x-ape",
        ".wav" => "audio/x-wav",
        ".ac3" => "audio/ac3",
        ".mka" => "audio/x-matroska",
        ".wma" => "audio/x-ms-wma",
        ".dif" | ".dv" => "video/dv",
        ".fli" => "video/fli",
        ".mp4" | ".m4v" => "video/mp4",
        ".mpeg" | ".mpg" | ".mpe" => "video/mpeg",
        ".mpv" | ".mkv" => "video/x-matroska",
        ".ts" | ".m2ts" | ".mts" => "video/mp2t",
        ".ogv" => "video/ogg",
        ".webm" => "video/webm",
        ".vob" => "video/x-ms-vob",
        ".avi" => "video/x-msvideo",
        ".qt" | ".mov" => "video/x-quicktime",
        ".wmv" => "video/x-ms-wmv",
        ".flv" => "video/x-flv",
        ".3gp" => "video/3gpp",
        ".rmvb" => "application/vnd.rn-realmedia-vbr",
        ".srt" => "text/srt",
        ".smi" => "text/smi",
        ".ssa" => "text/ssa",
        ".css" => "text/css; charset=utf-8",
        ".htm" | ".html" => "text/html; charset=utf-8",
        ".txt" => "text/plain; charset=utf-8",
        ".xml" => "text/xml; charset=utf-8",
        ".js" | ".mjs" => "text/javascript; charset=utf-8",
        ".json" => "application/json",
        ".pdf" => "application/pdf",
        ".wasm" => "application/wasm",
        _ => return None,
    })
}

/// The type a stream is announced with; `None` leaves it to the generic file rules.
pub fn stream_type(path: &str) -> Option<&'static str> {
    let is_media = |mime: &&str| {
        ["video/", "audio/", "image/"].iter().any(|kind| mime.starts_with(kind)) || *mime == "application/vnd.rn-realmedia-vbr"
    };
    mime_type(path).filter(is_media).map(|mime| match mime {
        // what DLNA players understand
        "video/mp2t" => "video/mpeg",
        "video/x-msvideo" => "video/avi",
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_matches_go() {
        let names = [
            "01x.mkv", "1.mkv", "2.mkv", "10.mkv", "100000000000000000000", "99999999999999999999", "Show1", "Show", "Show 1",
            "Show S01E2.mkv", "Show S01E2.srt", "Show S01E10.mkv", "show",
        ];
        let mut sorted = names;
        sorted.reverse();
        sorted.sort_by(|a, b| compare(a, b));
        assert_eq!(sorted, names);
        // sorting panics if the order contradicts itself
        for a in names {
            for b in names {
                assert_eq!(compare(a, b), compare(b, a).reverse(), "{a} {b}");
                for c in names {
                    assert!(!(compare(a, b).is_lt() && compare(b, c).is_lt()) || compare(a, c).is_lt(), "{a} {b} {c}");
                }
            }
        }
    }

    #[test]
    fn names_tell_the_kind_of_file() {
        assert_eq!((base("a/b/c.x"), base("c"), base("a/")), ("c.x", "c", "a"));
        assert_eq!((extension("a.b/c"), extension("a/c.tar.GZ"), extension(".hidden")), ("", ".GZ", ".hidden"));
        assert!(is_playable("a.MKV") && is_playable("a.mp3") && !is_playable("a.srt") && !is_playable("mkv"));
        assert!(is_external_track("a.mka") && is_external_track("a.srt") && !is_external_track("a.m3u") && !is_external_track("a.mkv"));
        assert_eq!(stream_type("a.ts"), Some("video/mpeg"));
        assert_eq!(stream_type("a.AVI"), Some("video/avi"));
        assert_eq!((stream_type("a.srt"), mime_type("a.srt.part")), (None, Some("text/srt")));
    }
}
