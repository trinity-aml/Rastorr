//! The HTTPS certificate. Modes and ports are set on the command line only.

use super::{ErrorBody, blocking, error, json};
use crate::app::App;
use crate::config::query_escape;
use crate::gojson::{self, GoFields};
use crate::security::certs::{CertDir, Info, MAX_PEM_SIZE, certificates_only};
use crate::security::tls::{ChangeError, Tls, configured_paths};
use axum::body::Bytes;
use axum::extract::multipart::{Field, MultipartRejection};
use axum::extract::{Multipart, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use utoipa::ToSchema;

#[derive(Debug, Serialize, ToSchema)]
pub struct SslStatus {
    /// Whether TorrServer was started with `--ssl`; the certificate can be changed only then
    enabled: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    port: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    http_port: String,
    http_enabled: bool,
    force_https: bool,
    http_media: bool,
    read_only: bool,
    /// The certificate is set by `--sslcert` and `--sslkey`, so it cannot be changed here
    cert_from_flags: bool,
    cert: Info,
}

fn current_status(app: &App) -> SslStatus {
    let args = &app.args;
    let paths = app.tls.as_ref().map_or_else(|| configured_paths(&app.store), |tls| tls.paths());
    SslStatus {
        enabled: args.ssl,
        port: if args.ssl { app.ports.https.to_string() } else { String::new() },
        http_port: app.ports.http.to_string(),
        http_enabled: app.http_enabled(),
        force_https: args.ssl && args.force_https,
        http_media: args.ssl && args.force_https && args.http_media,
        read_only: app.store.read_only(),
        cert_from_flags: args.cert_from_flags().is_some(),
        cert: CertDir::new(app.store.dir()).inspect(&paths),
    }
}

/// HTTPS status
///
/// Mode, ports and the configured certificate. Never contains key material.
#[utoipa::path(get, path = "/ssl/status", tag = "API", security(("BasicAuth" = [])),
    responses((status = 200, body = SslStatus)))]
pub async fn status(State(app): State<Arc<App>>) -> Response {
    json(StatusCode::OK, &blocking(&app, |app| current_status(app)).await)
}

/// Download the HTTPS certificate
///
/// For devices that should trust the self-signed certificate. The private key is never served.
#[utoipa::path(get, path = "/ssl/cert", tag = "API", security(("BasicAuth" = [])),
    responses(
        (status = 200, description = "The certificate chain, PEM", content_type = "application/x-x509-ca-cert", body = String),
        (status = 404, description = "HTTPS is off", body = ErrorBody),
    ))]
pub async fn certificate(State(app): State<Arc<App>>) -> Response {
    let file = blocking(&app, |app| {
        let tls = app.tls.as_ref()?;
        let path = tls.paths().0;
        let name = if tls.is_self_signed() { "torrserver.crt".into() } else { path.file_name()?.to_string_lossy().into_owned() };
        let pem = std::fs::read_to_string(&path).inspect_err(|err| tracing::error!("{}: {err}", path.display())).ok()?;
        Some((name, certificates_only(&pem)))
    });
    let Some((name, pem)) = file.await else { return error(StatusCode::NOT_FOUND, "no certificate configured") };
    let disposition = match name.is_ascii() {
        true => format!("attachment; filename=\"{}\"", name.replace(['"', '\\'], "_")),
        false => format!("attachment; filename*=UTF-8''{}", query_escape(&name)),
    };
    let headers = [(header::CONTENT_TYPE, "application/x-x509-ca-cert".to_owned()), (header::CONTENT_DISPOSITION, disposition)];
    (headers, pem).into_response()
}

/// Makes a change and returns the new status. `invalid` is the status for a certificate that
/// cannot be used.
async fn change<F>(app: &Arc<App>, invalid: StatusCode, action: F) -> Response
where
    F: FnOnce(&Tls) -> Result<(), ChangeError> + Send + 'static,
{
    let result = blocking(app, move |app| match &app.tls {
        Some(tls) => action(tls).map(|()| current_status(app)).map_err(|err| refusal(&err, invalid)),
        None => Err(https_is_off()),
    });
    result.await.map_or_else(|refusal| refusal, |status| json(StatusCode::OK, &status))
}

fn https_is_off() -> Response {
    error(StatusCode::CONFLICT, "HTTPS is not enabled (start TorrServer with --ssl)")
}

fn refusal(err: &ChangeError, invalid: StatusCode) -> Response {
    let status = match err {
        ChangeError::ReadOnly => StatusCode::FORBIDDEN,
        ChangeError::SetByFlags | ChangeError::NotSelfSigned => StatusCode::CONFLICT,
        ChangeError::Cert(_) => invalid,
    };
    error(status, err)
}

/// Whether the certificate may be changed at all, asked before looking at the request.
fn check_changeable(app: &App) -> Result<(), Response> {
    let tls = app.tls.as_ref().ok_or_else(https_is_off)?;
    tls.check_changeable().map_err(|err| refusal(&err, StatusCode::INTERNAL_SERVER_ERROR))
}

#[derive(ToSchema)]
#[allow(dead_code)] // only describes the form
pub struct UploadForm {
    /// Certificate chain, PEM
    #[schema(format = Binary, content_media_type = "application/octet-stream")]
    cert: String,
    /// Unencrypted private key, PEM
    #[schema(format = Binary, content_media_type = "application/octet-stream")]
    key: String,
}

/// Upload an HTTPS certificate
///
/// The pair must match and be valid now. It is used at once, without a restart.
#[utoipa::path(post, path = "/ssl/upload", tag = "API", security(("BasicAuth" = [])),
    request_body(content = UploadForm, content_type = "multipart/form-data"),
    responses(
        (status = 200, body = SslStatus),
        (status = 400, description = "Not a usable pair", body = ErrorBody),
        (status = 403, description = "Read-only mode", body = ErrorBody),
        (status = 409, description = "HTTPS is off or the certificate is set by flags", body = ErrorBody),
    ))]
pub async fn upload(State(app): State<Arc<App>>, form: Result<Multipart, MultipartRejection>) -> Response {
    if let Err(refusal) = check_changeable(&app) {
        return refusal;
    }
    let (mut cert, mut key) = (Err("file is required"), Err("file is required"));
    if let Ok(mut form) = form {
        while let Ok(Some(field)) = form.next_field().await {
            match field.name() {
                Some("cert") if field.file_name().is_some() => cert = read_file(field).await,
                Some("key") if field.file_name().is_some() => key = read_file(field).await,
                _ => {}
            }
        }
    }
    let (cert, key) = match (cert, key) {
        (Ok(cert), Ok(key)) => (cert, key),
        (Err(err), _) => return error(StatusCode::BAD_REQUEST, format!("cert: {err}")),
        (_, Err(err)) => return error(StatusCode::BAD_REQUEST, format!("key: {err}")),
    };
    change(&app, StatusCode::BAD_REQUEST, move |tls| tls.upload(&cert, &key)).await
}

async fn read_file(mut field: Field<'_>) -> Result<Vec<u8>, &'static str> {
    let mut data = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(|_| "file is incomplete")? {
        if data.len() + chunk.len() > MAX_PEM_SIZE {
            return Err("file is too large");
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default)]
pub struct SslPathsRequest {
    #[schema(required = true)]
    cert: String,
    #[schema(required = true)]
    key: String,
}

impl GoFields for SslPathsRequest {
    const FIELDS: &'static [&'static str] = &["cert", "key"];
}

/// Use HTTPS certificate files by path
///
/// For files on the server that acme.sh or certbot keep up to date. Renewals are picked up
/// without a restart.
#[utoipa::path(post, path = "/ssl/paths", tag = "API", security(("BasicAuth" = [])), request_body = SslPathsRequest,
    responses(
        (status = 200, body = SslStatus),
        (status = 400, description = "Not a usable pair", body = ErrorBody),
        (status = 403, description = "Read-only mode", body = ErrorBody),
        (status = 409, description = "HTTPS is off or the certificate is set by flags", body = ErrorBody),
    ))]
pub async fn use_paths(State(app): State<Arc<App>>, body: Bytes) -> Response {
    if let Err(refusal) = check_changeable(&app) {
        return refusal;
    }
    match gojson::decode::<SslPathsRequest>(&body) {
        Ok(paths) if !paths.cert.is_empty() && !paths.key.is_empty() => {
            let action = move |tls: &Tls| tls.use_files(Path::new(&paths.cert), Path::new(&paths.key));
            change(&app, StatusCode::BAD_REQUEST, action).await
        }
        _ => error(StatusCode::BAD_REQUEST, "cert and key paths are required"),
    }
}

/// Use the self-signed HTTPS certificate
///
/// Reuses the existing one if possible, and deletes an uploaded certificate.
#[utoipa::path(post, path = "/ssl/selfsigned", tag = "API", security(("BasicAuth" = [])),
    responses(
        (status = 200, body = SslStatus),
        (status = 403, description = "Read-only mode", body = ErrorBody),
        (status = 409, description = "HTTPS is off or the certificate is set by flags", body = ErrorBody),
        (status = 500, description = "The certificate cannot be made", body = ErrorBody),
    ))]
pub async fn use_self_signed(State(app): State<Arc<App>>) -> Response {
    change(&app, StatusCode::INTERNAL_SERVER_ERROR, Tls::use_self_signed).await
}

/// Regenerate the self-signed HTTPS certificate
///
/// For the current addresses and host name. Only if the self-signed certificate is in use.
#[utoipa::path(post, path = "/ssl/regenerate", tag = "API", security(("BasicAuth" = [])),
    responses(
        (status = 200, body = SslStatus),
        (status = 403, description = "Read-only mode", body = ErrorBody),
        (status = 409, description = "Another certificate is in use", body = ErrorBody),
        (status = 500, description = "The certificate cannot be made", body = ErrorBody),
    ))]
pub async fn regenerate(State(app): State<Arc<App>>) -> Response {
    change(&app, StatusCode::INTERNAL_SERVER_ERROR, Tls::regenerate).await
}
