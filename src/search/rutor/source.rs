//! Where the list comes from, and which version of it is there.

use crate::http_client::{self, FetchError, Version};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const STANDARD: &str = "http://releases.yourok.ru/torr/rutor.ls";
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

/// The addresses to try for what was typed in, none if it is not one. `http://` may be missing, incomplete or there
/// twice, and there may be too many slashes.
pub fn addresses(typed: &str) -> Vec<String> {
    let (mut scheme, mut rest) = (None, typed.trim());
    while let Some((found, after)) = split_scheme(rest) {
        (scheme, rest) = (Some(found), after);
    }
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        return vec![STANDARD.to_owned()];
    }
    // `ftp://host`, `magnet:?xt`
    if rest.split(['/', '?']).next().is_some_and(|host| host.ends_with(':')) {
        return Vec::new();
    }
    let address = |scheme| {
        let mut url = Url::parse(&format!("{scheme}://{rest}")).ok()?;
        url.set_path(&without_doubled_slashes(url.path()));
        url.set_fragment(None);
        Some(url.into())
    };
    scheme.map_or(vec!["http", "https"], |scheme| vec![scheme]).into_iter().filter_map(address).collect()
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

pub struct Source {
    addresses: Vec<String>,
    file: PathBuf,
    notes: PathBuf,
    /// Whether the file that is there comes from here
    is_origin: bool,
    /// The version that was downloaded last
    known: Option<Version>,
    /// Why it was not used
    pub refused: Option<String>,
}

impl Source {
    pub fn new(file: &Path, addresses: Vec<String>) -> Self {
        let notes = file.with_extension("json");
        let size = std::fs::metadata(file).map(|data| data.len()).ok();
        let origin = std::fs::read(&notes).ok().and_then(|text| serde_json::from_slice::<Origin>(&text).ok());
        let origin = origin.filter(|origin| Some(origin.size) == size);
        // a list without notes was loaded by the original or an older version
        let address = origin.as_ref().map_or(STANDARD, |origin| &origin.address);
        let is_origin = size.is_some() && addresses.first().is_some_and(|first| first == address);
        let known = origin.filter(|_| is_origin).map(|origin| origin.version);
        Self { addresses, file: file.to_owned(), notes, is_origin, known, refused: None }
    }

    /// Whether the file comes from here and is so young that there cannot be a newer one.
    pub fn is_fresh(&self) -> bool {
        let modified = std::fs::metadata(&self.file).and_then(|data| data.modified());
        self.is_origin && modified.is_ok_and(|time| SystemTime::now().duration_since(time).is_ok_and(|age| age < FRESH))
    }

    /// Downloads the list to `new` unless it is the one that was downloaded last. Returns whether it did.
    pub async fn download(&mut self, new: &Path) -> Result<bool, SourceError> {
        let mut first_error = None;
        for address in &self.addresses {
            match http_client::download(address, new, MAX_SIZE, self.known.as_ref()).await {
                Ok(None) => return Ok(false),
                Ok(version) => {
                    (self.known, self.refused) = (version, None);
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
    pub fn forget_version(&mut self) {
        self.known = None;
    }

    /// What was downloaded is now the file.
    pub fn used(&mut self) -> io::Result<()> {
        self.is_origin = true;
        let version = self.known.clone().unwrap_or_default();
        let origin = Origin { address: self.addresses[0].clone(), size: std::fs::metadata(&self.file)?.len(), version };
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
            assert_eq!(addresses(typed), ["http://host/torr/rutor.ls"], "{typed}");
        }
        for typed in ["host:81/rutor.ls", "//host:81/rutor.ls/", "host:81//rutor.ls"] {
            assert_eq!(addresses(typed), ["http://host:81/rutor.ls", "https://host:81/rutor.ls"], "{typed}");
        }
        // names that only start like it
        assert_eq!(addresses("httpbin.org/a/")[0], "http://httpbin.org/a");
        assert_eq!(addresses("https.example")[0], "http://https.example/");
        assert_eq!(addresses("https://mirror/https://host//file/"), ["https://mirror/https://host/file"]);
        assert_eq!(addresses("https://u:p@host/get//file?name=/a//b/"), ["https://u:p@host/get/file?name=/a//b/"]);
        for nothing in ["", "  ", "/", "http://", "https:"] {
            assert_eq!(addresses(nothing), [STANDARD], "{nothing}");
        }
        for wrong in ["ftp://host/file", "magnet:?xt=1", "a b/c", "http://[x"] {
            assert_eq!(addresses(wrong), [""; 0], "{wrong}");
        }
    }
}
