//! Where the list comes from, and which version of it is there.

use crate::http_client::{self, FetchError, Version};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The main address and the one for the time when it does not work
pub const STANDARD: [&str; 2] = ["https://trinity-aml.github.io/rutor/rutor.ls", ORIGINAL];
/// Where the original gets the list
const ORIGINAL: &str = "http://releases.yourok.ru/torr/rutor.ls";
/// A file younger than this is not loaded again
const FRESH: Duration = Duration::from_secs(175 * 60);
/// The list has about 50 MB. Another address may lead to anything.
const MAX_SIZE: usize = 512 << 20;

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("wrong address")]
    WrongAddress,
    #[error("{0}")]
    Fetch(#[from] FetchError),
}

/// A place to get the list from
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: &'static str,
    /// The first one that answers is used
    addresses: Vec<String>,
}

/// The places in the order in which they are tried: the address from the settings, if there is one, and the standard
/// ones.
pub fn places(typed: &str, standard: &[String]) -> Vec<Place> {
    let mut places = Vec::new();
    places.extend(addresses(typed).map(|addresses| Place { name: "settings", addresses }));
    for (name, address) in ["main", "reserve"].into_iter().zip(standard) {
        if !places.iter().any(|place| place.addresses.contains(address)) {
            places.push(Place { name, addresses: vec![address.clone()] });
        }
    }
    places
}

/// The addresses to try for what was typed in, none of them if it makes no sense, and `None` if there is nothing.
/// `http://` may be missing, incomplete or there twice, and there may be too many slashes.
fn addresses(typed: &str) -> Option<Vec<String>> {
    let (mut scheme, mut rest) = (None, typed.trim());
    while let Some((found, after)) = split_scheme(rest) {
        (scheme, rest) = (Some(found), after);
    }
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        return None;
    }
    // `ftp://host`, `magnet:?xt`
    if rest.split(['/', '?']).next().is_some_and(|host| host.ends_with(':')) {
        return Some(Vec::new());
    }
    let address = |scheme| {
        let mut url = Url::parse(&format!("{scheme}://{rest}")).ok()?;
        url.set_path(&without_doubled_slashes(url.path()));
        url.set_fragment(None);
        Some(url.into())
    };
    Some(scheme.map_or(vec!["http", "https"], |scheme| vec![scheme]).into_iter().filter_map(address).collect())
}

fn split_scheme(text: &str) -> Option<(&'static str, &str)> {
    ["https", "http"].into_iter().find_map(|scheme| {
        let (start, after) = text.split_at_checked(scheme.len())?;
        let is_scheme = start.eq_ignore_ascii_case(scheme) && after.starts_with([':', '/', '\\']);
        is_scheme.then(|| (scheme, after.trim_start_matches([':', '/', '\\', ' '])))
    })
}

fn without_doubled_slashes(path: &str) -> String {
    let mut tidy = String::with_capacity(path.len());
    for char in path.trim_end_matches('/').chars() {
        // some mirrors have the address of a file inside of their own: `https://mirror/https://host/file`
        if char != '/' || !tidy.ends_with('/') || tidy.ends_with(":/") {
            tidy.push(char);
        }
    }
    tidy
}

/// What is known about the file that is there. It is kept next to it.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Origin {
    address: String,
    /// Other programs know nothing of this and may put another file there
    size: u64,
    #[serde(flatten)]
    version: Version,
}

/// What was downloaded from a place last
#[derive(Default)]
struct Latest {
    version: Option<Version>,
    /// Why it was not used
    refused: Option<String>,
}

pub struct Source {
    pub places: Vec<Place>,
    latest: Vec<Latest>,
    file: PathBuf,
    notes: PathBuf,
    /// The place that the file comes from
    origin: Option<usize>,
    /// Why the places before the one that is used were of no use
    pub passed_over: Option<String>,
}

impl Source {
    pub fn new(file: &Path, places: Vec<Place>) -> Self {
        let notes = file.with_extension("json");
        let size = std::fs::metadata(file).map(|data| data.len()).ok();
        let known = std::fs::read(&notes).ok().and_then(|text| serde_json::from_slice::<Origin>(&text).ok());
        let known = known.filter(|origin| Some(origin.size) == size);
        // a list without notes was loaded by the original or an older version
        let address = known.as_ref().map_or(ORIGINAL, |origin| &origin.address);
        let has_address = |place: &Place| place.addresses.iter().any(|other| other == address);
        let origin = size.and_then(|_| places.iter().position(has_address));
        let mut latest: Vec<_> = places.iter().map(|_| Latest::default()).collect();
        if let Some(number) = origin {
            latest[number].version = known.map(|origin| origin.version);
        }
        Self { places, latest, file: file.to_owned(), notes, origin, passed_over: None }
    }

    /// Whether the file comes from the first place and is so young that there cannot be a newer one.
    pub fn is_fresh(&self) -> bool {
        let modified = std::fs::metadata(&self.file).and_then(|data| data.modified());
        self.origin == Some(0) && modified.is_ok_and(|time| SystemTime::now().duration_since(time).is_ok_and(|age| age < FRESH))
    }

    /// Downloads the list of a place to `new` unless it still has the one that was downloaded last. Returns whether it
    /// did.
    pub async fn download(&mut self, number: usize, new: &Path) -> Result<bool, SourceError> {
        let (place, latest) = (&self.places[number], &mut self.latest[number]);
        let mut first_error = None;
        for address in &place.addresses {
            match http_client::download(address, new, MAX_SIZE, latest.version.as_ref()).await {
                Ok(None) => return Ok(false),
                Ok(version) => {
                    *latest = Latest { version, refused: None };
                    return Ok(true);
                }
                Err(err) => {
                    // servers say 400 if they want `https://`; any other answer means that the scheme is right
                    let is_answer = matches!(&err, FetchError::Status(status) if *status != StatusCode::BAD_REQUEST);
                    first_error = first_error.or(Some(err));
                    if is_answer {
                        break;
                    }
                }
            }
        }
        Err(first_error.map_or(SourceError::WrongAddress, SourceError::Fetch))
    }

    /// The file is of no use, so its version is to be downloaded again.
    pub fn forget_file(&mut self) {
        self.origin = None;
        self.latest.iter_mut().filter(|latest| latest.refused.is_none()).for_each(|latest| latest.version = None);
    }

    /// Why the version that a place still has was not used.
    pub fn refused(&self, number: usize) -> Option<&String> {
        self.latest[number].refused.as_ref()
    }

    pub fn refuse(&mut self, number: usize, reason: String) {
        self.latest[number].refused = Some(reason);
    }

    /// What was downloaded from a place is now the file.
    pub fn used(&mut self, number: usize) -> io::Result<()> {
        self.latest[number].refused = None;
        let version = self.latest[number].version.take();
        // others may still have the version that was there before, but the file is another one now
        self.forget_file();
        self.origin = Some(number);
        let address = self.places[number].addresses[0].clone();
        let origin = Origin { address, size: std::fs::metadata(&self.file)?.len(), version: version.clone().unwrap_or_default() };
        self.latest[number].version = version;
        std::fs::write(&self.notes, serde_json::to_vec(&origin)?)
    }

    /// The file is still the newest one, which its time tells.
    pub fn confirmed(&self) {
        let file = File::options().append(true).open(&self.file);
        if let Err(err) = file.and_then(|file| file.set_modified(SystemTime::now())) {
            tracing::warn!("The time of the RuTor list cannot be changed: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_understood_however_they_are_typed() {
        for typed in [
            "http://host/torr/rutor.ls", " http://host/torr/rutor.ls/ ", "HTTP://host//torr///rutor.ls//", "http:///host/torr/rutor.ls",
            "http:/host/torr/rutor.ls", "http//host/torr/rutor.ls", "http:host/torr/rutor.ls", "http:\\\\host\\torr\\rutor.ls",
            "http://http://host/torr/rutor.ls", "https://http://host/torr/rutor.ls#x",
        ] {
            assert_eq!(addresses(typed).unwrap(), ["http://host/torr/rutor.ls"], "{typed}");
        }
        for typed in ["host:81/rutor.ls", "//host:81/rutor.ls/", "host:81//rutor.ls"] {
            assert_eq!(addresses(typed).unwrap(), ["http://host:81/rutor.ls", "https://host:81/rutor.ls"], "{typed}");
        }
        // names that only start like it
        assert_eq!(addresses("httpbin.org/a/").unwrap()[0], "http://httpbin.org/a");
        assert_eq!(addresses("https.example").unwrap()[0], "http://https.example/");
        assert_eq!(addresses("https://mirror/https://host//file/").unwrap(), ["https://mirror/https://host/file"]);
        assert_eq!(addresses("https://u:p@host/get//file?name=/a//b/").unwrap(), ["https://u:p@host/get/file?name=/a//b/"]);
        for nothing in ["", "  ", "/", "http://", "https:"] {
            assert_eq!(addresses(nothing), None, "{nothing}");
        }
        for wrong in ["ftp://host/file", "magnet:?xt=1", "a b/c", "http://[x"] {
            assert_eq!(addresses(wrong).unwrap(), [""; 0], "{wrong}");
        }
    }

    #[test]
    fn the_address_from_the_settings_comes_first() {
        let standard = STANDARD.map(str::to_owned);
        let names = |typed: &str| places(typed, &standard).iter().map(|place| place.name).collect::<Vec<_>>();
        assert_eq!(names(""), ["main", "reserve"]);
        assert_eq!(names("host/list"), ["settings", "main", "reserve"]);
        // it makes no sense, which is told, but there are others
        assert_eq!(names("ftp://host/list"), ["settings", "main", "reserve"]);
        // none is tried twice
        assert_eq!(names(&format!("{}/", STANDARD[0])), ["settings", "reserve"]);
        assert_eq!(names(STANDARD[1].trim_start_matches("http://")), ["settings", "main"]);
    }
}
