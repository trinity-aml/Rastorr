//! External subtitles of a video.

use super::{ErrorBody, error, json};
use super::stream::{file_index, known};
use crate::app::App;
use crate::engine::cache::ReaderKind;
use crate::engine::metainfo::TorrentFile;
use crate::library::entry::Entry;
use crate::library::status::file_stats;
use crate::subs::{self, Encoding, Track};
use crate::web::query::Query;
use axum::extract::{Path, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use utoipa::ToSchema;

/// How long the data of a subtitle file may take
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Serialize, ToSchema)]
pub struct TrackLink {
    #[serde(flatten)]
    track: Track,
    /// Relative link: prepend scheme and host
    url: String,
}

/// External subtitles of a video file
///
/// Without `track`: list external subtitle tracks found in the torrent for the given video file.
/// With `track`: return that subtitle file, by default converted to WebVTT.
#[utoipa::path(get, path = "/subs/{hash}/{id}", tag = "API",
    params(
        ("hash" = String, Path, description = "Torrent infohash"),
        ("id" = String, Path, description = "Video file index in torrent"),
        ("track" = Option<i64>, Query, description = "Subtitle file index (from the list)"),
        ("format" = Option<String>, Query, description = "vtt (default) or original (no conversion)"),
        ("encoding" = Option<String>, Query, description = "Output encoding, default utf8 (also: windows-1251)"),
    ),
    responses(
        (status = 200, description = "List of tracks (JSON) or WebVTT", body = Vec<TrackLink>),
        (status = 400, description = "Wrong parameters, or the file is not a video", body = ErrorBody),
        (status = 404, description = "No such torrent, file or track", body = ErrorBody),
        (status = 422, description = "The subtitles cannot be converted", body = ErrorBody),
        (status = 504, description = "The data has not arrived in time", body = ErrorBody),
    ))]
pub async fn subtitles(State(app): State<Arc<App>>, Path((hash, id)): Path<(String, String)>, request: Parts) -> Response {
    match find(&app, &hash, &id, &request).await {
        Ok(response) | Err(response) => response,
    }
}

async fn find(app: &Arc<App>, hash: &str, id: &str, request: &Parts) -> Result<Response, Response> {
    let entry = known(app, request, hash, StatusCode::NOT_FOUND).await?;
    let info = entry.info().ok_or_else(|| error(StatusCode::NOT_FOUND, "torrent not found"))?;
    let id = file_index(&entry, id).ok_or_else(|| error(StatusCode::BAD_REQUEST, "file \"index\" is wrong"))?;
    let video = info.file(id).ok_or_else(|| error(StatusCode::NOT_FOUND, "video file not found"))?;
    if !subs::is_video(&video.path) {
        return Err(error(StatusCode::BAD_REQUEST, "file is not a video"));
    }
    let tracks = subs::tracks(&video.path, &file_stats(&info));

    let query = Query::new(request.uri.query());
    if query.get("track").is_empty() {
        let link = |track: Track| TrackLink { url: format!("/subs/{}/{id}?track={}", entry.hash(), track.index), track };
        return Ok(json(StatusCode::OK, &tracks.into_iter().map(link).collect::<Vec<_>>()));
    }
    let index: i64 = query.get("track").parse().map_err(|_| error(StatusCode::BAD_REQUEST, "\"track\" is wrong"))?;
    let track = tracks.iter().find(|track| usize::try_from(index) == Ok(track.index));
    let track = track.and_then(|track| Some((track, info.file(track.index)?)));
    let (track, file) = track.ok_or_else(|| error(StatusCode::NOT_FOUND, "subtitle track not found"))?;
    // checked before waiting for the data
    let is_converted = match &*query.get("format").to_lowercase() {
        "vtt" => true,
        "original" => false,
        "" if !query.has("format") => true,
        _ => return Err(error(StatusCode::BAD_REQUEST, "\"format\" must be \"vtt\" or \"original\"")),
    };
    let encoding = Encoding::parse(query.get("encoding"))
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, format!("unknown encoding: {:?}", query.get("encoding"))))?;

    let data = tokio::time::timeout(TIMEOUT, read(&entry, file)).await.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
    let data = data.map_err(|err| {
        tracing::error!("subs: read file {} ({}) failed: {err}", track.index, track.name);
        let status = if err.kind() == io::ErrorKind::TimedOut { StatusCode::GATEWAY_TIMEOUT } else { StatusCode::INTERNAL_SERVER_ERROR };
        error(status, err)
    })?;
    let (kind, text) = if is_converted {
        let text = subs::to_vtt(&data, &track.format).map_err(|err| {
            tracing::error!("subs: convert file {} ({}) failed: {err}", track.index, track.name);
            error(StatusCode::UNPROCESSABLE_ENTITY, err)
        })?;
        ("text/vtt", text)
    } else {
        ("text/plain", subs::decode(&data))
    };
    let kind = format!("{kind}; charset={}", encoding.name());
    Ok(([(header::CONTENT_TYPE, kind)], encoding.encode(text)).into_response())
}

/// Reads a small file as a whole. All its data is checked, even if streams do not wait for that.
async fn read(entry: &Arc<Entry>, file: &TorrentFile) -> io::Result<Vec<u8>> {
    let reader = entry.torrent.reader(file, ReaderKind::Stream { responsive: false });
    let mut reader = reader.ok_or(io::ErrorKind::NotConnected)?;
    let mut data = Vec::new();
    loop {
        let chunk = reader.next_chunk(1 << 20).await?;
        if chunk.is_empty() {
            entry.touch();
            return Ok(data);
        }
        data.extend_from_slice(&chunk);
    }
}
