//! M3U playlists.

use super::{ErrorBody, error, json};
use crate::app::App;
use crate::config::InfoHash;
use crate::engine::metainfo::parse_hash;
use crate::engine::names;
use crate::library::status::{FileStat, file_stats, saved_files};
use crate::library::{Details, Found};
use crate::web::content::{self, InMemory, Meta, text_header};
use crate::web::middleware::{Peer, request_host, request_scheme, without_port};
use crate::web::query::Query;
use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use utoipa::ToSchema;

/// Go's `url.PathEscape`
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-').remove(b'_').remove(b'.').remove(b'~').remove(b'$').remove(b'&').remove(b'+').remove(b':').remove(b'=').remove(b'@');

/// Go's `url.PathEscape`.
pub fn path_escape(text: &str) -> String {
    utf8_percent_encode(text, PATH).to_string()
}

/// Where a list starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstFile {
    First,
    /// The file with this number, or the first if there is none
    Index(usize),
    LastPlayed,
}

impl FirstFile {
    pub fn new(index: &str, from_last: bool) -> Self {
        match index {
            "" if from_last => Self::LastPlayed,
            "" => Self::First,
            index => index.parse().map_or(Self::First, Self::Index),
        }
    }
}

/// Scheme and host for links in answers, as the client sees them.
fn origin(request: &Parts) -> String {
    let headers = &request.headers;
    let given = |name: &str| headers.get(name).and_then(|value| value.to_str().ok()).filter(|value| !value.is_empty());
    let host = given("x-forwarded-host").or_else(|| given("x-host")).unwrap_or_else(|| request_host(&request.uri, headers));
    let host = if host.is_empty() { "localhost:8080" } else { host };
    format!("{}://{host}", request_scheme(request))
}

fn is_tls(request: &Parts) -> bool {
    request.extensions.get::<Peer>().is_some_and(|peer| peer.tls)
}

/// Scheme and host for links that go to media players. They refuse the certificate the server
/// makes for itself, so if the HTTP port serves media, the links point there.
fn media_origin(app: &App, request: &Parts) -> String {
    if is_tls(request) && app.serves_media_over_http() && app.tls.as_ref().is_some_and(|tls| tls.is_self_signed()) {
        return format!("http://{}:{}", without_port(request_host(&request.uri, &request.headers)), app.ports.http);
    }
    origin(request)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MediaBase {
    base: String,
}

/// Base URL for external players
///
/// Scheme and host that links handed to external players (VLC, copied links) should use. It differs from
/// the web UI origin when the UI is served over the server's self-signed HTTPS certificate, which players
/// reject, and the plain HTTP port serves media. In-page playback should keep using the UI origin.
#[utoipa::path(get, path = "/mediabase", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "The base URL", body = MediaBase)))]
pub async fn media_base(State(app): State<Arc<App>>, request: Parts) -> Response {
    let answer = json(StatusCode::OK, &MediaBase { base: media_origin(&app, &request) });
    ([(header::CACHE_CONTROL, "no-store")], answer).into_response()
}

/// Get a M3U playlist with all torrents
///
/// Retrieve all torrents and generates a bundled M3U playlist.
#[utoipa::path(get, path = "/playlistall/all.m3u", tag = "API", security(("BasicAuth" = [])),
    params(
        ("category" = Option<String>, Query, description = "Only this category; `uncategorized` for those without one"),
        ("search" = Option<String>, Query, description = "Only titles that contain this"),
    ),
    responses((status = 200, description = "The playlist", content_type = "audio/x-mpegurl")))]
pub async fn all(State(app): State<Arc<App>>, request: Parts) -> Response {
    let query = Query::new(request.uri.query());
    let (category, search) = (query.get("category"), query.get("search").to_lowercase());
    let is_listed = |found: &Found, details: &Details| {
        let fits = match category {
            "" => true,
            "uncategorized" => details.category.is_empty(),
            category => details.category == category,
        };
        // like the list of the page
        let has = |text: &str| text.to_lowercase().contains(&search);
        fits && (has(&details.title) || has(&found.status().name))
    };
    let host = media_origin(&app, &request);
    let (merge, proxied) = (app.store.sets().merge_all_m3u, proxied(&app));
    let (mut list, mut hashes) = ("#EXTM3U\n".to_owned(), String::new());
    for found in app.library.list().await {
        let details = found.details();
        if !is_listed(&found, &details) {
            continue;
        }
        let files = match &found {
            _ if !merge => None,
            Found::Live(entry) => entry.info().map(|info| file_stats(&info)),
            Found::Saved(record) => saved_files(record),
        };
        let hash = found.hash().to_string();
        if let Some(files) = files {
            list += &entries(&hash, &files, &host, 0, proxied);
        } else {
            // a list of its own, also if the files are not known yet
            let poster = if details.poster.is_empty() { String::new() } else { format!(" tvg-logo=\"{}\"", details.poster) };
            // the end of the link is for ForkPlayer, which looks at it to tell playlists
            list += &format!(
                "#EXTINF:0{poster} type=\"playlist\",{title}\n{host}/stream/{name}.m3u?link={hash}&m3u&fn=file.m3u\n",
                title = details.title,
                name = path_escape(&details.title),
            );
        }
        hashes += &hash;
    }
    send(&request, "all.m3u", &hashes, list).await
}

/// Get HTTP link of torrent in M3U list
#[utoipa::path(get, path = "/playlist", tag = "API",
    params(("hash" = String, Query, description = "Torrent hash"), ("fromlast" = Option<bool>, Query, description = "From last play file")),
    responses((status = 200, description = "The playlist", content_type = "audio/x-mpegurl"),
        (status = 400, description = "No hash given", body = ErrorBody), (status = 404, description = "No such torrent", body = ErrorBody)))]
pub async fn playlist(State(app): State<Arc<App>>, request: Parts) -> Response {
    let query = Query::new(request.uri.query());
    let hash = query.get("hash");
    if hash.is_empty() {
        return error(StatusCode::BAD_REQUEST, "hash is empty");
    }
    let found = match parse_hash(hash) {
        Ok(hash) => app.library.find(hash).await,
        Err(_) => None,
    };
    let Some(found) = found else { return error(StatusCode::NOT_FOUND, "torrent not found") };
    let first = FirstFile::new(query.get("index"), query.has("fromlast"));
    if let Found::Saved(record) = &found
        && let Some(files) = saved_files(record)
    {
        let name = if record.display_name.is_empty() { &record.title } else { &record.display_name };
        return of_files(&app, &request, record.info_hash, name, &files, first).await;
    }
    let is_running = matches!(found, Found::Live(_));
    let entry = app.library.load(found).await;
    let is_ready = match &entry {
        Some(entry) => is_running || entry.ready().await,
        None => false,
    };
    match entry.filter(|_| is_ready) {
        Some(entry) => {
            let files = entry.info().map(|info| file_stats(&info)).unwrap_or_default();
            of_files(&app, &request, entry.hash(), &entry.name(), &files, first).await
        }
        None => error(StatusCode::INTERNAL_SERVER_ERROR, "error get torrent info"),
    }
}

/// The files of a torrent. The name of the list is what follows the route in the address, or else
/// that of the torrent.
pub async fn of_files(app: &Arc<App>, request: &Parts, hash: InfoHash, name: &str, files: &[FileStat], first: FirstFile) -> Response {
    let hash = hash.to_string();
    let index = match first {
        FirstFile::First => None,
        FirstFile::Index(index) => Some(index),
        FirstFile::LastPlayed => {
            let (store, hash) = (Arc::clone(&app.store), hash.clone());
            let viewed = tokio::task::spawn_blocking(move || store.viewed(&hash)).await.ok().flatten();
            let last = viewed.iter().flatten().map(|viewed| viewed.file_index).max();
            last.and_then(|index| usize::try_from(index).ok())
        }
    };
    let start = index.and_then(|index| files.iter().position(|file| file.id == index)).unwrap_or(0);
    let list = format!("#EXTM3U\n{}", entries(&hash, files, &media_origin(app, request), start, proxied(app)));

    let path = percent_decode_str(request.uri.path()).decode_utf8_lossy();
    let own = name;
    let name = path.trim_start_matches('/').split_once('/').map_or("", |(_, name)| name).replace('/', "");
    let lower = name.to_lowercase();
    let name = match name.as_str() {
        "" => format!("{own}.m3u"),
        _ if lower.ends_with(".m3u") || lower.ends_with(".m3u8") => name,
        _ => format!("{name}.m3u"),
    };
    send(request, &name, &hash, list).await
}

async fn send(request: &Parts, name: &str, hash: &str, list: String) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/x-mpegurl"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    if !hash.is_empty() {
        // the list changes with titles, viewed files and settings, so the tag covers it as well
        let tag = hex::encode(Sha1::digest(format!("{hash}/{name}\n{list}")));
        headers.insert(header::ETAG, text_header(&format!("\"{tag}\"")));
    }
    headers.insert(header::CONTENT_DISPOSITION, text_header(&format!("attachment; filename=\"{name}\"")));
    let meta = Meta { name, modified: chrono::Utc::now().timestamp(), headers };
    content::serve(&request.method, &request.headers, meta, InMemory::new(list)).await
}

/// Extensions of the files that players get through GStreamer
#[cfg(feature = "gst")]
fn proxied(app: &App) -> &'static [&'static str] {
    app.gst.config().proxied()
}

#[cfg(not(feature = "gst"))]
fn proxied(_: &App) -> &'static [&'static str] {
    &[]
}

fn entries(hash: &str, files: &[FileStat], host: &str, start: usize, proxied: &[&str]) -> String {
    let link = |file: &FileStat| format!("{host}/stream/{}?link={hash}&index={}&play", path_escape(names::base(&file.path)), file.id);
    let tracks = external_tracks(files);
    let mut list = String::new();
    for file in files.iter().skip(start).filter(|file| names::is_playable(&file.path)) {
        list += &format!("#EXTINF:0,{}\n", names::base(&file.path));
        if proxied.contains(&&*names::extension(&file.path).to_lowercase()) {
            list += &format!("{host}/gst/{hash}/master.m3u8?index={}\n", file.id);
            continue;
        }
        if let Some(tracks) = tracks.get(&file.id) {
            // VLC opens these sound tracks and subtitles together with the video
            list += "#EXTVLCOPT:input-slave=";
            tracks.iter().for_each(|track| list += &format!("{}#", link(track)));
            list.push('\n');
        }
        list += &format!("{}\n", link(file));
    }
    list
}

/// Files with sound or subtitles, by the number of the file they belong to: its name is in their
/// paths. If this is so for several videos, those with the longest name are meant, and of these the
/// ones in the same folder or closest to it: every season can have an episode `01`.
fn external_tracks(files: &[FileStat]) -> HashMap<usize, Vec<&FileStat>> {
    let mut found: HashMap<usize, Vec<&FileStat>> = HashMap::new();
    let tracks: Vec<_> = files.iter().filter(|file| names::is_external_track(&file.path)).collect();
    if tracks.is_empty() {
        return found;
    }
    let mut named: HashMap<&str, Vec<&FileStat>> = HashMap::new();
    for file in files.iter().filter(|file| names::is_playable(&file.path)) {
        let name = names::base(&file.path);
        named.entry(name.strip_suffix(names::extension(name)).unwrap_or(name)).or_default().push(file);
    }
    named.remove("");
    let lengths: BTreeSet<usize> = named.keys().map(|name| name.len()).collect();
    for track in tracks {
        let fits = names_in(&track.path, &lengths).into_iter().filter_map(|name| Some((name, named.get(name)?)));
        let fits = fits.flat_map(|(name, files)| files.iter().map(move |file| (name.len(), *file))).filter(|(_, file)| file.id != track.id);
        let (videos, others): (Vec<_>, Vec<_>) = fits.partition(|(_, file)| names::media_type(&file.path) == "video/*");
        let ranked: Vec<_> = videos.into_iter().map(|(length, file)| ((length, common_folders(&file.path, &track.path)), file)).collect();
        let best = ranked.iter().map(|(rank, _)| *rank).max();
        let owners = ranked.into_iter().filter(|(rank, _)| Some(*rank) == best).map(|(_, file)| file);
        owners.chain(others.into_iter().map(|(_, file)| file)).for_each(|file| found.entry(file.id).or_default().push(track));
    }
    found
}

/// How many folders of the first path are in the second, too
fn common_folders(path: &str, other: &str) -> usize {
    let folders = |path| str::rsplit(path, '/').skip(1);
    folders(path).filter(|folder| folders(other).any(|other| other == *folder)).count()
}

/// The parts of a path that have one of the lengths and are whole words: `Show S01E1` is in
/// `Show S01E1.rus.mka`, but not in `Show S01E10.mka`, and `01` is not in `101.mka`.
fn names_in<'a>(path: &'a str, lengths: &BTreeSet<usize>) -> BTreeSet<&'a str> {
    let starts = path.char_indices().map(|(start, _)| start).filter(|start| !path[..*start].ends_with(char::is_alphanumeric));
    let parts = starts.flat_map(|start| lengths.iter().map_while(move |length| (start + length <= path.len()).then_some(start..start + length)));
    parts.filter_map(|part| (!path.get(part.end..)?.starts_with(char::is_alphanumeric)).then(|| path.get(part))?).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_belong_to_one_video() {
        let has = |path: &str, name: &str| names_in(path, &BTreeSet::from([1, name.len(), 99])).contains(name);
        assert!(has("Show/Show S01E1.rus.mka", "Show S01E1"));
        assert!(!has("Show/Show S01E10.mka", "Show S01E1"));
        assert!(has("Show S01E10/Show S01E1.srt", "Show S01E1"));
        assert!(has("Шоу/Серия 1.srt", "Серия 1") && !has("Шоу/Серия 1.srt", "ерия 1"));
        let paths = ["S/a 1.mkv", "S/a 1.srt", "S/a 1.rus.mka", "S/a 10.mkv", "S/a 10.srt", "S/a 1.txt"];
        let files: Vec<_> = paths.iter().zip(1..).map(|(path, id)| FileStat { id, path: (*path).to_owned(), length: 1 }).collect();
        assert_eq!(
            entries("h", &files, "http://x", 1, &[]),
            "#EXTINF:0,a 10.mkv\n#EXTVLCOPT:input-slave=http://x/stream/a%2010.srt?link=h&index=5&play#\n\
             http://x/stream/a%2010.mkv?link=h&index=4&play\n"
        );
        assert_eq!(entries("h", &files, "http://x", 1, &[".mkv"]), "#EXTINF:0,a 10.mkv\nhttp://x/gst/h/master.m3u8?index=4\n");
        assert_eq!(numbers(&paths, 1), [2, 3]);
        assert_eq!(path_escape("a/b;c,d?e f&g=h@i:j+k$"), "a%2Fb%3Bc%2Cd%3Fe%20f&g=h@i:j+k$");
    }

    /// The numbers of the files that belong to one
    fn numbers(paths: &[&str], id: usize) -> Vec<usize> {
        let files: Vec<_> = paths.iter().zip(1..).map(|(path, id)| FileStat { id, path: (*path).to_owned(), length: 1 }).collect();
        external_tracks(&files).get(&id).into_iter().flatten().map(|file| file.id).collect()
    }

    #[test]
    fn tracks_of_other_seasons_are_left_out() {
        let paths = [
            "Show/Season 1/01.mkv", "Show/Season 2/01.mkv", "Show/Season 1/01.srt", "Show/Season 2/01.srt", "Show/Season 1/101.srt",
            "Show/Sound/Season 2/01.mka", "Show/01.en.srt",
        ];
        assert_eq!((numbers(&paths, 1), numbers(&paths, 2)), (vec![3, 7], vec![4, 6, 7]));
        // the longest name is meant, but only of videos
        let paths = ["Film.mkv", "Film 2.mkv", "Film 2.srt", "Film.srt", "Film.rus.ac3", "Film.rus.srt", ".mkv"];
        assert_eq!((numbers(&paths, 1), numbers(&paths, 2), numbers(&paths, 5), numbers(&paths, 7)), (vec![4, 5, 6], vec![3], vec![6], vec![]));
    }

    #[test]
    fn the_first_file_is_chosen() {
        assert_eq!(FirstFile::new("", false), FirstFile::First);
        assert_eq!(FirstFile::new("", true), FirstFile::LastPlayed);
        assert_eq!(FirstFile::new("3", true), FirstFile::Index(3));
        assert_eq!(FirstFile::new("x", true), FirstFile::First);
    }
}
