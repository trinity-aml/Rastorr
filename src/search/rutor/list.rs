//! The list of the torrents of RuTor: JSON packed with deflate.

use crate::search::TorrentDetails;
use flate2::bufread::DeflateDecoder;
use serde::de::{DeserializeSeed, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Read};
use std::path::Path;

const STOP_WORDS: &[&str] = &[
    "a", "am", "an", "and", "are", "as", "at", "be", "by", "did", "do", "is", "of", "or", "s", "so", "t", //
    "и", "в", "с", "со", "а", "но", "к", "у", "же", "бы", "по", "от", "о", "из", "ну", "ли", "ни", "нибудь", "уж",
    "ведь", "ж", "об",
];

/// What a list may take. The one of today has 244 MB in 366,000 entries of up to 1.4 KB.
#[derive(Clone, Copy)]
struct Limits {
    unpacked: usize,
    entry: usize,
    /// About what the list takes in memory
    index: usize,
}

const LIMITS: Limits = Limits { unpacked: 1 << 30, entry: 1 << 20, index: 1 << 30 };
/// A list is damaged if more than one in so many entries cannot be understood
const FEW: usize = 100;
/// About what a new word takes in memory besides its text
const WORD: usize = 100;

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("there are no torrents in the list")]
    Empty,
    #[error("this is not a RuTor list: {0}")]
    NoList(serde_json::Error),
    #[error("the list is too large")]
    TooLarge,
}

#[derive(Default)]
pub struct List {
    pub torrents: Vec<TorrentDetails>,
    /// Which torrents have a word in their title, in ascending order
    pub words: HashMap<Box<str>, Vec<u32>>,
    /// Why a part of the list could not be read
    pub damage: Option<String>,
    /// About how much memory it takes
    pub size: usize,
}

impl List {
    /// Reads a list. Of one that is cut off or damaged it takes what can be read.
    pub fn load(path: &Path) -> Result<Self, ListError> {
        Self::load_within(path, LIMITS)
    }

    fn load_within(path: &Path, limits: Limits) -> Result<Self, ListError> {
        let mut list = Self::default();
        let (_, damage) = read(path, limits, |details, length| {
            list.size += length + list.add(details);
            list.size <= limits.index
        })?;
        list.damage = damage;
        list.torrents.shrink_to_fit();
        list.words.values_mut().for_each(Vec::shrink_to_fit);
        Ok(list)
    }

    /// How many torrents a list has, without keeping them.
    pub fn count(path: &Path) -> Result<usize, ListError> {
        read(path, LIMITS, |_, _| true).map(|(count, _)| count)
    }

    /// Returns about how much memory it takes besides the texts of the torrent.
    fn add(&mut self, details: TorrentDetails) -> usize {
        let Ok(id) = u32::try_from(self.torrents.len()) else { return usize::MAX / 2 };
        let mut size = size_of::<TorrentDetails>() + details.names.as_ref().map_or(0, |names| names.len() * size_of::<String>());
        for word in words(&details.title) {
            let length = word.len();
            let ids = self.words.entry(word.into_boxed_str()).or_insert_with(|| {
                size += WORD + length;
                Vec::new()
            });
            if ids.last() != Some(&id) {
                ids.push(id);
                size += size_of::<u32>();
            }
        }
        self.torrents.push(details);
        size
    }

    /// The best torrents, not more than `limit`.
    pub fn search(&self, query: &str, limit: usize) -> Vec<TorrentDetails> {
        let Some(mut lists) = words(query).map(|word| self.words.get(&*word)).collect::<Option<Vec<_>>>() else { return Vec::new() };
        lists.sort_by_key(|ids| ids.len());
        let Some((shortest, others)) = lists.split_first() else { return Vec::new() };
        let has_all = |id: &&u32| others.iter().all(|ids| ids.binary_search(id).is_ok());
        let query = letters(query);
        let mut found: Vec<_> = shortest
            .iter()
            .filter(has_all)
            .map(|id| {
                let details = &self.torrents[*id as usize];
                let names = details.names.as_deref().unwrap_or_default().join(" ");
                let name = letters(&format!("{}{names}", details.name)) + &details.year.to_string();
                (strsim::levenshtein(&query, &name), std::cmp::Reverse(details.create_date), details)
            })
            .collect();
        found.sort_by_key(|(distance, date, _)| (*distance, *date));
        found.into_iter().take(limit).map(|(_, _, details)| details.clone()).collect()
    }
}

fn words(text: &str) -> impl Iterator<Item = String> {
    text.split(|char: char| !char.is_alphabetic() && !char.is_numeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_lowercase().replace('ё', "е"))
        .filter(|word| !STOP_WORDS.contains(&&**word))
}

/// The Latin and Russian letters and digits of a text, in lower case.
fn letters(text: &str) -> String {
    text.to_lowercase().chars().filter(|char| matches!(char, '0'..='9' | 'a'..='z' | 'а'..='я' | 'ё')).collect()
}

/// Hands the torrents of a list to `take` one by one, with the length of their JSON, until that says that they are too
/// many. Returns how many there are and, if that is not the whole list, why.
fn read(path: &Path, limits: Limits, take: impl FnMut(TorrentDetails, usize) -> bool) -> Result<(usize, Option<String>), ListError> {
    let entry = Cell::new(0);
    let unpacked = DeflateDecoder::new(BufReader::with_capacity(1 << 16, File::open(path)?));
    let limited = Limited { inner: unpacked, limits, all: 0, entry: &entry };
    let mut json = serde_json::Deserializer::from_reader(BufReader::with_capacity(1 << 16, limited));
    let (mut count, mut left_out, mut is_full) = (0, 0, false);
    let entries = Entries { take, count: &mut count, left_out: &mut left_out, is_full: &mut is_full, entry: &entry };
    let end = entries.deserialize(&mut json).and_then(|()| json.end());
    match end {
        _ if is_full => Err(ListError::TooLarge),
        Err(err) if err.io_error_kind() == Some(ErrorKind::FileTooLarge) => Err(ListError::TooLarge),
        Err(err) if count == 0 => Err(ListError::NoList(err)),
        Err(err) => Ok((count, Some(err.to_string()))),
        Ok(()) if count == 0 => Err(ListError::Empty),
        Ok(()) if left_out > (count + left_out) / FEW => Ok((count, Some(format!("{left_out} torrents cannot be understood")))),
        Ok(()) => Ok((count, None)),
    }
}

/// Fails if there is more to read than the limits allow.
struct Limited<'a, R> {
    inner: R,
    limits: Limits,
    all: usize,
    /// What was read since the last entry
    entry: &'a Cell<usize>,
}

impl<R: Read> Read for Limited<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let size = self.inner.read(buffer)?;
        self.all += size;
        self.entry.set(self.entry.get() + size);
        if self.all > self.limits.unpacked || self.entry.get() > self.limits.entry { Err(ErrorKind::FileTooLarge.into()) } else { Ok(size) }
    }
}

/// Reads the array of torrents one by one: as a whole it takes hundreds of megabytes. Those that
/// cannot be understood are left out.
struct Entries<'a, F> {
    take: F,
    count: &'a mut usize,
    left_out: &'a mut usize,
    is_full: &'a mut bool,
    entry: &'a Cell<usize>,
}

impl<'de, F: FnMut(TorrentDetails, usize) -> bool> DeserializeSeed<'de> for Entries<'_, F> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de, F: FnMut(TorrentDetails, usize) -> bool> Visitor<'de> for Entries<'_, F> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of torrents")
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<(), A::Error> {
        while let Some(entry) = seq.next_element::<Box<RawValue>>()? {
            self.entry.set(0);
            let Ok(details) = serde_json::from_str(entry.get()) else {
                *self.left_out += 1;
                continue;
            };
            if !(self.take)(details, entry.get().len()) {
                *self.is_full = true;
                return Err(serde::de::Error::custom("too many torrents"));
            }
            *self.count += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write(json: &str) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut packer = flate2::write::DeflateEncoder::new(&mut file, flate2::Compression::fast());
        packer.write_all(json.as_bytes()).unwrap();
        packer.finish().unwrap();
        file
    }

    #[test]
    fn what_is_missing_is_reported() {
        let load = |json: &str| List::load(write(json).path()).unwrap();
        let (good, bad) = (r#"{"Title":"one"}"#, r#"{"Title":"two","Year":"x"}"#);
        for (json, count) in [(format!("[{good},{bad},{good}]"), 2), (format!("[{good}][{good}]"), 1), (format!("[{good}] x"), 1)] {
            let list = load(&json);
            assert_eq!((list.torrents.len(), list.search("one", 9).len(), list.damage.is_some()), (count, count, true), "{json}");
        }
        // a single one of many does not make a list worse than an older one
        let list = load(&format!("[{}{bad}]\n", format!("{good},").repeat(150)));
        assert_eq!((list.torrents.len(), list.search("one", 9).len(), list.damage), (150, 9, None));
    }

    #[test]
    fn a_list_that_is_too_large_is_refused() {
        let file = write(&format!("[{}]", vec![r#"{"Title":"one two three"}"#; 10_000].join(",")));
        let load = |limits| List::load_within(file.path(), limits).map(|list| list.torrents.len());
        assert_eq!((load(LIMITS).unwrap(), List::count(file.path()).unwrap()), (10_000, 10_000));
        for limits in [Limits { unpacked: 200_000, ..LIMITS }, Limits { index: 1 << 20, ..LIMITS }] {
            assert!(matches!(load(limits), Err(ListError::TooLarge)));
        }
        let long = write(&format!(r#"[{{"Title":"one"}},{{"Title":"{}"}}]"#, "x".repeat(300_000)));
        assert_eq!(List::load(long.path()).unwrap().torrents.len(), 2);
        assert!(matches!(List::load_within(long.path(), Limits { entry: 200_000, ..LIMITS }), Err(ListError::TooLarge)));
    }
}
