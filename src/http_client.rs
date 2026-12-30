//! HTTP requests of the server itself: torrent files, tracker lists, trackers, posters, search.

use crate::dns::Resolver;
use crate::security::crypto_provider;
use reqwest::header::{ETAG, HeaderMap, HeaderName, HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, LOCATION, USER_AGENT};
use reqwest::{Client, ClientBuilder, Response, StatusCode, Url};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};
use std::error::Error as _;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const MAX_REDIRECTS: usize = 10;
/// How long a download may stand still
const STALLED: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("{0}")]
    Request(String),
    #[error("{0}")]
    Status(StatusCode),
    #[error("answer is larger than {0} bytes")]
    TooLarge(usize),
    #[error("stopped after {MAX_REDIRECTS} redirects")]
    Redirects,
    #[error("{0}")]
    File(#[from] std::io::Error),
    /// A redirect to something other than HTTP, such as a magnet link
    #[error("redirected to {0}")]
    Elsewhere(String),
}

impl From<reqwest::Error> for FetchError {
    fn from(err: reqwest::Error) -> Self {
        // the address may contain a key
        let err = err.without_url();
        // the reason is in the innermost error, the outer ones only say that something failed
        let (mut text, mut source) = (err.to_string(), err.source());
        while let Some(inner) = source {
            text += &format!(": {inner}");
            source = inner.source();
        }
        Self::Request(text)
    }
}

pub fn tls_config(verify: bool) -> ClientConfig {
    let provider = Arc::new(crypto_provider());
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("ring supports the default versions");
    if !verify {
        return builder.dangerous().with_custom_certificate_verifier(Arc::new(AnyCertificate(provider))).with_no_client_auth();
    }
    // apps cannot read the certificates there, only ask the system about others
    #[cfg(target_os = "ios")]
    {
        let verifier = rustls_platform_verifier::Verifier::new(provider).expect("it needs nothing on this system");
        builder.dangerous().with_custom_certificate_verifier(Arc::new(verifier)).with_no_client_auth()
    }
    #[cfg(not(target_os = "ios"))]
    {
        static ROOTS: OnceLock<Arc<rustls::RootCertStore>> = OnceLock::new();
        let roots = ROOTS.get_or_init(|| {
            let mut store = rustls::RootCertStore::empty();
            store.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            Arc::new(store)
        });
        builder.with_root_certificates(Arc::clone(roots)).with_no_client_auth()
    }
}

/// A client that checks certificates and uses the proxy from the environment, if any.
pub fn builder() -> ClientBuilder {
    Client::builder().tls_backend_preconfigured(tls_config(true)).dns_resolver(Resolver::shared()).redirect(reqwest::redirect::Policy::none())
}

/// A client for trackers. Many have expired certificates, and what they say is not trusted anyway.
pub fn tracker_builder() -> ClientBuilder {
    Client::builder().tls_backend_preconfigured(tls_config(false)).dns_resolver(Resolver::shared())
}

/// The client for everything but trackers.
pub fn shared() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| builder().build().expect("the TLS settings are valid"))
}

/// A client for pages that are passed on as they are.
pub fn following_redirects() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        let builder = builder().redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS));
        let builder = builder.user_agent(concat!("Rastorr/", env!("TS_VERSION"))).connect_timeout(Duration::from_secs(30));
        builder.build().expect("the TLS settings are valid")
    })
}

/// Gets a document of limited size.
pub async fn fetch(url: &str, user_agent: &str, timeout: Duration, limit: usize) -> Result<Vec<u8>, FetchError> {
    let request = async { read_body(open(url, user_agent, HeaderMap::new()).await?, limit).await };
    tokio::time::timeout(timeout, request).await.unwrap_or_else(|_| Err(timed_out()))
}

/// What a server says about the version of a document. It is sent back to learn whether there is another one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Version {
    etag: String,
    last_modified: String,
}

impl Version {
    fn of(headers: &HeaderMap) -> Self {
        let text = |name: HeaderName| headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default().to_owned();
        Self { etag: text(ETAG), last_modified: text(LAST_MODIFIED) }
    }

    fn conditions(&self) -> HeaderMap {
        [(IF_NONE_MATCH, &self.etag), (IF_MODIFIED_SINCE, &self.last_modified)]
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .filter_map(|(name, value)| Some((name, HeaderValue::from_str(value).ok()?)))
            .collect()
    }
}

/// Saves a document of at most `limit` bytes to a file. Returns its version, or nothing if it is still the `known` one.
pub async fn download(url: &str, path: &Path, limit: usize, known: Option<&Version>) -> Result<Option<Version>, FetchError> {
    let agent = format!("Rastorr/{}", crate::VERSION);
    let conditions = known.map(Version::conditions).unwrap_or_default();
    let is_asked = !conditions.is_empty();
    let mut response = match tokio::time::timeout(STALLED, open(url, &agent, conditions)).await.map_err(|_| timed_out())? {
        Err(FetchError::Status(StatusCode::NOT_MODIFIED)) if is_asked => return Ok(None),
        answer => answer?,
    };
    let mut size = 0;
    let mut file = tokio::fs::File::create(path).await?;
    while let Some(chunk) = tokio::time::timeout(STALLED, response.chunk()).await.map_err(|_| timed_out())?? {
        size += chunk.len();
        if size > limit {
            return Err(FetchError::TooLarge(limit));
        }
        file.write_all(&chunk).await?;
    }
    file.sync_all().await?;
    Ok(Some(Version::of(response.headers())))
}

fn timed_out() -> FetchError {
    FetchError::Request("timeout".to_owned())
}

/// Requests a document and follows redirects.
async fn open(url: &str, user_agent: &str, headers: HeaderMap) -> Result<Response, FetchError> {
    let mut url = Url::parse(url).map_err(|err| FetchError::Request(err.to_string()))?;
    for _ in 0..=MAX_REDIRECTS {
        let response = shared().get(url.clone()).headers(headers.clone()).header(USER_AGENT, user_agent).send().await?;
        let status = response.status();
        if !status.is_redirection() {
            return if status == StatusCode::OK { Ok(response) } else { Err(FetchError::Status(status)) };
        }
        url = next_url(&url, response.headers()).ok_or(FetchError::Status(status))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(FetchError::Elsewhere(url.into()));
        }
    }
    Err(FetchError::Redirects)
}

fn next_url(url: &Url, headers: &HeaderMap) -> Option<Url> {
    url.join(std::str::from_utf8(headers.get(LOCATION)?.as_bytes()).ok()?).ok()
}

/// Reads the body of an answer unless it is larger than `limit`.
pub async fn read_body(mut response: Response, limit: usize) -> Result<Vec<u8>, FetchError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            return Err(FetchError::TooLarge(limit));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, signature, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, signature, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
