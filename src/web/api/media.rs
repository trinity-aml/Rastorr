//! Information about media files.

use super::{ErrorBody, error, json};
use crate::app::App;
use crate::ffprobe;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Serialize;
use std::sync::Arc;
use utoipa::ToSchema;

#[derive(Debug, Serialize, ToSchema)]
pub struct FfprobeStatus {
    available: bool,
}

/// ffprobe availability
///
/// Reports whether the ffprobe binary is available. Features that need real media duration (e.g. saving
/// playback position) are only usable when true.
#[utoipa::path(get, path = "/ffp/status", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "Whether ffprobe was found", body = FfprobeStatus)))]
pub async fn status() -> Response {
    json(StatusCode::OK, &FfprobeStatus { available: ffprobe::exists() })
}

/// Gather informations using ffprobe
#[utoipa::path(get, path = "/ffp/{hash}/{id}", tag = "API", security(("BasicAuth" = [])),
    params(("hash" = String, Path, description = "Torrent hash"), ("id" = String, Path, description = "File index in torrent")),
    responses((status = 200, description = "Data returned from ffprobe", body = ffprobe::ProbeData),
        (status = 400, description = "The file cannot be read", body = ErrorBody),
        (status = 404, description = "ffprobe is not installed", body = ErrorBody)))]
pub async fn probe(State(app): State<Arc<App>>, Path((hash, index)): Path<(String, String)>) -> Response {
    if !ffprobe::exists() {
        return error(StatusCode::NOT_FOUND, "ffprobe binary not found");
    }
    // both come from outside and become part of an address
    if !hash.bytes().chain(index.bytes()).all(|byte| byte.is_ascii_alphanumeric()) {
        return error(StatusCode::BAD_REQUEST, "error getting data: wrong hash or index");
    }
    match ffprobe::probe(&format!("{}/play/{hash}/{index}", app.own_url())).await {
        Ok(data) => json(StatusCode::OK, &data),
        Err(err) => error(StatusCode::BAD_REQUEST, format!("error getting data: {err}")),
    }
}
