//! JacRed, a server that has collected the torrents of many trackers.

use super::{TorrentDetails, format_size, magnet_hash};
use crate::config::BtSets;
use crate::config::records::query_escape;
use crate::http_client::{self, FetchError};
use chrono::{DateTime, FixedOffset, Local, NaiveDateTime};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ANSWER: usize = 32 << 20;
const PATH: &str = "/api/v1.0/torrents";

#[derive(Debug, thiserror::Error)]
pub enum JacRedError {
    #[error("empty host")]
    NoHost,
    #[error("invalid host: {0}")]
    WrongHost(String),
    #[error("{0}")]
    Fetch(#[from] FetchError),
    #[error("unexpected response (not a JacRed search endpoint)")]
    NotJacRed,
}

/// The address of a search. The host may be given with or without `http://` and the path.
fn search_url(host: &str, key: &str, query: &str) -> Result<String, JacRedError> {
    let host = host.trim();
    if host.is_empty() {
        return Err(JacRedError::NoHost);
    }
    let scheme = if host.starts_with("http://") || host.starts_with("https://") { "" } else { "http://" };
    let wrong = || JacRedError::WrongHost(format!("{scheme}{host}"));
    let mut url = reqwest::Url::parse(&format!("{scheme}{host}")).map_err(|_| wrong())?;
    if !url.has_host() {
        return Err(wrong());
    }
    let path = url.path().trim_end_matches('/');
    let is_complete = path.to_ascii_lowercase().ends_with(PATH);
    let path = if is_complete { path.to_owned() } else { format!("{path}{PATH}") };
    url.set_path(&path);
    url.set_fragment(None);
    let key = if key.trim().is_empty() { String::new() } else { format!("apikey={}&", query_escape(key)) };
    url.set_query(Some(&format!("{key}search={}", query_escape(query))));
    Ok(url.into())
}

async fn ask(host: &str, key: &str, query: &str) -> Result<Vec<Value>, JacRedError> {
    let agent = format!("TorrServer-JacRed/{}", crate::VERSION);
    let answer = http_client::fetch(&search_url(host, key, query)?, &agent, TIMEOUT, MAX_ANSWER).await?;
    serde_json::from_slice(&answer).map_err(|_| JacRedError::NotJacRed)
}

/// Asks the server from the settings, if it is switched on.
pub async fn search(sets: &BtSets, query: &str) -> Vec<TorrentDetails> {
    let query = query.trim();
    if !sets.enable_jacred_search || sets.jacred_url.trim().is_empty() || query.is_empty() {
        return Vec::new();
    }
    match ask(&sets.jacred_url, &sets.jacred_key, query).await {
        Ok(items) => items.into_iter().filter_map(details).collect(),
        Err(err) => {
            tracing::error!("JacRed: {err}");
            Vec::new()
        }
    }
}

/// Checks a server.
pub async fn test(host: &str, key: &str) -> Result<(), JacRedError> {
    ask(host, key, "test").await.map(drop)
}

/// What a torrent has. Numbers can also come as text.
#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[derive(Default)]
struct Item {
    tracker: Option<String>,
    url: Option<String>,
    title: Option<String>,
    size: Value,
    size_name: Option<String>,
    create_time: Option<String>,
    sid: Value,
    pir: Value,
    magnet: Option<String>,
    name: Option<String>,
    #[serde(rename = "originalname")]
    original_name: Option<String>,
    /// The year, spelled as JacRed does
    relased: Value,
}

/// `None` if there is nothing to download.
fn details(item: Value) -> Option<TorrentDetails> {
    let item: Item = serde_json::from_value(item).ok()?;
    let trimmed = |text: &Option<String>| text.as_deref().unwrap_or_default().trim().to_owned();
    let magnet = trimmed(&item.magnet);
    if magnet.is_empty() {
        return None;
    }
    let (name, original) = (trimmed(&item.name), trimmed(&item.original_name));
    let title = [trimmed(&item.title), name.clone(), original.clone()].into_iter().find(|text| !text.is_empty()).unwrap_or_default();
    let mut names = vec![name.clone(), original];
    names.retain(|name| !name.is_empty());
    names.dedup_by_key(|name| name.to_lowercase());
    let size = match trimmed(&item.size_name) {
        size if size.is_empty() && number(&item.size) > 0 => format_size(number(&item.size)),
        size => size,
    };
    Some(TorrentDetails {
        name: if name.is_empty() { title.clone() } else { name },
        title,
        names: (!names.is_empty()).then_some(names),
        size,
        create_date: parse_time(&trimmed(&item.create_time)),
        tracker: item.tracker.unwrap_or_default(),
        link: item.url.unwrap_or_default(),
        year: number(&item.relased),
        seed: number(&item.sid),
        peer: number(&item.pir),
        hash: magnet_hash(&magnet).unwrap_or_default().to_lowercase(),
        magnet,
        ..TorrentDetails::default()
    })
}

fn number(value: &Value) -> i64 {
    let number = match value {
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        value => value.as_f64().unwrap_or(0.0),
    };
    number as i64
}

/// Now if it is not a time.
fn parse_time(text: &str) -> DateTime<FixedOffset> {
    let without_zone = |format| NaiveDateTime::parse_from_str(text, format).map(|time| time.and_utc().fixed_offset());
    DateTime::parse_from_rfc3339(text)
        .or_else(|_| without_zone("%Y-%m-%d %H:%M:%S%.f"))
        .or_else(|_| without_zone("%Y-%m-%dT%H:%M:%S%.f"))
        .unwrap_or_else(|_| Local::now().fixed_offset())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hosts_are_completed() {
        for host in ["h:9117", " http://h:9117/ ", "http://h:9117/api/v1.0/torrents/", "h:9117/api/v1.0/torrents?x=1#y"] {
            assert_eq!(search_url(host, "", "a б").unwrap(), "http://h:9117/api/v1.0/torrents?search=a+%D0%B1", "{host}");
        }
        assert_eq!(search_url("https://h/x", "k&", "q").unwrap(), "https://h/x/api/v1.0/torrents?apikey=k%26&search=q");
        for (host, error) in [(" ", "empty host"), ("http://", "invalid host: http://"), ("http://a b", "invalid host: http://a b")] {
            assert_eq!(search_url(host, "", "").unwrap_err().to_string(), error);
        }
    }

    #[test]
    fn torrents_are_read() {
        let item = json!({
            "tracker": "rutor", "url": "http://t/1", "title": " Film (2020) ", "size": "1500000000", "createTime": "2024-01-02 03:04:05",
            "sid": 7, "pir": "3", "magnet": "magnet:?xt=urn:btih:ABC&dn=x", "name": "Фильм", "originalname": "Film", "relased": 2020.0,
            "types": "movie", "quality": null,
        });
        let want = TorrentDetails {
            title: "Film (2020)".into(),
            name: "Фильм".into(),
            names: Some(vec!["Фильм".into(), "Film".into()]),
            size: "1.4 GiB".into(),
            create_date: DateTime::parse_from_rfc3339("2024-01-02T03:04:05+00:00").unwrap(),
            tracker: "rutor".into(),
            link: "http://t/1".into(),
            year: 2020,
            seed: 7,
            peer: 3,
            magnet: "magnet:?xt=urn:btih:ABC&dn=x".into(),
            hash: "abc".into(),
            ..Default::default()
        };
        assert_eq!(details(item).unwrap(), want);
        let bare = details(json!({"magnet": "magnet:?xt=urn:btih:D", "originalname": "O", "sizeName": "2 GB", "size": 5, "name": null})).unwrap();
        assert_eq!((&*bare.title, &*bare.name, &*bare.size, bare.names), ("O", "O", "2 GB", Some(vec!["O".to_owned()])));
        assert_eq!(details(json!({"title": "no magnet"})), None);
        assert_eq!(details(json!(5)), None);
    }
}
