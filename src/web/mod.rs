//! The web server: API, web UI and the connections they are served on.

pub mod api;
pub mod content;
mod files;
pub mod middleware;
pub mod msx;
pub mod openapi;
pub mod pages;
pub mod query;
pub mod routes;
pub mod server;
mod sniff;

use crate::app::App;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{StatusCode, header};
use axum::middleware::{from_fn, from_fn_with_state, map_response};
use axum::response::{IntoResponse, Response};
use routes::Routes;
use std::any::Any;
use std::sync::Arc;
use tower_http::catch_panic::CatchPanicLayer;

/// Largest request body. Uploaded torrents are the biggest; those of huge collections take up
/// tens of megabytes.
pub const MAX_BODY: usize = 64 * 1024 * 1024;

fn routes(app: &Arc<App>) -> Routes {
    let routes = api::add_routes(Routes::new(Arc::clone(app)));
    let routes = openapi::add_routes(pages::add_routes(routes));
    let routes = files::add_routes(msx::add_routes(routes));
    #[cfg(feature = "webdav")]
    let routes = crate::webdav::add_routes(routes);
    #[cfg(feature = "gst")]
    let routes = crate::gst::http::add_routes(routes);
    routes
}

pub fn router(app: &Arc<App>) -> Router {
    let state = || Arc::clone(app);
    // Layers of a router run inside its routes, which then add headers such as `Allow`. The
    // outer router has no routes, so its layers see every answer in its final form. The last
    // layer is the outermost one.
    Router::new()
        .fallback_service(routes(app).finish())
        .layer(map_response(without_allow))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(from_fn_with_state(state(), middleware::identify))
        .layer(from_fn(middleware::cors))
        .layer(CatchPanicLayer::custom(on_panic))
        .layer(from_fn_with_state(state(), middleware::access_lists))
        .layer(from_fn_with_state(state(), middleware::access_log))
}

/// axum tells which methods an address has even if the answer is a plain 404.
async fn without_allow(mut response: Response) -> Response {
    if response.status() == StatusCode::NOT_FOUND {
        response.headers_mut().remove(header::ALLOW);
    }
    response
}

/// The panic itself is logged by the panic hook.
fn on_panic(_: Box<dyn Any + Send>) -> Response {
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}
