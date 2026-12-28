//! The log of the server.

use super::{ErrorBody, error, json};
use crate::app::App;
use crate::gojson::{self, GoFields};
use crate::logging::{self, Level, recent};
use crate::web::query::Query;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;
use utoipa::ToSchema;

#[derive(Serialize, ToSchema)]
pub struct Logs {
    /// What is logged now: `debug`, `info`, `warn`, `error` or `none`
    level: Level,
    /// Always `text`
    format: &'static str,
    /// How many lines the server remembers
    capacity: usize,
    /// The parts of the server these lines are from
    subsystems: BTreeSet<String>,
    entries: Vec<recent::Entry>,
}

/// The last lines of the log
///
/// Oldest first. Addresses in them are cut down to the host, so there are no keys in them.
#[utoipa::path(get, path = "/logs", tag = "API", security(("BasicAuth" = [])),
    params(("level" = Option<String>, Query, description = "This level and the more important ones: debug (default), info, warn or error"),
        ("sub" = Option<String>, Query, description = "Only this part of the server, for example engine"),
        ("q" = Option<String>, Query, description = "Only lines with this text, in any case"),
        ("limit" = Option<i64>, Query, description = "Only the newest (default 200)")),
    responses((status = 200, description = "Lines and the level", body = Logs),
        (status = 400, description = "Unknown level or wrong limit", body = ErrorBody)))]
pub async fn logs(uri: Uri) -> Response {
    let query = Query::new(uri.query());
    let level = match query.get("level") {
        "" => None,
        name => match Level::parse(name) {
            Some(level) => Some(level),
            None => return error(StatusCode::BAD_REQUEST, WRONG_LEVEL),
        },
    };
    let limit = match query.get("limit") {
        "" => 200,
        number => match number.parse() {
            Ok(limit) if limit > 0 => limit,
            _ => return error(StatusCode::BAD_REQUEST, "limit must be a positive integer"),
        },
    };
    let entries = recent::find(&recent::Filter { level, sub: query.get("sub"), text: query.get("q"), limit });
    json(StatusCode::OK, &Logs { level: logging::level(), format: "text", capacity: recent::CAPACITY, subsystems: recent::parts(), entries })
}

const WRONG_LEVEL: &str = "level must be debug, info, warn, error or none";

#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
#[serde(default)]
pub struct LogLevel {
    /// `debug`, `info`, `warn`, `error` or `none`
    #[schema(example = "debug")]
    level: String,
}

impl GoFields for LogLevel {
    const FIELDS: &'static [&'static str] = &["level"];
}

/// Changes how much is logged
///
/// Until the server is restarted or the setting `EnableDebug` is switched.
#[utoipa::path(post, path = "/logs/level", tag = "API", security(("BasicAuth" = [])), request_body = LogLevel,
    responses((status = 200, description = "The new level", body = LogLevel), (status = 400, description = "Unknown level", body = ErrorBody),
        (status = 403, description = "Read-only mode", body = ErrorBody),
        (status = 409, description = "The variable `RUST_LOG` decides about it", body = ErrorBody)))]
pub async fn set_level(State(app): State<Arc<App>>, body: Bytes) -> Response {
    if app.store.read_only() {
        return error(StatusCode::FORBIDDEN, "Read-only mode");
    }
    let level = match gojson::decode::<LogLevel>(&body) {
        Ok(request) => Level::parse(&request.level),
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let Some(level) = level else { return error(StatusCode::BAD_REQUEST, WRONG_LEVEL) };
    if !logging::set_level(level) {
        return error(StatusCode::CONFLICT, "the variable RUST_LOG decides what is logged");
    }
    tracing::info!("Log level: {}", level.name());
    json(StatusCode::OK, &LogLevel { level: level.name().to_owned() })
}

/// Downloads the log
///
/// The file of `--logpath`, or the last lines if the server logs elsewhere.
#[utoipa::path(get, path = "/logs/download", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "The log", content_type = "text/plain", body = String)))]
pub async fn download(State(app): State<Arc<App>>) -> Response {
    let (length, body) = match log_file(&app).await {
        Some((length, body)) => (length, body),
        None => {
            let lines = recent::find(&recent::Filter { limit: usize::MAX, ..Default::default() });
            let text: String = lines.into_iter().map(|entry| entry.line + "\n").collect();
            (text.len() as u64, text.into())
        }
    };
    let headers = [
        (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_owned()),
        (header::CONTENT_DISPOSITION, "attachment; filename=\"torrserver.log\"".to_owned()),
        (header::CONTENT_LENGTH, length.to_string()),
    ];
    (headers, body).into_response()
}

async fn log_file(app: &App) -> Option<(u64, Body)> {
    let path = app.args.log_path.as_deref()?;
    // opening a pipe would wait for somebody to write to it
    if !tokio::fs::metadata(path).await.ok()?.is_file() {
        return None;
    }
    let file = tokio::fs::File::open(path).await.ok()?;
    let length = file.metadata().await.ok()?.len();
    // it goes on growing
    Some((length, Body::from_stream(ReaderStream::new(file.take(length)))))
}
