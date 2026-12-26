//! Torznab, the search protocol of Jackett and Prowlarr.

use super::{TorrentDetails, format_size, magnet_hash};
use crate::config::TorznabConfig;
use crate::config::records::query_escape;
use crate::http_client::{self, FetchError};
use chrono::{DateTime, FixedOffset, Local};
use futures_util::future::join_all;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde::Serialize;
use std::time::Duration;
use utoipa::ToSchema;

/// Jackett itself waits long for slow trackers.
const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ANSWER: usize = 32 << 20;
const MOVIES_AND_TV: &str = "5000,2000";

#[derive(Debug, thiserror::Error)]
pub enum TorznabError {
    #[error("status: {0}")]
    Status(reqwest::StatusCode),
    #[error("{0}")]
    Fetch(FetchError),
    #[error("invalid xml response: {0}")]
    Xml(String),
    #[error("api error: {0}")]
    Api(String),
    #[error("unexpected xml root: {0}")]
    Root(String),
}

impl From<FetchError> for TorznabError {
    fn from(err: FetchError) -> Self {
        match err {
            FetchError::Status(status) => Self::Status(status),
            err => Self::Fetch(err),
        }
    }
}

impl From<quick_xml::Error> for TorznabError {
    fn from(err: quick_xml::Error) -> Self {
        Self::Xml(err.to_string())
    }
}

/// The address of the API of a host, which may be given with or without `http://` and `/api`.
fn api_url(host: &str, key: &str, parameters: &[(&str, &str)]) -> String {
    let host = host.trim();
    let scheme = if host.starts_with("http://") || host.starts_with("https://") { "" } else { "http://" };
    let host = host.trim_end_matches('/');
    let host = host.strip_suffix("/api").unwrap_or(host).trim_end_matches('/');
    let mut pairs = [&[("apikey", key)], parameters].concat();
    pairs.sort_unstable();
    let query: Vec<String> = pairs.iter().map(|(name, value)| format!("{name}={}", query_escape(value))).collect();
    format!("{scheme}{host}/api?{}", query.join("&"))
}

async fn ask(url: &str) -> Result<String, TorznabError> {
    let agent = format!("TorrServer-Torznab/{}", crate::VERSION);
    let answer = http_client::fetch(url, &agent, TIMEOUT, MAX_ANSWER).await?;
    String::from_utf8(answer).map_err(|_| TorznabError::Xml("not in UTF-8".to_owned()))
}

/// What a search may ask for besides the words.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options<'a> {
    /// Only the indexer with this number
    pub index: Option<usize>,
    /// Instead of the categories from the settings; an empty text means all
    pub categories: Option<&'a str>,
    /// Used only if one indexer is asked
    pub offset: usize,
    /// 0 - as many as the indexer likes to send
    pub limit: usize,
}

/// Asks all indexers at once, or only the one with the given number. The order of the answers is
/// that of the indexers.
pub async fn search(indexers: &[TorznabConfig], query: &str, options: Options<'_>) -> Vec<TorrentDetails> {
    let (chosen, offset) = match options.index.and_then(|index| indexers.get(index)) {
        Some(indexer) => (std::slice::from_ref(indexer), options.offset),
        None => (indexers, 0),
    };
    let usable = chosen.iter().filter(|indexer| !indexer.host.is_empty() && !indexer.key.is_empty());
    let answers = usable.map(async |indexer| {
        let found = search_one(indexer, query, Options { offset, ..options }).await;
        found.inspect_err(|err| tracing::error!("Torznab {}: {err}", indexer.host)).unwrap_or_default()
    });
    join_all(answers).await.concat()
}

async fn search_one(indexer: &TorznabConfig, query: &str, options: Options<'_>) -> Result<Vec<TorrentDetails>, TorznabError> {
    let categories = options.categories.unwrap_or(match &*indexer.cat_type {
        "all" => "",
        "manual" => &indexer.categories,
        _ => MOVIES_AND_TV,
    });
    let (offset, limit) = (options.offset.to_string(), options.limit.to_string());
    let more = [("cat", categories.trim()), ("offset", &*offset), ("limit", &*limit)];
    let more = more.into_iter().filter(|(_, value)| !matches!(*value, "" | "0"));
    let parameters: Vec<_> = [("t", "search"), ("q", query)].into_iter().chain(more).collect();
    let mut found = read_items(&ask(&api_url(&indexer.host, &indexer.key, &parameters)).await?)?;
    // the answers of several indexers are mixed, so each needs a name
    for details in found.iter_mut().filter(|details| details.tracker.is_empty()) {
        details.tracker = if indexer.name.trim().is_empty() { host_name(&indexer.host) } else { indexer.name.clone() };
    }
    Ok(found)
}

fn host_name(host: &str) -> String {
    let host = host.trim();
    let host = host.split_once("://").map_or(host, |(_, rest)| rest);
    host.split('/').next().unwrap_or_default().to_owned()
}

/// Checks an indexer.
pub async fn test(host: &str, key: &str) -> Result<(), TorznabError> {
    capabilities(host, key).await.map(drop)
}

/// What an indexer can do.
#[derive(Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Capabilities {
    pub limits: Limits,
    pub categories: Option<Vec<Category>>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Limits {
    max: i64,
    default: i64,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Category {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(no_recursion)]
    subcategories: Vec<Category>,
}

pub async fn capabilities(host: &str, key: &str) -> Result<Capabilities, TorznabError> {
    read_capabilities(&ask(&api_url(host, key, &[("t", "caps")])).await?)
}

fn read_capabilities(xml: &str) -> Result<Capabilities, TorznabError> {
    let mut reader = Reader::from_str(xml);
    let mut found = Capabilities::default();
    let mut path = Vec::<String>::new();
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                let name = local_name(tag);
                check_root(path.is_empty().then_some(&name), "caps", tag)?;
                let number = |name| attribute(tag, name).and_then(|value| value.trim().parse().ok()).unwrap_or(0);
                let category = || {
                    let [id, name] = ["id", "name"].map(|name| attribute(tag, name).unwrap_or_default());
                    Category { id, name, subcategories: Vec::new() }
                };
                match (path.get(1).map(String::as_str), &*name) {
                    (None, "limits") => found.limits = Limits { max: number("max"), default: number("default") },
                    (Some("categories"), "category") if path.len() == 2 => found.categories.get_or_insert_default().push(category()),
                    (Some("categories"), "subcat") if path.len() == 3 => {
                        found.categories.iter_mut().flat_map(|all| all.last_mut()).for_each(|last| last.subcategories.push(category()));
                    }
                    _ => {}
                }
                if matches!(event, Event::Start(_)) {
                    path.push(name);
                } else if path.is_empty() {
                    return Ok(found);
                }
            }
            Event::End(_) => {
                path.pop();
                if path.is_empty() {
                    return Ok(found);
                }
            }
            Event::Eof => return Err(TorznabError::Xml("EOF".to_owned())),
            _ => {}
        }
    }
}

/// Finds out why there is something else than what was asked for.
fn check_root(root: Option<&String>, expected: &str, tag: &BytesStart<'_>) -> Result<(), TorznabError> {
    match root.map(String::as_str) {
        Some("error") => {
            let description = attribute(tag, "description").filter(|text| !text.is_empty());
            Err(TorznabError::Api(description.or_else(|| attribute(tag, "code")).unwrap_or_default()))
        }
        Some(root) if root != expected => Err(TorznabError::Root(root.to_owned())),
        _ => Ok(()),
    }
}

fn local_name(tag: &BytesStart<'_>) -> String {
    tag.local_name().as_ref().to_owned()
}

fn attribute(tag: &BytesStart<'_>, name: &str) -> Option<String> {
    let attribute = tag.attributes().flatten().find(|attribute| attribute.key.local_name().as_ref() == name)?;
    Some(match attribute.normalized_value(XmlVersion::Implicit1_0) {
        Ok(value) => value.into_owned(),
        Err(_) => attribute.value.into_owned(),
    })
}

/// What an `<item>` has.
#[derive(Default)]
struct Item {
    title: String,
    link: String,
    date: String,
    size: String,
    jackett: String,
    prowlarr: String,
    /// Address and size
    enclosure: Option<(String, i64)>,
    attributes: Vec<(String, String)>,
}

impl Item {
    fn field(&mut self, tag: &str) -> Option<&mut String> {
        Some(match tag {
            "title" => &mut self.title,
            "link" => &mut self.link,
            "pubDate" => &mut self.date,
            "size" => &mut self.size,
            "jackettindexer" => &mut self.jackett,
            "prowlarrindexer" => &mut self.prowlarr,
            _ => return None,
        })
    }

    fn open(&mut self, tag: &BytesStart<'_>) {
        let get = |name| attribute(tag, name).unwrap_or_default();
        match &*local_name(tag) {
            "enclosure" if self.enclosure.is_none() => {
                self.enclosure = Some((get("url"), get("length").trim().parse().unwrap_or(0)));
            }
            "attr" => self.attributes.push((get("name"), get("value"))),
            // the last one counts
            tag => self.field(tag).into_iter().for_each(String::clear),
        }
    }

    fn details(self) -> TorrentDetails {
        let attribute = |name: &str| self.attributes.iter().rfind(|(other, _)| other.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str());
        let number = |name| attribute(name).map(|value| value.parse().unwrap_or(0));
        let (link, size) = self.enclosure.unwrap_or_else(|| (self.link, self.size.trim().parse().unwrap_or(0)));
        let magnet = attribute("magneturl").filter(|magnet| !magnet.is_empty());
        let magnet = magnet.or_else(|| Some(&*link).filter(|link| link.starts_with("magnet:"))).unwrap_or_default().to_owned();
        TorrentDetails {
            name: self.title.clone(),
            title: self.title,
            size: format_size(size),
            create_date: parse_date(&self.date),
            tracker: if self.jackett.is_empty() { self.prowlarr } else { self.jackett },
            // `peers` includes the seeders
            peer: number("leechers").or_else(|| number("peers")).unwrap_or(0),
            seed: number("seeders").unwrap_or(0),
            hash: attribute("infohash").map(str::to_owned).or_else(|| magnet_hash(&magnet)).unwrap_or_default(),
            magnet,
            link,
            ..TorrentDetails::default()
        }
    }
}

fn read_items(xml: &str) -> Result<Vec<TorrentDetails>, TorznabError> {
    let mut reader = Reader::from_str(xml);
    let (mut found, mut item, mut path) = (Vec::new(), None::<Item>, Vec::<String>::new());
    // `rss/channel/item` and what is right inside
    const ITEM: usize = 3;
    loop {
        match reader.read_event()? {
            Event::Start(tag) => {
                check_root(path.is_empty().then(|| local_name(&tag)).as_ref(), "rss", &tag)?;
                path.push(local_name(&tag));
                match (path.len(), &mut item) {
                    (ITEM, _) if path[1] == "channel" && path[2] == "item" => item = Some(Item::default()),
                    (depth, Some(item)) if depth == ITEM + 1 => item.open(&tag),
                    _ => {}
                }
            }
            Event::Empty(tag) => {
                check_root(path.is_empty().then(|| local_name(&tag)).as_ref(), "rss", &tag)?;
                if let (ITEM, Some(item)) = (path.len(), &mut item) {
                    item.open(&tag);
                }
            }
            Event::End(_) => {
                path.pop();
                if path.len() < ITEM {
                    found.extend(item.take().map(Item::details));
                }
            }
            Event::Eof if path.is_empty() => return Ok(found),
            Event::Eof => return Err(TorznabError::Xml("unexpected EOF".to_owned())),
            event => {
                let text = match event {
                    Event::Text(text) => text.xml10_content().into_owned(),
                    Event::CData(text) => text.xml10_content().into_owned(),
                    Event::GeneralRef(name) => entity(&name),
                    _ => continue,
                };
                if let (depth, Some(item)) = (path.len(), &mut item)
                    && depth == ITEM + 1
                    && let Some(field) = item.field(&path[ITEM])
                {
                    *field += &text;
                }
            }
        }
    }
}

/// `amp` or `#38`; an unknown one stays as it is.
fn entity(name: &str) -> String {
    let reference = format!("&{name};");
    quick_xml::escape::unescape(&reference).map_or_else(|_| reference.clone(), |text| text.into_owned())
}

/// Dates of RSS; now if it is not one. The day of the week may be wrong.
fn parse_date(text: &str) -> DateTime<FixedOffset> {
    let date = text.split_once(',').map_or(text, |(_, date)| date).trim();
    DateTime::parse_from_rfc2822(date).unwrap_or_else(|_| Local::now().fixed_offset())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_completed() {
        for host in ["h:9117/x", " http://h:9117/x/ ", "h:9117/x/api", "http://h:9117/x/api//"] {
            assert_eq!(api_url(host, "k&y", &[("t", "search"), ("q", "a б")]), "http://h:9117/x/api?apikey=k%26y&q=a+%D0%B1&t=search");
        }
        assert_eq!(api_url("https://h", "k", &[]), "https://h/api?apikey=k");
    }

    #[test]
    fn items_are_read() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <rss xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel><title>Jackett</title><item>
              <title>old</title><title>Tom &amp; <![CDATA[<Jerry>]]> &#1058;</title><link>http://h/dl</link><size>1500000000</size>
              <pubDate>Mon, 03 Jan 2024 10:00:00 +0300</pubDate><jackettindexer id="x">Rutracker</jackettindexer>
              <image><title>not this</title></image>
              <torznab:attr name="seeders" value="12"/><torznab:attr name="peers" value="x"></torznab:attr>
              <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:ABC&amp;dn=x"/>
            </item><item><title>Second</title><enclosure url="magnet:?dn=y&amp;xt=urn:btih:DEF" length="10"/><prowlarrindexer>P</prowlarrindexer></item>
            </channel></rss>"#;
        let items = read_items(xml).unwrap();
        let want = TorrentDetails {
            title: "Tom & <Jerry> Т".into(),
            name: "Tom & <Jerry> Т".into(),
            size: "1.4 GiB".into(),
            create_date: DateTime::parse_from_rfc3339("2024-01-03T10:00:00+03:00").unwrap(),
            tracker: "Rutracker".into(),
            link: "http://h/dl".into(),
            seed: 12,
            magnet: "magnet:?xt=urn:btih:ABC&dn=x".into(),
            hash: "ABC".into(),
            ..Default::default()
        };
        assert_eq!(items[0], want);
        assert_eq!((&*items[1].hash, &*items[1].size, &*items[1].tracker), ("DEF", "10 B", "P"));
        assert_eq!(items[1].magnet, items[1].link);
        assert_eq!(items.len(), 2);
        let refused = r#"<error code="100" description="Invalid API Key"/>"#;
        assert_eq!(read_items(refused).unwrap_err().to_string(), "api error: Invalid API Key");
        for broken in ["<rss><channel>", "<rss></channel>"] {
            assert!(read_items(broken).is_err(), "{broken}");
        }
    }
    #[test]
    fn capabilities_are_read() {
        let xml = r#"<?xml version="1.0"?><caps><server title="Jackett"/><limits default="50" max="100"/><searching><search available="yes"/></searching>
            <categories><category id="2000" name="Movies"><subcat id="2030" name="Movies/SD"/><subcat id="2040" name="HD &amp; more"></subcat></category>
            <category id="5000" name="TV"/></categories><tags><category id="1" name="x"/></tags></caps>"#;
        let json = serde_json::to_value(read_capabilities(xml).unwrap()).unwrap();
        let sub = serde_json::json!([{"id": "2030", "name": "Movies/SD"}, {"id": "2040", "name": "HD & more"}]);
        let categories = serde_json::json!([{"id": "2000", "name": "Movies", "subcategories": sub}, {"id": "5000", "name": "TV"}]);
        assert_eq!(json, serde_json::json!({"limits": {"max": 100, "default": 50}, "categories": categories}));
        assert_eq!(read_capabilities("<caps/>").unwrap(), Capabilities::default());
        for (xml, error) in [("<rss/>", "unexpected xml root: rss"), ("<error code='5'/>", "api error: 5"), ("<caps>", "invalid xml response: EOF")] {
            assert_eq!(read_capabilities(xml).unwrap_err().to_string(), error);
        }
    }
}
