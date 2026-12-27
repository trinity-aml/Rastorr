//! Search in a copy of the RuTor list, which is loaded from the web and refreshed every 3 hours.

use super::TorrentDetails;
use crate::http_client::{self, FetchError};
use flate2::bufread::DeflateDecoder;
use serde::de::{DeserializeSeed, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime};
use tokio_util::sync::CancellationToken;

const URL: &str = "http://releases.yourok.ru/torr/rutor.ls";
const REFRESH: Duration = Duration::from_secs(3 * 60 * 60);
/// A file younger than this is not loaded again
const FRESH: Duration = Duration::from_secs(175 * 60);
/// How soon it is tried again if there is no list at all
const RETRY: Duration = Duration::from_secs(10 * 60);

const STOP_WORDS: &[&str] = &[
    "a", "am", "an", "and", "are", "as", "at", "be", "by", "did", "do", "is", "of", "or", "s", "so", "t", //
    "и", "в", "с", "со", "а", "но", "к", "у", "же", "бы", "по", "от", "о", "из", "ну", "ли", "ни", "нибудь", "уж",
    "ведь", "ж", "об",
];

#[derive(Debug, thiserror::Error)]
enum RutorError {
    #[error("{0}")]
    Fetch(#[from] FetchError),
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
}

pub struct Rutor {
    dir: PathBuf,
    offline: bool,
    list: RwLock<Option<Arc<List>>>,
    /// Cancelled to switch the search off; present while it is on
    running: Mutex<Option<CancellationToken>>,
}

impl Rutor {
    pub fn new(dir: &Path, offline: bool) -> Arc<Self> {
        Arc::new(Self { dir: dir.to_owned(), offline, list: RwLock::default(), running: Mutex::default() })
    }

    /// Switches the search on or off. `stop` ends it with the server.
    pub fn enable(self: &Arc<Self>, enabled: bool, stop: &CancellationToken) {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        match (&*running, enabled) {
            (None, true) => {
                let token = stop.child_token();
                tokio::spawn(Arc::clone(self).run(token.clone()));
                *running = Some(token);
            }
            (Some(token), false) => {
                token.cancel();
                *running = None;
                self.set_list(None);
            }
            _ => {}
        }
    }

    fn set_list(&self, list: Option<Arc<List>>) {
        *self.list.write().unwrap_or_else(PoisonError::into_inner) = list;
        // the old list, or what loading the new one took
        crate::memory::give_back(&tokio::runtime::Handle::current());
    }

    fn list(&self) -> Option<Arc<List>> {
        self.list.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    async fn run(self: Arc<Self>, stop: CancellationToken) {
        loop {
            let is_new = if self.offline { false } else { stop.run_until_cancelled(self.update()).await.unwrap_or(false) };
            if is_new || self.list().is_none() {
                self.load(&stop).await;
            }
            let pause = if self.list().is_some() { REFRESH } else { RETRY };
            if stop.run_until_cancelled(tokio::time::sleep(pause)).await.is_none() {
                return;
            }
        }
    }

    async fn load(&self, stop: &CancellationToken) {
        let path = self.dir.join("rutor.ls");
        let start = Instant::now();
        match tokio::task::spawn_blocking(move || List::load(&path)).await {
            Ok(Ok(list)) => {
                tracing::info!("RuTor list: {} torrents, {} words, loaded in {:.1?}", list.torrents.len(), list.words.len(), start.elapsed());
                // it may have been switched off meanwhile
                let _running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
                if !stop.is_cancelled() {
                    self.set_list(Some(Arc::new(list)));
                }
            }
            Ok(Err(err)) => tracing::error!("Error loading the RuTor list: {err}"),
            Err(err) => tracing::error!("Error loading the RuTor list: {err}"),
        }
    }

    /// Gets a new list unless the present one is fresh. Returns whether it has changed.
    async fn update(&self) -> bool {
        let (path, new) = (self.dir.join("rutor.ls"), self.dir.join("rutor.tmp"));
        let modified = tokio::fs::metadata(&path).await.and_then(|data| data.modified());
        if modified.is_ok_and(|time| SystemTime::now().duration_since(time).is_ok_and(|age| age < FRESH)) {
            return false;
        }
        tracing::info!("Updating the RuTor list");
        let update = async {
            http_client::download(URL, &new).await?;
            let is_same = {
                let (path, new) = (path.clone(), new.clone());
                tokio::task::spawn_blocking(move || have_same_content(&path, &new)).await.map_err(io::Error::other)?
            };
            // also if it is the same: its time tells when it was loaded
            tokio::fs::rename(&new, &path).await?;
            Ok::<_, RutorError>(!is_same)
        };
        match update.await {
            Ok(is_new) => is_new,
            Err(err) => {
                tracing::error!("Error updating the RuTor list: {err}");
                let _ = tokio::fs::remove_file(&new).await;
                false
            }
        }
    }

    /// Torrents with all the words in their title, those with the most similar name first.
    pub async fn search(&self, query: &str) -> Vec<TorrentDetails> {
        let Some(list) = self.list() else { return Vec::new() };
        let query = query.to_owned();
        tokio::task::spawn_blocking(move || list.search(&query)).await.unwrap_or_default()
    }
}

fn have_same_content(a: &Path, b: &Path) -> bool {
    let is_same = || -> io::Result<bool> {
        let (a, b) = (File::open(a)?, File::open(b)?);
        if a.metadata()?.len() != b.metadata()?.len() {
            return Ok(false);
        }
        let (mut a, mut b) = (BufReader::new(a).bytes(), BufReader::new(b).bytes());
        loop {
            match (a.next().transpose()?, b.next().transpose()?) {
                (None, None) => return Ok(true),
                (x, y) if x != y => return Ok(false),
                _ => {}
            }
        }
    };
    is_same().unwrap_or(false)
}

#[derive(Default)]
struct List {
    torrents: Vec<TorrentDetails>,
    /// Which torrents have a word in their title, in ascending order
    words: HashMap<Box<str>, Vec<u32>>,
}

impl List {
    fn load(path: &Path) -> Result<Self, RutorError> {
        let json = BufReader::with_capacity(1 << 16, DeflateDecoder::new(BufReader::with_capacity(1 << 16, File::open(path)?)));
        let mut list = Self::default();
        let mut deserializer = serde_json::Deserializer::from_reader(json);
        Entries(&mut list).deserialize(&mut deserializer)?;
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

    fn search(&self, query: &str) -> Vec<TorrentDetails> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;

    fn write_list(dir: &Path, json: &str) {
        let mut file = DeflateEncoder::new(File::create(dir.join("rutor.ls")).unwrap(), Compression::fast());
        file.write_all(json.as_bytes()).unwrap();
        file.finish().unwrap();
    }

    const LIST: &str = r#"[
        {"Title":"Ёлки и палки / Trees (2010)","Name":"Ёлки и палки","Names":["Trees"],"Year":2010,"CreateDate":"2010-01-01T00:00:00+03:00"},
        {"Title":"Ёлки (2010)","Name":"Ёлки","Names":null,"Year":2010,"CreateDate":"2010-01-01T00:00:00+03:00","Seed":3},
        {"Title":"broken","Year":"x"},
        {"Title":"Ёлки (2010) 1080p","Name":"Ёлки","Year":2010,"CreateDate":"2011-01-01T00:00:00Z"}
    ]"#;

    #[test]
    fn all_words_must_be_in_the_title() {
        let dir = tempfile::tempdir().unwrap();
        write_list(dir.path(), LIST);
        let list = List::load(&dir.path().join("rutor.ls")).unwrap();
        let titles = |query: &str| list.search(query).into_iter().map(|details| details.title).collect::<Vec<_>>();
        // the closest name first, then the newest
        assert_eq!(titles("елки"), ["Ёлки (2010) 1080p", "Ёлки (2010)", "Ёлки и палки / Trees (2010)"]);
        assert_eq!(titles("ЁЛКИ, и Trees!"), ["Ёлки и палки / Trees (2010)"]);
        for nothing in ["", "и", "елки 2011", "broken"] {
            assert_eq!(titles(nothing), [""; 0], "{nothing}");
        }
        std::fs::write(dir.path().join("rutor.ls"), "junk").unwrap();
        assert!(List::load(&dir.path().join("rutor.ls")).is_err());
    }

    #[tokio::test]
    async fn it_can_be_switched_off_and_on() {
        let dir = tempfile::tempdir().unwrap();
        write_list(dir.path(), LIST);
        let (rutor, stop) = (Rutor::new(dir.path(), true), CancellationToken::new());
        assert_eq!(rutor.search("елки").await, []);
        for _ in 0..2 {
            rutor.enable(true, &stop);
            tokio::time::timeout(Duration::from_secs(10), async {
                while rutor.search("елки").await.is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            rutor.enable(false, &stop);
            assert_eq!(rutor.search("елки").await, []);
        }
    }

    #[test]
    fn files_are_compared() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, content: &str| {
            std::fs::write(dir.path().join(name), content).unwrap();
            dir.path().join(name)
        };
        let (a, b, c) = (file("a", "123"), file("b", "123"), file("c", "124"));
        assert!(have_same_content(&a, &b) && !have_same_content(&a, &c) && !have_same_content(&a, &dir.path().join("none")));
    }

    /// Loads a real list: `RUTOR_LS=path cargo test --release --lib real_list -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, needs a list"]
    fn real_list() {
        let start = Instant::now();
        let list = List::load(Path::new(&std::env::var("RUTOR_LS").unwrap())).unwrap();
        println!("{} torrents, {} words, {:?}", list.torrents.len(), list.words.len(), start.elapsed());
        for query in ["матрица", "the matrix 1999", "2160p"] {
            let start = Instant::now();
            let found = list.search(query);
            println!("{query}: {} in {:?}, first {:?}", found.len(), start.elapsed(), found.first().map(|details| &details.title));
        }
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        println!("{}", status.lines().filter(|line| line.starts_with("VmRSS") || line.starts_with("VmHWM")).collect::<Vec<_>>().join(", "));
    }
}
