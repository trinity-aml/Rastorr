//! Search for torrents.

use super::{ErrorBody, error, json};
use crate::app::App;
use crate::gojson::{self, GoFields};
use crate::search::torznab::{Capabilities, Options};
use crate::search::rutor::RutorStatus;
use crate::search::{TorrentDetails, jacred, torznab};
use crate::web::query::Query;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa::ToSchema;

/// Makes a rutor search
///
/// All words must be in the title. Works without an account if the server runs with `--searchwa`.
#[utoipa::path(get, path = "/search/", tag = "API", security(("BasicAuth" = [])),
    params(("query" = String, Query, description = "Rutor query")),
    responses((status = 200, description = "Rutor torrent search result(s)", body = Vec<TorrentDetails>),
        (status = 400, description = "The search is switched off")))]
pub async fn rutor(State(app): State<Arc<App>>, uri: Uri) -> Response {
    if !app.store.sets().enable_rutor_search {
        return switched_off();
    }
    json(StatusCode::OK, &app.rutor.search(&Query::new(uri.query()).get_unescaped("query"), usize::MAX).await)
}

/// Tells the state of the RuTor list
///
/// The search finds nothing until it is loaded. Works without an account if the server runs with `--searchwa`.
#[utoipa::path(get, path = "/rutor/status", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "Whether it can be searched", body = RutorStatus)))]
pub async fn rutor_status(State(app): State<Arc<App>>) -> Response {
    let mut status = app.rutor.status();
    if app.store.sets().enable_rutor_search && !status.enabled {
        // the server answers a moment before it starts everything else
        (status.enabled, status.loading) = (true, true);
    }
    json(StatusCode::OK, &status)
}

/// Makes a torznab search
///
/// Asks all indexers from the settings, or one of them. Works without an account if the server
/// runs with `--searchwa`.
#[utoipa::path(get, path = "/torznab/search/", tag = "API", security(("BasicAuth" = [])),
    params(("query" = String, Query, description = "Torznab query"),
        ("index" = Option<i64>, Query, description = "Number of the indexer in the settings, from 0; all by default"),
        ("cat" = Option<String>, Query, description = "Torznab categories, comma-separated, instead of those of the indexer; empty to search all"),
        ("offset" = Option<i64>, Query, description = "How many results to skip; only with `index`"),
        ("limit" = Option<i64>, Query, description = "Max results of an indexer (default 100, at most 250)")),
    responses((status = 200, description = "Torznab torrent search result(s)", body = Vec<TorrentDetails>),
        (status = 400, description = "The search is switched off")))]
pub async fn torznab(State(app): State<Arc<App>>, uri: Uri) -> Response {
    let sets = app.store.sets();
    if !sets.enable_torznab_search {
        return switched_off();
    }
    let query = Query::new(uri.query());
    let indexers = sets.torznab_urls.as_deref().unwrap_or_default();
    let number = |name| query.get(name).parse().ok().filter(|number| *number > 0);
    let options = Options {
        index: query.get("index").parse().ok(),
        categories: query.has("cat").then(|| query.get("cat")),
        offset: number("offset").unwrap_or(0),
        limit: number("limit").unwrap_or(100).min(250),
    };
    json(StatusCode::OK, &torznab::search(indexers, &query.get_unescaped("query"), options).await)
}

/// What a torznab indexer can do
///
/// Its categories and limits. Works without an account if the server runs with `--searchwa`.
#[utoipa::path(get, path = "/torznab/caps", tag = "API", security(("BasicAuth" = [])),
    params(("index" = i64, Query, description = "Number of the indexer in the settings, from 0")),
    responses((status = 200, description = "Categories and limits", body = Capabilities),
        (status = 400, description = "The search is switched off or there is no such indexer", body = ErrorBody),
        (status = 500, description = "The indexer does not answer", body = ErrorBody)))]
pub async fn capabilities(State(app): State<Arc<App>>, uri: Uri) -> Response {
    let (sets, query) = (app.store.sets(), Query::new(uri.query()));
    if !sets.enable_torznab_search {
        return error(StatusCode::BAD_REQUEST, "torznab disabled");
    }
    if query.get("index").is_empty() {
        return error(StatusCode::BAD_REQUEST, "index required");
    }
    let index = query.get("index").parse::<usize>().ok();
    let Some(indexer) = index.and_then(|index| sets.torznab_urls.as_ref()?.get(index)) else {
        return error(StatusCode::BAD_REQUEST, "invalid index");
    };
    if indexer.host.is_empty() || indexer.key.is_empty() {
        return error(StatusCode::BAD_REQUEST, "indexer not configured");
    }
    match torznab::capabilities(&indexer.host, &indexer.key).await {
        Ok(capabilities) => json(StatusCode::OK, &capabilities),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, err),
    }
}

/// Makes a JacRed search
///
/// Asks the JacRed server from the settings. Works without an account if the server runs with
/// `--searchwa`.
#[utoipa::path(get, path = "/jacred/search/", tag = "API", security(("BasicAuth" = [])),
    params(("query" = String, Query, description = "JacRed query")),
    responses((status = 200, description = "JacRed torrent search result(s)", body = Vec<TorrentDetails>),
        (status = 400, description = "The search is switched off")))]
pub async fn jacred(State(app): State<Arc<App>>, uri: Uri) -> Response {
    let sets = app.store.sets();
    if !sets.enable_jacred_search {
        return switched_off();
    }
    json(StatusCode::OK, &jacred::search(&sets, &Query::new(uri.query()).get_unescaped("query")).await)
}

fn switched_off() -> Response {
    json(StatusCode::BAD_REQUEST, &[] as &[TorrentDetails])
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default)]
pub struct SearchTest {
    host: String,
    key: String,
}

impl GoFields for SearchTest {
    const FIELDS: &'static [&'static str] = &["host", "key"];
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TestResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    success: bool,
}

/// Checks a torznab indexer
#[utoipa::path(post, path = "/torznab/test", tag = "API", security(("BasicAuth" = [])), request_body = SearchTest,
    responses((status = 200, description = "Whether it answers", body = TestResult), (status = 400, description = "Wrong request")))]
pub async fn test_torznab(body: Bytes) -> Response {
    let Ok(request) = gojson::decode::<SearchTest>(&body) else { return StatusCode::BAD_REQUEST.into_response() };
    result_of(torznab::test(&request.host, &request.key).await)
}

/// Checks a JacRed server
#[utoipa::path(post, path = "/jacred/test", tag = "API", security(("BasicAuth" = [])), request_body = SearchTest,
    responses((status = 200, description = "Whether it answers", body = TestResult), (status = 400, description = "Wrong request")))]
pub async fn test_jacred(body: Bytes) -> Response {
    let Ok(request) = gojson::decode::<SearchTest>(&body) else { return StatusCode::BAD_REQUEST.into_response() };
    result_of(jacred::test(&request.host, &request.key).await)
}

fn result_of(result: Result<(), impl std::fmt::Display>) -> Response {
    let error = result.err().map(|err| err.to_string());
    json(StatusCode::OK, &TestResult { success: error.is_none(), error })
}
