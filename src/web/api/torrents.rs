//! Adding, listing and changing torrents.

use super::{ErrorBody, error, json};
use crate::app::App;
use crate::engine::metainfo::{Spec, parse_hash};
use crate::gojson::{self, GoFields};
use crate::library::entry::Entry;
use crate::library::status::{CacheState, TorrentStatus};
use crate::library::{Details, link};
use axum::body::Bytes;
use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa::ToSchema;

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default)]
pub struct TorrentsRequest {
    /// `add`, `get`, `set`, `rem`, `list`, `drop` or `wipe`
    #[schema(example = "list")]
    action: String,
    /// For `add`: magnet, hash, `torrs://`, or address of a .torrent file
    link: String,
    /// For `get`, `set`, `rem` and `drop`
    hash: String,
    title: String,
    /// The web UI knows `movie`, `tv`, `music` and `other`
    category: String,
    /// Address of an image
    poster: String,
    /// Anything the client wants to keep
    data: String,
    /// For `add`
    save_to_db: bool,
}

impl GoFields for TorrentsRequest {
    const FIELDS: &'static [&'static str] = &["action", "link", "hash", "title", "category", "poster", "data", "save_to_db"];
}

/// Handle torrents informations
///
/// Allow to list, add, remove, get, set, drop, wipe torrents on server.
/// The action depends of what has been asked.
#[utoipa::path(post, path = "/torrents", tag = "API", security(("BasicAuth" = [])), request_body = TorrentsRequest,
    responses(
        (status = 200, description = "A list for `list`, the torrent for `add` and `get`, otherwise nothing", body = Vec<TorrentStatus>),
        (status = 400, description = "Unknown action or missing link or hash", body = ErrorBody),
        (status = 404, description = "No such torrent", body = ErrorBody),
    ))]
pub async fn torrents(State(app): State<Arc<App>>, body: Bytes) -> Response {
    let request = match gojson::decode::<TorrentsRequest>(&body) {
        Ok(request) => request,
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let library = &app.library;
    match request.action.as_str() {
        "add" => return add(&app, request).await,
        "list" => {
            let list: Vec<_> = library.list().await.iter().map(|found| found.status()).collect();
            return json(StatusCode::OK, &list);
        }
        "wipe" => {
            for found in library.list().await {
                if let Ok(hash) = parse_hash(&found.status().hash) {
                    app.remove_torrent(hash).await;
                }
            }
        }
        "get" | "set" | "rem" | "drop" if request.hash.is_empty() => return error(StatusCode::BAD_REQUEST, "hash is empty"),
        "get" => {
            let found = match parse_hash(&request.hash) {
                Ok(hash) => library.get(hash).await,
                Err(_) => None,
            };
            return match found {
                Some(found) => json(StatusCode::OK, &found.status()),
                None => error(StatusCode::NOT_FOUND, "torrent not found"),
            };
        }
        // a wrong hash is not an error, there is just nothing to do
        "set" => {
            if let Ok(hash) = parse_hash(&request.hash) {
                let TorrentsRequest { title, category, poster, data, .. } = request;
                library.set(hash, Details { title, category, poster, data }).await;
            }
        }
        "rem" => {
            if let Ok(hash) = parse_hash(&request.hash) {
                app.remove_torrent(hash).await;
            }
        }
        "drop" => {
            if let Ok(hash) = parse_hash(&request.hash) {
                app.drop_torrent(hash).await;
            }
        }
        action => return error(StatusCode::BAD_REQUEST, format!("unknown action: {action:?}")),
    }
    StatusCode::OK.into_response()
}

async fn add(app: &Arc<App>, request: TorrentsRequest) -> Response {
    let TorrentsRequest { link, title, category, poster, data, save_to_db, .. } = request;
    if link.is_empty() {
        return error(StatusCode::BAD_REQUEST, "link is empty");
    }
    tracing::info!("add torrent {link}");
    let link = link.replace("&amp;", "&");
    let mut details = Details { title, category, poster, data };
    let spec = if link.starts_with(crate::engine::torrshash::SCHEME) {
        match link::parse_token(&link) {
            Ok((spec, more)) => {
                details.fill_from(&more);
                spec
            }
            Err(err) => return refused("error parse torrshash", err),
        }
    } else {
        match link::parse(&link).await {
            Ok(spec) => spec,
            Err(err) => return refused("error parse link", err),
        }
    };
    let name = link_title(&spec);
    match start(app, spec, details, name, save_to_db).await {
        Ok(status) => json(StatusCode::OK, &status),
        Err(err) => {
            tracing::error!("error add torrent: {err}");
            error(StatusCode::INTERNAL_SERVER_ERROR, format!("error adding torrent: {err}"))
        }
    }
}

fn refused(what: &str, err: impl std::fmt::Display) -> Response {
    tracing::error!("{what}: {err}");
    error(StatusCode::BAD_REQUEST, format!("{what}: {err}"))
}

/// Runs a torrent and finishes the rest in the background: the title may be known only once the
/// info is there.
async fn start(
    app: &Arc<App>,
    spec: Spec,
    details: Details,
    link_name: String,
    save: bool,
) -> Result<TorrentStatus, crate::library::NotConnected> {
    let entry = app.library.add(spec, details).await?;
    let status = entry.status();
    let app = Arc::clone(app);
    tokio::spawn(async move {
        if !entry.ready().await {
            return tracing::error!("error add torrent: timeout connection get torrent info");
        }
        set_title(&entry, &link_name);
        if save {
            app.library.save(&entry).await;
        }
        app.torrents_changed();
    });
    Ok(status)
}

/// The title of a torrent according to its link.
pub fn link_title(spec: &Spec) -> String {
    spec.name.replace("rutor.info", "").replace('_', " ").trim().to_owned()
}

/// Gives a torrent without a title the name from the link, or else its own.
pub fn set_title(entry: &Entry, link_name: &str) {
    let name = if link_name.is_empty() { entry.name() } else { link_name.to_owned() };
    entry.change_details(|details| {
        if details.title.is_empty() {
            details.title = name;
        }
    });
}

#[derive(ToSchema)]
#[allow(dead_code)] // describes the form for the API documentation
pub struct UploadForm {
    /// One or more .torrent files
    #[schema(value_type = String, format = Binary)]
    file: Vec<u8>,
    /// Save to the database if present
    save: Option<String>,
    title: Option<String>,
    category: Option<String>,
    poster: Option<String>,
    data: Option<String>,
}

/// Add .torrent files
///
/// Supports multiple files. Returns array of statuses, or a single one for one file.
#[utoipa::path(post, path = "/torrent/upload", tag = "API", security(("BasicAuth" = [])),
    request_body(content = UploadForm, content_type = "multipart/form-data"),
    responses((status = 200, description = "Torrent statuses", body = Vec<TorrentStatus>), (status = 400, description = "Not a form", body = ErrorBody)))]
pub async fn upload(State(app): State<Arc<App>>, form: Result<Multipart, MultipartRejection>) -> Response {
    let mut form = match form {
        Ok(form) => form,
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let (mut files, mut details, mut save) = (Vec::new(), Details::default(), false);
    loop {
        let field = match form.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(err) => {
                tracing::error!("error upload torrent: {err}");
                return error(StatusCode::BAD_REQUEST, err);
            }
        };
        let (name, file_name) = (field.name().unwrap_or_default().to_owned(), field.file_name().map(str::to_owned));
        let content = match field.bytes().await {
            Ok(content) => content,
            Err(err) => return error(StatusCode::BAD_REQUEST, err),
        };
        let text = || String::from_utf8_lossy(&content).into_owned();
        // the first value counts
        let target = match (file_name, name.as_str()) {
            (Some(file_name), _) => {
                files.push((file_name, content));
                continue;
            }
            (None, "save") => {
                save = true;
                continue;
            }
            (None, "title") => &mut details.title,
            (None, "category") => &mut details.category,
            (None, "poster") => &mut details.poster,
            (None, "data") => &mut details.data,
            _ => continue,
        };
        if target.is_empty() {
            *target = text();
        }
    }
    let mut statuses = Vec::new();
    for (name, content) in files {
        tracing::info!("add .torrent {name}");
        let result = match Spec::from_torrent(&content) {
            Ok(spec) => start(&app, spec, details.clone(), String::new(), save).await.map_err(|err| err.to_string()),
            Err(err) => Err(err.to_string()),
        };
        match result {
            Ok(status) => statuses.push(status),
            Err(err) => tracing::error!("error upload torrent: {err}"),
        }
    }
    match &statuses[..] {
        [] => json(StatusCode::OK, &None::<TorrentStatus>),
        [status] => json(StatusCode::OK, status),
        statuses => json(StatusCode::OK, statuses),
    }
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default)]
pub struct CacheRequest {
    /// `get`
    #[schema(example = "get")]
    action: String,
    hash: String,
    /// Only look: neither start the torrent nor keep it running
    peek: bool,
}

impl GoFields for CacheRequest {
    const FIELDS: &'static [&'static str] = &["action", "hash", "peek"];
}

#[derive(Serialize)]
struct Nothing {}

/// Return cache stats
///
/// Keeps the torrent running, and starts it if it is only saved. With `peek` it does neither.
#[utoipa::path(post, path = "/cache", tag = "API", security(("BasicAuth" = [])), request_body = CacheRequest,
    responses((status = 200, description = "Cache stats, empty if the torrent does not run or its info is not there yet", body = CacheState),
        (status = 400, description = "Unknown action or no hash", body = ErrorBody),
        (status = 404, description = "No such torrent", body = ErrorBody)))]
pub async fn cache(State(app): State<Arc<App>>, body: Bytes) -> Response {
    let request = match gojson::decode::<CacheRequest>(&body) {
        Ok(request) if request.action != "get" => return error(StatusCode::BAD_REQUEST, format!("unknown action: {:?}", request.action)),
        Ok(request) if request.hash.is_empty() => return error(StatusCode::BAD_REQUEST, "hash is empty"),
        Ok(request) => request,
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let found = match parse_hash(&request.hash) {
        // our page asks as long as it is open, which must not keep a torrent that nobody watches
        Ok(hash) if request.peek => app.library.find(hash).await,
        // players rely on this to keep a torrent while they are paused
        Ok(hash) => app.library.get(hash).await,
        Err(_) => None,
    };
    match found {
        None => error(StatusCode::NOT_FOUND, "torrent not found"),
        Some(crate::library::Found::Live(entry)) if let Some(state) = entry.cache_state() => json(StatusCode::OK, &state),
        Some(_) => json(StatusCode::OK, &Nothing {}),
    }
}

/// Torrent client status
///
/// Describes all torrents and connections as text for people.
#[utoipa::path(get, path = "/stat", tag = "Pages", security(("BasicAuth" = [])),
    responses((status = 200, description = "Torrent client status", body = String, content_type = "text/plain")))]
pub async fn status(State(app): State<Arc<App>>) -> Response {
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], app.library.engine_status().await).into_response()
}
