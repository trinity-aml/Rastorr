//! A router that treats unknown addresses the way gin does.

use crate::app::App;
use crate::security::auth::{Identity, wants_prompt};
use crate::security::redirect::html_escape;
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::handler::Handler;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, MethodRouter, any, on};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Open,
    /// Needs an account if the server runs with `--httpauth`
    Authorized,
}

pub struct Routes {
    app: Arc<App>,
    router: Router<Arc<App>>,
    known: Vec<(Method, String)>,
    /// Filled when all routes are known
    tables: Arc<OnceLock<Tables>>,
}

type Tables = HashMap<Method, matchit::Router<()>>;

impl Routes {
    pub fn new(app: Arc<App>) -> Self {
        Self { app, router: Router::new(), known: Vec::new(), tables: Arc::default() }
    }

    pub fn app(&self) -> &App {
        &self.app
    }

    /// Unlike in plain axum, `HEAD` does not reach the handler of `GET`: the Go server answers
    /// it with 404 unless the route has it.
    pub fn get<H, T>(self, path: &str, access: Access, handler: H) -> Self
    where
        H: Handler<T, Arc<App>>,
        T: 'static,
    {
        let route = self.guard(access, on(MethodFilter::GET, handler));
        let tables = Arc::clone(&self.tables);
        self.add(Method::GET, path, route.head(async move |request: Request| no_route(&tables, &request)))
    }

    /// A route that answers `HEAD` too.
    pub fn get_or_head<H, T>(mut self, path: &str, access: Access, handler: H) -> Self
    where
        H: Handler<T, Arc<App>>,
        T: 'static,
    {
        let route = self.guard(access, on(MethodFilter::GET, handler));
        self.known.push((Method::HEAD, path.to_owned()));
        self.add(Method::GET, path, route)
    }

    pub fn post<H, T>(self, path: &str, access: Access, handler: H) -> Self
    where
        H: Handler<T, Arc<App>>,
        T: 'static,
    {
        let route = self.guard(access, on(MethodFilter::POST, handler));
        self.add(Method::POST, path, route)
    }

    /// A route that answers every method.
    pub fn any<H, T>(mut self, path: &str, access: Access, handler: H) -> Self
    where
        H: Handler<T, Arc<App>>,
        T: 'static,
    {
        let route = match access {
            Access::Open => any(handler),
            Access::Authorized => any(handler).layer(from_fn_with_state(Arc::clone(&self.app), require_account)),
        };
        for method in [Method::HEAD, Method::POST, Method::PUT, Method::PATCH, Method::DELETE, Method::OPTIONS] {
            self.known.push((method, path.to_owned()));
        }
        self.add(Method::GET, path, route)
    }

    fn guard(&self, access: Access, route: MethodRouter<Arc<App>>) -> MethodRouter<Arc<App>> {
        match access {
            Access::Open => route,
            Access::Authorized => route.route_layer(from_fn_with_state(Arc::clone(&self.app), require_account)),
        }
    }

    fn add(mut self, method: Method, path: &str, route: MethodRouter<Arc<App>>) -> Self {
        self.router = self.router.route(path, route);
        self.known.push((method, path.to_owned()));
        self
    }

    pub fn known(&self) -> &[(Method, String)] {
        &self.known
    }

    pub fn finish(self) -> Router {
        let mut tables = Tables::new();
        for (method, path) in self.known {
            // cannot fail: axum has already accepted the same paths
            let _ = tables.entry(method).or_default().insert(path, ());
        }
        let _ = self.tables.set(tables);
        let tables = self.tables;
        let fallback = async move |request: Request| no_route(&tables, &request);
        self.router.method_not_allowed_fallback(fallback.clone()).fallback(fallback).with_state(self.app)
    }
}

pub fn not_found() -> Response {
    (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/plain")], "404 page not found").into_response()
}

/// `/echo/` is redirected to `/echo` and the other way round if that address exists.
fn no_route(tables: &OnceLock<Tables>, request: &Request) -> Response {
    let path = request.uri().path();
    let other = match path.strip_suffix('/') {
        Some(shorter) => shorter.to_owned(),
        None => format!("{path}/"),
    };
    // `//host` would lead to another site
    let is_local = other.starts_with('/') && !other.starts_with("//");
    if !is_local || tables.get().and_then(|tables| tables.get(request.method())).is_none_or(|table| table.at(&other).is_err()) {
        return not_found();
    }
    let query = request.uri().query().map(|query| format!("?{query}")).unwrap_or_default();
    redirect(request.method(), &(other + &query))
}

/// Like Go's `http.Redirect`: 301 for `GET`, otherwise 307, which keeps the method.
pub fn redirect(method: &Method, location: &str) -> Response {
    let (status, text) = match *method {
        Method::GET => (StatusCode::MOVED_PERMANENTLY, "Moved Permanently"),
        _ => (StatusCode::TEMPORARY_REDIRECT, "Temporary Redirect"),
    };
    let Ok(value) = HeaderValue::try_from(location) else { return not_found() };
    let mut response = status.into_response();
    response.headers_mut().insert(header::LOCATION, value);
    if matches!(*method, Method::GET | Method::HEAD) {
        response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    }
    if *method == Method::GET {
        *response.body_mut() = Body::from(format!("<a href=\"{}\">{text}</a>.\n\n", html_escape(location)));
    }
    response
}

async fn require_account(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let identity = request.extensions().get::<Identity>().cloned().unwrap_or_default();
    if app.auth.allows(&identity) { next.run(request).await } else { unauthorized(request.headers()) }
}

pub fn unauthorized(headers: &HeaderMap) -> Response {
    let mut response = StatusCode::UNAUTHORIZED.into_response();
    if wants_prompt(headers) {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Basic realm=Authorization Required"));
    }
    response
}
