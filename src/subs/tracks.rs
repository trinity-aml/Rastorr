//! Which subtitle files of a torrent belong to a video.

use super::MAX_SIZE;
use crate::engine::names::{base, extension};
use crate::library::status::FileStat;
use regex::Regex;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use utoipa::ToSchema;

const SUBTITLES: &[&str] = &[".srt", ".ass", ".ssa", ".vtt"];
const VIDEO: &[&str] = &[".mkv", ".mp4", ".avi", ".m4v", ".ts", ".mov", ".webm"];
const AUDIO: &[&str] = &[
    ".mka", ".aac", ".ac3", ".eac3", ".dts", ".flac", ".mp3", ".ogg", ".opus", ".wav", ".m4a", ".thd",
];

/// Words in names of folders that tell nothing
const DIR_STOP_WORDS: &[&str] = &["subs", "sub", "subtitles", "subtitle", "субтитры", "субтитр"];

const LANGUAGES: &[(&str, &[&str])] = &[
    ("ru", &["ru", "rus", "russian", "рус", "русский", "русские"]),
    ("en", &["en", "eng", "english", "англ", "английский", "английские"]),
    ("ja", &["ja", "jpn", "jap", "japanese", "японский", "японские"]),
];

/// An external subtitle file of a video.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Track {
    /// Number of the file, for `?track=`
    pub index: usize,
    pub name: String,
    /// The name, with that of the folder if several tracks have the same
    pub title: String,
    /// `ru`, `en`, `ja` or `und`
    pub lang: &'static str,
    /// `srt`, `ass`, `ssa` or `vtt`
    pub format: String,
}

fn has_extension(path: &str, list: &[&str]) -> bool {
    list.contains(&&*extension(path).to_lowercase())
}

pub fn is_video(path: &str) -> bool {
    has_extension(path, VIDEO)
}

fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The file name without its extension
fn stem(path: &str) -> &str {
    let name = base(path);
    name.strip_suffix(extension(name)).unwrap_or(name)
}

/// The subtitles of a video, ordered by language and title.
pub fn tracks(video: &str, files: &[FileStat]) -> Vec<Track> {
    let paths: Vec<String> = files.iter().map(|file| file.path.replace('\\', "/")).collect();
    let dirs_with = |list: &[&str]| -> HashSet<&str> {
        paths.iter().filter(|path| has_extension(path, list)).map(|path| dir(path)).collect()
    };
    let video = video.replace('\\', "/");
    let videos: Vec<&str> = paths.iter().filter(|path| is_video(path)).map(|path| stem(path)).collect();
    let (video_dirs, audio_dirs) = (dirs_with(VIDEO), dirs_with(AUDIO));
    let name = Name { stem: stem(&video), episode: Episode::find(stem(&video)).filter(|episode| episode.is_unique(&videos)) };

    let mut found = Vec::new();
    for (file, path) in files.iter().zip(&paths) {
        let folder = dir(path);
        // next to audio only they belong to it, such as signs for a dubbing
        let is_of_audio = audio_dirs.contains(folder) && !video_dirs.contains(folder);
        if !has_extension(path, SUBTITLES) || file.length > MAX_SIZE || is_of_audio || !are_related(dir(&video), folder) {
            continue;
        }
        // all subtitles belong to the only video, otherwise the names decide
        if videos.len() > 1 && !name.fits(stem(path)) {
            continue;
        }
        let track = Track {
            index: file.id,
            name: base(path).to_owned(),
            title: base(path).to_owned(),
            lang: language(path),
            format: extension(path).trim_start_matches('.').to_lowercase(),
        };
        found.push((dir_label(folder), track));
    }

    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, track) in &found {
        *counts.entry(track.name.clone()).or_default() += 1;
    }
    let mut tracks: Vec<Track> = Vec::with_capacity(found.len());
    for (label, mut track) in found {
        if counts[&track.name] > 1 && !label.is_empty() {
            track.title = format!("{label} - {}", track.name);
        }
        tracks.push(track);
    }
    tracks.sort_by(|a, b| (a.lang, &a.title).cmp(&(b.lang, &b.title)));
    tracks
}

/// A short name for a folder: `Subs [Group]` is `Group`.
fn dir_label(dir: &str) -> String {
    let name = base(dir).replace(['[', ']', '{', '}', '_'], " ");
    let is_kept = |word: &&str| !DIR_STOP_WORDS.contains(&&*word.trim_matches(&['.', ',', ':', ';', '-'][..]).to_lowercase());
    let words: Vec<&str> = name.split_whitespace().filter(is_kept).collect();
    words.join(" ").trim_matches(&[' ', '.', ',', ':', ';', '-'][..]).to_owned()
}

/// Whether one folder is inside the other.
fn are_related(a: &str, b: &str) -> bool {
    let is_inside = |inner: &str, outer: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/'));
    a.is_empty() || b.is_empty() || a == b || is_inside(a, b) || is_inside(b, a)
}

/// What the subtitles of a video are recognised by.
struct Name<'a> {
    stem: &'a str,
    /// Only if it tells the video from the others: it may as well be a resolution
    episode: Option<Episode>,
}

impl Name<'_> {
    fn fits(&self, other: &str) -> bool {
        starts_with_name(other, self.stem)
            || self.episode.is_some_and(|own| Episode::find(other).is_some_and(|other| own.is_same(other)))
    }
}

/// Whether a name starts with another one that ends there: `ep01.rus` starts with `ep01`, but
/// `Show - 10` does not start with `Show - 1`.
fn starts_with_name(name: &str, start: &str) -> bool {
    let (name, start) = (name.to_lowercase(), start.to_lowercase());
    let Some(rest) = name.strip_prefix(&start) else { return false };
    let is_in_word = |char: Option<char>| char.is_some_and(char::is_alphanumeric);
    !(is_in_word(start.chars().next_back()) && is_in_word(rest.chars().next()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Episode {
    season: Option<u32>,
    number: u32,
}

impl Episode {
    fn find(name: &str) -> Option<Self> {
        static PATTERNS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
            [
                r"(?i)s([0-9]{1,2})[ ._-]?e([0-9]{1,3})",
                r"(?i)(?:^|[^0-9a-z])([0-9]{1,2})x([0-9]{1,3})(?:[^0-9a-z]|$)",
                r"(?:^|[\t\n\f\r ._\[(-])([0-9]{1,3})(?:[\t\n\f\r ._\])-]|$)",
            ]
            .map(|pattern| Regex::new(pattern).expect("a valid pattern"))
        });
        let [season_episode, cross, number] = &*PATTERNS;
        if let Some(found) = season_episode.captures(name).or_else(|| cross.captures(name)) {
            return Some(Self { season: found[1].parse().ok(), number: found[2].parse().ok()? });
        }
        // the last number, unless it is a part of `x.265`, `H.264` or `5.1`
        let numbers: Vec<_> = number.captures_iter(name).filter_map(|found| found.get(1)).collect();
        let is_episode = |found: &&regex::Match<'_>| {
            let before = name[..found.start()].strip_suffix('.').and_then(|before| before.chars().next_back());
            let after = name[found.end()..].strip_prefix('.').and_then(|after| after.chars().next());
            !before.is_some_and(|char| matches!(char, 'x' | 'X' | 'h' | 'H') || char.is_ascii_digit())
                && !after.is_some_and(|char| char.is_ascii_digit())
        };
        let found = numbers.iter().rfind(is_episode)?;
        Some(Self { season: None, number: found.as_str().parse().ok()? })
    }

    /// An unknown season can be any.
    fn is_same(self, other: Self) -> bool {
        self.number == other.number && (self.season.is_none() || other.season.is_none() || self.season == other.season)
    }

    fn is_unique(self, videos: &[&str]) -> bool {
        videos.iter().filter_map(|name| Self::find(name)).filter(|other| self.is_same(*other)).count() == 1
    }
}

/// From a word in the file name or, failing that, in the folders from the inside out. Without one
/// Cyrillic letters mean Russian.
fn language(path: &str) -> &'static str {
    let of_word = |word: &str| LANGUAGES.iter().find(|(_, words)| words.contains(&word)).map(|(language, _)| *language);
    for part in path.rsplit('/') {
        let part = part.to_lowercase();
        if let Some(language) = part.split(|char: char| !char.is_alphabetic()).find_map(of_word) {
            return language;
        }
    }
    let is_cyrillic = |char: char| matches!(char, '\u{400}'..='\u{52F}' | '\u{1C80}'..='\u{1C8F}' | '\u{2DE0}'..='\u{2DFF}' | '\u{A640}'..='\u{A69F}');
    if path.contains(is_cyrillic) { "ru" } else { "und" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> Vec<FileStat> {
        let file = |(i, path): (usize, &&str)| FileStat { id: i + 1, path: (*path).to_owned(), length: 30_000 };
        paths.iter().enumerate().map(file).collect()
    }

    /// Numbers of the subtitles found for the video with the given number.
    fn found(files: &[FileStat], video: usize) -> Vec<usize> {
        tracks(&files[video - 1].path, files).iter().map(|track| track.index).collect()
    }

    #[test]
    fn the_only_video_gets_everything() {
        let mut list = files(&["Show/ep01.mkv", "Show/a.rus.srt", "Show/Subs/b.eng.ASS", "Show/notes.txt", "Show/big.srt"]);
        list[4].length = MAX_SIZE + 1;
        let got = tracks("Show/ep01.mkv", &list);
        let track = |index, name: &str, lang, format: &str| Track { index, name: name.into(), title: name.into(), lang, format: format.into() };
        assert_eq!(got, [track(3, "b.eng.ASS", "en", "ass"), track(2, "a.rus.srt", "ru", "srt")]);
        // folders with nothing in common
        assert_eq!(found(&files(&["A/x.mkv", "B/x.srt"]), 1), [0; 0]);
        assert!(is_video("Show/EP01.MP4") && !is_video("Show/ep01.srt"));
    }

    #[test]
    fn episodes_are_told_apart() {
        let list = files(&["S/Show - 01.mkv", "S/Show - 02.mkv", "S/Subs/Show - 01.rus.ass", "S/Subs/Show - 02.rus.ass", "S/Subs/2.srt"]);
        assert_eq!((found(&list, 1), found(&list, 2)), (vec![3], vec![4, 5]));
        let list = files(&["Show - 1.mkv", "Show - 1.srt", "Show - 10.mkv", "Show - 10.srt", "Show - 11.mkv", "Show - 11.rus.srt"]);
        assert_eq!((found(&list, 1), found(&list, 3), found(&list, 5)), (vec![2], vec![4], vec![6]));
        let list = files(&["Alien.mkv", "Aliens.mkv", "Alien.eng.srt", "Aliens.eng.srt"]);
        assert_eq!((found(&list, 1), found(&list, 2)), (vec![3], vec![4]));
        // the same number everywhere tells nothing
        let list = files(&["Alpha - 10.mkv", "Beta - 10.mkv", "Alpha - 10.rus.srt", "Beta - 10.rus.srt"]);
        assert_eq!(found(&list, 1), [3]);
        let list = files(&["a.S01E02.mkv", "a.S02E02.mkv", "sub 2x02.srt", "sub 02.srt"]);
        assert_eq!((found(&list, 1), found(&list, 2)), (vec![4], vec![4, 3]));
    }

    #[test]
    fn numbers_of_codecs_are_not_episodes() {
        let number = |name| Episode::find(name).map(|episode| episode.number);
        for (name, want) in [
            ("[Moozzi2] Kandagawa Jet Girls - 03 (BD 1920x1080 x.265-10Bit Flac)", Some(3)),
            ("Show - 04 [BDRip 1920x1080 x264 FLAC 2.0]", Some(4)),
            ("Show - 05 (H.264 5.1)", Some(5)),
            ("Mob Psycho 100 - 02", Some(2)),
            ("Movie 5.1", None),
        ] {
            assert_eq!(number(name), want, "{name}");
        }
        assert_eq!(Episode::find("Show s1 e12"), Some(Episode { season: Some(1), number: 12 }));
    }

    #[test]
    fn subtitles_of_audio_are_left_out() {
        let list = files(&["Show - 01.mkv", "Sound [Dub]/Show - 01.mka", "Sound [Dub]/Show - 01.ass", "Subs [Group]/Show - 01.ass"]);
        assert_eq!(found(&list, 1), [4]);
        assert_eq!(found(&files(&["M/M.mkv", "M/M.rus.ac3", "M/M.rus.srt"]), 1), [3]);
    }

    #[test]
    fn titles_name_the_folder_if_needed() {
        let list = files(&["Show 01.mkv", "Subs [DJATOM & Jarly]/Show 01.ass", "Subs [Exmel & Reddog]/Show 01.ass", "Subs [Exmel & Reddog]/Show 01.rus.srt"]);
        let titles: Vec<String> = tracks("Show 01.mkv", &list).into_iter().map(|track| track.title).collect();
        assert_eq!(titles, ["Show 01.rus.srt", "DJATOM & Jarly - Show 01.ass", "Exmel & Reddog - Show 01.ass"]);
        for (dir, want) in [
            ("Show/Ru Subs", "Ru"), ("Show/Subs", ""), ("Show/Субтитры", ""), ("Show/[Fansub] Rus", "Fansub Rus"),
            ("Show/Sub_Rus", "Rus"), ("Show/Subs - Exmel", "Exmel"), ("", ""),
        ] {
            assert_eq!(dir_label(dir), want, "{dir}");
        }
    }

    #[test]
    fn languages_are_detected() {
        for (path, want) in [
            ("Show/Russian subs/ep01.srt", "ru"), ("Show/ep01.eng.srt", "en"), ("Show/Subs/English/ep01.srt", "en"), ("Show/ep01.srt", "und"),
            ("Субтитры/ep01.srt", "ru"), ("Show/ep01.субтитры.srt", "ru"), ("Субтитры/en/ep01.srt", "en"),
            ("Субтитры/Английские/ep01.srt", "en"), ("English/Субтитры/ep01.srt", "en"), ("Сериал.ENG/Subs/ep01.srt", "en"),
        ] {
            assert_eq!(language(path), want, "{path}");
        }
    }
}
