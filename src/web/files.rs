//! `/files`: a folder of the user's choice, `media` in the data directory. It is a link that
//! `POST /files` sets, so that Media Station X can play what is not a torrent.

use super::api::{blocking, json};
use super::content::{self, Meta, Source};
use super::routes::{Access, Routes};
use crate::app::App;
use crate::gojson;
use crate::security::redirect::html_escape;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::{BufMut, Bytes, BytesMut};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, percent_encode};
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::UNIX_EPOCH;
use std::{fs, io};
use tokio::io::AsyncSeek;
use tokio_util::io::poll_read_buf;

const PREFIX: &str = "/files/";
const INDEX: &str = "index.html";

/// What Go leaves as it is in a path
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-').remove(b'_').remove(b'.').remove(b'~')
    .remove(b'$').remove(b'&').remove(b'+').remove(b',').remove(b'/').remove(b':').remove(b';').remove(b'=').remove(b'@');

pub fn add_routes(routes: Routes) -> Routes {
    routes
        .get("/files", Access::Authorized, target)
        .post("/files", Access::Authorized, set_target)
        .get_or_head(PREFIX, Access::Authorized, serve)
        .get_or_head("/files/{*path}", Access::Authorized, serve)
}

fn link(app: &App) -> PathBuf {
    app.store.dir().join("media")
}

/// Which folder is shared.
async fn target(State(app): State<Arc<App>>) -> Response {
    match blocking(&app, |app| fs::read_link(link(app))).await {
        Ok(target) => json(StatusCode::OK, &target.to_string_lossy()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => json(StatusCode::OK, ""),
        // a real folder
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, [(header::CONTENT_TYPE, "application/json; charset=utf-8")]).into_response(),
    }
}

async fn set_target(State(app): State<Arc<App>>, body: Bytes) -> Response {
    let target = match gojson::decode_value(&body) {
        Ok(Value::String(target)) => target,
        Ok(Value::Null) => String::new(),
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    blocking(&app, move |app| {
        let link = link(app);
        if let Err(err) = remove(&link) {
            tracing::error!("Cannot remove {}: {err}", link.display());
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
        if target.is_empty() {
            tracing::info!("/files: nothing is shared any more");
            return StatusCode::OK;
        }
        if !Path::new(&target).is_dir() {
            tracing::warn!("/files: {target} is not a folder");
            return StatusCode::BAD_REQUEST;
        }
        match symlink(Path::new(&target), &link) {
            Ok(()) => {
                tracing::info!("/files: {target} is shared");
                StatusCode::OK
            }
            Err(err) => {
                tracing::error!("Cannot link {} to {target}: {err}", link.display());
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    })
    .await
    .into_response()
}

/// Deletes a link or an empty folder.
fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => fs::remove_dir(path).map_err(|_| err),
        _ => Ok(()),
    }
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[cfg(unix)]
fn as_path(name: &[u8]) -> Option<&OsStr> {
    use std::os::unix::ffi::OsStrExt;
    (!name.contains(&0)).then(|| OsStr::from_bytes(name))
}

#[cfg(windows)]
fn as_path(name: &[u8]) -> Option<&OsStr> {
    let is_plain = !name.iter().any(|byte| matches!(byte, 0 | b'\\' | b':'));
    std::str::from_utf8(name).ok().filter(|_| is_plain).map(OsStr::new)
}

enum Found {
    File { name: String, file: fs::File, size: u64, modified: i64 },
    Folder { page: String, modified: i64 },
    /// To the address with the right end
    Redirect(String),
}

/// The rules of Go's `http.FileServer`.
async fn serve(State(app): State<Arc<App>>, request: Request) -> Response {
    let (request, _) = request.into_parts();
    let path: Vec<u8> = percent_decode_str(request.uri.path().strip_prefix(PREFIX).unwrap_or_default()).collect();
    let found = blocking(&app, move |app| find(&link(app), &path)).await;
    match found {
        Ok(Found::Redirect(location)) => {
            let query = request.uri.query().filter(|query| !query.is_empty()).map(|query| format!("?{query}")).unwrap_or_default();
            (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, content::text_header(&(location + &query)))]).into_response()
        }
        Ok(Found::File { name, file, size, modified }) => {
            let meta = Meta { name: &name, modified, headers: HeaderMap::new() };
            content::serve(&request.method, &request.headers, meta, Disk::new(file, size)).await
        }
        Ok(Found::Folder { modified, .. }) if content::is_unchanged(&request.headers, modified) => StatusCode::NOT_MODIFIED.into_response(),
        Ok(Found::Folder { page, modified }) => {
            let mut headers = HeaderMap::from_iter([
                (header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8")),
                (header::CONTENT_LENGTH, page.len().into()),
            ]);
            headers.extend(content::http_date(modified).map(|date| (header::LAST_MODIFIED, date)));
            (headers, if request.method == Method::HEAD { Body::empty() } else { page.into() }).into_response()
        }
        Err(err) => {
            tracing::debug!("{}: {err}", request.uri.path());
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

fn find(root: &Path, path: &[u8]) -> io::Result<Found> {
    let mut names: Vec<&[u8]> = Vec::new();
    for name in path.split(|byte| *byte == b'/') {
        match name {
            b"" | b"." => {}
            b".." => drop(names.pop()),
            name => names.push(name),
        }
    }
    let mut full = root.to_owned();
    for name in &names {
        full.push(as_path(name).ok_or(io::ErrorKind::InvalidInput)?);
    }
    let mut metadata = fs::metadata(&full)?;
    let wants_folder = path.is_empty() || path.ends_with(b"/");
    let last = path.split(|byte| *byte == b'/').rfind(|name| !name.is_empty()).unwrap_or_default();
    if path == INDEX.as_bytes() || path.ends_with(b"/index.html") {
        return Ok(Found::Redirect("./".to_owned()));
    }
    if metadata.is_dir() && !wants_folder {
        return Ok(Found::Redirect(href(last) + "/"));
    }
    if !metadata.is_dir() && wants_folder {
        return Ok(Found::Redirect(format!("../{}", percent_encode(last, PATH))));
    }
    if metadata.is_dir() {
        let index = full.join(INDEX);
        match fs::metadata(&index) {
            Ok(found) if found.is_file() => (full, metadata) = (index, found),
            _ => return Ok(Found::Folder { page: listing(&full)?, modified: modified(&metadata) }),
        }
    }
    if !metadata.is_file() {
        return Err(io::Error::other("neither a file nor a folder"));
    }
    let name = full.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Ok(Found::File { name, file: fs::File::open(&full)?, size: metadata.len(), modified: modified(&metadata) })
}

fn modified(metadata: &fs::Metadata) -> i64 {
    let since = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    since.and_then(|since| since.as_secs().try_into().ok()).unwrap_or_default()
}

fn listing(folder: &Path) -> io::Result<String> {
    let mut entries: Vec<_> = fs::read_dir(folder)?.filter_map(Result::ok).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    let mut page = "<!doctype html>\n<meta name=\"viewport\" content=\"width=device-width\">\n<pre>\n".to_owned();
    for entry in entries {
        let end = if entry.file_type().is_ok_and(|kind| kind.is_dir()) { "/" } else { "" };
        let name = entry.file_name();
        page += &format!("<a href=\"{}{end}\">{}{end}</a>\n", href(name.as_encoded_bytes()), html_escape(&name.to_string_lossy()));
    }
    Ok(page + "</pre>\n")
}

/// A relative link. What is before a colon would be a scheme.
fn href(name: &[u8]) -> String {
    format!("{}{}", if name.contains(&b':') { "./" } else { "" }, percent_encode(name, PATH))
}

/// A file on the disk as a source of content.
struct Disk {
    file: tokio::fs::File,
    size: u64,
    seek: Seek,
    buffer: BytesMut,
}

enum Seek {
    Done,
    Wanted(u64),
    Started,
}

impl Disk {
    fn new(file: fs::File, size: u64) -> Self {
        Self { file: file.into(), size, seek: Seek::Done, buffer: BytesMut::new() }
    }
}

impl Source for Disk {
    fn size(&self) -> u64 {
        self.size
    }

    fn seek(&mut self, position: u64) {
        self.seek = Seek::Wanted(position);
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, max: usize) -> Poll<io::Result<Bytes>> {
        let mut file = Pin::new(&mut self.file);
        if let Seek::Wanted(position) = self.seek {
            // it cannot start while the file is busy
            ready!(file.as_mut().poll_complete(cx))?;
            file.as_mut().start_seek(io::SeekFrom::Start(position))?;
            self.seek = Seek::Started;
        }
        if let Seek::Started = self.seek {
            ready!(file.as_mut().poll_complete(cx))?;
            self.seek = Seek::Done;
        }
        self.buffer.reserve(max);
        ready!(poll_read_buf(file, cx, &mut (&mut self.buffer).limit(max)))?;
        Poll::Ready(Ok(self.buffer.split().freeze()))
    }
}
