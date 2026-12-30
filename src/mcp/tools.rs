//! What the tools do. The descriptions for clients are in `tools.json`.

use super::episode::{self, Episode, NextUnwatched, Snapshot, Wanted};
use crate::app::App;
use crate::config::InfoHash;
use crate::config::records::{Viewed, query_escape};
use crate::engine::metainfo::parse_hash;
use crate::engine::names::{base, media_type};
use crate::engine::torrshash;
use crate::library::status::{FileStat, TorrentStatus, saved_files};
use crate::library::{Details, Found, link};
use crate::search::{Sources, TorrentDetails, torznab};
use crate::web::api::blocking;
use crate::web::api::playlist::path_escape;
use crate::web::api::torrents::{link_title, set_title};
use futures_util::StreamExt;
use futures_util::stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const MAX_FOUND: usize = 50;
/// How many saved torrents without a file list are asked for it at once
const LOADED_AT_ONCE: usize = 8;

/// The text goes to the assistant.
type Result<T, E = String> = std::result::Result<T, E>;

/// The server as the client sees it.
pub struct Tools {
    pub app: Arc<App>,
    /// Scheme and host
    pub base: String,
}

impl Tools {
    /// Runs a tool with arguments that have been checked.
    /// Whether a tool changes nothing but takes long, so that it can stop if nobody waits for the answer.
    pub fn may_stop(name: &str) -> bool {
        matches!(name, "get_next_unwatched" | "search_torrents")
    }

    pub async fn run(&self, name: &str, arguments: Value) -> Result<Value> {
        fn input<T: serde::de::DeserializeOwned>(arguments: Value) -> Result<T> {
            serde_json::from_value(arguments).map_err(|err| format!("validating \"arguments\": {err}"))
        }
        fn output<T: Serialize>(value: T) -> Result<Value> {
            serde_json::to_value(value).map_err(|err| err.to_string())
        }
        match name {
            "get_server_info" => output(self.server_info()),
            "list_torrents" => output(self.list(input(arguments)?).await),
            "get_torrent" => output(self.get(input(arguments)?).await?),
            "add_torrent" => output(self.add(input(arguments)?).await?),
            "update_torrent" => output(self.update(input(arguments)?).await?),
            "remove_torrent" => output(self.remove(input(arguments)?).await?),
            "drop_torrent" => output(self.drop(input(arguments)?).await?),
            "get_play_url" => output(self.play_url(input(arguments)?).await?),
            "get_playlist_url" => output(self.playlist_url(input(arguments)?)),
            "list_viewed" => output(self.viewed(input(arguments)?).await?),
            "mark_viewed" => output(self.mark_viewed(input(arguments)?).await?),
            "unmark_viewed" => output(self.unmark_viewed(input(arguments)?).await?),
            "get_next_unwatched" => output(self.next_unwatched(input(arguments)?).await),
            "search_torrents" => output(self.search(input(arguments)?).await?),
            name => Err(format!("unknown tool {name:?}")),
        }
    }

    fn check_writable(&self) -> Result<()> {
        if self.app.store.read_only() { Err("server is in read-only mode".to_owned()) } else { Ok(()) }
    }

    fn server_info(&self) -> ServerInfo {
        let sets = self.app.store.sets();
        ServerInfo {
            name: "rastorr",
            version: crate::VERSION,
            mcp_endpoint: format!("{}/mcp", self.base),
            base_url: self.base.clone(),
            categories: ["movie", "tv", "music", "other"],
            auth_required: self.app.args.http_auth,
            read_only: self.app.store.read_only(),
            rutor_search: sets.enable_rutor_search,
            torznab_search: sets.enable_torznab_search,
            jacred_search: sets.enable_jacred_search,
            track_timecode: sets.track_timecode,
        }
    }

    async fn list(&self, ListInput { category, search }: ListInput) -> Torrents {
        let wanted = Wanted::new("", &category, "");
        let search = search.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&search);
        let found = self.app.library.list().await.iter().map(Found::status).collect::<Vec<_>>();
        let fits = |status: &&TorrentStatus| wanted.may_fit(&status.category, &status.hash) && (has(&status.title) || has(&status.name));
        let torrents: Vec<_> = found.iter().filter(fits).map(Summary::new).collect();
        Torrents { count: torrents.len(), torrents }
    }

    /// Finds a torrent and gets its file list if it is not known yet.
    async fn load(&self, hash: &str) -> Result<TorrentStatus> {
        let found = self.app.library.get(info_hash(hash)?).await.ok_or("torrent not found")?;
        let status = found.status();
        if status.file_stats.is_empty() { Ok(self.with_files(found).await.unwrap_or(status)) } else { Ok(status) }
    }

    async fn with_files(&self, found: Found) -> Option<TorrentStatus> {
        let entry = self.app.library.load(found).await?;
        entry.ready().await.then(|| entry.status())
    }

    async fn with_links(&self, status: &TorrentStatus) -> Torrent {
        let hash = status.hash.clone();
        let viewed = blocking(&self.app, move |app| app.store.viewed(&hash)).await.unwrap_or_default();
        let viewed: HashMap<i64, f64> = viewed.into_iter().map(|viewed| (viewed.file_index, viewed.timecode)).collect();
        let file = |file: &FileStat| {
            let time = i64::try_from(file.id).ok().and_then(|id| viewed.get(&id));
            let episode = Episode::parse(&file.path);
            File {
                id: file.id,
                path: file.path.clone(),
                length: file.length,
                mime: media_type(&file.path),
                viewed: time.is_some(),
                timecode: time.copied().filter(|time| *time != 0.0),
                season: episode.season,
                episode: episode.episode,
                code: Some(episode.code()).filter(|code| !code.is_empty()),
                play_url: self.stream_url(&status.hash, file),
            }
        };
        Torrent {
            summary: Summary::new(status),
            files: status.file_stats.iter().map(file).collect(),
            playlist_url: self.list_url(&status.hash),
        }
    }

    fn stream_url(&self, hash: &str, file: &FileStat) -> String {
        let name = Some(base(&file.path)).filter(|name| !name.is_empty()).unwrap_or("file");
        format!("{}/stream/{}?link={}&index={}&play", self.base, path_escape(name), query_escape(hash), file.id)
    }

    fn short_url(&self, hash: &str, file: usize) -> String {
        format!("{}/play/{}/{file}", self.base, path_escape(hash))
    }

    fn list_url(&self, hash: &str) -> String {
        format!("{}/playlist?hash={}", self.base, query_escape(hash))
    }

    async fn get(&self, HashInput { hash }: HashInput) -> Result<Torrent> {
        Ok(self.with_links(&self.load(&hash).await?).await)
    }

    async fn add(&self, input: AddInput) -> Result<Added> {
        self.check_writable()?;
        let given = input.link.replace("&amp;", "&");
        let given = given.trim();
        if given.is_empty() {
            return Err("link is empty".to_owned());
        }
        tracing::info!("mcp add torrent {given}");
        let mut details = Details { title: input.title, category: input.category, poster: input.poster, data: String::new() };
        let is_token = given.get(..torrshash::SCHEME.len()).is_some_and(|scheme| scheme.eq_ignore_ascii_case(torrshash::SCHEME));
        let spec = if is_token {
            let (spec, more) = link::parse_token(given).map_err(|err| err.to_string())?;
            details.fill_from(&more);
            spec
        } else {
            link::parse(given).await.map_err(|err| err.to_string())?
        };
        let title = link_title(&spec);
        let entry = self.app.library.add(spec, details).await.map_err(|err| err.to_string())?;
        let is_ready = entry.ready().await;
        let saved = is_ready && input.save.unwrap_or(true);
        if is_ready {
            set_title(&entry, &title);
        }
        if saved {
            self.app.library.save(&entry).await;
        }
        self.app.torrents_changed();
        let message = if is_ready { "torrent added" } else { "added but metadata timed out; files may appear later via get_torrent" };
        Ok(Added { torrent: self.with_links(&entry.status()).await, saved, message })
    }

    async fn update(&self, input: UpdateInput) -> Result<Torrent> {
        self.check_writable()?;
        let hash = info_hash(&input.hash)?;
        let library = &self.app.library;
        let current = library.get(hash).await.ok_or("torrent not found")?.details();
        let details = Details {
            title: input.title.unwrap_or(current.title),
            category: input.category.unwrap_or(current.category),
            poster: input.poster.unwrap_or(current.poster),
            data: String::new(),
        };
        library.set(hash, details).await;
        let status = library.get(hash).await.ok_or("torrent not found")?.status();
        Ok(self.with_links(&status).await)
    }

    async fn remove(&self, HashInput { hash }: HashInput) -> Result<Done> {
        self.check_writable()?;
        let info_hash = self.known(&hash).await?;
        self.app.remove_torrent(info_hash).await;
        Ok(Done { ok: true, hash, message: "torrent removed" })
    }

    async fn drop(&self, HashInput { hash }: HashInput) -> Result<Done> {
        let info_hash = self.known(&hash).await?;
        self.app.drop_torrent(info_hash).await;
        Ok(Done { ok: true, hash, message: "torrent dropped from memory" })
    }

    async fn known(&self, hash: &str) -> Result<InfoHash> {
        let hash = info_hash(hash)?;
        if self.app.library.contains(hash).await { Ok(hash) } else { Err("torrent not found".to_owned()) }
    }

    async fn play_url(&self, input: FileInput) -> Result<PlayUrl> {
        let status = self.load(&input.hash).await?;
        let file = status.file_stats.iter().find(|file| i64::try_from(file.id) == Ok(input.file_index));
        let file = file.ok_or_else(|| format!("file index {} not found", input.file_index))?;
        Ok(PlayUrl {
            play_url: self.stream_url(&status.hash, file),
            short_play_url: self.short_url(&status.hash, file.id),
            file_path: file.path.clone(),
            title: status.title,
        })
    }

    fn playlist_url(&self, PlaylistInput { hash, category }: PlaylistInput) -> PlaylistUrl {
        let all = format!("{}/playlistall/all.m3u", self.base);
        let playlist_url = match (&*hash, &*category) {
            ("", "") => all,
            ("", category) => format!("{all}?category={}", query_escape(category)),
            (hash, _) => self.list_url(hash),
        };
        PlaylistUrl { playlist_url }
    }

    async fn viewed(&self, ViewedInput { hash }: ViewedInput) -> Result<ViewedList> {
        if !hash.is_empty() {
            info_hash(&hash)?;
        }
        let viewed = blocking(&self.app, move |app| app.store.viewed(&hash)).await.unwrap_or_default();
        Ok(ViewedList { count: viewed.len(), viewed })
    }

    async fn mark_viewed(&self, FileInput { hash, file_index, timecode }: FileInput) -> Result<Done> {
        self.check_writable()?;
        info_hash(&hash)?;
        if file_index < 1 {
            return Err("file_index must be >= 1".to_owned());
        }
        let viewed = Viewed { hash: hash.clone(), file_index, timecode };
        blocking(&self.app, move |app| app.store.set_viewed(&viewed)).await.map_err(|err| err.to_string())?;
        Ok(Done { ok: true, hash, message: "marked viewed" })
    }

    async fn unmark_viewed(&self, UnmarkInput { hash, file_index }: UnmarkInput) -> Result<Done> {
        self.check_writable()?;
        info_hash(&hash)?;
        let viewed = Viewed { hash: hash.clone(), file_index: file_index.unwrap_or(-1), timecode: 0.0 };
        blocking(&self.app, move |app| app.store.remove_viewed(&viewed)).await.map_err(|err| err.to_string())?;
        Ok(Done { ok: true, hash, message: "viewed status cleared" })
    }

    async fn next_unwatched(&self, NextInput { query, hash, category }: NextInput) -> NextUnwatched {
        let category = if category.trim().is_empty() { "tv" } else { &category };
        let wanted = Wanted::new(&query, category, &hash);
        let mut found = self.app.library.list().await;
        found.retain(|found| {
            let status = found.status();
            wanted.may_fit(&status.category, &status.hash)
        });
        let snapshot = async |found: Found| {
            let mut status = found.status();
            // what is known already needs no torrent to be started
            if let Found::Saved(record) = &found {
                status.file_stats = saved_files(record).unwrap_or_default();
            }
            let status = if status.file_stats.is_empty() { self.with_files(found).await.unwrap_or(status) } else { status };
            Snapshot { title: status.title, category: status.category, hash: status.hash, files: status.file_stats }
        };
        let torrents: Vec<Snapshot> = stream::iter(found).map(snapshot).buffered(LOADED_AT_ONCE).collect().await;
        let viewed = blocking(&self.app, |app| app.store.viewed("")).await.unwrap_or_default();
        let viewed: HashSet<_> = viewed.into_iter().map(|viewed| (viewed.hash.to_lowercase(), viewed.file_index)).collect();

        let mut next = episode::next_unwatched(&torrents, &viewed, &wanted);
        if let Some(id) = next.file_index {
            let file = FileStat { id, path: next.file_path.clone(), length: 0 };
            next.play_url = Some(self.stream_url(&next.hash, &file));
            next.short_play_url = Some(self.short_url(&next.hash, id));
            next.playlist_url = Some(self.list_url(&next.hash));
        }
        next
    }

    async fn search(&self, SearchInput { query, source, limit }: SearchInput) -> Result<SearchResults> {
        let query = query.trim();
        if query.is_empty() {
            return Err("query is required".to_owned());
        }
        let on = Sources::enabled(&self.app.store.sets());
        let none = Sources { rutor: false, torznab: false, jacred: false };
        let (sources, disabled) = match &*source.trim().to_lowercase() {
            "rutor" => (Sources { rutor: on.rutor, ..none }, "RuTor search is disabled"),
            "torznab" => (Sources { torznab: on.torznab, ..none }, "Torznab search is disabled"),
            "jacred" => (Sources { jacred: on.jacred, ..none }, "JacRed search is disabled"),
            "" | "all" => (on, "search is disabled in settings"),
            _ => return Err("source must be all, rutor, torznab, or jacred".to_owned()),
        };
        if sources == none {
            return Ok(SearchResults { message: disabled, ..SearchResults::default() });
        }
        let limit = usize::try_from(limit).ok().filter(|limit| *limit > 0).unwrap_or(25).min(MAX_FOUND);
        let options = torznab::Options { limit: MAX_FOUND, ..Default::default() };
        let results: Vec<_> = sources.search(&self.app, query, options).await.into_iter().take(limit).map(Hit::from).collect();
        Ok(SearchResults { count: results.len(), results, message: "" })
    }
}

fn info_hash(text: &str) -> Result<InfoHash> {
    let is_hex = text.len() == 40 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_hex.then(|| parse_hash(text).ok()).flatten().ok_or_else(|| "invalid torrent hash".to_owned())
}

// ----- arguments

#[derive(Deserialize)]
struct HashInput {
    hash: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ListInput {
    category: String,
    search: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AddInput {
    link: String,
    title: String,
    category: String,
    poster: String,
    save: Option<bool>,
}

#[derive(Deserialize)]
struct UpdateInput {
    hash: String,
    title: Option<String>,
    category: Option<String>,
    poster: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct FileInput {
    hash: String,
    file_index: i64,
    timecode: f64,
}

#[derive(Deserialize)]
struct UnmarkInput {
    hash: String,
    file_index: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PlaylistInput {
    hash: String,
    category: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ViewedInput {
    hash: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct NextInput {
    query: String,
    hash: String,
    category: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SearchInput {
    query: String,
    source: String,
    limit: i64,
}

// ----- results

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Serialize)]
struct ServerInfo {
    name: &'static str,
    version: &'static str,
    mcp_endpoint: String,
    base_url: String,
    categories: [&'static str; 4],
    auth_required: bool,
    read_only: bool,
    rutor_search: bool,
    torznab_search: bool,
    jacred_search: bool,
    track_timecode: bool,
}

#[derive(Serialize)]
struct Summary {
    title: String,
    #[serde(skip_serializing_if = "is_default")]
    name: String,
    #[serde(skip_serializing_if = "is_default")]
    category: String,
    hash: String,
    #[serde(skip_serializing_if = "is_default")]
    poster: String,
    stat: &'static str,
    #[serde(skip_serializing_if = "is_default")]
    size: i64,
    #[serde(skip_serializing_if = "is_default")]
    loaded_size: u64,
    #[serde(skip_serializing_if = "is_default")]
    file_count: usize,
}

impl Summary {
    fn new(status: &TorrentStatus) -> Self {
        Self {
            title: status.title.clone(),
            name: status.name.clone(),
            category: status.category.clone(),
            hash: status.hash.clone(),
            poster: status.poster.clone(),
            stat: status.stat_string,
            size: status.torrent_size,
            loaded_size: status.loaded_size,
            file_count: status.file_stats.len(),
        }
    }
}

#[derive(Serialize)]
struct Torrents {
    torrents: Vec<Summary>,
    count: usize,
}

#[derive(Serialize)]
struct Torrent {
    #[serde(flatten)]
    summary: Summary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    files: Vec<File>,
    playlist_url: String,
}

#[derive(Serialize)]
struct File {
    id: usize,
    path: String,
    #[serde(skip_serializing_if = "is_default")]
    length: u64,
    mime: &'static str,
    viewed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    timecode: Option<f64>,
    #[serde(skip_serializing_if = "is_default")]
    season: u32,
    #[serde(skip_serializing_if = "is_default")]
    episode: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    play_url: String,
}

#[derive(Serialize)]
struct Added {
    #[serde(flatten)]
    torrent: Torrent,
    saved: bool,
    message: &'static str,
}

#[derive(Serialize)]
struct Done {
    ok: bool,
    /// As it was given
    hash: String,
    message: &'static str,
}

#[derive(Serialize)]
struct PlayUrl {
    play_url: String,
    short_play_url: String,
    file_path: String,
    #[serde(skip_serializing_if = "is_default")]
    title: String,
}

#[derive(Serialize)]
struct PlaylistUrl {
    playlist_url: String,
}

#[derive(Serialize)]
struct ViewedList {
    viewed: Vec<Viewed>,
    count: usize,
}

#[derive(Default, Serialize)]
struct SearchResults {
    results: Vec<Hit>,
    count: usize,
    #[serde(skip_serializing_if = "is_default")]
    message: &'static str,
}

#[derive(Serialize)]
struct Hit {
    title: String,
    #[serde(skip_serializing_if = "is_default")]
    magnet: String,
    #[serde(skip_serializing_if = "is_default")]
    hash: String,
    #[serde(skip_serializing_if = "is_default")]
    size: String,
    #[serde(skip_serializing_if = "is_default")]
    seed: i64,
    #[serde(skip_serializing_if = "is_default")]
    peer: i64,
    #[serde(skip_serializing_if = "is_default")]
    tracker: String,
    #[serde(skip_serializing_if = "is_default")]
    categories: String,
    #[serde(skip_serializing_if = "is_default")]
    year: i64,
    #[serde(skip_serializing_if = "is_default")]
    imdb_id: String,
}

impl From<TorrentDetails> for Hit {
    fn from(found: TorrentDetails) -> Self {
        Self {
            title: found.title,
            magnet: found.magnet,
            hash: found.hash,
            size: found.size,
            seed: found.seed,
            peer: found.peer,
            tracker: found.tracker,
            categories: found.categories,
            year: found.year,
            imdb_id: found.imdb_id,
        }
    }
}
