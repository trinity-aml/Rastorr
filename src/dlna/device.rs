//! The HTTP side of the media server: what it is, its icons, control and events.

use super::control::control;
use super::uuid;
use crate::app::App;
use crate::web::content::{self, InMemory, Meta};
use crate::web::middleware::{Peer, access_lists, request_host};
use crate::web::pages;
use crate::web::routes::{not_found, redirect};
use crate::xml::{self, escape};
use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use bytes::Bytes;
use chrono::Utc;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tower_http::catch_panic::CatchPanicLayer;

/// Some players only talk to servers that look like this
pub const SERVER: &str = "Linux/3.4 DLNADOC/1.50 UPnP/1.0 dms/1";
pub const DESCRIPTION: &str = "/rootDesc.xml";
pub const XML: HeaderValue = HeaderValue::from_static("text/xml; charset=\"utf-8\"");

pub const DIRECTORY: &str = "urn:schemas-upnp-org:service:ContentDirectory:1";
pub const CONNECTIONS: &str = "urn:schemas-upnp-org:service:ConnectionManager:1";
pub const REGISTRAR: &str = "urn:microsoft.com:service:X_MS_MediaReceiverRegistrar:1";

/// Name, type, the start of the identifier, and description
const SERVICES: [(&str, &str, &str, &str); 3] = [
    ("ContentDirectory", DIRECTORY, "urn:upnp-org", include_str!("scpd/ContentDirectory.xml")),
    ("ConnectionManager", CONNECTIONS, "urn:upnp-org", include_str!("scpd/ConnectionManager.xml")),
    ("X_MS_MediaReceiverRegistrar", REGISTRAR, "urn:microsoft.com", include_str!("scpd/X_MS_MediaReceiverRegistrar.xml")),
];

/// Pages of the web UI and their sizes
const ICONS: [(&str, u32); 2] = [("/dlnaicon-48.png", 48), ("/dlnaicon-120.png", 120)];

const SUBSCRIPTION: u64 = 1800;
const NOTIFY_DELAY: Duration = Duration::from_millis(100);
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);

const FIRST_EVENT: &str = "<?xml version=\"1.0\"?>\n<e:propertyset xmlns:e=\"urn:schemas-upnp-org:event-1-0\">\n  <e:property>\n    \
    <SystemUpdateID>0</SystemUpdateID>\n  </e:property>\n</e:propertyset>";

pub struct Device {
    pub app: Arc<App>,
    uuid: String,
    description: String,
    started: i64,
}

impl Device {
    pub fn new(app: Arc<App>, name: &str, uuid: String) -> Arc<Self> {
        let description = description(name, &uuid);
        Arc::new(Self { app, uuid, description, started: Utc::now().timestamp() })
    }

    pub fn uuid(&self) -> &str {
        &self.uuid
    }

    pub fn router(self: &Arc<Self>) -> Router {
        let mut router = Router::new()
            .route(DESCRIPTION, any(async |State(device): State<Arc<Self>>| ([(header::CONTENT_TYPE, XML)], device.description.clone())))
            .route("/ctl", any(control))
            .route("/evt/ContentDirectory", any(events))
            .route("/icon", any(async |request: Parts| icon(request, ICONS[0].0).await));
        for (name, _, _, text) in SERVICES {
            router = router.route(
                &format!("/scpd/{name}.xml"),
                any(async move |State(device): State<Arc<Self>>, request: Parts| {
                    let meta = Meta { name: "", modified: device.started, headers: HeaderMap::from_iter([(header::CONTENT_TYPE, XML)]) };
                    content::serve(&request.method, &request.headers, meta, InMemory::new(text)).await
                }),
            );
        }
        for (number, (page, _)) in ICONS.into_iter().enumerate() {
            router = router.route(&format!("/deviceIcon/{number}"), any(async move |request: Parts| icon(request, page).await));
        }
        router
            .fallback(anything_else)
            .layer(DefaultBodyLimit::max(xml::MAX_TEXT))
            .layer(CatchPanicLayer::new())
            .layer(from_fn(with_server_name))
            // whoever may not use the server must not see here what it has either
            .layer(from_fn_with_state(Arc::clone(&self.app), access_lists))
            .with_state(Arc::clone(self))
    }
}

async fn with_server_name(request: Request, next: Next) -> Response {
    tracing::debug!("DLNA: {} {}", request.method(), request.uri());
    let mut response = next.run(request).await;
    response.headers_mut().insert(HeaderName::from_static("ext"), HeaderValue::from_static(""));
    response.headers_mut().insert(header::SERVER, HeaderValue::from_static(SERVER));
    response
}

/// The spaces are those of Go's encoder, which gets one as a prefix for every line.
fn description(name: &str, uuid: &str) -> String {
    let icons = ICONS.iter().enumerate().map(|(number, (_, size))| {
        format!(
            "\n       <icon>\n         <mimetype>image/png</mimetype>\n         <width>{size}</width>\n         <height>{size}</height>\n         \
             <depth>24</depth>\n         <url>/deviceIcon/{number}</url>\n       </icon>"
        )
    });
    let services = SERVICES.iter().map(|(name, kind, owner, _)| {
        let events = if *name == "ContentDirectory" { "/evt/ContentDirectory" } else { "" };
        format!(
            "\n       <service>\n         <serviceType>{kind}</serviceType>\n         <serviceId>{owner}:serviceId:{name}</serviceId>\n         \
             <SCPDURL>/scpd/{name}.xml</SCPDURL>\n         <controlURL>/ctl</controlURL>\n         <eventSubURL>{events}</eventSubURL>\n       </service>"
        )
    });
    format!(
        "<?xml version=\"1.0\"?> <root xmlns=\"urn:schemas-upnp-org:device-1-0\" xmlns:dlna=\"urn:schemas-dlna-org:device-1-0\" \
         xmlns:sec=\"http://www.sec.co.kr/dlna\">
   <specVersion>
     <major>1</major>
     <minor>0</minor>
   </specVersion>
   <device>
     <deviceType>urn:schemas-upnp-org:device:MediaServer:1</deviceType>
     <friendlyName>{}</friendlyName>
     <manufacturer>Matt Joiner &lt;anacrolix@gmail.com&gt;</manufacturer>
     <modelName>dms 1</modelName>
     <UDN>{uuid}</UDN>
     <dlna:X_DLNACAP/>
     <dlna:X_DLNADOC>DMS-1.50</dlna:X_DLNADOC>
     <dlna:X_DLNADOC>M-DMS-1.50</dlna:X_DLNADOC>
     <sec:ProductCap>smi,DCM10,getMediaInfo.sec,getCaptionInfo.sec</sec:ProductCap>
     <sec:X_ProductCap>smi,DCM10,getMediaInfo.sec,getCaptionInfo.sec</sec:X_ProductCap>
     <iconList>{}
     </iconList>
     <serviceList>{}
     </serviceList>
     <presentationURL>/</presentationURL>
   </device>
 </root>",
        escape(name),
        icons.collect::<String>(),
        services.collect::<String>()
    )
}

async fn icon(request: Parts, page: &str) -> Response {
    let Some(data) = pages::content(page) else { return not_found() };
    let headers = HeaderMap::from_iter([(header::CONTENT_TYPE, HeaderValue::from_static("image/png"))]);
    content::serve(&request.method, &request.headers, Meta { name: "", modified: 0, headers }, InMemory::new(data)).await
}

/// The page of the device is the web UI. Services without events are subscribed to at any
/// address, and an error would make some TVs give up.
async fn anything_else(State(device): State<Arc<Device>>, request: Request) -> Response {
    match (request.method(), request.uri().path()) {
        (&Method::GET | &Method::HEAD, "/") => redirect(&Method::POST, &link(&device.app, request_host(request.uri(), request.headers()), "")),
        (&Method::GET | &Method::HEAD, _) => not_found(),
        _ => StatusCode::OK.into_response(),
    }
}

/// An address at the web server, on the host that was asked.
pub fn link(app: &App, host: &str, path: &str) -> String {
    let (scheme, port) = if app.serves_media_over_http() { ("http", app.ports.http) } else { ("https", app.ports.https) };
    format!("{scheme}://{}:{port}/{path}", crate::web::middleware::without_port(host))
}

/// Subscriptions to changes. Nothing is sent but the first event, which players wait for; that
/// torrents have changed is told by a new announcement.
async fn events(peer: Option<axum::Extension<Peer>>, request: Request) -> Response {
    if request.method().as_str() != "SUBSCRIBE" {
        return StatusCode::OK.into_response();
    }
    let given = |name: &str| request.headers().get(name).and_then(|value| value.to_str().ok()).unwrap_or_default();
    if !given("sid").is_empty() {
        // the subscription has ended, the player makes a new one
        return content::plain_error(HeaderMap::new(), StatusCode::PRECONDITION_FAILED, "meh");
    }
    let id = uuid(&rand::random());
    let seconds = given("timeout").strip_prefix("Second-").and_then(|text| text.parse().ok()).unwrap_or(SUBSCRIPTION);
    let callbacks = given("callback").split('<').filter_map(|part| part.split_once('>')?.0.parse::<Uri>().ok());
    // Only the player itself is told. Otherwise anybody could have the server send requests to
    // any address: https://kb.cert.org/vuls/id/339275
    let client = peer.map(|peer| peer.addr.ip().to_canonical());
    let callbacks: Vec<Uri> = callbacks
        .filter(|callback| {
            let host = callback.host().unwrap_or_default().trim_matches(['[', ']']);
            let is_client = host.parse().ok() == client && client.is_some() && callback.scheme_str() == Some("http");
            if !is_client {
                tracing::warn!("DLNA: events for {client:?} would go to {callback}, not sent");
            }
            is_client
        })
        .collect();
    tokio::spawn({
        let id = id.clone();
        async move {
            tokio::time::sleep(NOTIFY_DELAY).await;
            for callback in callbacks {
                match tokio::time::timeout(NOTIFY_TIMEOUT, notify(&callback, &id)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => tracing::warn!("DLNA: could not notify {callback}: {err}"),
                    Err(_) => tracing::warn!("DLNA: could not notify {callback}: timeout"),
                }
            }
        }
    });
    [("sid", id), ("timeout", format!("Second-{seconds}"))].into_response()
}

/// Written by hand, because some players only know the headers in capitals.
async fn notify(callback: &Uri, id: &str) -> io::Result<()> {
    let host = callback.authority().map(|authority| authority.as_str()).unwrap_or_default();
    let mut address = host.to_owned();
    if callback.port().is_none() {
        address += ":80";
    }
    let path = callback.path_and_query().map_or("/", |path| path.as_str());
    let message = format!(
        "NOTIFY {path} HTTP/1.1\r\nHOST: {host}\r\nCONTENT-TYPE: text/xml; charset=\"utf-8\"\r\nCONTENT-LENGTH: {}\r\nNT: upnp:event\r\n\
         NTS: upnp:propchange\r\nSID: {id}\r\nSEQ: 0\r\nCONNECTION: close\r\n\r\n{FIRST_EVENT}",
        FIRST_EVENT.len()
    );
    let mut stream = TcpStream::connect(address).await?;
    stream.write_all(message.as_bytes()).await?;
    let mut answer = [0; 1024];
    while stream.read(&mut answer).await? > 0 {}
    Ok(())
}

pub fn xml_answer(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, XML)], Bytes::from(body)).into_response()
}
