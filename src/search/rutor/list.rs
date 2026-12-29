//! The list of the torrents of RuTor: JSON packed with deflate.

use crate::search::TorrentDetails;
use flate2::bufread::DeflateDecoder;
use serde::de::{DeserializeSeed, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;

const STOP_WORDS: &[&str] = &[
    "a", "am", "an", "and", "are", "as", "at", "be", "by", "did", "do", "is", "of", "or", "s", "so", "t", //
    "и", "в", "с", "со", "а", "но", "к", "у", "же", "бы", "по", "от", "о", "из", "ну", "ли", "ни", "нибудь", "уж",
    "ведь", "ж", "об",
];

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("there are no torrents in the list")]
    Empty,
    #[error("this is not a RuTor list: {0}")]
    NoList(serde_json::Error),
}

#[derive(Default)]
pub struct List {
    pub torrents: Vec<TorrentDetails>,
    /// Which torrents have a word in their title, in ascending order
    pub words: HashMap<Box<str>, Vec<u32>>,
    /// Why the rest of the list could not be read
    pub damage: Option<String>,
}

impl List {
    /// Reads a list. Of one that is cut off or damaged it takes what comes before that.
    pub fn load(path: &Path) -> Result<Self, ListError> {
        let json = BufReader::with_capacity(1 << 16, DeflateDecoder::new(BufReader::with_capacity(1 << 16, File::open(path)?)));
        let mut list = Self::default();
        let damage = Entries(&mut list).deserialize(&mut serde_json::Deserializer::from_reader(json)).err();
        if list.torrents.is_empty() {
            return Err(damage.map_or(ListError::Empty, ListError::NoList));
        }
        list.damage = damage.map(|err| err.to_string());
        list.torrents.shrink_to_fit();
        list.words.values_mut().for_each(Vec::shrink_to_fit);
        Ok(list)
    }

    fn add(&mut self, details: TorrentDetails) {
        let Ok(id) = u32::try_from(self.torrents.len()) else { return };
        for word in words(&details.title) {
            let ids = self.words.entry(word.into_boxed_str()).or_default();
            if ids.last() != Some(&id) {
                ids.push(id);
            }
        }
        self.torrents.push(details);
    }

    pub fn search(&self, query: &str) -> Vec<TorrentDetails> {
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
        found.into_iter().map(|(_, _, details)| details.clone()).collect()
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

/// Reads the array of torrents one by one: as a whole it takes hundreds of megabytes. Those that
/// cannot be understood are left out.
struct Entries<'a>(&'a mut List);

impl<'de> DeserializeSeed<'de> for Entries<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Entries<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of torrents")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(entry) = seq.next_element::<Box<RawValue>>()? {
            if let Ok(details) = serde_json::from_str(entry.get()) {
                self.0.add(details);
            }
        }
        Ok(())
    }
}
