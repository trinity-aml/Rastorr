//! Version and shutdown.

use super::json;
use super::stream::active_streams;
use crate::app::App;
use crate::library::status::TorrentStatus;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::net::IpAddr;
use std::sync::Arc;
use utoipa::ToSchema;

/// Tests server status
///
/// Returns the server version. Works without an account.
#[utoipa::path(get, path = "/echo", tag = "API",
    responses((status = 200, description = "Server version", content_type = "text/plain", body = String)))]
pub async fn echo() -> &'static str {
    crate::VERSION
}

/// Shuts down server
///
/// In read-only mode a reason is required, as in `/shutdown/update`. The address does not exist if the
/// server runs with `--disable-shutdown`.
#[utoipa::path(get, path = "/shutdown", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "The server is stopping"), (status = 403, description = "Read-only mode")))]
pub async fn shutdown(State(app): State<Arc<App>>, uri: Uri) -> Response {
    let reason = uri.path().trim_start_matches("/shutdown").replace('/', "");
    if app.store.read_only() && reason.is_empty() {
        return StatusCode::FORBIDDEN.into_response();
    }
    tracing::info!("Stopping: requested by {}", uri.path());
    // the connection of this request is given time to finish, so the answer still gets out
    app.stop.cancel();
    StatusCode::OK.into_response()
}

/// Longest text of `/stat` in the answer
const MAX_TEXT: usize = 200_000;

#[derive(Serialize, ToSchema)]
pub struct RuntimeStatus {
    dlna_enabled: bool,
    bonjour_enabled: bool,
    friendly_name: String,
    webdav_enabled: bool,
    webdav_path: &'static str,
    fuse_path: String,
    fuse_enabled: bool,
    /// Whether `/shutdown` works
    shutdown_enabled: bool,
    network: Network,
    bt: ClientStatus,
}

/// Where the server can be reached
#[derive(Serialize, ToSchema)]
pub struct Network {
    /// 0 with `--https-only`
    http_port: u16,
    /// 0 without `--ssl`
    https_port: u16,
    /// The port that is open for peers, also if the settings leave it to chance; 0 without a torrent client
    peers_port: u16,
    #[schema(value_type = Vec<String>)]
    local_ips: Vec<IpAddr>,
    /// Empty until they are found
    #[schema(value_type = Vec<String>)]
    public_ips: Vec<IpAddr>,
}

impl Network {
    fn of(app: &App) -> Self {
        let args = &app.args;
        Self {
            http_port: if args.ssl && args.https_only { 0 } else { app.ports.http },
            https_port: if args.ssl { app.ports.https } else { 0 },
            peers_port: app.library.engine_port(),
            local_ips: crate::net::local_ips(),
            public_ips: app.library.public_ips(),
        }
    }
}

/// Sums of all torrents
#[derive(Default, Serialize, ToSchema)]
pub struct ClientStatus {
    /// From the settings; 0 - any
    listen_port: i64,
    active_streams: usize,
    torrent_count: usize,
    total_size: i64,
    loaded_size: u64,
    active_peers: usize,
    total_peers: usize,
    connected_seeders: usize,
    bytes_read: u64,
    bytes_written: u64,
    /// Bytes per second
    download_speed: f64,
    /// Bytes per second
    upload_speed: f64,
    torrents: Vec<TorrentRow>,
    /// The text of `/stat`
    raw_stat: String,
}

#[derive(Serialize, ToSchema)]
pub struct TorrentRow {
    hash: String,
    title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
    stat: u8,
    stat_string: &'static str,
    torrent_size: i64,
    loaded_size: u64,
    download_speed: f64,
    upload_speed: f64,
    active_peers: usize,
    total_peers: usize,
    connected_seeders: usize,
    preloaded_bytes: u64,
    preload_size: u64,
}

impl TorrentRow {
    fn new(status: TorrentStatus) -> Self {
        Self {
            hash: status.hash,
            title: if status.title.is_empty() { status.name.clone() } else { status.title },
            name: status.name,
            stat: status.stat as u8,
            stat_string: status.stat_string,
            torrent_size: status.torrent_size,
            loaded_size: status.loaded_size,
            download_speed: status.download_speed,
            upload_speed: status.upload_speed,
            active_peers: status.active_peers,
            total_peers: status.total_peers,
            connected_seeders: status.connected_seeders,
            preloaded_bytes: status.preloaded_bytes,
            preload_size: status.preload_size,
        }
    }
}

/// What the server is doing
///
/// Which services are on, and the state of the torrent client.
#[utoipa::path(get, path = "/runtime/status", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "Services and torrents", body = RuntimeStatus)))]
pub async fn runtime(State(app): State<Arc<App>>) -> Response {
    let sets = app.store.sets();
    let mut raw_stat = app.library.engine_status().await;
    if raw_stat.len() > MAX_TEXT {
        raw_stat.truncate(raw_stat.floor_char_boundary(MAX_TEXT));
        raw_stat += "\n…\n";
    }
    let mut bt = ClientStatus { listen_port: sets.peers_listen_port, active_streams: active_streams(), raw_stat, ..ClientStatus::default() };
    for status in app.library.list().await.iter().map(|found| found.status()) {
        bt.torrent_count += 1;
        bt.total_size += status.torrent_size;
        bt.loaded_size += status.loaded_size;
        bt.active_peers += status.active_peers;
        bt.total_peers += status.total_peers;
        bt.connected_seeders += status.connected_seeders;
        bt.bytes_read += status.bytes_read;
        bt.bytes_written += status.bytes_written;
        bt.download_speed += status.download_speed;
        bt.upload_speed += status.upload_speed;
        bt.torrents.push(TorrentRow::new(status));
    }
    let fuse_path = app.args.fuse_path.as_ref().map(|path| path.display().to_string()).unwrap_or_default();
    json(StatusCode::OK, &RuntimeStatus {
        dlna_enabled: sets.enable_dlna,
        bonjour_enabled: sets.enable_bonjour,
        friendly_name: sets.friendly_name.clone(),
        webdav_enabled: app.args.webdav,
        webdav_path: "/dav",
        fuse_enabled: !fuse_path.is_empty(),
        fuse_path,
        shutdown_enabled: !app.args.disable_shutdown,
        network: Network::of(&app),
        bt,
    })
}
