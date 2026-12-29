//! The API description at `/swagger/`.

use super::api::{logs, media, playlist, search, settings, ssl, stream, subs, system, torrents, viewed, waf};
use super::pages;
#[cfg(feature = "gst")]
use crate::gst::http as gst;
use super::routes::{Access, Routes, not_found, redirect};
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use std::sync::{Arc, LazyLock};
use utoipa::openapi::security::{Http, HttpAuthScheme, SecurityScheme};
use utoipa::{Modify, OpenApi};
use utoipa_swagger_ui::Config;

#[derive(OpenApi)]
#[openapi(
    info(title = "Swagger Torrserver API", description = "Torrent streaming server.", version = crate::VERSION,
        license(name = "GPL 3.0")),
    external_docs(url = "https://swagger.io/resources/open-api/", description = "OpenAPI"),
    paths(
        system::echo, system::shutdown, system::runtime, logs::logs, logs::set_level, logs::download,
        torrents::torrents, torrents::upload, torrents::cache, torrents::status,
        stream::stream, stream::play, stream::download, subs::subtitles,
        search::rutor, search::rutor_status, search::torznab, search::capabilities, search::test_torznab, search::jacred, search::test_jacred,
        playlist::playlist, playlist::all, playlist::media_base, media::status, media::probe,
        settings::settings, settings::storage, settings::update_storage, settings::tmdb,
        waf::lists, waf::update, viewed::viewed,
        ssl::status, ssl::certificate, ssl::upload, ssl::use_paths, ssl::use_self_signed, ssl::regenerate,
        pages::magnets,
    ),
    modifiers(&BasicAuth),
)]
pub struct ApiDoc;

struct BasicAuth;

impl Modify for BasicAuth {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let scheme = SecurityScheme::Http(Http::new(HttpAuthScheme::Basic));
        openapi.components.get_or_insert_default().add_security_scheme("BasicAuth", scheme);
    }
}

/// What only some builds have
#[cfg(feature = "gst")]
#[derive(OpenApi)]
#[openapi(paths(
    gst::settings, gst::update_settings, gst::echo, gst::remove, gst::heartbeat, gst::probe,
    gst::master, gst::video, gst::init, gst::segment, gst::subtitles,
))]
struct Gstreamer;

#[cfg(not(feature = "gst"))]
#[derive(OpenApi)]
#[openapi(paths(settings::gstreamer, settings::update_gstreamer))]
struct Gstreamer;

pub fn document() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi().merge_from(Gstreamer::openapi())
}

static DOC: LazyLock<Option<String>> = LazyLock::new(|| {
    document().to_json().inspect_err(|err| tracing::error!("Error encoding the API description: {err}")).ok()
});

/// Relative, so that it also works behind a proxy that adds a path prefix.
static UI_CONFIG: LazyLock<Arc<Config<'static>>> = LazyLock::new(|| Arc::new(Config::new(["doc.json"])));

pub fn add_routes(routes: Routes) -> Routes {
    routes.get("/swagger/", Access::Open, swagger).get("/swagger/{*file}", Access::Open, swagger)
}

async fn swagger(uri: Uri) -> Response {
    match uri.path().trim_start_matches("/swagger/") {
        "" => redirect(&Method::GET, "/swagger/index.html"),
        "doc.json" => match &*DOC {
            Some(doc) => ([(header::CONTENT_TYPE, "application/json; charset=utf-8")], doc.as_str()).into_response(),
            None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        },
        file => match utoipa_swagger_ui::serve(file, Arc::clone(&UI_CONFIG)) {
            Ok(Some(file)) => ([(header::CONTENT_TYPE, file.content_type)], file.bytes.into_owned()).into_response(),
            Ok(None) => not_found(),
            Err(err) => {
                tracing::error!("Swagger UI: {err}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        },
    }
}
