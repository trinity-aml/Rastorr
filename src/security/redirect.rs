//! Redirects from plain HTTP to HTTPS (`--force-https`, `--http-media`, and plain HTTP sent to the
//! HTTPS port).

use axum::body::Body;
use axum::http::uri::PathAndQuery;
use axum::http::{HeaderValue, Method, Request, Response, StatusCode, header};

const MEDIA_PREFIXES: [&str; 4] = ["/stream/", "/play/", "/playlist/", "/playlistall/"];

/// Paths that `--http-media` keeps on plain HTTP: streams, playlists and GStreamer's HLS files.
pub fn is_media_path(path: &str) -> bool {
    if path == "/stream" || path == "/playlist" {
        return true;
    }
    // /gst/<hash>/...; the control endpoints /gst/settings, /gst/remove and /gst/echo have no
    // second segment
    if let Some(rest) = path.strip_prefix("/gst/") {
        return rest.find('/').is_some_and(|at| at > 0);
    }
    MEDIA_PREFIXES.iter().any(|prefix| path.starts_with(prefix))
}

/// Sends the client to the same address on the HTTPS port.
pub fn to_https<B>(request: &Request<B>, ssl_port: u16) -> Response<Body> {
    // an absolute URI (HTTP/1.1 proxies) wins over the Host header
    let host = match request.uri().authority() {
        Some(authority) => Some(authority.as_str()),
        None => request.headers().get(header::HOST).and_then(|host| host.to_str().ok()),
    };
    let location = host.filter(|host| !host.is_empty()).and_then(|host| {
        let path = request.uri().path_and_query().map_or("/", PathAndQuery::as_str);
        HeaderValue::try_from(https_url(host, path, ssl_port)).ok()
    });
    let Some(location) = location else {
        let mut response = Response::new(Body::from("400 Bad Request: missing required Host header"));
        *response.status_mut() = StatusCode::BAD_REQUEST;
        return response;
    };
    let body = match *request.method() {
        Method::GET => format!(
            "<a href=\"{}\">Temporary Redirect</a>.\n\n",
            html_escape(&String::from_utf8_lossy(location.as_bytes()))
        ),
        _ => String::new(),
    };
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::TEMPORARY_REDIRECT;
    response.headers_mut().insert(header::LOCATION, location);
    if matches!(*request.method(), Method::GET | Method::HEAD) {
        response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    }
    response
}

fn https_url(host: &str, path: &str, ssl_port: u16) -> String {
    let name = match host.rsplit_once(':') {
        Some((name, _)) if name.ends_with(']') || !name.contains(':') => name,
        _ => host,
    };
    let name = name.trim_start_matches('[').trim_end_matches(']');
    let name = if name.contains(':') { format!("[{name}]") } else { name.to_owned() };
    let slash = if path.starts_with('/') { "" } else { "/" };
    match ssl_port {
        443 => format!("https://{name}{slash}{path}"),
        port => format!("https://{name}:{port}{slash}{path}"),
    }
}

pub fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&#34;",
            '\'' => out += "&#39;",
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table of the Go test `TestBuildHTTPSRedirectTarget`.
    #[test]
    fn builds_the_target_like_go() {
        for (port, host, path, want) in [
            (8091, "192.168.1.2:8090", "/web/?a=1", "https://192.168.1.2:8091/web/?a=1"),
            (8091, "example.local", "/", "https://example.local:8091/"),
            (443, "example.com:80", "/x", "https://example.com/x"),
            (8091, "[::1]:8090", "/", "https://[::1]:8091/"),
            (8091, "[::1]", "/", "https://[::1]:8091/"),
            (443, "[fe80::1]:80", "/", "https://[fe80::1]/"),
            (8091, "h:8090", "/stream/a%20b%2Fc.mkv", "https://h:8091/stream/a%20b%2Fc.mkv"),
        ] {
            let request = Request::builder().uri(path).header("host", host).body(()).unwrap();
            let response = to_https(&request, port);
            assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
            assert_eq!(response.headers()["location"], want);
        }
        let request = Request::builder().uri("/").body(()).unwrap();
        assert_eq!(to_https(&request, 1).status(), StatusCode::BAD_REQUEST);
    }

    /// The paths of the Go test `TestForceHTTPSHandler`.
    #[test]
    fn media_paths_match_go() {
        for path in [
            "/play/abc/1", "/stream/Movie.mkv", "/stream", "/playlist", "/playlistall/all.m3u", "/gst/abc/master.m3u8",
            "/gst/abc/video.m3u8", "/gst/abc/init.mp4", "/gst/abc/seg/00001.m4s", "/gst/abc/subs/0.m3u8", "/gst/abc/heartbeat",
        ] {
            assert!(is_media_path(path), "{path}");
        }
        for path in ["/", "/settings", "/streamx", "/playlistfoo", "/gst/settings", "/gst/remove", "/gst/echo", "/gst//master.m3u8"] {
            assert!(!is_media_path(path), "{path}");
        }
    }
}
