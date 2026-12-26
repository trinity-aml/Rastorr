//! Who may talk to the server and how: accounts, access lists, TLS and redirects to HTTPS.

pub mod auth;
pub mod caroots;
pub mod certs;
pub mod redirect;
pub mod tls;
pub mod waf;

/// `ring` rather than `aws-lc-rs`, which needs CMake and more for many of the routers and TV boxes
/// TorrServer is built for. The price is that connections use no post-quantum key exchange, which
/// is why rustls discourages it.
#[allow(deprecated)]
pub fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}
