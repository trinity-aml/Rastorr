//! Links to torrents: magnet, `torrs://`, hash, web address or file.

use super::Details;
use crate::engine::metainfo::{MagnetError, MetainfoError, Spec, parse_hash, parse_magnet};
use crate::engine::torrshash::{self, TorrsHash};
use crate::http_client::{self, FetchError};
use percent_encoding::percent_decode_str;
use std::io;
use std::time::Duration;

const USER_AGENT: &str = "DWL/1.1.1 (Torrent)";
const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_TORRENT: usize = 64 << 20;

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error(transparent)]
    Magnet(#[from] MagnetError),
    #[error("{0}")]
    Torrent(#[from] MetainfoError),
    #[error("{0}")]
    Fetch(#[from] FetchError),
    #[error("{0}")]
    File(#[from] io::Error),
    #[error("unknown scheme {0:?}: {1}")]
    Scheme(String, String),
}

/// The scheme in lower case and what follows it. As for Go, a link that does not start with a
/// letter has none.
fn split_scheme(link: &str) -> (String, &str) {
    let is_scheme = |text: &str| {
        text.starts_with(|c: char| c.is_ascii_alphabetic())
            && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
    };
    match link.split_once(':') {
        Some((scheme, rest)) if is_scheme(scheme) => (scheme.to_ascii_lowercase(), rest),
        _ => (String::new(), link),
    }
}

/// Reads any link but `torrs://`.
pub async fn parse(link: &str) -> Result<Spec, LinkError> {
    let (scheme, rest) = split_scheme(link);
    match scheme.as_str() {
        "magnet" => Ok(parse_magnet(link)?),
        "" => {
            let path = rest.split(['?', '#']).next().unwrap_or_default();
            Ok(parse_magnet(&format!("magnet:?xt=urn:btih:{}", percent_decode_str(path).decode_utf8_lossy()))?)
        }
        "http" | "https" => match http_client::fetch(link, USER_AGENT, TIMEOUT, MAX_TORRENT).await {
            Ok(data) => Ok(Spec::from_torrent(&data)?),
            Err(FetchError::Elsewhere(link)) if link.starts_with("magnet:") => Ok(parse_magnet(&link)?),
            Err(err) => Err(err.into()),
        },
        "file" => {
            // file:///path and file://host/path; the host does not matter
            let path = rest.strip_prefix("//").map_or(rest, |rest| rest.find('/').map_or("", |start| &rest[start..]));
            let path = percent_decode_str(path.split(['?', '#']).next().unwrap_or_default()).decode_utf8_lossy().into_owned();
            let path = if cfg!(windows) { path.trim_start_matches('/').to_owned() } else { path };
            Ok(Spec::from_torrent(&tokio::fs::read(path).await?)?)
        }
        _ => Err(LinkError::Scheme(scheme, link.to_owned())),
    }
}

/// Whether anybody may use this link in a server with accounts: only if it makes the server load
/// nothing from the web or the disk.
pub fn is_harmless(link: &str) -> bool {
    matches!(split_scheme(link).0.as_str(), "magnet" | "torrs" | "")
}

/// A token without its scheme is recognised too, unless it could be a hash.
pub fn is_token(link: &str) -> bool {
    link.starts_with(torrshash::SCHEME) || (link.len() > 45 && torrshash::is_base62(link))
}

/// Reads a `torrs://` link, which has details besides the torrent. Web pages up to 1.0.8 have written
/// just the hash after the scheme for torrents that did not run, when they saved the library to a file.
pub fn parse_token(link: &str) -> io::Result<(Spec, Details)> {
    let text = link.strip_prefix(torrshash::SCHEME).unwrap_or(link);
    let token = match TorrsHash::unpack(text) {
        Ok(token) => token,
        Err(err) => {
            let hash = parse_hash(text).ok().filter(|_| text.len() == 40).ok_or(err)?;
            return Ok((Spec { hash, info: None, trackers: Vec::new(), name: String::new() }, Details::default()));
        }
    };
    let trackers = if token.trackers.is_empty() { Vec::new() } else { vec![token.trackers] };
    let spec = Spec { hash: token.hash, info: None, trackers, name: token.title.clone() };
    Ok((spec, Details { title: token.title, category: token.category, poster: token.poster, data: String::new() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn links_are_told_apart() {
        const HASH: &str = "18b51b5fb4c93a24861820fefc1d6b274fa849b9";
        for link in [HASH.to_owned(), format!("magnet:?xt=urn:btih:{HASH}"), format!("MAGNET:?xt=urn:btih:{HASH}&dn=x"), format!("{HASH}?a=b")] {
            assert_eq!(parse(&link).await.unwrap().hash.to_string(), HASH, "{link}");
        }
        assert_eq!(parse("ftp://x").await.unwrap_err().to_string(), "unknown scheme \"ftp\": ftp://x");
        assert!(parse("zz").await.is_err());
        assert!(parse("file:///no/such/file.torrent").await.is_err());
        assert!(is_harmless(HASH) && is_harmless("magnet:?x") && !is_harmless("http://host/x") && !is_harmless("file:///etc/passwd"));
        assert_eq!(parse_token(&format!("torrs://{HASH}")).unwrap().0.hash.to_string(), HASH);
        assert!(parse_token("torrs://zz").is_err() && parse_token(&format!("torrs://{HASH}0")).is_err());
        assert!(is_token("torrs://x") && !is_token(HASH) && is_token(&"a".repeat(46)));
    }

    #[tokio::test]
    async fn torrent_files_are_read_from_disk() {
        use crate::engine::metainfo::tests::info;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a b.torrent");
        std::fs::write(&path, [b"d4:info", &info("n", 4, &[("a", 4)], &[1; 4])[..], b"e"].concat()).unwrap();
        let path = path.to_str().unwrap().replace(' ', "%20").replace('\\', "/");
        let link = format!("file://{}{path}", if cfg!(windows) { "/" } else { "" });
        assert_eq!(parse(&link).await.unwrap().name, "n");
    }
}
