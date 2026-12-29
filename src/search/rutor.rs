//! Search in a copy of the RuTor list, which is loaded from the web and refreshed every 3 hours.

mod list;
mod source;

use super::TorrentDetails;
use chrono::{DateTime, Utc};
use list::{List, ListError};
use serde::Serialize;
use source::{Source, SourceError};
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use utoipa::ToSchema;

const REFRESH: Duration = Duration::from_secs(3 * 60 * 60);
/// How soon it is tried again if there is no list at all
const RETRY: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, thiserror::Error)]
enum RutorError {
    #[error("{0}")]
    Source(#[from] SourceError),
    #[error("{0}")]
    List(#[from] ListError),
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("the list is damaged ({0}), the one from before has more torrents")]
    Damaged(String),
    /// The server still has the version that could not be used
    #[error("{0}")]
    Refused(String),
}

pub struct Rutor {
    file: PathBuf,
    offline: bool,
    state: RwLock<State>,
    control: Mutex<Control>,
}

#[derive(Default)]
struct State {
    list: Option<Arc<List>>,
    is_loading: bool,
    updated: Option<DateTime<Utc>>,
    error: String,
}

#[derive(Default)]
struct Control {
    /// Cancelled to switch the search off or to change the addresses; present while it is on
    running: Option<(CancellationToken, Vec<String>)>,
    /// It may still be ending
    task: Option<JoinHandle<()>>,
}

/// The state of the RuTor list
#[derive(Debug, Serialize, ToSchema)]
pub struct RutorStatus {
    pub enabled: bool,
    /// It is being downloaded or read. The list from before can be searched meanwhile, if there is one
    pub loading: bool,
    /// How many can be found, 0 without a list
    pub torrents: usize,
    /// False if the list is cut off or damaged, so that only a part of it could be read
    pub complete: bool,
    /// When this was the newest list, null without one
    #[schema(value_type = Option<String>, format = DateTime)]
    pub updated: Option<DateTime<Utc>>,
    /// Why there is no list or no newer one
    pub error: String,
}

impl Rutor {
    pub fn new(dir: &Path, offline: bool) -> Arc<Self> {
        Arc::new(Self { file: dir.join("rutor.ls"), offline, state: RwLock::default(), control: Mutex::default() })
    }

    /// Switches the search on or off, or changes the address of the list. `stop` ends it with the server.
    pub fn enable(self: &Arc<Self>, enabled: bool, address: &str, stop: &CancellationToken) {
        let wanted = enabled.then(|| source::addresses(address));
        let mut control = self.control.lock().unwrap_or_else(PoisonError::into_inner);
        if control.running.as_ref().map(|(_, addresses)| addresses) == wanted.as_ref() {
            return;
        }
        if let Some((token, _)) = control.running.take() {
            token.cancel();
        }
        let Some(addresses) = wanted else {
            self.change(|state| *state = State::default());
            crate::memory::give_back(&tokio::runtime::Handle::current());
            return;
        };
        // a list from another address is better than none
        self.change(|state| {
            state.is_loading = true;
            state.error.clear();
        });
        let token = stop.child_token();
        let run = Arc::clone(self).run(addresses.clone(), token.clone(), control.task.take());
        control.task = Some(tokio::spawn(run));
        control.running = Some((token, addresses));
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.write().unwrap_or_else(PoisonError::into_inner));
    }

    /// Changes the state unless the search was switched off or has another address meanwhile.
    fn change_unless(&self, stop: &CancellationToken, change: impl FnOnce(&mut State)) {
        let _control = self.control.lock().unwrap_or_else(PoisonError::into_inner);
        if !stop.is_cancelled() {
            self.change(change);
        }
    }

    fn list(&self) -> Option<Arc<List>> {
        self.state.read().unwrap_or_else(PoisonError::into_inner).list.clone()
    }

    pub fn status(&self) -> RutorStatus {
        let enabled = self.control.lock().unwrap_or_else(PoisonError::into_inner).running.is_some();
        let state = self.state.read().unwrap_or_else(PoisonError::into_inner);
        RutorStatus {
            enabled,
            loading: state.is_loading,
            torrents: state.list.as_ref().map_or(0, |list| list.torrents.len()),
            complete: state.list.as_ref().is_some_and(|list| list.damage.is_none()),
            updated: state.updated,
            error: state.error.clone(),
        }
    }

    async fn run(self: Arc<Self>, addresses: Vec<String>, stop: CancellationToken, before: Option<JoinHandle<()>>) {
        // both would write to the same files
        if let Some(before) = before {
            let _ = before.await;
        }
        let mut source = Source::new(&self.file, addresses);
        while !stop.is_cancelled() {
            self.change_unless(&stop, |state| state.is_loading = true);
            let result = self.refresh(&mut source, &stop).await;
            if let Err(err) = &result {
                tracing::error!("Error updating the RuTor list: {err}");
            }
            let modified = std::fs::metadata(&self.file).and_then(|data| data.modified()).ok();
            self.change_unless(&stop, |state| {
                state.is_loading = false;
                state.updated = modified.filter(|_| state.list.is_some()).map(DateTime::from);
                state.error = result.err().map(|err| err.to_string()).unwrap_or_default();
            });
            let pause = if self.list().is_some() { REFRESH } else { RETRY };
            stop.run_until_cancelled(tokio::time::sleep(pause)).await;
        }
    }

    /// Gets the newest list. If that fails, the one from before stays, or is read from the file.
    async fn refresh(&self, source: &mut Source, stop: &CancellationToken) -> Result<(), RutorError> {
        let is_newest = self.offline || source.is_fresh();
        let updated = if is_newest { Ok(false) } else { self.update(source, stop).await };
        if stop.is_cancelled() || self.list().is_some() {
            return updated.map(drop);
        }
        let file = self.file.clone();
        match blocking(move || List::load(&file).map_err(RutorError::from)).await {
            Ok(list) => {
                self.set_list(list, stop);
                updated.map(drop)
            }
            // the file is young or still the newest one, but it is damaged
            Err(err) if updated.is_ok() && !self.offline => {
                tracing::error!("Error loading the RuTor list: {err}");
                source.forget_version();
                self.update(source, stop).await.map(drop)
            }
            Err(err) => Err(updated.err().unwrap_or(err)),
        }
    }

    /// Downloads the list if there is a newer one. Returns whether there is.
    async fn update(&self, source: &mut Source, stop: &CancellationToken) -> Result<bool, RutorError> {
        tracing::info!("Updating the RuTor list");
        let new = self.file.with_extension("tmp");
        let result = match stop.run_until_cancelled(source.download(&new)).await {
            None => Ok(false),
            Some(Err(err)) => Err(err.into()),
            Some(Ok(false)) => match &source.refused {
                Some(reason) => return Err(RutorError::Refused(reason.clone())),
                None => {
                    source.confirmed();
                    return Ok(false);
                }
            },
            Some(Ok(true)) => {
                let (file, new, present) = (self.file.clone(), new.clone(), self.list());
                let list = blocking(move || exchange(&file, &new, present.as_deref())).await;
                source.refused = list.as_ref().err().map(ToString::to_string);
                match list {
                    Ok(list) => {
                        if let Err(err) = source.used() {
                            tracing::warn!("It cannot be noted which RuTor list this is: {err}");
                        }
                        let is_new = list.is_some();
                        list.into_iter().for_each(|list| self.set_list(list, stop));
                        Ok(is_new)
                    }
                    Err(err) => Err(err),
                }
            }
        };
        let _ = tokio::fs::remove_file(&new).await;
        result
    }

    fn set_list(&self, list: List, stop: &CancellationToken) {
        tracing::info!("RuTor list: {} torrents, {} words", list.torrents.len(), list.words.len());
        if let Some(damage) = &list.damage {
            tracing::warn!("The RuTor list is damaged, the rest of it is missing: {damage}");
        }
        self.change_unless(stop, |state| state.list = Some(Arc::new(list)));
        // the old list, or what loading the new one took
        crate::memory::give_back(&tokio::runtime::Handle::current());
    }

    /// Torrents with all the words in their title, those with the most similar name first.
    pub async fn search(&self, query: &str) -> Vec<TorrentDetails> {
        let Some(list) = self.list() else { return Vec::new() };
        let query = query.to_owned();
        tokio::task::spawn_blocking(move || list.search(&query)).await.unwrap_or_default()
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, RutorError> + Send + 'static) -> Result<T, RutorError> {
    tokio::task::spawn_blocking(work).await.map_err(io::Error::other)?
}

/// Puts the new list in the place of the old one, but only after it could be read. Returns nothing if it is the
/// `present` one. A damaged list has to have more torrents than the old one.
fn exchange(file: &Path, new: &Path, present: Option<&List>) -> Result<Option<List>, RutorError> {
    if present.is_some() && have_same_content(file, new) {
        std::fs::rename(new, file)?;
        return Ok(None);
    }
    let list = List::load(new)?;
    if let Some(damage) = &list.damage {
        let count = |list: &List| list.torrents.len();
        let before = present.map_or_else(|| List::load(file).map_or(0, |old| count(&old)), count);
        if before >= count(&list) {
            return Err(RutorError::Damaged(damage.clone()));
        }
    }
    std::fs::rename(new, file)?;
    Ok(Some(list))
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

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;
    use std::time::{Instant, SystemTime};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn packed(json: &str) -> Vec<u8> {
        let mut packer = DeflateEncoder::new(Vec::new(), Compression::fast());
        packer.write_all(json.as_bytes()).unwrap();
        packer.finish().unwrap()
    }

    /// Without its end, as after a download that was interrupted
    fn cut_off(json: &str) -> Vec<u8> {
        let mut packer = DeflateEncoder::new(Vec::new(), Compression::fast());
        packer.write_all(json.as_bytes()).unwrap();
        packer.flush().unwrap();
        packer.get_ref().clone()
    }

    fn write_list(dir: &Path, json: &str) {
        std::fs::write(dir.join("rutor.ls"), packed(json)).unwrap();
    }

    fn titles(names: &[&str]) -> String {
        let entries: Vec<_> = names.iter().map(|name| format!(r#"{{"Title":"{name}","Name":"{name}","CreateDate":"2010-01-01T00:00:00Z"}}"#)).collect();
        format!("[{}]", entries.join(","))
    }

    /// A site with one file at `/a/list`, which can be changed; it counts how often the file was sent.
    #[derive(Clone, Default)]
    struct Site(Arc<Mutex<(Vec<u8>, usize, usize)>>);

    impl Site {
        async fn start() -> (Self, String) {
            let site = Self::default();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let host = listener.local_addr().unwrap().to_string();
            let shared = site.clone();
            tokio::spawn(async move {
                while let Ok((mut client, _)) = listener.accept().await {
                    let (mut request, mut part) = (Vec::new(), [0; 1024]);
                    while !request.ends_with(b"\r\n\r\n") {
                        match client.read(&mut part).await {
                            Ok(size) if size > 0 => request.extend_from_slice(&part[..size]),
                            _ => break,
                        }
                    }
                    let _ = client.write_all(&shared.answer(&String::from_utf8_lossy(&request))).await;
                }
            });
            (site, host)
        }

        fn answer(&self, request: &str) -> Vec<u8> {
            let mut state = self.0.lock().unwrap();
            let version = format!("\"{}\"", state.1);
            let (status, file) = if state.0.is_empty() || !request.starts_with("GET /a/list ") {
                ("404 Not Found", Vec::new())
            } else if request.contains(&format!("if-none-match: {version}")) {
                ("304 Not Modified", Vec::new())
            } else {
                state.2 += 1;
                ("200 OK", state.0.clone())
            };
            let head = format!("HTTP/1.1 {status}\r\nETag: {version}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", file.len());
            [head.into_bytes(), file].concat()
        }

        fn put(&self, file: Vec<u8>) {
            let mut state = self.0.lock().unwrap();
            state.0 = file;
            state.1 += 1;
        }

        fn sent(&self) -> usize {
            self.0.lock().unwrap().2
        }
    }

    /// Starts the search anew, as after a restart of the server.
    async fn started(dir: &Path, address: &str) -> (Arc<Rutor>, CancellationToken) {
        let (rutor, stop) = (Rutor::new(dir, false), CancellationToken::new());
        rutor.enable(true, address, &stop);
        ready(&rutor).await;
        (rutor, stop)
    }

    async fn ready(rutor: &Rutor) {
        let wait = async {
            while rutor.status().loading {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait).await.unwrap();
    }

    /// Lets the file look so old that there may be a newer one.
    fn make_old(dir: &Path) {
        let file = File::options().append(true).open(dir.join("rutor.ls")).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(4 * 60 * 60)).unwrap();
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
            rutor.enable(true, "", &stop);
            tokio::time::timeout(Duration::from_secs(10), async {
                while rutor.search("елки").await.is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            rutor.enable(false, "", &stop);
            assert_eq!(rutor.search("елки").await, []);
        }
    }

    #[test]
    fn what_can_be_read_of_a_damaged_list_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rutor.ls");
        let load = |content: Vec<u8>| {
            std::fs::write(&file, content).unwrap();
            List::load(&file)
        };
        let list = load(cut_off(&titles(&["one", "two", "three"])[..150])).unwrap();
        assert_eq!((list.torrents.len(), list.damage.is_some(), list.search("two").len()), (2, true, 1));
        let list = load(packed(&(titles(&["one"]).replace(']', ",") + "junk"))).unwrap();
        assert_eq!((list.torrents.len(), list.damage.is_some()), (1, true));
        assert!(load(packed(&titles(&["one"]))).unwrap().damage.is_none());
        assert!(matches!(load(packed("[]")), Err(ListError::Empty)));
        assert!(matches!(load(b"<!DOCTYPE html><html></html>".to_vec()), Err(ListError::NoList(_))));
        assert!(matches!(load(cut_off("[{")), Err(ListError::NoList(_))));
    }

    #[tokio::test]
    async fn the_list_is_downloaded_only_if_there_is_a_newer_one() {
        let (dir, (site, host)) = (tempfile::tempdir().unwrap(), Site::start().await);
        site.put(packed(&titles(&["one"])));
        // the scheme is missing, and there are too many slashes
        let address = format!("{host}//a/list/");
        let (rutor, stop) = started(dir.path(), &address).await;
        let status = rutor.status();
        assert_eq!((status.enabled, status.torrents, status.complete, &*status.error), (true, 1, true, ""));
        assert!(status.updated.is_some_and(|time| (Utc::now() - time).num_seconds() < 60));
        // the same address, only typed another way
        rutor.enable(true, &format!(" {host}/a/list"), &stop);
        assert!(!rutor.status().loading);
        stop.cancel();

        // it is young
        site.put(packed(&titles(&["one", "two"])));
        started(dir.path(), &address).await.1.cancel();
        assert_eq!(site.sent(), 1);
        // it is old, and there is another one
        make_old(dir.path());
        let (rutor, stop) = started(dir.path(), &address).await;
        assert_eq!((rutor.status().torrents, site.sent()), (2, 2));
        stop.cancel();
        // it is old, but still the newest one
        make_old(dir.path());
        let (rutor, stop) = started(dir.path(), &address).await;
        let status = rutor.status();
        assert_eq!((status.torrents, &*status.error, site.sent()), (2, "", 2));
        assert!(status.updated.is_some_and(|time| (Utc::now() - time).num_seconds() < 60));
        stop.cancel();
        // it is the newest one, but was damaged here
        let size = std::fs::metadata(dir.path().join("rutor.ls")).unwrap().len();
        std::fs::write(dir.path().join("rutor.ls"), vec![b'x'; usize::try_from(size).unwrap()]).unwrap();
        let (rutor, stop) = started(dir.path(), &address).await;
        assert_eq!((rutor.status().torrents, site.sent()), (2, 3));
        stop.cancel();
    }

    #[tokio::test]
    async fn a_list_of_no_use_does_not_replace_the_one_from_before() {
        let (dir, (site, host)) = (tempfile::tempdir().unwrap(), Site::start().await);
        let address = format!("http://{host}/a/list");
        site.put(packed(&titles(&["one", "two"])));
        started(dir.path(), &address).await.1.cancel();
        for (file, error) in [
            (b"<html>".to_vec(), "not a RuTor list"),
            (packed("[]"), "no torrents"),
            (cut_off(&titles(&["new", "two", "three"])[..150]), "damaged"),
            (Vec::new(), "404"),
        ] {
            site.put(file);
            make_old(dir.path());
            let (rutor, stop) = started(dir.path(), &address).await;
            let status = rutor.status();
            assert_eq!((status.torrents, rutor.search("one").await.len()), (2, 1), "{error}");
            assert!(status.error.contains(error), "{} instead of {error}", status.error);
            stop.cancel();
            assert!(!dir.path().join("rutor.tmp").exists());
        }
        // a damaged one is better if it has more torrents
        site.put(cut_off(&(titles(&["one", "two", "three"]).replace(']', ",") + "{")));
        let (rutor, stop) = started(dir.path(), &address).await;
        let status = rutor.status();
        assert_eq!((status.torrents, status.complete, &*status.error), (3, false, ""));
        stop.cancel();
    }

    #[tokio::test]
    async fn a_list_that_was_refused_is_not_downloaded_again() {
        let (dir, (site, host)) = (tempfile::tempdir().unwrap(), Site::start().await);
        site.put(b"junk".to_vec());
        let rutor = Rutor::new(dir.path(), false);
        let (mut source, stop) = (Source::new(&rutor.file, source::addresses(&format!("{host}/a/list"))), CancellationToken::new());
        for _ in 0..3 {
            let error = rutor.refresh(&mut source, &stop).await.unwrap_err().to_string();
            assert!(error.contains("not a RuTor list"), "{error}");
        }
        assert_eq!(site.sent(), 1);
        site.put(packed(&titles(&["one"])));
        rutor.refresh(&mut source, &stop).await.unwrap();
        assert_eq!((rutor.status().torrents, site.sent()), (1, 2));
    }

    #[tokio::test]
    async fn another_address_is_used_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let ((one, first), (two, second)) = (Site::start().await, Site::start().await);
        one.put(packed(&titles(&["one", "two"])));
        two.put(packed(&titles(&["three"])));
        let (rutor, stop) = started(dir.path(), &format!("{first}/a/list")).await;
        rutor.enable(true, &format!("{second}/a/list"), &stop);
        // the list from before can be used until then
        assert_eq!((rutor.status().loading, rutor.status().torrents), (true, 2));
        ready(&rutor).await;
        assert_eq!((rutor.search("three").await.len(), rutor.search("one").await.len()), (1, 0));
        for (address, error) in [(format!("{second}/other"), "404"), ("ftp://x/y".to_owned(), "wrong address")] {
            rutor.enable(true, &address, &stop);
            ready(&rutor).await;
            let status = rutor.status();
            assert_eq!((status.torrents, status.error.contains(error)), (1, true), "{}", status.error);
        }
        // the young file is not from there
        rutor.enable(true, &format!("{first}/a/list"), &stop);
        ready(&rutor).await;
        assert_eq!((rutor.status().torrents, one.sent()), (2, 2));
        rutor.enable(false, "", &stop);
        let status = rutor.status();
        assert_eq!((status.enabled, status.loading, status.torrents, status.updated), (false, false, 0, None));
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
