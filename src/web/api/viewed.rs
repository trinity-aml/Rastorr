//! Viewed files.

use super::{ErrorBody, blocking, error, json};
use crate::app::App;
use crate::config::Viewed;
use crate::gojson::{self, GoFields};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use std::sync::Arc;
use utoipa::ToSchema;

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default)]
pub struct ViewedRequest {
    /// `set`, `rem` or `list`
    #[schema(example = "list")]
    action: String,
    /// Required for `set` and `rem`; without it `list` returns everything
    hash: String,
    /// Starts at 1; `rem` with -1 removes the whole torrent
    file_index: i64,
    /// Playback position in seconds, kept if the setting `TrackTimecode` is on
    timecode: f64,
}

impl GoFields for ViewedRequest {
    const FIELDS: &'static [&'static str] = &["action", "hash", "file_index", "timecode"];
}

/// Set / List / Remove viewed torrents
#[utoipa::path(post, path = "/viewed", tag = "API", security(("BasicAuth" = [])), request_body = ViewedRequest,
    responses((status = 200, description = "The list for `list`, otherwise nothing", body = Vec<Viewed>),
        (status = 400, description = "No hash given", body = ErrorBody)))]
pub async fn viewed(State(app): State<Arc<App>>, body: Bytes) -> Response {
    let request = match gojson::decode::<ViewedRequest>(&body) {
        Ok(request) => request,
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let ViewedRequest { action, hash, file_index, timecode } = request;
    match action.as_str() {
        "list" => return json(StatusCode::OK, &blocking(&app, move |app| app.store.viewed(&hash)).await.unwrap_or_default()),
        "set" | "rem" if hash.is_empty() => return error(StatusCode::BAD_REQUEST, "hash is empty"),
        "set" | "rem" => {
            let file = Viewed { hash, file_index, timecode };
            let result = blocking(&app, move |app| match action.as_str() {
                "set" => app.store.set_viewed(&file),
                _ => app.store.remove_viewed(&file),
            });
            if let Err(err) = result.await {
                tracing::error!("Error saving viewed files: {err}");
            }
        }
        _ => {}
    }
    StatusCode::OK.into_response()
}
