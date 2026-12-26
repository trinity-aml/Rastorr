//! What every request passes through, in this order: access log, access lists, CORS, accounts.

use crate::app::App;
use crate::security::auth::Identity;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header, request};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use percent_encoding::percent_decode_str;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

/// The other end of the connection.
#[derive(Clone, Copy, Debug)]
pub struct Peer {
    pub addr: SocketAddr,
    pub tls: bool,
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default()
}

/// The host the client asked for, with its port.
pub fn request_host<'a>(uri: &'a axum::http::Uri, headers: &'a HeaderMap) -> &'a str {
    // HTTP/2 has it in the URI
    uri.authority().map_or_else(|| header_str(headers, "host"), |authority| authority.as_str())
}

/// Cuts the port off, but not a part of an IPv6 address, which keeps its brackets.
pub fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((name, port)) if !port.contains(']') => name,
        _ => host,
    }
}

/// The scheme the client used, as far as a proxy in front of the server tells.
pub fn request_scheme(request: &request::Parts) -> &'static str {
    let is_tls = request.extensions.get::<Peer>().is_some_and(|peer| peer.tls);
    if is_tls || header_str(&request.headers, "x-forwarded-proto") == "https" { "https" } else { "http" }
}

pub async fn access_log(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let Some(log) = app.web_log.clone() else { return next.run(request).await };
    let (parts, body) = request.into_parts();
    let line = LogLine::new(&parts);
    let (body, text) = if header_str(&parts.headers, "content-type").starts_with("multipart/form-data") {
        (body, "body hidden, too large".to_owned())
    } else {
        match to_bytes(body, super::MAX_BODY).await {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                (Body::from(bytes), text)
            }
            Err(err) => {
                log.line(format_args!("{}", line.format(StatusCode::BAD_REQUEST, &err.to_string())));
                return StatusCode::BAD_REQUEST.into_response();
            }
        }
    };
    let response = next.run(Request::from_parts(parts, body)).await;
    log.line(format_args!("{}", line.format(response.status(), &text)));
    response
}

struct LogLine {
    client: String,
    method: Method,
    path: String,
}

impl LogLine {
    fn new(parts: &request::Parts) -> Self {
        let mut path = percent_decode_str(parts.uri.path()).decode_utf8_lossy().into_owned();
        if let Some(query) = parts.uri.query().filter(|query| !query.is_empty()) {
            path = format!("{path}?{query}");
        }
        Self { client: client_name(parts), method: parts.method.clone(), path }
    }

    fn format(&self, status: StatusCode, body: &str) -> String {
        format!("{:3} | {:>12} | {:<7} {:?} {body}", status.as_u16(), self.client, self.method.as_str(), self.path)
    }
}

/// The client's address for the log. Behind a proxy it is the one the proxy names; anybody can
/// send these headers, so nothing is decided by them.
fn client_name(parts: &request::Parts) -> String {
    let forwarded: Vec<&str> = header_str(&parts.headers, "x-forwarded-for").split(',').map(str::trim).collect();
    let real = header_str(&parts.headers, "x-real-ip").trim();
    if forwarded.iter().all(|ip| ip.parse::<IpAddr>().is_ok()) {
        return forwarded[0].to_owned();
    }
    if real.parse::<IpAddr>().is_ok() {
        return real.to_owned();
    }
    parts.extensions.get::<Peer>().map(|peer| peer.addr.ip().to_canonical().to_string()).unwrap_or_default()
}

pub async fn access_lists(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let allowed = match request.extensions().get::<Peer>() {
        Some(peer) => app.waf.allows(request.headers(), peer.addr.ip()),
        None => {
            tracing::error!("request without a client address");
            false
        }
    };
    if allowed { next.run(request).await } else { (StatusCode::FORBIDDEN, "Banned").into_response() }
}

const PREFLIGHT_HEADERS: [(HeaderName, &str); 4] = [
    (
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        "Origin,Content-Length,Content-Type,X-Requested-With,Accept,Authorization,Range,\
         Mcp-Protocol-Version,Mcp-Session-Id,Last-Event-Id,Mcp-Method,Mcp-Name",
    ),
    (header::ACCESS_CONTROL_ALLOW_METHODS, "GET,POST,PUT,PATCH,HEAD,OPTIONS,DELETE"),
    (HeaderName::from_static("access-control-allow-private-network"), "true"),
    (header::ACCESS_CONTROL_MAX_AGE, "43200"),
];

/// Any site may use the API: Lampa and other web players run on their own domains.
pub async fn cors(request: Request, next: Next) -> Response {
    let origin = header_str(request.headers(), "origin");
    let host = request_host(request.uri(), request.headers());
    let same_site = ["http://", "https://"].iter().any(|scheme| origin.strip_prefix(scheme) == Some(host));
    if !request.headers().contains_key(header::ORIGIN) || origin.is_empty() || same_site {
        return next.run(request).await;
    }
    let mut response = if request.method() == Method::OPTIONS {
        (StatusCode::NO_CONTENT, PREFLIGHT_HEADERS).into_response()
    } else {
        next.run(request).await
    };
    response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    response
}

pub async fn identify(State(app): State<Arc<App>>, mut request: Request, next: Next) -> Response {
    let authorization = request.headers().get(header::AUTHORIZATION).map(HeaderValue::as_bytes);
    let identity: Identity = app.auth.identify(authorization);
    request.extensions_mut().insert(identity);
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_line_matches_go() {
        let peer = Peer { addr: "[::ffff:10.0.0.7]:5000".parse().unwrap(), tls: false };
        let line = |headers: &[(&str, &str)]| {
            let mut request = Request::builder().method("POST").uri("/a%20b?x=1").extension(peer);
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            LogLine::new(&request.body(()).unwrap().into_parts().0).format(StatusCode::OK, "{}")
        };
        assert_eq!(line(&[]), "200 |     10.0.0.7 | POST    \"/a b?x=1\" {}");
        assert!(line(&[("x-forwarded-for", "1.2.3.4, 10.0.0.1")]).contains("|      1.2.3.4 |"));
        assert!(line(&[("x-forwarded-for", "junk"), ("x-real-ip", "1.2.3.5")]).contains("|      1.2.3.5 |"));
    }
}
