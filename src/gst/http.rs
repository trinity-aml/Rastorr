//! The addresses below `/gst/`.

use super::config::Config;
use super::mp4::Segment;
use super::service::Heartbeat;
use super::task::Task;
use super::{Error, discover, playlist, runtime};
use crate::app::App;
use crate::config::StoreError;
use crate::gojson;
use crate::web::api::settings::StatusBody;
use crate::web::api::{ErrorBody, error, json};
use crate::web::query::Query;
use crate::web::routes::{Access, Routes};
use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::Serialize;
use serde_json::Value;
use std::ops::Range;
use std::sync::Arc;
use utoipa::ToSchema;

const PLAYLIST: &str = "application/vnd.apple.mpegurl; charset=utf-8";

pub fn add_routes(routes: Routes) -> Routes {
    use Access::{Authorized, Open};
    routes
        .get("/gst/settings", Authorized, settings)
        .post("/gst/settings", Authorized, update_settings)
        .get("/gst/remove", Open, remove)
        .get("/gst/echo", Open, echo)
        .get("/gst/{hash}/heartbeat", Open, heartbeat)
        .get("/gst/{hash}/probe", Open, probe)
        .get("/gst/{hash}/master.m3u8", Open, master)
        .get("/gst/{hash}/video.m3u8", Open, video)
        .get("/gst/{hash}/init.mp4", Open, init)
        .get("/gst/{hash}/seg/", Open, segment)
        .get("/gst/{hash}/seg/{*segment}", Open, segment)
        .get("/gst/{hash}/subs/", Open, subtitles)
        .get("/gst/{hash}/subs/{*subtitle}", Open, subtitles)
}

// ----- helpers

type NoCache = [(HeaderName, &'static str); 3];

const NO_CACHE: NoCache = [
    (header::CACHE_CONTROL, "no-store, no-cache, must-revalidate, max-age=0"),
    (header::PRAGMA, "no-cache"),
    (header::EXPIRES, "0"),
];

/// A whole number, or `default` if the parameter is missing or not a number
fn number(query: &Query, name: &str, default: i64) -> i64 {
    query.get(name).parse().unwrap_or(default)
}

/// The number of the file. Clients call it differently.
fn file_of(query: &Query) -> &str {
    ["index", "id", "fileID"].into_iter().map(|name| query.get(name)).find(|value| !value.is_empty()).unwrap_or("")
}

fn index_at(task: &Task, query: &Query) -> usize {
    task.film.index_at(number(query, "seconds", 0))
}

/// The film cannot be opened. The web UI shows the text.
fn source_failure(hash: &str, file: &str, audio: i64, what: &str, err: &Error) -> Response {
    tracing::error!("[GStreamer] hash={hash} file={file} audio={audio} {what} failed: {err}");
    let status = if *err == Error::Deadline { StatusCode::GATEWAY_TIMEOUT } else { StatusCode::BAD_GATEWAY };
    (status, NO_CACHE, err.to_string()).into_response()
}

fn task_failure(task: &Task, what: &str, err: &Error) -> Response {
    let (id, file, audio) = (&task.film.id, &task.film.file, task.film.audio);
    if *err == Error::Cancelled {
        tracing::debug!("[GStreamer] hash={id} file={file} audio={audio} {what} canceled");
    } else {
        tracing::error!("[GStreamer] hash={id} file={file} audio={audio} {what} failed: {err}");
    }
    (StatusCode::BAD_GATEWAY, NO_CACHE).into_response()
}

fn text(kind: &'static str, body: impl Into<Body>) -> Response {
    let mut response = (NO_CACHE, body.into()).into_response();
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    response
}

// ----- settings

#[derive(Serialize, ToSchema)]
pub struct Settings {
    /// Whether this build contains GStreamer
    built_in: bool,
    config: Config,
    defaults: Config,
}

/// The body of `POST /gst/settings`
#[derive(ToSchema)]
#[expect(dead_code, reason = "it only describes the request")]
pub struct SettingsRequest {
    /// `set` (also if it is missing), or `def` for the defaults
    action: Option<String>,
    config: Option<Config>,
}

/// Get GStreamer settings
#[utoipa::path(get, path = "/gst/settings", tag = "GStreamer", security(("BasicAuth" = [])),
    responses((status = 200, description = "Only `built_in` in builds without GStreamer", body = Settings)))]
pub async fn settings(State(app): State<Arc<App>>) -> Response {
    let config = app.gst.config_with_version().await;
    json(StatusCode::OK, &Settings { built_in: true, config, defaults: Config::default() })
}

/// Update GStreamer settings
#[utoipa::path(post, path = "/gst/settings", tag = "GStreamer", security(("BasicAuth" = [])),
    request_body = SettingsRequest,
    responses(
        (status = 200, description = "Saved", body = StatusBody),
        (status = 400, description = "Invalid input", body = ErrorBody),
        (status = 403, description = "Read-only mode", body = ErrorBody),
        (status = 404, description = "GStreamer is not built in", body = ErrorBody),
    ))]
pub async fn update_settings(State(app): State<Arc<App>>, body: Bytes) -> Response {
    let mut fields = match gojson::decode_value(&body) {
        Ok(Value::Object(fields)) => fields,
        Ok(Value::Null) => serde_json::Map::new(),
        Ok(_) => return error(StatusCode::BAD_REQUEST, "json: cannot unmarshal: expected an object"),
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let mut field = |name: &str| {
        let key = fields.keys().find(|key| key.eq_ignore_ascii_case(name)).cloned();
        key.and_then(|key| fields.remove(&key)).filter(|value| !value.is_null())
    };
    let action = match field("action") {
        None => String::new(),
        Some(Value::String(action)) => action,
        Some(_) => return error(StatusCode::BAD_REQUEST, "json: cannot unmarshal: expected a string for action"),
    };
    // it is read before the action is looked at
    let config = match field("config").map(Config::from_request).transpose() {
        Ok(config) => config,
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let result = match (action.as_str(), config) {
        ("def", _) => app.gst.change_config(Config::default()).await.map_err(|err| (StatusCode::FORBIDDEN, err)),
        ("set" | "", Some(config)) => app.gst.change_config(config).await.map_err(|err| match err {
            StoreError::ReadOnly => (StatusCode::FORBIDDEN, err),
            err => (StatusCode::INTERNAL_SERVER_ERROR, err),
        }),
        ("set" | "", None) => return error(StatusCode::BAD_REQUEST, "config is required"),
        _ => return error(StatusCode::BAD_REQUEST, "unknown action"),
    };
    match result {
        Ok(()) => json(StatusCode::OK, &StatusBody { status: "ok" }),
        Err((status, err)) => error(status, err),
    }
}

// ----- state

#[derive(Serialize, ToSchema)]
pub struct Echo {
    gst_discoverer: Component,
    gstreamer: Component,
    hdr_tone_mapping: Component,
    /// Only in builds for Windows
    embedded_runtime: Component,
}

#[derive(Default, Serialize, ToSchema)]
struct Component {
    found: bool,
    available: bool,
    works: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Check GStreamer
#[utoipa::path(get, path = "/gst/echo", tag = "GStreamer",
    responses((status = 200, description = "Which parts are there and work", body = Echo)))]
pub async fn echo(State(app): State<Arc<App>>) -> Response {
    let config = app.gst.config();
    let discoverer = if discover::is_found(&config) {
        let result = discover::check(&config).await;
        Component { found: true, available: true, works: result.is_ok(), error: result.err().map(|err| err.to_string()), version: None }
    } else {
        Component::default()
    };
    let loaded = tokio::task::spawn_blocking(move || {
        let is_found = runtime::is_found(&config);
        match runtime::load(&config) {
            Err(err) => (Component { found: is_found, error: Some(err.to_owned()), ..Component::default() }, Component::default()),
            Ok(runtime) => {
                let version = Some(runtime.version.to_string());
                let has = runtime.api.has_element("hdrtonemap");
                let error = (!has).then(|| "hdrtonemap element is not available".to_owned());
                (
                    Component { found: true, available: true, works: true, version, error: None },
                    Component { found: has, available: has, works: has, error, version: None },
                )
            }
        }
    });
    let (gstreamer, hdr_tone_mapping) = loaded.await.unwrap_or_default();
    json(StatusCode::OK, &Echo { gst_discoverer: discoverer, gstreamer, hdr_tone_mapping, embedded_runtime: Component::default() })
}

#[derive(Serialize, ToSchema)]
pub struct Removed {
    success: bool,
}

/// Stop converting a film
///
/// The torrent is dropped too if nobody else watches it.
#[utoipa::path(get, path = "/gst/remove", tag = "GStreamer",
    params(
        ("hash" = Option<String>, Query, description = "Name of the task: the hash of the torrent, or `<hash>.<sid>`"),
        ("id" = Option<String>, Query, description = "The same"),
        ("drop" = Option<bool>, Query, description = "`false` to leave the torrent for as long as the settings say"),
    ),
    responses(
        (status = 200, description = "Stopped", body = Removed),
        (status = 400, description = "No name"),
        (status = 404, description = "There is no such task"),
    ))]
pub async fn remove(State(app): State<Arc<App>>, RawQuery(query): RawQuery) -> Response {
    let query = Query::new(query.as_deref());
    match ["hash", "id"].into_iter().map(|name| query.get(name)).find(|value| !value.is_empty()) {
        None => StatusCode::BAD_REQUEST.into_response(),
        Some(id) => {
            let (gst, id, drops) = (Arc::clone(&app.gst), id.to_owned(), query.get("drop") != "false");
            // a page that has been closed does not wait for the answer
            let removal = tokio::spawn(async move { gst.remove(&id, drops).await });
            if removal.await.unwrap_or(false) {
                json(StatusCode::OK, &Removed { success: true })
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
    }
}

/// Keep a task alive and get statistics of its torrent
#[utoipa::path(get, path = "/gst/{hash}/heartbeat", tag = "GStreamer",
    params(("hash" = String, Path, description = "Name of the task, or the hash of the torrent")),
    responses(
        (status = 200, description = "State of the cache", body = Heartbeat),
        (status = 404, description = "There is no such task"),
    ))]
pub async fn heartbeat(State(app): State<Arc<App>>, Path(id): Path<String>) -> Response {
    match app.gst.heartbeat(&id).await {
        Some(state) => json(StatusCode::OK, &state),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Get what a film consists of
#[utoipa::path(get, path = "/gst/{hash}/probe", tag = "GStreamer",
    params(
        ("hash" = String, Path, description = "Hash of the torrent"),
        ("index" = String, Query, description = "Number of the file, also as `id` or `fileID`"),
    ),
    responses(
        (status = 200, description = "Its tracks", body = discover::Probe),
        (status = 400, description = "No number of a file"),
        (status = 502, description = "The film cannot be played", body = String),
        (status = 504, description = "It has taken too long", body = String),
    ))]
pub async fn probe(State(app): State<Arc<App>>, Path(hash): Path<String>, RawQuery(query): RawQuery) -> Response {
    let query = Query::new(query.as_deref());
    let file = file_of(&query);
    if file.is_empty() {
        return (StatusCode::BAD_REQUEST, NO_CACHE).into_response();
    }
    match app.gst.probe(&hash, file).await {
        Ok(probe) => (NO_CACHE, json(StatusCode::OK, &probe)).into_response(),
        Err(err) => source_failure(&hash, file, 0, "probe request", &err),
    }
}

// ----- HLS

/// Start playing a film
#[utoipa::path(get, path = "/gst/{hash}/master.m3u8", tag = "GStreamer",
    params(
        ("hash" = String, Path, description = "Hash of the torrent"),
        ("index" = String, Query, description = "Number of the file, also as `id` or `fileID`"),
        ("audio" = Option<i64>, Query, description = "Number of the audio track, from 0; by default the first in the language from the settings"),
        ("seconds" = Option<i64>, Query, description = "Where to start"),
        ("sid" = Option<String>, Query, description = "Name of the viewer, if there may be several"),
    ),
    responses(
        (status = 200, description = "Playlist with the video and the subtitles", body = String, content_type = "application/vnd.apple.mpegurl"),
        (status = 502, description = "The film cannot be played", body = String),
        (status = 504, description = "It has taken too long", body = String),
    ))]
pub async fn master(State(app): State<Arc<App>>, Path(hash): Path<String>, RawQuery(query): RawQuery) -> Response {
    let query = Query::new(query.as_deref());
    let (file, wanted) = (file_of(&query), number(&query, "audio", -1));
    // the links in the playlist name the track
    let audio = match app.gst.choose_audio(&hash, file, wanted).await {
        Ok(audio) => audio,
        Err(err) => return source_failure(&hash, file, wanted, "master task creation", &err),
    };
    let task = match app.gst.open(&hash, query.get("sid"), file, audio).await {
        Ok(task) => task,
        Err(err) => return source_failure(&hash, file, audio, "master task creation", &err),
    };
    if let Err(err) = task.ensure_init(audio, index_at(&task, &query)).await {
        return task_failure(&task, "master init", &err);
    }
    task.load_external_subtitles(app.gst.own_url()).await;
    let external = task.external_subtitles();
    let external: Vec<_> = external.iter().map(playlist::Subtitles::from).collect();
    let list = playlist::master(&task.film, task.variant().as_ref(), &external, audio, number(&query, "seconds", 0));
    text(PLAYLIST, list)
}

/// Get the list of video segments
#[utoipa::path(get, path = "/gst/{hash}/video.m3u8", tag = "GStreamer",
    params(
        ("hash" = String, Path, description = "Name of the task"),
        ("audio" = Option<i64>, Query, description = "Number of the audio track"),
        ("seconds" = Option<i64>, Query, description = "Where to start"),
    ),
    responses(
        (status = 200, description = "Playlist", body = String, content_type = "application/vnd.apple.mpegurl"),
        (status = 404, description = "There is no such task"),
    ))]
pub async fn video(State(app): State<Arc<App>>, Path(id): Path<String>, RawQuery(query): RawQuery) -> Response {
    let Some(task) = app.gst.find(&id) else { return (StatusCode::NOT_FOUND, NO_CACHE).into_response() };
    let query = Query::new(query.as_deref());
    text(PLAYLIST, playlist::video(&task.film, index_at(&task, &query), number(&query, "audio", task.film.audio)))
}

/// Get the start of the MP4 file
#[utoipa::path(get, path = "/gst/{hash}/init.mp4", tag = "GStreamer",
    params(
        ("hash" = String, Path, description = "Name of the task"),
        ("audio" = Option<i64>, Query, description = "Number of the audio track"),
        ("seconds" = Option<i64>, Query, description = "Where to start"),
    ),
    responses(
        (status = 200, description = "What all segments need", body = Vec<u8>, content_type = "video/mp4"),
        (status = 404, description = "There is no such task"),
        (status = 502, description = "The film cannot be converted"),
    ))]
pub async fn init(State(app): State<Arc<App>>, Path(id): Path<String>, RawQuery(query): RawQuery) -> Response {
    let Some(task) = app.gst.find(&id) else { return (StatusCode::NOT_FOUND, NO_CACHE).into_response() };
    let query = Query::new(query.as_deref());
    if let Err(err) = task.ensure_init(number(&query, "audio", task.film.audio), index_at(&task, &query)).await {
        return task_failure(&task, "init.mp4 preparation", &err);
    }
    match task.init() {
        Some(data) => text("video/mp4", data),
        None => task_failure(&task, "init.mp4 response", &Error::NotReady),
    }
}

/// `5.m4s` in the segment `5`
fn segment_index(path: &str) -> Option<usize> {
    let index = path.strip_suffix(".m4s").unwrap_or(path).parse::<i64>().ok()?;
    usize::try_from(index).ok()
}

/// Get a segment of the film
#[utoipa::path(get, path = "/gst/{hash}/seg/{segment}", tag = "GStreamer",
    params(
        ("hash" = String, Path, description = "Name of the task"),
        ("segment" = String, Path, description = "Its number and `.m4s`"),
        ("audio" = Option<i64>, Query, description = "Number of the audio track"),
        ("Range" = Option<String>, Header, description = "One part of it"),
    ),
    responses(
        (status = 200, description = "Video and audio", body = Vec<u8>, content_type = "video/mp4"),
        (status = 206, description = "The part that was asked for", body = Vec<u8>, content_type = "video/mp4"),
        (status = 400, description = "Not a number"),
        (status = 404, description = "There is no such task"),
        (status = 416, description = "There is no such part"),
        (status = 502, description = "The film cannot be converted"),
    ))]
pub async fn segment(
    State(app): State<Arc<App>>,
    Path(path): Path<Vec<String>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let (id, name) = (path.first().map_or("", String::as_str), path.get(1).map_or("", String::as_str));
    let Some(task) = app.gst.find(id) else { return (StatusCode::NOT_FOUND, NO_CACHE).into_response() };
    let Some(index) = segment_index(name) else { return (StatusCode::BAD_REQUEST, NO_CACHE).into_response() };
    let audio = number(&Query::new(query.as_deref()), "audio", task.film.audio);
    if !task.has_init()
        && let Err(err) = task.ensure_init(audio, index).await
    {
        return task_failure(&task, &format!("segment {index} init"), &err);
    }
    match task.segment(index, audio).await {
        Ok(segment) if segment.len() > 0 => segment_response(segment, headers.get(header::RANGE)),
        Ok(_) => task_failure(&task, &format!("segment {index} response"), &Error::NotReady),
        Err(err) => task_failure(&task, &format!("segment {index} response"), &err),
    }
}

fn segment_response(segment: Segment, range: Option<&HeaderValue>) -> Response {
    let total = segment.len();
    let head = [(header::CONTENT_TYPE, "video/mp4"), (header::ACCEPT_RANGES, "bytes")];
    let Some(range) = range.filter(|range| !range.is_empty()) else {
        return (NO_CACHE, head, [(header::CONTENT_LENGTH, total)], parts_of(segment, 0..total)).into_response();
    };
    let Some(range) = range.to_str().ok().and_then(|range| parse_range(range, total)) else {
        let range = [(header::CONTENT_RANGE, format!("bytes */{total}"))];
        return (StatusCode::RANGE_NOT_SATISFIABLE, NO_CACHE, head, range).into_response();
    };
    let place = [
        (header::CONTENT_RANGE, format!("bytes {}-{}/{total}", range.start, range.end - 1)),
        (header::CONTENT_LENGTH, (range.end - range.start).to_string()),
    ];
    (StatusCode::PARTIAL_CONTENT, NO_CACHE, head, place, parts_of(segment, range)).into_response()
}

fn parts_of(segment: Segment, range: Range<usize>) -> Body {
    let mut start = 0;
    let parts = segment.parts.into_iter().filter_map(move |part| {
        let place = start..start + part.len();
        start = place.end;
        let (from, to) = (range.start.max(place.start), range.end.min(place.end));
        (from < to).then(|| Ok::<_, std::convert::Infallible>(part.slice(from - place.start..to - place.start)))
    });
    Body::from_stream(futures_util::stream::iter(parts.collect::<Vec<_>>()))
}

/// Reads a header with one range. Unlike those of other files, a wrong one is refused.
fn parse_range(range: &str, total: usize) -> Option<Range<usize>> {
    let (first, last) = range.strip_prefix("bytes=")?.trim().split_once('-')?;
    let (first, last) = (Some(first).filter(|text| !text.is_empty()), Some(last).filter(|text| !text.is_empty()));
    let number = |text: &str| usize::try_from(text.parse::<i64>().ok()?).ok();
    let range = match (first, last) {
        (Some(first), None) => number(first)?..total,
        (Some(first), Some(last)) => number(first)?..number(last)?.saturating_add(1).min(total),
        (None, Some(length)) => total.saturating_sub(number(length)?)..total,
        (None, None) => return None,
    };
    (range.start < range.end).then_some(range)
}

/// Get subtitles
///
/// `<track>.m3u8` is the list of their segments, `<track>/<segment>.vtt` one of these.
#[utoipa::path(get, path = "/gst/{hash}/subs/{subtitle}", tag = "GStreamer",
    params(
        ("hash" = String, Path, description = "Name of the task"),
        ("subtitle" = String, Path, description = "Number of the track and `.m3u8`, or with the number of a segment and `.vtt`"),
    ),
    responses(
        (status = 200, description = "Playlist or WebVTT", body = String, content_type = "text/vtt"),
        (status = 400, description = "Not a number"),
        (status = 404, description = "There is no such task"),
    ))]
pub async fn subtitles(State(app): State<Arc<App>>, Path(path): Path<Vec<String>>) -> Response {
    let (id, name) = (path.first().map_or("", String::as_str), path.get(1).map_or("", String::as_str));
    let Some(task) = app.gst.find(id) else { return (StatusCode::NOT_FOUND, NO_CACHE).into_response() };
    let index = |text: &str| usize::try_from(text.parse::<i64>().ok()?).ok();
    match (name.split_once('/'), name.strip_suffix(".m3u8")) {
        (None, Some(track)) => {
            if let Some(track) = index(track) {
                return text(PLAYLIST, playlist::subtitles(&task.film, track));
            }
        }
        (Some((track, segment)), _) => {
            if let (Some(track), Some(segment)) = (index(track), segment.strip_suffix(".vtt").and_then(index)) {
                return text("text/vtt; charset=utf-8", task.subtitle_segment(track, segment).await);
            }
        }
        (None, None) => {}
    }
    (StatusCode::BAD_REQUEST, NO_CACHE).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_segments() {
        assert_eq!((segment_index("5.m4s"), segment_index("0"), segment_index("+7.m4s")), (Some(5), Some(0), Some(7)));
        assert!(["", ".m4s", "-1.m4s", "a/5.m4s", "5.mp4", "99999999999999999999"].into_iter().all(|path| segment_index(path).is_none()));
    }

    #[test]
    fn ranges() {
        let range = |text: &str| parse_range(text, 100);
        assert_eq!((range("bytes=0-"), range("bytes=10-19"), range("bytes=90-500")), (Some(0..100), Some(10..20), Some(90..100)));
        assert_eq!((range("bytes=-10"), range("bytes=-500")), (Some(90..100), Some(0..100)));
        for wrong in ["", "bytes=", "bytes=-", "bytes=-0", "bytes=100-", "bytes=5-4", "bytes=0-1,5-6", "items=0-1", "bytes=a-b"] {
            assert_eq!(range(wrong), None, "{wrong}");
        }
        assert_eq!(parse_range("bytes=0-", 0), None);
    }

    #[tokio::test]
    async fn parts_of_segments() {
        let segment = Segment { parts: ["abc", "", "def", "gh"].map(Bytes::from).to_vec(), start_ns: 0, end_ns: 1 };
        for (range, want) in [(0..8, "abcdefgh"), (2..4, "cd"), (3..6, "def"), (7..8, "h")] {
            let body = axum::body::to_bytes(parts_of(segment.clone(), range), 100).await.unwrap();
            assert_eq!(body, want);
        }
        let response = segment_response(segment, Some(&HeaderValue::from_static("bytes=6-")));
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        let header = |name| response.headers().get(name).unwrap().to_str().unwrap();
        assert_eq!((header(header::CONTENT_RANGE), header(header::CONTENT_LENGTH)), ("bytes 6-7/8", "2"));
    }
}
