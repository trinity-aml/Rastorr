//! What the TorrServer plugin of Media Station X needs: `/msx/…`.

use super::api::{blocking, json};
use super::content::text_header;
use super::middleware::{request_host, request_scheme};
use super::query::Query;
use super::routes::{Access, Routes, not_found, redirect};
use crate::app::App;
use crate::engine::metainfo::parse_hash;
use crate::gojson::{self, GoFields};
use crate::http_client::{self, FetchError};
use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The plugin itself
const PLUGIN: &str = "http://tsmsx.yourok.ru";
const START: &str = "menu:request:interaction:{SERVER}@{PREFIX}tsmsx.yourok.ru/start.html";
const POSTERS: &str = "https://v2.sg.media-imdb.com/suggestion/h/";
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ANSWER: usize = 1 << 20;

/// Headers that belong to the connection. Go does not take them from a request either.
const OWN_HEADERS: [HeaderName; 4] = [header::HOST, header::CONTENT_LENGTH, header::TRANSFER_ENCODING, header::TRAILER];

/// What the plugin shows first. It can be changed until the server stops.
pub struct StartPage(Mutex<String>);

impl Default for StartPage {
    fn default() -> Self {
        Self(Mutex::new(START.to_owned()))
    }
}

pub fn add_routes(routes: Routes) -> Routes {
    use Access::Authorized;
    if !routes.app().args.http_auth {
        tracing::warn!(
            "Without --httpauth everybody who can reach this server can see the folder shared at /files/ and choose another one, \
             and request pages through /msx/proxy. Don't expose the port to the internet."
        );
    }
    routes
        .get("/msx/", Authorized, async |State(app): State<Arc<App>>| if app.args.offline { offline() } else { front_page(PLUGIN).await })
        .get("/msx/start.json", Authorized, start)
        .post("/msx/start.json", Authorized, set_start)
        .get("/msx/trn", Authorized, is_saved)
        .post("/msx/trn", Authorized, torrent_state)
        .any("/msx/proxy", Authorized, proxy)
        .get("/msx/imdb/{id}", Authorized, async |State(app): State<Arc<App>>, Path(id): Path<String>| {
            if app.args.offline { offline() } else { poster(POSTERS, &id).await }
        })
}

async fn front_page(url: &str) -> Response {
    match http_client::following_redirects().get(url).timeout(TIMEOUT).send().await {
        Ok(answer) => pass_on(answer),
        Err(err) => failure(err),
    }
}

/// Status, type and content of an answer of another server.
fn pass_on(answer: reqwest::Response) -> Response {
    let status = answer.status();
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, answer.headers().get(header::CONTENT_TYPE).cloned().unwrap_or(HeaderValue::from_static("")));
    if status.is_informational() || matches!(status, StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED) {
        return (status, headers).into_response();
    }
    if let Some(length) = answer.headers().get(header::CONTENT_LENGTH) {
        headers.insert(header::CONTENT_LENGTH, length.clone());
    }
    (status, headers, Body::from_stream(answer.bytes_stream())).into_response()
}

fn offline() -> Response {
    failure(FetchError::Request("the server works offline".to_owned()))
}

fn failure(err: impl Into<FetchError>) -> Response {
    tracing::warn!("Media Station X: {}", err.into());
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

async fn start(State(app): State<Arc<App>>, request: Parts) -> Response {
    let parameter = app.msx_start.0.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let image = format!("{}://{}/logo.png", request_scheme(&request), request_host(&request.uri, &request.headers));
    let page = json!({
        "launcher": {"image": image, "type": "start"},
        "name": "TorrServer",
        "parameter": parameter,
        "version": crate::VERSION,
    });
    json(StatusCode::OK, &page)
}

async fn set_start(State(app): State<Arc<App>>, body: Bytes) -> StatusCode {
    match gojson::decode_value(&body) {
        Ok(Value::String(parameter)) => {
            *app.msx_start.0.lock().unwrap_or_else(PoisonError::into_inner) = parameter;
            StatusCode::OK
        }
        Ok(Value::Null) => StatusCode::OK,
        _ => StatusCode::BAD_REQUEST,
    }
}

async fn is_saved(State(app): State<Arc<App>>, RawQuery(query): RawQuery) -> Response {
    let hash = Query::new(query.as_deref()).get("hash").to_owned();
    let is_saved = !hash.is_empty() && blocking(&app, move |app| app.store.torrents().iter().any(|saved| saved.info_hash.to_string() == hash)).await;
    json(StatusCode::OK, &is_saved)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct StateRequest {
    data: String,
}

impl GoFields for StateRequest {
    const FIELDS: &'static [&'static str] = &["data"];
}

/// Peers of a torrent, to be shown by the player (`?hash=`) or on a tile of a menu.
async fn torrent_state(State(app): State<Arc<App>>, request: Parts, body: Bytes) -> Response {
    let query = Query::new(request.uri.query());
    let hash = query.get("hash");
    if !hash.is_empty() {
        let (state, color) = state(&app, hash).await;
        let color = if color.is_empty() { String::new() } else { format!("{{col:{color}}}") };
        let action = format!("player:label:position:{{VALUE}}{{tb}}{{tb}}{color}{state}");
        return json(StatusCode::OK, &Answer::data(json!({"action": action})));
    }
    let data = match gojson::decode(&body) {
        Ok(StateRequest { data }) => data,
        Err(err) => {
            let mut response = json(StatusCode::BAD_REQUEST, &Answer::error(err.to_string()));
            response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
            return response;
        }
    };
    if data.is_empty() {
        return json(StatusCode::OK, &Answer::error("data is not set".to_owned()));
    }
    let (state, color) = state(&app, data.rsplit(':').next().unwrap_or_default()).await;
    let mut tile = json!({"stamp": state, "stampColor": color});
    if !color.is_empty() {
        let path = percent_decode_str(request.uri.path()).decode_utf8_lossy();
        let action = format!("execute:{}://{}{path}", request_scheme(&request), request_host(&request.uri, &request.headers));
        tile["live"] = json!({"duration": 3000, "over": {"action": action, "data": data}, "type": "airtime"});
    }
    json(StatusCode::OK, &Answer::data(json!({"action": data, "data": tile})))
}

#[derive(Serialize)]
struct Answer {
    response: Reply,
}

#[derive(Serialize)]
struct Reply {
    status: u16,
    text: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

impl Answer {
    fn data(data: Value) -> Self {
        Self { response: Reply { status: 200, text: "OK", message: None, data: Some(data) } }
    }

    fn error(message: String) -> Self {
        Self { response: Reply { status: 400, text: "Bad Request", message: Some(message), data: None } }
    }
}

/// Asked about a saved torrent, the server starts it.
async fn state(app: &App, hash: &str) -> (String, &'static str) {
    let Ok(hash) = parse_hash(hash) else { return Default::default() };
    let Some(found) = app.library.get(hash).await else { return Default::default() };
    let status = found.status();
    let color = match status.stat as u8 {
        4 => "msx-red",
        3 => "msx-green",
        0..=2 => "msx-yellow",
        _ => return Default::default(),
    };
    (format!("{{ico:north}} {} / {} {{ico:south}} {}", status.active_peers, status.total_peers, status.connected_seeders), color)
}

/// Requests a page for the plugin, which cannot do it itself because of the rules for web pages.
async fn proxy(request: Parts, body: Bytes) -> Response {
    let is_known = [Method::GET, Method::HEAD, Method::POST, Method::PUT, Method::PATCH, Method::DELETE, Method::OPTIONS].contains(&request.method);
    if !is_known {
        return not_found();
    }
    let query = Query::new(request.uri.query());
    let url = query.get("url");
    if url.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut headers = HeaderMap::new();
    for (name, value) in query.all("header").filter_map(|header| header.split_once(':')) {
        let Ok(name) = HeaderName::try_from(name) else {
            return failure(FetchError::Request(format!("invalid header field name {name:?}")));
        };
        if !OWN_HEADERS.contains(&name) {
            headers.append(name, text_header(value.trim()));
        }
    }
    let mut page = http_client::following_redirects().request(request.method, url).headers(headers);
    if !body.is_empty() {
        page = page.body(body);
    }
    match page.send().await {
        Ok(answer) => pass_on(answer),
        Err(err) => failure(err),
    }
}

/// Leads to the poster of a film with this IMDb number, or passes on everything known about it
/// if the number ends with `.json`.
async fn poster(base: &str, id: &str) -> Response {
    #[derive(Deserialize)]
    struct Suggestions {
        #[serde(default)]
        d: Vec<Suggestion>,
    }
    #[derive(Deserialize)]
    struct Suggestion {
        i: Option<Image>,
    }
    #[derive(Deserialize)]
    struct Image {
        #[serde(default, rename = "imageUrl")]
        url: String,
    }
    let (name, wants_json) = match id.strip_suffix(".json") {
        Some(name) => (name, true),
        None => (id, false),
    };
    let url = format!("{base}{}.json", super::api::playlist::path_escape(name));
    let answer = match http_client::following_redirects().get(url).timeout(TIMEOUT).send().await {
        Ok(answer) if wants_json || answer.status() != StatusCode::OK => return pass_on(answer),
        Ok(answer) => answer,
        Err(err) => return failure(err),
    };
    let found: Suggestions = match http_client::read_body(answer, MAX_ANSWER).await.map(|body| serde_json::from_slice(&body)) {
        Ok(Ok(found)) => found,
        Ok(Err(err)) => return failure(FetchError::Request(format!("unexpected answer about {name}: {err}"))),
        Err(err) => return failure(err),
    };
    match found.d.into_iter().next().and_then(|first| first.i).filter(|image| !image.url.is_empty()) {
        Some(image) => redirect(&Method::GET, &image.url),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// A site that answers like IMDb.
    fn start_site() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let lines: Vec<String> = BufReader::new(&stream).lines().map(Result::unwrap).take_while(|line| !line.is_empty()).collect();
                let (status, body) = match lines[0].split(' ').nth(1).unwrap() {
                    "/" => ("200 OK", "<html>"),
                    "/tt1.json" => ("200 OK", r#"{"d":[{"i":{"height":9,"imageUrl":"https://i/x.jpg","width":6},"id":"tt1"}],"q":"tt1","v":1}"#),
                    "/tt2.json" => ("200 OK", r#"{"d":[{"id":"tt2"}]}"#),
                    "/tt3.json" => ("200 OK", r#"{"v":1}"#),
                    "/tt4.json" => ("200 OK", "<html>"),
                    path => ("403 Forbidden", path),
                };
                let answer = format!("HTTP/1.1 {status}\r\nContent-Type: a/b\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        base
    }

    async fn read(answer: Response) -> (u16, String, String) {
        let (parts, body) = answer.into_parts();
        let header = |name| parts.headers.get(name).map_or("", |value: &HeaderValue| value.to_str().unwrap());
        let place = format!("{}{}", header(header::LOCATION), if header(header::CONTENT_TYPE) == "a/b" { "passed on" } else { "" });
        (parts.status.as_u16(), place, String::from_utf8(to_bytes(body, 10_000).await.unwrap().into()).unwrap())
    }

    #[tokio::test]
    async fn posters_and_the_front_page_come_from_other_sites() {
        let base = start_site();
        assert_eq!(read(front_page(&base).await).await, (200, "passed on".into(), "<html>".into()));
        let (status, place, _) = read(poster(&base, "tt1").await).await;
        assert_eq!((status, &*place), (301, "https://i/x.jpg"));
        let (status, place, body) = read(poster(&base, "tt1.json").await).await;
        assert!(status == 200 && place == "passed on" && body.starts_with("{\"d\""));
        for (id, status) in [("tt2", 404), ("tt3", 404), ("tt4", 500)] {
            assert_eq!(read(poster(&base, id).await).await, (status, String::new(), String::new()), "{id}");
        }
        assert_eq!(read(poster(&base, "a/../b?c").await).await, (403, "passed on".into(), "/a%2F..%2Fb%3Fc.json".into()));
    }
}
