//! The access lists of the web server.

use super::{ErrorBody, blocking, error, json};
use crate::app::App;
use crate::config::{WafConfig, text_to_list};
use crate::gojson::{self, GoFields};
use crate::security::waf::{DEFAULT_BLOCKED_REFERERS, Rules, Warning};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa::ToSchema;

#[derive(Debug, Serialize, ToSchema)]
pub struct WafResponse {
    /// One IP, range, CIDR or comment per line
    whitelist: String,
    blacklist: String,
    /// One blocked site per line
    referers: String,
    /// Sites that are blocked unless this is switched off
    default_referers: &'static [&'static str],
    default_referers_enabled: bool,
    ip_enabled: bool,
    referer_enabled: bool,
    read_only: bool,
    /// Rules that were ignored
    warnings: Vec<Warning>,
}

impl WafResponse {
    fn new(rules: &Rules, read_only: bool) -> Self {
        Self {
            whitelist: rules.whitelist.clone(),
            blacklist: rules.blacklist.clone(),
            referers: rules.referers.clone(),
            default_referers: &DEFAULT_BLOCKED_REFERERS,
            default_referers_enabled: rules.blocks_defaults,
            ip_enabled: rules.ip_enabled(),
            referer_enabled: rules.referer_enabled(),
            read_only,
            warnings: rules.warnings.clone(),
        }
    }
}

/// All three lists are required; an empty text clears a list.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default)]
pub struct WafRequest {
    #[schema(required = true, nullable = false)]
    whitelist: Option<String>,
    #[schema(required = true, nullable = false)]
    blacklist: Option<String>,
    #[schema(required = true, nullable = false)]
    referers: Option<String>,
    /// Whether to block the sites known to the server; stays as it is if missing
    default_referers_enabled: Option<bool>,
}

impl GoFields for WafRequest {
    const FIELDS: &'static [&'static str] = &["whitelist", "blacklist", "referers", "default_referers_enabled"];
}

/// Get HTTP WAF lists
#[utoipa::path(get, path = "/waf", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, description = "Allowed and blocked IPs, blocked sites", body = WafResponse)))]
pub async fn lists(State(app): State<Arc<App>>) -> Response {
    json(StatusCode::OK, &WafResponse::new(&app.waf.rules(), app.store.read_only()))
}

/// Update HTTP WAF lists
///
/// Replaces all lists and applies them at once.
#[utoipa::path(post, path = "/waf", tag = "API", security(("BasicAuth" = [])), request_body = WafRequest,
    responses(
        (status = 200, description = "The new lists", body = WafResponse),
        (status = 400, description = "A list is missing", body = ErrorBody),
        (status = 403, description = "Read-only mode", body = ErrorBody),
        (status = 500, description = "Saving failed, the old lists stay in force", body = ErrorBody),
    ))]
pub async fn update(State(app): State<Arc<App>>, body: Bytes) -> Response {
    if app.store.read_only() {
        return error(StatusCode::FORBIDDEN, "Read-only mode");
    }
    let request: WafRequest = match gojson::decode(&body) {
        Ok(request) => request,
        Err(err) => return error(StatusCode::BAD_REQUEST, err),
    };
    let (whitelist, blacklist, referers) = match (&request.whitelist, &request.blacklist, &request.referers) {
        (Some(whitelist), Some(blacklist), Some(referers)) => (whitelist, blacklist, referers),
        (whitelist, blacklist, referers) => {
            let missing = [("Whitelist", whitelist), ("Blacklist", blacklist), ("Referers", referers)];
            let missing = missing.iter().filter(|(_, value)| value.is_none());
            let messages: Vec<String> = missing
                .map(|(name, _)| {
                    format!("Key: 'wafUpdateReq.{name}' Error:Field validation for '{name}' failed on the 'required' tag")
                })
                .collect();
            return error(StatusCode::BAD_REQUEST, messages.join("\n"));
        }
    };
    let config = WafConfig {
        whitelist: text_to_list(whitelist),
        blacklist: text_to_list(blacklist),
        referers: text_to_list(referers),
        disable_default_referers: !request.default_referers_enabled.unwrap_or_else(|| app.waf.rules().blocks_defaults),
        ..WafConfig::default()
    };
    match blocking(&app, move |app| app.waf.update(config)).await {
        Ok(rules) => json(StatusCode::OK, &WafResponse::new(&rules, app.store.read_only())),
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, err),
    }
}
