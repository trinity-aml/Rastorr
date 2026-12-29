//! The JSON API.

pub mod logs;
pub mod media;
pub mod playlist;
pub mod search;
pub mod settings;
pub mod ssl;
pub mod stream;
pub mod subs;
pub mod system;
pub mod torrents;
pub mod viewed;
pub mod waf;

use super::routes::{Access, Routes};
use crate::app::App;
use crate::{gojson, mcp};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::fmt::Display;
use std::sync::Arc;
use utoipa::ToSchema;

pub fn add_routes(routes: Routes) -> Routes {
    use Access::{Authorized, Open};
    let search = if routes.app().args.search_wa { Open } else { Authorized };
    #[cfg(not(feature = "gst"))]
    let routes = routes
        .get("/gst/settings", Authorized, settings::gstreamer)
        .post("/gst/settings", Authorized, settings::update_gstreamer);
    let routes = match routes.app().args.disable_shutdown {
        true => routes,
        false => routes
            .get("/shutdown", Authorized, system::shutdown)
            .get("/shutdown/", Authorized, system::shutdown)
            .get("/shutdown/{*reason}", Authorized, system::shutdown),
    };
    routes
        .get("/echo", Open, system::echo)
        .get("/runtime/status", Authorized, system::runtime)
        .get("/logs", Authorized, logs::logs)
        .post("/logs/level", Authorized, logs::set_level)
        .get("/logs/download", Authorized, logs::download)
        .post("/torrents", Authorized, torrents::torrents)
        .post("/torrent/upload", Authorized, torrents::upload)
        .post("/cache", Authorized, torrents::cache)
        .get("/stat", Authorized, torrents::status)
        .get_or_head("/stream", Open, stream::stream)
        .get_or_head("/stream/", Open, stream::stream)
        .get_or_head("/stream/{*name}", Open, stream::stream)
        .get_or_head("/play/{hash}/{id}", Open, stream::play)
        .get("/subs/{hash}/{id}", Open, subs::subtitles)
        .get("/search/", search, search::rutor)
        .get("/search/{*query}", search, search::rutor)
        .get("/rutor/status", search, search::rutor_status)
        .get("/torznab/search/", search, search::torznab)
        .get("/torznab/search/{*query}", search, search::torznab)
        .get("/torznab/caps", search, search::capabilities)
        .post("/torznab/test", Authorized, search::test_torznab)
        .get("/jacred/search/", search, search::jacred)
        .get("/jacred/search/{*query}", search, search::jacred)
        .post("/jacred/test", Authorized, search::test_jacred)
        .any("/mcp", Authorized, mcp::endpoint)
        .any("/mcp/", Authorized, mcp::endpoint)
        .any("/mcp/{*path}", Authorized, mcp::endpoint)
        .get("/playlist", Open, playlist::playlist)
        .get("/playlist/", Open, playlist::playlist)
        .get("/playlist/{*name}", Open, playlist::playlist)
        .get("/playlistall/all.m3u", Authorized, playlist::all)
        .get("/mediabase", Authorized, playlist::media_base)
        .get("/download/{size}", Authorized, stream::download)
        .get("/ffp/status", Authorized, media::status)
        .get("/ffp/{hash}/{id}", Authorized, media::probe)
        .post("/settings", Authorized, settings::settings)
        .get("/storage/settings", Authorized, settings::storage)
        .post("/storage/settings", Authorized, settings::update_storage)
        .get("/tmdb/settings", Authorized, settings::tmdb)
        .get("/waf", Authorized, waf::lists)
        .post("/waf", Authorized, waf::update)
        .post("/viewed", Authorized, viewed::viewed)
        .get("/ssl/status", Authorized, ssl::status)
        .get("/ssl/cert", Authorized, ssl::certificate)
        .post("/ssl/upload", Authorized, ssl::upload)
        .post("/ssl/paths", Authorized, ssl::use_paths)
        .post("/ssl/selfsigned", Authorized, ssl::use_self_signed)
        .post("/ssl/regenerate", Authorized, ssl::regenerate)
}

/// Runs work with files away from the threads that serve streams.
pub async fn blocking<T: Send + 'static>(app: &Arc<App>, work: impl FnOnce(&Arc<App>) -> T + Send + 'static) -> T {
    let app = Arc::clone(app);
    match tokio::task::spawn_blocking(move || work(&app)).await {
        Ok(result) => result,
        Err(err) => std::panic::resume_unwind(err.into_panic()),
    }
}

pub fn json<T: Serialize + ?Sized>(status: StatusCode, value: &T) -> Response {
    match gojson::to_vec(value) {
        Ok(body) => (status, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], body).into_response(),
        Err(err) => {
            tracing::error!("Error encoding a response: {err}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorBody {
    pub error: String,
}

pub fn error(status: StatusCode, message: impl Display) -> Response {
    json(status, &ErrorBody { error: message.to_string() })
}
