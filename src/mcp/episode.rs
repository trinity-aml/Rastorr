//! Finds the next episode to watch by the names of files.

use crate::engine::names::{base, media_type};
use crate::library::status::FileStat;
use regex::{Captures, Regex};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::LazyLock;

struct Patterns {
    season_episode: Regex,
    cross: Regex,
    season: Regex,
    episode: Regex,
    letter: Regex,
    sample: Regex,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    let regex = |pattern: &str| Regex::new(pattern).expect("a valid pattern");
    Patterns {
        season_episode: regex(r"(?i)(?:^|[^0-9A-Za-z])s([0-9]{1,3})[.\-_ ]*e([0-9]{1,4})(?:[^0-9A-Za-z]|$)"),
        cross: regex(r"(?i)(?:^|[^0-9A-Za-z])([0-9]{1,2})x([0-9]{1,3})(?:[^0-9A-Za-z]|$)"),
        season: regex(r"(?i)(?:season|sezon|сезон)[- .]*([0-9]{1,3})|([0-9]{1,3})[- .]*(?:season|sezon|сезон)"),
        episode: regex(r"(?i)(?:episode|ep(?:isode)?|серия|серии)[- .]*([0-9]{1,4})"),
        letter: regex(r"(?i)(?:^|[^0-9A-Za-z])e([0-9]{1,4})(?:[^0-9A-Za-z]|$)"),
        sample: regex(r"(?i)(?:^|[._\-\t\n\f\r \[(])(?:sample|trailer|preview)(?:[._\-\t\n\f\r \])]|$)"),
    }
});

/// What a file name says. Without a season or an episode the number is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Episode {
    #[serde(skip_serializing_if = "is_zero")]
    pub season: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub episode: u32,
    /// Whether it says anything
    pub parsed: bool,
}

fn is_zero(number: &u32) -> bool {
    *number == 0
}

impl Episode {
    pub fn parse(path: &str) -> Self {
        let path = path.replace('\\', "/");
        // the first group that has something
        let number = |found: Option<Captures<'_>>| -> u32 {
            found.and_then(|found| found.iter().skip(1).flatten().next()?.as_str().parse().ok()).unwrap_or(0)
        };
        let Patterns { season_episode, cross, season, episode, letter, .. } = &*PATTERNS;
        if let Some(found) = season_episode.captures(&path).or_else(|| cross.captures(&path)) {
            let number = |group: usize| found[group].parse().unwrap_or(0);
            return Self { season: number(1), episode: number(2), parsed: true };
        }
        let season = number(season.captures(&path));
        let mut episode = number(episode.captures(&path));
        if episode == 0 && season > 0 {
            episode = number(letter.captures(&path));
        }
        Self { season, episode, parsed: season > 0 || episode > 0 }
    }

    /// `S01E05`
    pub fn code(self) -> String {
        match (self.season, self.episode) {
            (0, 0) => String::new(),
            (0, episode) => format!("E{episode:02}"),
            (season, 0) => format!("S{season:02}"),
            (season, episode) => format!("S{season:02}E{episode:02}"),
        }
    }
}

fn is_episode_file(path: &str) -> bool {
    media_type(path) == "video/*" && !PATTERNS.sample.is_match(base(path))
}

/// A torrent of the library.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub title: String,
    pub category: String,
    pub hash: String,
    pub files: Vec<FileStat>,
}

/// Which torrents are wanted.
pub struct Wanted {
    query: String,
    category: String,
    hash: String,
}

impl Wanted {
    pub fn new(query: &str, category: &str, hash: &str) -> Self {
        let clean = |text: &str| text.trim().to_lowercase();
        Self { query: clean(query), category: clean(category), hash: clean(hash) }
    }

    /// Whether the hash or the category fits, which can be told without the files.
    pub fn may_fit(&self, category: &str, hash: &str) -> bool {
        if !self.hash.is_empty() {
            return hash.eq_ignore_ascii_case(&self.hash);
        }
        let category = category.trim().to_lowercase();
        match &*self.category {
            "" | "all" => true,
            "uncategorized" => category.is_empty(),
            // torrents without a category are found by name
            wanted => category == wanted || (category.is_empty() && !self.query.is_empty()),
        }
    }

    fn fits(&self, torrent: &Snapshot) -> bool {
        let has_query = |text: &str| text.to_lowercase().contains(&self.query);
        self.may_fit(&torrent.category, &torrent.hash)
            && (has_query(&torrent.title) || has_query(&torrent.hash) || torrent.files.iter().any(|file| has_query(&file.path)))
    }
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct NextUnwatched {
    pub caught_up: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub show_title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hash: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub season: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub episode: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_index: Option<usize>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_play_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlist_url: Option<String>,
    pub remaining_unwatched: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_watched: Option<Episode>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_watched_title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_watched_path: String,
    pub matched_torrents: usize,
    pub message: &'static str,
}

struct Candidate<'a> {
    torrent: &'a Snapshot,
    file: &'a FileStat,
    episode: Episode,
    is_viewed: bool,
}

impl Candidate<'_> {
    /// Files whose names say nothing come last, in their own order.
    fn compare(&self, other: &Self) -> Ordering {
        let key = |it: &Self| match it.episode {
            Episode { season, episode, parsed: true } => (season, episode as usize, it.file.id),
            _ => (u32::MAX, it.file.id, it.file.id),
        };
        key(self).cmp(&key(other)).then_with(|| self.torrent.title.to_lowercase().cmp(&other.torrent.title.to_lowercase()))
    }
}

/// `viewed` has hashes in lower case and file numbers.
pub fn next_unwatched(torrents: &[Snapshot], viewed: &HashSet<(String, i64)>, wanted: &Wanted) -> NextUnwatched {
    let torrents: Vec<&Snapshot> = torrents.iter().filter(|torrent| wanted.fits(torrent)).collect();
    if torrents.is_empty() {
        return NextUnwatched { caught_up: true, message: "no matching torrents", ..Default::default() };
    }
    let mut candidates = Vec::new();
    for torrent in &torrents {
        let hash = torrent.hash.to_lowercase();
        candidates.extend(torrent.files.iter().filter(|file| is_episode_file(&file.path)).map(|file| Candidate {
            torrent,
            file,
            episode: Episode::parse(&file.path),
            is_viewed: i64::try_from(file.id).is_ok_and(|id| viewed.contains(&(hash.clone(), id))),
        }));
    }
    candidates.sort_by(Candidate::compare);

    let mut answer = NextUnwatched {
        matched_torrents: torrents.len(),
        remaining_unwatched: candidates.iter().filter(|candidate| !candidate.is_viewed).count(),
        ..Default::default()
    };
    let last = candidates.iter().rfind(|candidate| candidate.is_viewed);
    if let Some(last) = last {
        answer.last_watched = Some(last.episode);
        answer.last_watched_title.clone_from(&last.torrent.title);
        answer.last_watched_path.clone_from(&last.file.path);
    }
    let next = candidates.iter().find(|candidate| !candidate.is_viewed);
    answer.caught_up = next.is_none();
    answer.message = match (next, last) {
        (Some(next), _) if next.episode.season > 0 => "next unwatched episode",
        (Some(_), _) => "next unwatched video file",
        (None, Some(_)) => "all matching episodes are marked viewed",
        (None, None) => "no video files found in matching torrents",
    };
    if let Some(Candidate { torrent, file, episode, .. }) = next.or(last) {
        answer.show_title.clone_from(&torrent.title);
        answer.hash.clone_from(&torrent.hash);
        (answer.season, answer.episode, answer.code) = (episode.season, episode.episode, episode.code());
        answer.file_index = Some(file.id);
        answer.file_path.clone_from(&file.path);
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episodes_are_parsed() {
        for (path, season, episode) in [
            ("Show.Name.S01E05.1080p.mkv", 1, 5),
            ("show.s1e5.mkv", 1, 5),
            ("Show Name - 1x05.mkv", 1, 5),
            ("Show/Season 1/Episode 05.mkv", 1, 5),
            ("Show/Season 02/Show - Episode 03.mp4", 2, 3),
            ("Show/сезон 1/серия 08.mkv", 1, 8),
            ("Show/2 Сезон/Серия 3.mkv", 2, 3),
            ("Show.S01.E05.mkv", 1, 5),
            ("Show.Name.s02e10.mkv", 2, 10),
            (r"Show\Season 3\E12.mkv", 3, 12),
            ("Show/Season 3/x.mkv", 3, 0),
            ("Show ep 7.mkv", 0, 7),
            ("Movie.Name.2020.1080p.BluRay.mkv", 0, 0),
            ("Concert.Live.2160p.webm", 0, 0),
            ("Movie.1920x1080.mkv", 0, 0),
            ("", 0, 0),
        ] {
            assert_eq!(Episode::parse(path), Episode { season, episode, parsed: season + episode > 0 }, "{path}");
        }
    }

    #[test]
    fn codes() {
        let code = |season, episode| Episode { season, episode, parsed: true }.code();
        assert_eq!([code(1, 5), code(0, 3), code(2, 0), code(0, 0)], ["S01E05", "E03", "S02", ""]);
    }

    fn show(title: &str, category: &str, hash: char, files: &[&str]) -> Snapshot {
        let file = |(i, path): (usize, &&str)| FileStat { id: i + 1, path: (*path).to_owned(), length: 1000 };
        let files = files.iter().enumerate().map(file).collect();
        Snapshot { title: title.into(), category: category.into(), hash: hash.to_string().repeat(40), files }
    }

    fn next(torrents: &[Snapshot], viewed: &[(char, i64)], query: &str, category: &str, hash: &str) -> NextUnwatched {
        let viewed = viewed.iter().map(|(hash, id)| (hash.to_string().repeat(40), *id)).collect();
        next_unwatched(torrents, &viewed, &Wanted::new(query, category, hash))
    }

    #[test]
    fn the_next_episode_is_found() {
        let shows = [
            show("Show 2", "tv", 'B', &["Show.S02E01.mkv", "Show.S02E02.mkv"]),
            show("Show 1", " TV ", 'a', &["Show.S01E10.mkv", "Show.S01E01.sample.mkv", "Show.S01E02.mkv", "Show.S01E01.srt", "extra.mkv"]),
            show("Film", "movie", 'c', &["Film.mkv"]),
            show("Other", "", 'd', &["Zzz.avi"]),
        ];
        let first = next(&shows, &[], "", "tv", "");
        assert_eq!((&*first.code, first.file_index, first.remaining_unwatched, first.matched_torrents), ("S01E02", Some(3), 5, 2));
        assert_eq!((first.message, first.last_watched), ("next unwatched episode", None));

        // on to the next season, whatever case the hash is in
        let second = next(&shows, &[('a', 3), ('a', 1), ('b', 1)], "show", "tv", "");
        assert_eq!((&*second.show_title, &*second.code, &*second.last_watched_title), ("Show 2", "S02E02", "Show 2"));
        assert_eq!(second.last_watched, Some(Episode { season: 2, episode: 1, parsed: true }));

        let rest = next(&shows, &[('b', 1), ('b', 2), ('a', 1), ('a', 3)], "", "tv", "");
        assert_eq!((&*rest.file_path, rest.message, rest.caught_up), ("extra.mkv", "next unwatched video file", false));

        let all = next(&shows, &[('c', 1)], "", "movie", "");
        assert_eq!((all.caught_up, &*all.show_title, all.message), (true, "Film", "all matching episodes are marked viewed"));

        // by hash in any category, by a file name in none
        assert_eq!(next(&shows, &[], "", "tv", &"C".repeat(40)).show_title, "Film");
        assert_eq!(next(&shows, &[], "zZz", "tv", "").show_title, "Other");
        assert_eq!(next(&shows, &[], "", "uncategorized", "").show_title, "Other");
        assert_eq!(next(&shows, &[], "", "all", "").matched_torrents, 4);
        let nothing = next(&shows, &[], "missing", "tv", "");
        assert_eq!((nothing.caught_up, nothing.message), (true, "no matching torrents"));
        let no_video = next(&[show("X", "tv", 'e', &["a.txt"])], &[], "", "tv", "");
        assert_eq!((no_video.caught_up, no_video.message, no_video.file_index), (true, "no video files found in matching torrents", None));
    }
}
