//! Streams for players.

use super::playlist::{self, FirstFile};
use super::torrents::set_title;
use super::{error, json};
use crate::app::App;
use crate::config::Viewed;
use crate::engine::cache::ReaderKind;
use crate::engine::metainfo::Spec;
use crate::engine::names;
use crate::engine::torrent::TorrentStreamReader;
use crate::library::entry::Entry;
use crate::library::status::{Stat, file_stats, saved_files};
use crate::library::{Details, Found, link};
use crate::security::auth::Identity;
use crate::web::content::{self, Meta, Source, text_header};
use crate::web::middleware::{Peer, request_host};
use crate::web::query::Query;
use crate::web::routes::unauthorized;
use axum::extract::{Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

static ACTIVE_STREAMS: AtomicUsize = AtomicUsize::new(0);
/// The parameter of streams that are read by a pipeline of GStreamer, not by a player
pub const PIPELINE: &str = "pipeline";

/// How many files are being read by players.
pub fn active_streams() -> usize {
    ACTIVE_STREAMS.load(Ordering::Relaxed)
}

/// Whether the server has accounts and the request has none. Players often cannot log in, so
/// they still get torrents that are already here.
fn is_stranger(request: &Parts) -> bool {
    request.extensions.get::<Identity>().is_some_and(|identity| identity.auth_required && identity.user.is_none())
}

/// The file to play: the only one, or that with the given number.
pub fn file_index(entry: &Entry, index: &str) -> Option<usize> {
    if entry.info().is_some_and(|info| info.files.len() == 1) {
        return Some(1);
    }
    // a number that no file has is answered later
    index.parse::<i64>().ok().filter(|index| *index != -1).map(|index| usize::try_from(index).unwrap_or(0))
}

/// Multi usage endpoint
///
/// Depending on the parameters it plays a file, returns a playlist or the state, preloads or saves.
#[utoipa::path(get, path = "/stream", tag = "API",
    params(
        ("link" = String, Query, description = "Magnet/hash/link to torrent"),
        ("index" = Option<String>, Query, description = "File index in torrent"),
        ("preload" = Option<String>, Query, description = "Should preload torrent"),
        ("stat" = Option<String>, Query, description = "Get statistics from torrent"),
        ("save" = Option<String>, Query, description = "Should save torrent"),
        ("m3u" = Option<String>, Query, description = "Get torrent as M3U playlist"),
        ("fromlast" = Option<String>, Query, description = "Get M3U from last played file"),
        ("play" = Option<String>, Query, description = "Start stream torrent"),
        ("title" = Option<String>, Query, description = "Set title of torrent"),
        ("poster" = Option<String>, Query, description = "Set poster link of torrent"),
        ("category" = Option<String>, Query, description = "Set category of torrent, used in web: movie, tv, music, other"),
    ),
    responses((status = 200, description = "Data returned according to query", content_type = "application/octet-stream")))]
pub async fn stream(State(app): State<Arc<App>>, request: Parts) -> Response {
    let query = Query::new(request.uri.query());
    let (play, m3u) = (query.has("play"), query.has("m3u"));
    let is_stranger = is_stranger(&request);
    let link = query.get_unescaped("link");
    if is_stranger {
        if !link::is_harmless(&link) {
            tracing::warn!("Wrong link: auth required");
            return error(StatusCode::BAD_REQUEST, "wrong link");
        }
        if !play && !m3u {
            return unauthorized(&request.headers);
        }
    }
    if query.get("link").is_empty() {
        return error(StatusCode::BAD_REQUEST, "link should not be empty");
    }
    let mut details = Details {
        title: query.get_unescaped("title"),
        category: query.get_unescaped("category"),
        poster: query.get_unescaped("poster"),
        data: String::new(),
    };
    let spec = if link::is_token(&link) {
        match link::parse_token(&link) {
            Ok((spec, more)) => {
                details.fill_from(&more);
                spec
            }
            Err(err) => return error(StatusCode::BAD_REQUEST, format!("error parse torrshash: {err}")),
        }
    } else {
        match link::parse(&link).await {
            Ok(spec) => spec,
            Err(err) => return error(StatusCode::BAD_REQUEST, format!("error parse link: {err}")),
        }
    };
    // a list needs only the names of the files
    let is_list = m3u && !query.has("preload") && !query.has("stat");
    let found = if is_list { app.library.find(spec.hash).await } else { app.library.get(spec.hash).await };
    if is_stranger && found.is_none() && !app.args.stream_wa {
        return unauthorized(&request.headers);
    }
    if let (true, Some(Found::Saved(record))) = (is_list, &found)
        && let Some(files) = saved_files(record)
    {
        // nobody has to wait for peers to get a list
        let name = if record.title.is_empty() { &record.display_name } else { &record.title };
        let first = FirstFile::new(query.get("index"), query.has("fromlast"));
        return playlist::of_files(&app, &request, record.info_hash, name, &files, first).await;
    }
    let entry = match open(&app, found, spec, details).await {
        Ok(entry) => entry,
        Err(err) => return error(StatusCode::INTERNAL_SERVER_ERROR, format!("error adding torrent: {err}")),
    };
    if !entry.ready().await {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "torrent connection timeout");
    }
    if !is_stranger {
        set_title(&entry, "");
        if query.has("save") {
            app.library.save(&entry).await;
        }
    }
    let index = file_index(&entry, query.get("index"));
    if index.is_none() && play {
        return error(StatusCode::BAD_REQUEST, "\"index\" is empty or wrong");
    }
    if query.has("preload") {
        app.library.preload(&entry, index).await;
    }
    if query.has("stat") && !is_stranger {
        return json(StatusCode::OK, &entry.status());
    }
    if m3u {
        let first = FirstFile::new(query.get("index"), query.has("fromlast"));
        let files = entry.info().map(|info| file_stats(&info)).unwrap_or_default();
        return playlist::of_files(&app, &request, entry.hash(), &entry.name(), &files, first).await;
    }
    match index.filter(|_| play) {
        Some(index) => {
            if !query.has("preload") && is_start(&request) && !is_own(&app, &request) {
                app.library.preload_first(&entry, index).await;
            }
            play_file(&app, &request, &entry, index).await
        }
        None => StatusCode::OK.into_response(),
    }
}

/// Whether the server itself asks, to convert a film. That fills the cache by itself.
fn is_own(app: &App, request: &Parts) -> bool {
    app.ports.internal.is_some_and(|port| request_host(&request.uri, &request.headers) == format!("127.0.0.1:{port}"))
}

/// Whether a player wants a file from its start, not just a part of it.
fn is_start(request: &Parts) -> bool {
    let range = request.headers.get(header::RANGE).map_or(&b""[..], |range| range.as_bytes().trim_ascii());
    request.method == Method::GET && matches!(range, b"" | b"bytes=0-")
}

/// A running torrent keeps its details, only a new one gets those of the request.
async fn open(app: &Arc<App>, found: Option<Found>, spec: Spec, details: Details) -> Result<Arc<Entry>, crate::library::NotConnected> {
    match found {
        Some(Found::Live(entry)) => Ok(entry),
        Some(saved) => app.library.add(spec, saved.details()).await,
        None => app.library.add(spec, details).await,
    }
}

/// Play given torrent by infohash
///
/// Play given torrent referenced by infohash and file id.
#[utoipa::path(get, path = "/play/{hash}/{id}", tag = "API",
    params(("hash" = String, Path, description = "Torrent infohash"), ("id" = String, Path, description = "File index in torrent")),
    responses((status = 200, description = "Torrent data", content_type = "application/octet-stream")))]
pub async fn play(State(app): State<Arc<App>>, Path((hash, index)): Path<(String, String)>, request: Parts) -> Response {
    let entry = match known(&app, &request, &hash, StatusCode::INTERNAL_SERVER_ERROR).await {
        Ok(entry) => entry,
        Err(response) => return response,
    };
    match file_index(&entry, &index) {
        Some(index) => play_file(&app, &request, &entry, index).await,
        None => error(StatusCode::BAD_REQUEST, "file \"index\" is wrong"),
    }
}

/// Opens a torrent that is already here, and waits for its info. `missing` is the answer if it is
/// not here.
pub async fn known(app: &Arc<App>, request: &Parts, hash: &str, missing: StatusCode) -> Result<Arc<Entry>, Response> {
    let failed = |reason: &dyn std::fmt::Display| error(StatusCode::INTERNAL_SERVER_ERROR, reason);
    let is_stranger = is_stranger(request);
    if is_stranger && !link::is_harmless(hash) {
        return Err(failed(&"wrong link"));
    }
    let spec = link::parse(hash).await.map_err(|err| failed(&err))?;
    let entry = match app.library.get(spec.hash).await {
        None if is_stranger && !app.args.stream_wa => return Err(unauthorized(&request.headers)),
        None if !is_stranger => return Err(error(missing, "torrent not found")),
        found => open(app, found, spec, Details::default()).await.map_err(|err| failed(&err))?,
    };
    if entry.ready().await { Ok(entry) } else { Err(failed(&"torrent connection timeout")) }
}

/// Serves a file of a torrent; its info must be known.
pub async fn play_file(app: &Arc<App>, request: &Parts, entry: &Arc<Entry>, index: usize) -> Response {
    let plain = |status, message: String| content::plain_error(HeaderMap::new(), status, &message);
    let Some(info) = entry.info() else { return crate::web::routes::not_found() };
    let Some(file) = info.file(index) else {
        return plain(StatusCode::NOT_FOUND, format!("file with id {index} not found"));
    };
    if let Some(limit) = app.library.max_size().filter(|limit| file.length > *limit) {
        tracing::warn!("File {} size ({}) exceeded max allowed {limit} bytes", file.path, file.length);
        return plain(StatusCode::FORBIDDEN, format!("file size exceeded max allowed {limit} bytes"));
    }
    let sets = app.store.sets();
    let kind = ReaderKind::Stream { responsive: sets.responsive_mode };
    let peer = request.extensions.get::<Peer>();
    let reader = entry.torrent.reader_for(file, kind, peer.map(|peer| peer.addr.ip())).filter(|_| entry.stat() != Stat::Closed);
    let Some(reader) = reader else {
        return plain(StatusCode::SERVICE_UNAVAILABLE, "cannot create torrent reader".to_owned());
    };
    let client = peer.map(|peer| peer.addr.to_string()).filter(|_| sets.enable_debug);
    let mut stream = OpenStream::new(reader, Arc::clone(entry), client);
    stream.is_pipeline = Query::new(request.uri.query()).has(PIPELINE);
    mark_viewed(app, entry, index);

    let mut headers = HeaderMap::new();
    let mut set = |name: &'static str, value: HeaderValue| headers.insert(HeaderName::from_static(name), value);
    set("connection", HeaderValue::from_static("close"));
    // Kodi looks for what is in the brackets
    set("server", HeaderValue::from_static("Rastorr (Portable SDK for UPnP devices)"));
    if sets.torrent_disconnect_timeout > 0 {
        set("x-stream-timeout", sets.torrent_disconnect_timeout.into());
    }
    let tag = hex::encode(format!("{}/{}", entry.hash(), file.path));
    set("etag", text_header(&format!("\"{tag}\"")));
    set("transfermode.dlna.org", HeaderValue::from_static("Streaming"));
    if let Some(kind) = names::stream_type(&file.path) {
        set("content-type", HeaderValue::from_static(kind));
    }
    let asks = |name: &str| request.headers.get(name).is_some_and(|value| !value.is_empty());
    if asks("getcontentfeatures.dlna.org") {
        let features = "DLNA.ORG_OP=11;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000";
        set("contentfeatures.dlna.org", HeaderValue::from_static(features));
    }
    if asks(header::RANGE.as_str()) {
        set("accept-ranges", HeaderValue::from_static("bytes"));
    }
    let meta = Meta { name: &file.path, modified: entry.timestamp(), headers };
    content::serve(&request.method, &request.headers, meta, stream).await
}

/// Notes that a file was played. A known one is left alone: players open a stream on every seek.
fn mark_viewed(app: &Arc<App>, entry: &Entry, index: usize) {
    let (store, hash) = (Arc::clone(&app.store), entry.hash().to_string());
    let index = index as i64;
    tokio::task::spawn_blocking(move || {
        if store.viewed(&hash).iter().flatten().any(|viewed| viewed.file_index == index) {
            return;
        }
        if let Err(err) = store.set_viewed(&Viewed { hash, file_index: index, timecode: 0.0 }) {
            tracing::error!("Error set viewed: {err}");
        }
    });
}

/// A stream a client is reading. When it ends, the torrent stays for the time from the settings.
pub struct OpenStream {
    reader: TorrentStreamReader,
    entry: Arc<Entry>,
    /// Then the time counts from the last request of the viewer.
    is_pipeline: bool,
    /// Its address, if connections are to be logged
    client: Option<String>,
}

impl OpenStream {
    pub fn new(reader: TorrentStreamReader, entry: Arc<Entry>, client: Option<String>) -> Self {
        let count = ACTIVE_STREAMS.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(client) = &client {
            tracing::info!("[Stream] Connect client {client} (Active streams: {count})");
        }
        Self { reader, entry, is_pipeline: false, client }
    }
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        ACTIVE_STREAMS.fetch_sub(1, Ordering::Relaxed);
        if !self.is_pipeline {
            self.entry.touch();
        }
        if let Some(client) = &self.client {
            tracing::info!("[Stream] Disconnect client {client}");
        }
    }
}

impl Source for OpenStream {
    fn size(&self) -> u64 {
        self.reader.len()
    }

    fn seek(&mut self, position: u64) {
        self.reader.seek_to(position);
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, max: usize) -> Poll<io::Result<Bytes>> {
        self.reader.poll_chunk(cx, max)
    }
}

/// Zeros without end
struct Zeros(u64);

impl Source for Zeros {
    fn size(&self) -> u64 {
        self.0
    }

    fn seek(&mut self, _: u64) {}

    fn poll_next(&mut self, _: &mut Context<'_>, max: usize) -> Poll<io::Result<Bytes>> {
        static ZEROS: [u8; 256 << 10] = [0; 256 << 10];
        Poll::Ready(Ok(Bytes::from_static(&ZEROS[..max.min(ZEROS.len())])))
    }
}

/// Generates test file of given size
///
/// Download the test file of given size (for speed testing purpose).
#[utoipa::path(get, path = "/download/{size}", tag = "API", security(("BasicAuth" = [])),
    params(("size" = String, Path, description = "Test file size (in MB)")),
    responses((status = 200, description = "A file of zeros", content_type = "application/octet-stream")))]
pub async fn download(Path(size): Path<String>, method: Method, headers: HeaderMap) -> Response {
    let Some(bytes) = size.parse::<u64>().ok().and_then(|size| size.checked_mul(1 << 20)) else {
        return StatusCode::OK.into_response();
    };
    let own = HeaderMap::from_iter([(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"))]);
    let meta = Meta { name: "test.bin", modified: chrono::Utc::now().timestamp(), headers: own };
    content::serve(&method, &headers, meta, Zeros(bytes)).await
}
