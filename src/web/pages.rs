//! The web UI, embedded into the binary, and the list of magnet links.

use super::api::blocking;
use super::routes::{Access, Routes, not_found};
use crate::app::App;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use md5::{Digest, Md5};
use rust_embed::RustEmbed;
use std::borrow::Cow;
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::ready;
use std::sync::{Arc, LazyLock};
use tower::ServiceExt;
use tower_http::compression::Compression;

/// The directory is chosen by `build.rs`.
#[derive(RustEmbed)]
#[folder = "$TS_WEB_UI_DIR"]
struct Files;

struct Page {
    data: Bytes,
    etag: HeaderValue,
    mime: &'static str,
    immutable: bool,
}

/// Pages by address.
static PAGES: LazyLock<HashMap<String, Page>> = LazyLock::new(|| {
    let page = |name: Cow<'static, str>| {
        let data = match Files::get(&name)?.data {
            Cow::Borrowed(data) => Bytes::from_static(data),
            Cow::Owned(data) => Bytes::from(data),
        };
        let etag = HeaderValue::try_from(format!("\"{}\"", hex::encode(Md5::digest(&data)))).ok()?;
        let path = format!("/{name}");
        let immutable = path.starts_with("/static/");
        Some((path, Page { data, etag, mime: mime(&name), immutable }))
    };
    Files::iter().filter_map(page).collect()
});

fn mime(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |(_, extension)| extension) {
        "html" => "text/html; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "ico" => "image/vnd.microsoft.icon",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

pub fn add_routes(mut routes: Routes) -> Routes {
    for path in PAGES.keys() {
        // browsers fetch the manifest without credentials
        let access = if path == "/site.webmanifest" { Access::Open } else { Access::Authorized };
        routes = routes.get(path, access, compressed_page);
    }
    routes.get("/", Access::Authorized, compressed_page).get("/magnets", Access::Authorized, magnets)
}

async fn compressed_page(request: Request) -> Response {
    // A plain closure: rustc 1.100 fails to build this incrementally with an async one
    let service = Compression::new(tower::service_fn(|request: Request| ready(Ok::<_, Infallible>(page(&request)))));
    match service.oneshot(request).await {
        Ok(response) => response.map(Body::new),
        Err(never) => match never {},
    }
}

/// Names under `/static/` contain a hash of the content, so browsers may keep those files for
/// good. Everything else must be checked again, or a browser shows the old UI after an update.
fn page(request: &Request) -> Response {
    let path = match request.uri().path() {
        "/" => "/index.html",
        path => path,
    };
    let Some(page) = PAGES.get(path) else { return not_found() };
    let cache = if page.immutable { "public, max-age=31536000, immutable" } else { "no-cache" };
    let headers = [(header::CACHE_CONTROL, HeaderValue::from_static(cache)), (header::ETAG, page.etag.clone())];
    if etag_matches(request.headers(), &page.etag) {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    (headers, [(header::CONTENT_TYPE, page.mime)], page.data.clone()).into_response()
}

/// A file of the web UI.
#[cfg(feature = "dlna")]
pub fn content(path: &str) -> Option<Bytes> {
    PAGES.get(path).map(|page| page.data.clone())
}

fn etag_matches(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let given = headers.get(header::IF_NONE_MATCH).and_then(|value| value.to_str().ok()).unwrap_or_default();
    given.split(',').map(str::trim).any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag).as_bytes() == etag.as_bytes())
}

/// Get HTML of magnet links
#[utoipa::path(get, path = "/magnets", tag = "Pages", security(("BasicAuth" = [])),
    responses((status = 200, description = "HTML with magnet links", content_type = "text/html", body = String)))]
pub async fn magnets(State(app): State<Arc<App>>) -> Html<String> {
    let torrents = blocking(&app, |app| app.store.torrents()).await;
    let links = torrents.iter().map(|torrent| {
        // the address is percent-encoded, so it cannot end the attribute
        format!("<p><a href='{}'>magnet:?xt=urn:btih:{}</a></p>", torrent.magnet(), torrent.info_hash)
    });
    Html(format!("<div>{}</div>", links.collect::<String>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_web_ui_is_embedded() {
        assert_eq!(PAGES["/index.html"].mime, "text/html; charset=utf-8");
        // the new page and that of the original have other names
        let is_script = |path: &String| path.starts_with("/static/") && path.ends_with(".js");
        assert!(PAGES.keys().any(is_script));
        assert!(PAGES.values().all(|page| page.mime != "application/octet-stream"));
    }

    /// The table of the Go test `TestEtagMatches`, plus lists.
    #[test]
    fn etags_match_like_go() {
        let etag = HeaderValue::from_static("\"abc\"");
        for (given, want) in [
            ("\"abc\"", true),
            ("W/\"abc\"", true),
            ("\"x\", \"abc\"", true),
            ("*", true),
            ("\"abd\"", false),
            ("abc", false),
            ("", false),
        ] {
            let headers = HeaderMap::from_iter([(header::IF_NONE_MATCH, HeaderValue::from_static(given))]);
            assert_eq!(etag_matches(&headers, &etag), want, "{given}");
        }
        assert!(!etag_matches(&HeaderMap::new(), &etag));
    }
}
