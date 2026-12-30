//! The MCP server on `/mcp`, which gives AI assistants access to the library.
//!
//! It speaks "Streamable HTTP" without sessions: every request stands on its own.

mod episode;
mod message;
mod schema;
mod tools;

use crate::app::App;
use crate::gojson;
use crate::web::content::plain_error;
use crate::web::middleware::{Peer, request_host};
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use futures_util::{StreamExt, stream};
use message::{ErrorData, Id, Message, RpcError, code};
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;
use tokio::sync::mpsc;
use tools::Tools;

/// Versions of the protocol, the newest first.
const VERSIONS: &[&str] = &[MODERN, NEWEST_WITH_HANDSHAKE, "2025-06-18", ASSUMED, "2024-11-05"];
/// Since this version there is no handshake: every request tells its version, in a header and in
/// `_meta`.
const MODERN: &str = "2026-07-28";
const NEWEST_WITH_HANDSHAKE: &str = "2025-11-25";
/// The version of a request that does not tell it
const ASSUMED: &str = "2025-03-26";
const NO_BATCHES_SINCE: &str = "2025-06-18";

const MAX_BODY: usize = 4 << 20;
const NOT_CACHED: &str = "no-cache, no-transform";

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_KEY: &str = "io.modelcontextprotocol/serverInfo";
const SUBSCRIPTION_KEY: &str = "io.modelcontextprotocol/subscriptionId";

struct Known {
    name: &'static str,
    is_notification: bool,
    needs_params: bool,
}

const fn method(name: &'static str, is_notification: bool, needs_params: bool) -> Known {
    Known { name, is_notification, needs_params }
}

const METHODS: &[Known] = &[
    method("completion/complete", false, true),
    method("initialize", false, true),
    method("logging/setLevel", false, true),
    method("ping", false, false),
    method("prompts/get", false, true),
    method("prompts/list", false, false),
    method("resources/list", false, false),
    method("resources/read", false, true),
    method("resources/subscribe", false, true),
    method("resources/templates/list", false, false),
    method("resources/unsubscribe", false, true),
    method("server/discover", false, false),
    method("subscriptions/listen", false, true),
    method("tools/call", false, true),
    method("tools/list", false, false),
    method("notifications/cancelled", true, false),
    method("notifications/initialized", true, false),
    method("notifications/progress", true, true),
    method("notifications/roots/list_changed", true, false),
];

/// Why a request is refused as a whole.
enum Refusal {
    Http(StatusCode, String),
    Rpc(StatusCode, Id, RpcError),
}

impl Refusal {
    fn bad(message: impl Into<String>) -> Self {
        Self::Http(StatusCode::BAD_REQUEST, message.into())
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Self::Http(status, message) => {
                let mut headers = HeaderMap::new();
                if status == StatusCode::METHOD_NOT_ALLOWED {
                    headers.insert(header::ALLOW, HeaderValue::from_static("POST"));
                }
                plain_error(headers, status, &message)
            }
            Self::Rpc(status, id, error) => {
                (status, [(header::CONTENT_TYPE, "application/json")], message::error(&id, &error)).into_response()
            }
        }
    }
}

pub async fn endpoint(State(app): State<Arc<App>>, request: Request) -> Response {
    let (head, body) = request.into_parts();
    answer(app, &head, body).await.unwrap_or_else(Refusal::into_response)
}

/// Reads the body. The rest of one that is too large is read as well, within reason: a client that
/// is still sending when the connection is closed does not see the answer.
async fn read_body(body: Body) -> Result<Vec<u8>, Refusal> {
    let (mut data, mut length) = (Vec::new(), 0);
    let mut chunks = body.into_data_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|err| Refusal::bad(format!("failed to read body: {err}")))?;
        length += chunk.len();
        if length <= MAX_BODY {
            data.extend_from_slice(&chunk);
        } else if length > 4 * MAX_BODY {
            break;
        }
    }
    if length > MAX_BODY {
        return Err(Refusal::Http(StatusCode::PAYLOAD_TOO_LARGE, format!("request body exceeds {MAX_BODY} bytes")));
    }
    Ok(data)
}

async fn answer(app: Arc<App>, head: &Parts, body: Body) -> Result<Response, Refusal> {
    check_head(head)?;
    let body = read_body(body).await?;
    if body.is_empty() {
        return Err(Refusal::bad("POST requires a non-empty body"));
    }
    let (messages, is_batch) = message::parse(&body).map_err(|err| Refusal::bad(format!("malformed payload: {err}")))?;
    let version = version(&head.headers);
    if is_batch && version.unwrap_or(ASSUMED) >= NO_BATCHES_SINCE {
        let version = version.unwrap_or(ASSUMED);
        let message = format!("JSON-RPC batching is not supported in {NO_BATCHES_SINCE} and later (request version: {version})");
        return Err(Refusal::bad(message));
    }
    for message in &messages {
        check_message(message, version)?;
    }
    if let (false, [message]) = (is_batch, &*messages) {
        check_names(&head.headers, version, message)?;
    }

    let is_modern = is_modern(version);
    let mut work: Vec<(Id, Work)> = Vec::new();
    // notifications have nothing to tell this server
    for message in messages {
        let Some(id) = message.id.clone().filter(|id| work.iter().all(|(other, _)| other != id)) else { continue };
        let task = match prepare(message, version) {
            Err(error) if is_modern => {
                let mut response = Refusal::Rpc(error.status(), id, error).into_response();
                response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(NOT_CACHED));
                return Ok(response);
            }
            Err(error) => Work::Ready(message::error(&id, &error)),
            Ok(result) => result(&id),
        };
        work.push((id, task));
    }
    if work.is_empty() {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    let base = base_url(&app, head);
    Ok(event_stream(Tools { app, base }, work, is_modern))
}

/// Everything that can be told without the body.
fn check_head(head: &Parts) -> Result<(), Refusal> {
    let host = request_host(&head.uri, &head.headers);
    let is_local = head.extensions.get::<Peer>().is_some_and(|peer| peer.addr.ip().to_canonical().is_loopback());
    // A web page can point its own host name to 127.0.0.1 to talk to local servers
    if is_local && !is_loopback(host) {
        return Err(Refusal::Http(StatusCode::FORBIDDEN, format!("Forbidden: invalid Host header {host:?}")));
    }
    if head.method != Method::POST {
        return Err(Refusal::Http(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed".to_owned()));
    }
    if media_type(header_value(&head.headers, "content-type").unwrap_or_default()) != "application/json" {
        return Err(Refusal::Http(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Content-Type must be 'application/json'".to_owned()));
    }
    let accepted: Vec<String> = head.headers.get_all(header::ACCEPT).iter().filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(',')).map(media_type).collect();
    let accepts = |kinds: [&str; 3]| accepted.iter().any(|kind| kinds.contains(&&**kind));
    if !accepts(["application/json", "application/*", "*/*"]) || !accepts(["text/event-stream", "text/*", "*/*"]) {
        return Err(Refusal::bad("Accept must contain both 'application/json' and 'text/event-stream'"));
    }
    if version(&head.headers).is_some_and(|version| !VERSIONS.contains(&version) && version < MODERN) {
        let message = format!("Bad Request: Unsupported protocol version (supported versions: {})", VERSIONS.join(","));
        return Err(Refusal::bad(message));
    }
    if head.headers.contains_key("last-event-id") {
        return Err(Refusal::bad("can't send Last-Event-ID for POST request"));
    }
    Ok(())
}

fn check_message(message: &Message, version: Option<&str>) -> Result<(), Refusal> {
    let Message { id, method, .. } = message;
    let Some(known) = METHODS.iter().find(|known| known.name == method) else {
        let text = format!("JSON RPC not handled: {method:?} unsupported");
        return Err(match id {
            Some(id) if is_modern(version) => {
                Refusal::Rpc(StatusCode::NOT_FOUND, id.clone(), RpcError::new(code::METHOD_NOT_FOUND, text))
            }
            _ => Refusal::bad(text),
        });
    };
    match id {
        Some(_) if known.is_notification => return Err(Refusal::bad(format!("invalid request: unexpected id for {method:?}"))),
        None if !known.is_notification => return Err(Refusal::bad(format!("invalid request: missing id for {method:?}"))),
        _ if known.needs_params && message.params.is_none() => {
            return Err(Refusal::bad("invalid request: missing required \"params\""));
        }
        _ => {}
    }
    let Some(id) = id else { return Ok(()) };
    let in_meta = message.param("_meta").and_then(|meta| meta.get(VERSION_KEY)?.as_str()).filter(|version| !version.is_empty());
    let (code, text) = match (version, in_meta) {
        (None, Some(_)) => {
            (code::HEADER_MISMATCH, format!("Mcp-Protocol-Version header is required for requests carrying {VERSION_KEY:?}"))
        }
        (Some(header), Some(meta)) if header != meta => {
            let text = format!("Mcp-Protocol-Version header {header:?} does not match request {VERSION_KEY} {meta:?}");
            (code::HEADER_MISMATCH, text)
        }
        (Some(_), None) if is_modern(version) => (code::INVALID_PARAMS, format!("missing or invalid _meta field {VERSION_KEY:?}")),
        _ => return Ok(()),
    };
    Err(Refusal::Rpc(StatusCode::BAD_REQUEST, id.clone(), RpcError::new(code, text)))
}

/// Since 2026-07-28 headers repeat what is in the message, so that proxies need not read it.
fn check_names(headers: &HeaderMap, version: Option<&str>, message: &Message) -> Result<(), Refusal> {
    let (Some(id), true) = (&message.id, is_modern(version)) else { return Ok(()) };
    let refuse = |text: String| Err(Refusal::Rpc(StatusCode::BAD_REQUEST, id.clone(), RpcError::new(code::HEADER_MISMATCH, text)));
    let method = &message.method;
    match header_value(headers, "mcp-method").filter(|method| !method.is_empty()) {
        None => return refuse("missing required Mcp-Method header".to_owned()),
        Some(given) if given != method => {
            return refuse(format!("header mismatch: Mcp-Method header value '{given}' does not match body value '{method}'"));
        }
        _ => {}
    }
    let parameter = match &**method {
        "tools/call" | "prompts/get" => "name",
        "resources/read" => "uri",
        _ => return Ok(()),
    };
    let Some(given) = header_value(headers, "mcp-name") else {
        return refuse(format!("missing required Mcp-Name header for method {method:?}"));
    };
    let given = match given.strip_prefix("=?base64?").and_then(|rest| rest.strip_suffix("?=")) {
        Some(encoded) => match BASE64_STANDARD.decode(encoded) {
            Ok(name) => String::from_utf8_lossy(&name).into_owned(),
            Err(_) => return refuse("header mismatch: Mcp-Name header contains invalid Base64 encoding".to_owned()),
        },
        None => given.to_owned(),
    };
    let name = message.param(parameter).and_then(Value::as_str).unwrap_or_default();
    if given != name {
        return refuse(format!("header mismatch: Mcp-Name header value '{given}' does not match body value '{name}'"));
    }
    Ok(())
}

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn version(headers: &HeaderMap) -> Option<&str> {
    header_value(headers, "mcp-protocol-version").filter(|version| !version.is_empty())
}

fn is_modern(version: Option<&str>) -> bool {
    version.is_some_and(|version| version >= MODERN)
}

fn media_type(value: &str) -> String {
    value.split(';').next().unwrap_or_default().trim().to_lowercase()
}

fn is_loopback(host: &str) -> bool {
    // the port follows the last colon, unless that is a part of an IPv6 address
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) && (!name.contains(':') || name.ends_with(']')) => name,
        _ => host,
    };
    let name = name.trim_matches(['[', ']']);
    name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Scheme and host for links, as the client sees them.
fn base_url(app: &App, head: &Parts) -> String {
    let forwarded = |name: &str| header_value(&head.headers, name)?.split(',').next().map(str::trim).filter(|value| !value.is_empty());
    let is_tls = head.extensions.get::<Peer>().is_some_and(|peer| peer.tls);
    let scheme = forwarded("x-forwarded-proto").map_or_else(|| if is_tls { "https" } else { "http" }.to_owned(), str::to_lowercase);
    match forwarded("x-forwarded-host").unwrap_or_else(|| request_host(&head.uri, &head.headers).trim()) {
        "" => format!("{scheme}://127.0.0.1:{}", if is_tls { app.ports.https } else { app.ports.http }),
        host => format!("{scheme}://{host}"),
    }
}

// ----- calls

/// What is left to do for a call that is all right.
enum Work {
    /// The complete answer
    Ready(Vec<u8>),
    Tool { name: String, arguments: Value },
    /// Whether changes of the tool list are to be told. It never changes, so the stream just
    /// stays open.
    Listen { to_tools: bool },
}

/// Fields that results have since 2026-07-28.
#[derive(Default, Serialize)]
struct Common {
    #[serde(rename = "resultType", skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    meta: Option<Value>,
}

impl Common {
    fn new(is_modern: bool) -> Self {
        if is_modern { Self { kind: Some("complete"), meta: Some(json!({ SERVER_KEY: server() })) } } else { Self::default() }
    }
}

#[derive(Serialize)]
struct List {
    #[serde(flatten)]
    common: Common,
    #[serde(rename = "ttlMs")]
    lifetime: u32,
    #[serde(rename = "cacheScope")]
    scope: &'static str,
    #[serde(flatten)]
    items: Items,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Items {
    Tools(&'static RawValue),
    Prompts([(); 0]),
    Resources([(); 0]),
    ResourceTemplates([(); 0]),
    #[serde(untagged)]
    Server {
        #[serde(rename = "supportedVersions")]
        versions: &'static [&'static str],
        capabilities: Value,
        instructions: &'static str,
    },
}

fn server() -> Value {
    json!({"name": "rastorr", "title": crate::NAME, "version": crate::VERSION})
}

fn capabilities() -> Value {
    json!({"logging": {}, "tools": {"listChanged": true}})
}

fn instructions() -> &'static str {
    include_str!("instructions.txt").trim_end()
}

type Finish = Box<dyn FnOnce(&Id) -> Work + Send>;

/// Checks a call and answers it, unless that takes time.
fn prepare(message: Message, version: Option<&str>) -> Result<Finish, RpcError> {
    let is_modern = is_modern(version);
    if let (true, Some(version)) = (is_modern, version) {
        check_meta(&message, version)?;
    }
    fn ready<T: Serialize + Send + 'static>(result: T) -> Result<Finish, RpcError> {
        Ok(Box::new(move |id| Work::Ready(message::result(id, &result))))
    }
    let list = |items| ready(List { common: Common::new(is_modern), lifetime: 0, scope: "public", items });
    let invalid = |text: String| Err(RpcError::new(code::INVALID_PARAMS, text));
    let text = |name: &str| message.param(name).and_then(Value::as_str).unwrap_or_default();
    let has_cursor = !text("cursor").is_empty();
    match &*message.method {
        // these went away with the handshake
        "initialize" | "ping" | "logging/setLevel" if is_modern => Err(RpcError::method_not_found(&message.method)),
        "initialize" => {
            let asked = VERSIONS[1..].iter().find(|version| **version == text("protocolVersion"));
            ready(json!({
                "capabilities": capabilities(),
                "instructions": instructions(),
                "protocolVersion": asked.unwrap_or(&NEWEST_WITH_HANDSHAKE),
                "serverInfo": server(),
            }))
        }
        "ping" | "logging/setLevel" => ready(json!({})),
        "server/discover" if is_modern => {
            list(Items::Server { versions: VERSIONS, capabilities: capabilities(), instructions: instructions() })
        }
        // there is only one page
        "tools/list" | "prompts/list" | "resources/list" | "resources/templates/list" if has_cursor => {
            invalid("invalid params".to_owned())
        }
        "tools/list" => list(Items::Tools(schema::list())),
        "prompts/list" => list(Items::Prompts([])),
        "resources/list" => list(Items::Resources([])),
        "resources/templates/list" => list(Items::ResourceTemplates([])),
        "completion/complete" if message.param("ref").is_none() => invalid("invalid params: missing required 'ref' field".to_owned()),
        "prompts/get" => invalid(format!("unknown prompt {:?}", text("name"))),
        "resources/read" => {
            let data = Some(ErrorData::Resource { uri: text("uri").to_owned() });
            Err(RpcError { data, ..RpcError::new(code::INVALID_PARAMS, "Resource not found") })
        }
        "tools/call" => {
            let Some(tool) = schema::find(text("name")) else { return invalid(format!("unknown tool {:?}", text("name"))) };
            match tool.check(message.param("arguments").cloned()) {
                Ok(arguments) => Ok(Box::new(|_| Work::Tool { name: tool.name.clone(), arguments })),
                Err(err) => ready(ToolResult::new(Err(err), is_modern)),
            }
        }
        "subscriptions/listen" => {
            let Some(wanted) = message.param("notifications") else {
                return invalid("invalid params: missing required 'notifications' field".to_owned());
            };
            let to_tools = wanted.get("toolsListChanged") == Some(&Value::Bool(true));
            Ok(Box::new(move |_| Work::Listen { to_tools }))
        }
        method => Err(RpcError::method_not_found(method)),
    }
}

fn check_meta(message: &Message, version: &str) -> Result<(), RpcError> {
    if !VERSIONS.contains(&version) {
        let data = Some(ErrorData::Versions { supported: VERSIONS, requested: version.to_owned() });
        return Err(RpcError { data, ..RpcError::new(code::UNSUPPORTED_VERSION, "unsupported protocol version") });
    }
    let capabilities = message.param("_meta").and_then(|meta| meta.get(CAPABILITIES_KEY));
    if !capabilities.is_some_and(Value::is_object) {
        return Err(RpcError::new(code::INVALID_PARAMS, format!("missing or invalid _meta field {CAPABILITIES_KEY:?}")));
    }
    Ok(())
}

#[derive(Serialize)]
struct ToolResult {
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    meta: Option<Value>,
    content: [Text; 1],
    #[serde(rename = "structuredContent", skip_serializing_if = "Option::is_none")]
    structured: Option<Value>,
    #[serde(rename = "isError", skip_serializing_if = "std::ops::Not::not")]
    is_error: bool,
    #[serde(rename = "resultType", skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
}

#[derive(Serialize)]
struct Text {
    r#type: &'static str,
    text: String,
}

impl ToolResult {
    fn new(outcome: Result<Value, String>, is_modern: bool) -> Self {
        let Common { kind, meta } = Common::new(is_modern);
        let (text, structured, is_error) = match outcome {
            Ok(value) => {
                let json = gojson::to_vec(&value).ok().and_then(|json| String::from_utf8(json).ok());
                (json.unwrap_or_default(), Some(value), false)
            }
            Err(text) => (text, None, true),
        };
        Self { meta, content: [Text { r#type: "text", text }], structured, is_error, kind }
    }
}

/// Sends the answers one after another. The work goes on if the client leaves, so that adding a
/// torrent does not stop halfway; only a search ends.
fn event_stream(tools: Tools, work: Vec<(Id, Work)>, is_modern: bool) -> Response {
    let (sender, receiver) = mpsc::channel::<Bytes>(4);
    tokio::spawn(async move {
        let send = async |message: Vec<u8>| {
            let _ = sender.send([b"event: message\ndata: ", &*message, b"\n\n"].concat().into()).await;
        };
        for (id, work) in work {
            let answer = match work {
                Work::Ready(answer) => answer,
                Work::Tool { name, arguments } => {
                    let outcome = tokio::select! {
                        outcome = tools.run(&name, arguments) => outcome,
                        () = sender.closed(), if Tools::may_stop(&name) => return,
                    };
                    message::result(&id, &ToolResult::new(outcome, is_modern))
                }
                Work::Listen { to_tools } => {
                    let notifications = if to_tools { json!({"toolsListChanged": true}) } else { json!({}) };
                    let agreed = json!({"_meta": {SUBSCRIPTION_KEY: id}, "notifications": notifications});
                    send(message::notification("notifications/subscriptions/acknowledged", &agreed)).await;
                    if to_tools {
                        tools.app.stop.run_until_cancelled(sender.closed()).await;
                    }
                    let mut common = Common::new(is_modern);
                    common.meta.get_or_insert_with(|| json!({}))[SUBSCRIPTION_KEY] = json!(id);
                    message::result(&id, &common)
                }
            };
            send(answer).await;
        }
    });
    let events = stream::unfold(receiver, async |mut receiver| {
        let event = receiver.recv().await?;
        Some((Ok::<_, Infallible>(event), receiver))
    });
    let headers = [
        (header::CONTENT_TYPE.as_str(), "text/event-stream"),
        (header::CACHE_CONTROL.as_str(), NOT_CACHED),
        // asks reverse proxies not to hold it back
        ("x-accel-buffering", "no"),
    ];
    (headers, Body::from_stream(events)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_hosts_are_recognised() {
        for host in ["localhost", "LOCALHOST:8090", "127.0.0.1:1", "127.1.2.3", "[::1]:8090", "[::1]", "::1"] {
            assert!(is_loopback(host), "{host}");
        }
        for host in ["", "ts.local:8090", "192.168.1.1:8090", "localhost.evil.com", "[2001:db8::1]:80", "127.0.0.1.evil.com"] {
            assert!(!is_loopback(host), "{host}");
        }
    }
}
