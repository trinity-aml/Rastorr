//! The torrents as a tree of folders and films: categories, torrents, files.
//!
//! Objects are known by their escaped paths: `/TR/<category>`, `/<hash>`, `/<hash>/LD` for a
//! torrent that must be loaded first, `/<hash>/<file>`.

use super::device::link;
use crate::app::App;
use crate::engine::metainfo::parse_hash;
use crate::engine::names;
use crate::library::Found;
use crate::library::status::TorrentStatus;
use crate::web::api::playlist::path_escape;
use crate::web::query::unescape;
use crate::xml::escape;
use chrono::{DateTime, Local};
use std::collections::BTreeMap;
use std::time::Duration;

/// How long a TV waits for the files of a torrent
const LOADING: Duration = Duration::from_secs(60);

const FOLDER: &str = "object.container.storageFolder";
const TORRENTS: &str = "%2FTR";

/// Known categories come first, in this order
const CATEGORIES: [(&str, &str); 5] =
    [("movie", "Movies"), ("tv", "TV Shows"), ("music", "Music"), ("other", "Other"), (UNCATEGORIZED, "Uncategorized")];
const UNCATEGORIZED: &str = "uncategorized";

/// What a list for a player consists of.
#[derive(Debug, Default)]
pub struct Object {
    id: String,
    parent: String,
    title: String,
    class: String,
    icon: String,
    /// Unix time, or now
    time: Option<i64>,
    is_searchable: bool,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    Folder { children: usize },
    File { protocol: String, size: u64, url: String },
}

impl Default for Kind {
    fn default() -> Self {
        Self::Folder { children: 1 }
    }
}

impl Object {
    pub fn write(&self, out: &mut String) {
        let (tag, more) = match &self.kind {
            Kind::Folder { children } => ("container", format!(" childCount=\"{children}\"")),
            Kind::File { .. } => ("item", String::new()),
        };
        let time = self.time.and_then(|time| DateTime::from_timestamp(time, 0)).map_or_else(Local::now, |time| time.with_timezone(&Local));
        let optional = |tag: &str, text: &str| if text.is_empty() { String::new() } else { format!("<{tag}>{}</{tag}>", escape(text)) };
        *out += &format!(
            "<{tag} id=\"{}\" parentID=\"{}\" restricted=\"1\" searchable=\"{}\"{more}><dc:title>{}</dc:title><upnp:class>{}</upnp:class>{}\
             <dc:date>{}</dc:date>{}",
            escape(&self.id),
            escape(&self.parent),
            u8::from(self.is_searchable),
            escape(&self.title),
            self.class,
            optional("upnp:icon", &self.icon),
            time.format("%Y-%m-%d"),
            optional("upnp:albumArtURI", &self.icon),
        );
        if let Kind::File { protocol, size, url } = &self.kind {
            let size = if *size == 0 { String::new() } else { format!(" size=\"{size}\"") };
            *out += &format!("<res protocolInfo=\"{}\"{size}>{}</res>", escape(protocol), escape(url));
        }
        *out += &format!("</{tag}>");
    }
}

fn folder(id: impl Into<String>, parent: impl Into<String>, title: impl Into<String>, children: usize) -> Object {
    Object { id: id.into(), parent: parent.into(), title: title.into(), class: FOLDER.to_owned(), kind: Kind::Folder { children }, ..Object::default() }
}

/// The path that an identifier stands for, without `.` and `..`.
pub fn path_of(id: &str) -> Result<String, String> {
    let path = unescape(id).ok_or_else(|| format!("invalid URL escape in {id:?}"))?;
    let path = if path == "0" { "/" } else { &path };
    let is_absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => drop(parts.pop()),
            ".." if is_absolute => {}
            part => parts.push(part),
        }
    }
    let path = parts.join("/");
    if is_absolute { Ok(format!("/{path}")) } else { Err(format!("bad ObjectID {}", if path.is_empty() { "." } else { &path })) }
}

fn last_name(path: &str) -> &str {
    path.rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or("/")
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(parent, _)| parent).filter(|parent| !parent.is_empty()).unwrap_or("/")
}

fn is_hash(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn category_of(name: &str) -> String {
    let name = name.to_lowercase();
    let name = name.trim();
    if name.is_empty() { UNCATEGORIZED } else { name }.to_owned()
}

fn category_title(category: &str) -> &str {
    CATEGORIES.iter().find(|(name, _)| *name == category).map_or(category, |(_, title)| title)
}

/// The category in `/TR/<category>`.
fn category_in(path: &str) -> Option<String> {
    let name = path.strip_prefix("/TR/")?;
    Some(category_of(&unescape(&name.replace('+', "%2B")).unwrap_or_else(|| name.to_owned())))
}

async fn torrents_of(app: &App, category: &str) -> Vec<Found> {
    app.library.list().await.into_iter().filter(|found| category_of(&found.details().category) == category).collect()
}

async fn find(app: &App, path: &str) -> Option<Found> {
    app.library.list().await.into_iter().find(|found| path.contains(&found.hash().to_string()))
}

/// What a folder contains. Unknown folders are empty.
pub async fn children(app: &App, path: &str, host: &str) -> Vec<Object> {
    if path == "/" {
        return vec![folder(TORRENTS, "0", "Torrents", app.library.list().await.len())];
    }
    if path == "/TR" {
        return categories(app).await;
    }
    if let Some(category) = category_in(path) {
        return torrents(app, &category).await;
    }
    if is_hash(last_name(path)) {
        let Some(found) = find(app, path).await else { return Vec::new() };
        if found.status().file_stats.is_empty() {
            let id = format!("%2F{}", found.hash());
            return vec![folder(format!("{id}%2FLD"), id, "Load Torrent", 1)];
        }
        return files(app, last_name(path), host).await;
    }
    if last_name(path) == "LD" {
        return files(app, last_name(parent_of(path)), host).await;
    }
    Vec::new()
}

async fn categories(app: &App) -> Vec<Object> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for found in app.library.list().await {
        *counts.entry(category_of(&found.details().category)).or_default() += 1;
    }
    if counts.is_empty() {
        return vec![folder("%2FNT", TORRENTS, "No Torrents", 0)];
    }
    let known: Vec<_> = CATEGORIES.iter().filter_map(|(name, _)| counts.remove_entry(*name)).collect();
    let categories = known.into_iter().chain(counts);
    categories.map(|(name, count)| folder(path_escape(&format!("/TR/{name}")), TORRENTS, category_title(&name), count)).collect()
}

async fn torrents(app: &App, category: &str) -> Vec<Object> {
    let parent = path_escape(&format!("/TR/{category}"));
    let mut found = torrents_of(app, category).await;
    if found.is_empty() {
        return vec![folder("%2FNT", parent, "Empty", 0)];
    }
    found.sort_by_cached_key(|found| found.details().title);
    let object = |found: &Found| {
        let details = found.details();
        let object = folder(format!("%2F{}", found.hash()), parent.clone(), details.title.replace('/', "|"), 1);
        Object { icon: details.poster, time: Some(found.timestamp()), ..object }
    };
    found.iter().map(object).collect()
}

/// The films, music and pictures of a torrent, which is loaded for that.
async fn files(app: &App, hash: &str, host: &str) -> Vec<Object> {
    let Some(status) = load(app, hash).await else {
        tracing::warn!("DLNA: no files of torrent {hash}");
        return Vec::new();
    };
    let parent = format!("%2F{}", status.hash);
    let start = format!("{}/", last_name(&status.name));
    let object = |file: &crate::library::status::FileStat| {
        let mime = names::stream_type(&file.path)?;
        let class = format!("object.item.{}Item", mime.split('/').next()?);
        let kind = Kind::File {
            protocol: format!("http-get:*:{mime}:DLNA.ORG_OP=11;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000"),
            size: file.length,
            url: link(app, host, &format!("play/{}/{}", status.hash, file.id)),
        };
        let title = file.path.strip_prefix(&start).unwrap_or(&file.path).to_owned();
        Some(Object { id: format!("{parent}%2F{}", path_escape(&file.path)), parent: parent.clone(), title, class, kind, ..Object::default() })
    };
    status.file_stats.iter().filter_map(object).collect()
}

async fn load(app: &App, hash: &str) -> Option<TorrentStatus> {
    let hash = is_hash(hash).then(|| parse_hash(hash).ok()).flatten()?;
    let found = app.library.get(hash).await?;
    let entry = app.library.load(found).await?;
    let is_ready = tokio::time::timeout(LOADING, entry.ready()).await;
    is_ready.unwrap_or(false).then(|| entry.status())
}

/// One object without what is in it.
pub async fn describe(app: &App, path: &str) -> Option<Object> {
    let searchable = |object: Object| Some(Object { is_searchable: true, ..object });
    if path == "/" {
        return searchable(folder("0", "-1", "TorrServer", 1));
    }
    if let Some(category) = category_in(path) {
        return searchable(folder(path_escape(path), TORRENTS, category_title(&category), torrents_of(app, &category).await.len()));
    }
    let name = last_name(path);
    if name == "TR" {
        return searchable(folder(TORRENTS, "0", "Torrents", app.library.list().await.len()));
    }
    let object = |id: String, parent: String, title: &str| Object { id, parent, title: title.to_owned(), ..Object::default() };
    if is_hash(name) {
        let found = find(app, path).await?;
        let object = object(format!("%2F{}", found.hash()), TORRENTS.to_owned(), &found.details().title);
        return Some(Object { time: Some(found.timestamp()), ..object });
    }
    let title = if name == "LD" { "Load Torrents" } else { name };
    searchable(object(path_escape(path), path_escape(parent_of(path)), title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_paths() {
        for (id, path) in [("0", "/"), ("%2FTR%2Fa%20b", "/TR/a b"), ("/a/../b/./", "/b"), ("/..", "/"), ("%2Fx+y", "/x y")] {
            assert_eq!(path_of(id).as_deref(), Ok(path), "{id}");
        }
        for (id, error) in [("", "bad ObjectID ."), ("..", "bad ObjectID .."), ("a/../../b", "bad ObjectID ../b"), ("64", "bad ObjectID 64")] {
            assert_eq!(path_of(id).unwrap_err(), error);
        }
        assert!(path_of("%zz").is_err());
        assert_eq!((last_name("/"), last_name("/a/b"), parent_of("/a"), parent_of("/a/b"), parent_of("/")), ("/", "b", "/", "/a", "/"));
    }

    #[test]
    fn categories_are_named() {
        assert_eq!((category_of(" TV "), category_of("  "), category_of("Кино")), ("tv".into(), UNCATEGORIZED.into(), "кино".into()));
        assert_eq!((category_title("tv"), category_title("кино")), ("TV Shows", "кино"));
        assert_eq!((category_in("/TR/100% A+B"), category_in("/TR/a%20b"), category_in("/TR")), (Some("100% a+b".into()), Some("a b".into()), None));
    }
}
