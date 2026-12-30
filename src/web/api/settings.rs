//! Server settings and where they are stored.

use super::{ErrorBody, blocking, error, json};
use crate::app::App;
use crate::config::{BtSets, StoragePreferences, TmdbConfig};
use crate::gojson::{self, GoFields};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use utoipa::ToSchema;

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default)]
pub struct SettingsRequest {
    /// `get`, `set` or `def` (back to defaults)
    #[schema(example = "get")]
    action: String,
    /// All settings, for `set`: a missing field is set to zero
    sets: Option<BtSets>,
}

impl GoFields for SettingsRequest {
    const FIELDS: &'static [&'static str] = &["action", "sets"];
}

/// Get / Set server settings
#[utoipa::path(post, path = "/settings", tag = "API", security(("BasicAuth" = [])), request_body = SettingsRequest,
    responses(
        (status = 200, description = "The settings for `get`, otherwise nothing", body = BtSets),
        (status = 400, description = "Unknown action or no settings given", body = ErrorBody),
        (status = 500, description = "The settings cannot be saved, nothing is changed", body = ErrorBody),
    ))]
pub async fn settings(State(app): State<Arc<App>>, body: Bytes) -> Response {
    let Ok(mut value) = gojson::decode_value(&body) else { return error(StatusCode::BAD_REQUEST, "invalid JSON") };
    // `sets` has field names of its own, so it is decoded separately
    let sets = value.as_object_mut().and_then(|map| {
        let key = map.keys().find(|key| key.eq_ignore_ascii_case("sets"))?.clone();
        map.remove(&key).filter(|sets| !sets.is_null())
    });
    let decoded = gojson::from_value::<SettingsRequest>(value);
    let decoded = decoded.and_then(|request| Ok((request, sets.map(gojson::from_value::<BtSets>).transpose()?)));
    let (request, sets) = match decoded {
        Ok(decoded) => decoded,
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let changed = match (request.action.as_str(), sets) {
        ("get", _) => return json(StatusCode::OK, &*app.store.sets()),
        ("set", None) => return error(StatusCode::BAD_REQUEST, "sets is empty"),
        ("set", Some(sets)) => app.change_settings(Some(sets)).await,
        ("def", _) => app.change_settings(None).await,
        ("", _) => return error(StatusCode::BAD_REQUEST, "action is empty"),
        (action, _) => return error(StatusCode::BAD_REQUEST, format!("unknown action: {action:?}")),
    };
    match changed {
        Ok(()) => StatusCode::OK.into_response(),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, format!("the settings are not saved: {err}")),
    }
}

/// Get TMDB settings
#[utoipa::path(get, path = "/tmdb/settings", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "TMDB settings", body = TmdbConfig)))]
pub async fn tmdb(State(app): State<Arc<App>>) -> Response {
    json(StatusCode::OK, &app.store.sets().tmdb_settings)
}

/// Get storage settings
///
/// Where settings and viewed files are kept.
#[utoipa::path(get, path = "/storage/settings", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "Storage preferences", body = StoragePreferences)))]
pub async fn storage(State(app): State<Arc<App>>) -> Response {
    json(StatusCode::OK, &blocking(&app, |app| app.store.storage_preferences()).await)
}

/// At least one of the two must be given.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct StorageRequest {
    /// `json` or `bbolt`
    settings: Option<String>,
    /// `json` or `bbolt`
    viewed: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StatusBody {
    #[schema(example = "ok")]
    pub status: &'static str,
}

/// Update storage settings
///
/// Takes effect after a restart, which moves the data.
#[utoipa::path(post, path = "/storage/settings", tag = "API", security(("BasicAuth" = [])),
    request_body(content(
        (StorageRequest = "application/json"),
        (StorageRequest = "application/x-www-form-urlencoded"),
    )),
    responses(
        (status = 200, description = "Saved", body = StatusBody),
        (status = 400, description = "Invalid input", body = ErrorBody),
        (status = 403, description = "Read-only mode", body = ErrorBody),
    ))]
pub async fn update_storage(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Response {
    if app.store.read_only() {
        return error(StatusCode::FORBIDDEN, "Read-only mode");
    }
    let is_form = headers.get(header::CONTENT_TYPE).is_some_and(|value| value == "application/x-www-form-urlencoded");
    // the number of values matters: Go accepts any object that is not empty
    let (request, is_empty) = if is_form {
        let form = serde_urlencoded::from_bytes::<StorageRequest>(&body).unwrap_or_default();
        let given = |value: Option<String>| value.filter(|value| !value.is_empty());
        let request = StorageRequest { settings: given(form.settings), viewed: given(form.viewed) };
        let is_empty = request.settings.is_none() && request.viewed.is_none();
        (request, is_empty)
    } else {
        let map = match gojson::decode_value(&body) {
            Ok(Value::Object(map)) => map,
            Ok(Value::Null) => serde_json::Map::new(),
            Ok(_) => return error(StatusCode::BAD_REQUEST, "json: cannot unmarshal: expected an object"),
            Err(err) => return error(StatusCode::BAD_REQUEST, err),
        };
        let text = |name| map.get(name).and_then(Value::as_str).filter(|value| !value.is_empty()).map(str::to_owned);
        (StorageRequest { settings: text("settings"), viewed: text("viewed") }, map.is_empty())
    };
    let is_valid = |value: &Option<String>| value.as_deref().is_none_or(|value| matches!(value, "json" | "bbolt"));
    if !is_valid(&request.settings) {
        return error(StatusCode::BAD_REQUEST, "Invalid settings storage value");
    }
    if !is_valid(&request.viewed) {
        return error(StatusCode::BAD_REQUEST, "Invalid viewed storage value");
    }
    if is_empty {
        return error(StatusCode::BAD_REQUEST, "No preferences provided");
    }
    let result = blocking(&app, move |app| {
        app.store.set_storage_preferences(request.settings.as_deref(), request.viewed.as_deref())
    });
    match result.await {
        Ok(()) => json(StatusCode::OK, &StatusBody { status: "ok" }),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, err),
    }
}

#[cfg(not(feature = "gst"))]
#[derive(Debug, Serialize, ToSchema)]
pub struct GstreamerSettings {
    /// Whether this build contains GStreamer
    built_in: bool,
}

/// Get GStreamer settings
#[cfg(not(feature = "gst"))]
#[utoipa::path(get, path = "/gst/settings", tag = "GStreamer", security(("BasicAuth" = [])),
    responses((status = 200, description = "Only `built_in` in builds without GStreamer", body = GstreamerSettings)))]
pub async fn gstreamer() -> Response {
    json(StatusCode::OK, &GstreamerSettings { built_in: false })
}

/// Update GStreamer settings
#[cfg(not(feature = "gst"))]
#[utoipa::path(post, path = "/gst/settings", tag = "GStreamer", security(("BasicAuth" = [])),
    responses((status = 404, description = "GStreamer is not built in", body = ErrorBody)))]
pub async fn update_gstreamer() -> Response {
    error(StatusCode::NOT_FOUND, "gstreamer is not built in")
}
