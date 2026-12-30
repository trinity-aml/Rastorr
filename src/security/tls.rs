//! The certificate the HTTPS port serves. It is replaced without a restart when its files change,
//! when other files are chosen in the settings, and when the self-signed one is renewed.

use super::certs::{CertDir, CertError, Pair, Paths};
use crate::config::{BtSets, Store};
use rustls::ServerConfig;
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use tokio_util::sync::CancellationToken;

/// Handshakes look at the files, but not more often than this. File events are not used: they can
/// get lost (network drives, some containers), and the BSDs do not report every change.
const CHECK_INTERVAL: Duration = Duration::from_secs(5);
const RENEW_INTERVAL: Duration = Duration::from_secs(3600);

/// Why a certificate cannot be changed from the web UI.
#[derive(Debug, thiserror::Error)]
pub enum ChangeError {
    #[error("Read-only mode")]
    ReadOnly,
    #[error("the certificate is set by --sslcert/--sslkey")]
    SetByFlags,
    #[error("not using the self-signed certificate")]
    NotSelfSigned,
    #[error(transparent)]
    Cert(#[from] CertError),
}

#[derive(Default)]
pub struct TlsOptions {
    /// `--sslcert` and `--sslkey`, if both are given
    pub from_flags: Option<Paths>,
    /// The values of `--ip`
    pub bind_hosts: Vec<String>,
}

pub struct Tls {
    store: Arc<Store>,
    certs: CertDir,
    options: TlsOptions,
    current: Mutex<Current>,
    /// Serialises changes of the configured certificate.
    changes: Mutex<()>,
}

/// The served certificate and the state of its files when they were last looked at.
struct Current {
    key: Arc<CertifiedKey>,
    files: FileState,
    /// Newer files that could not be used. They are read again: they may be repaired without a sign of it.
    refused: Option<FileState>,
    checked: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileState {
    paths: Paths,
    modified: [Option<SystemTime>; 2],
}

impl FileState {
    fn of(paths: Paths) -> Self {
        let modified = [&paths.0, &paths.1].map(|path| path.metadata().and_then(|meta| meta.modified()).ok());
        Self { paths, modified }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tls {
    /// Loads the configured certificate, or makes a self-signed one if there is none.
    pub fn start(store: Arc<Store>, options: TlsOptions) -> Result<Arc<Self>, CertError> {
        let certs = CertDir::new(store.dir());
        let configured = options.from_flags.clone().unwrap_or_else(|| configured_paths(&store));
        let paths = certs.ensure(&configured, &crate::net::cert_ips(&options.bind_hosts))?;
        save_paths(&store, &paths);
        let pair = Pair::load(&paths.0, &paths.1)?;
        tracing::info!("Certificate valid: {} expires: {}", pair.leaf.subject, super::certs::rfc3339(pair.leaf.not_after));
        let current = Current { key: pair.key, files: FileState::of(paths), refused: None, checked: Instant::now() };
        Ok(Arc::new(Self {
            store,
            certs,
            options,
            current: Mutex::new(current),
            changes: Mutex::new(()),
        }))
    }

    /// Settings for the HTTPS port: HTTP/2 and HTTP/1.1 over TLS 1.2 and newer.
    pub fn server_config(self: &Arc<Self>) -> Result<Arc<ServerConfig>, rustls::Error> {
        let mut config = ServerConfig::builder_with_provider(Arc::new(super::crypto_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Resolver(Arc::clone(self))));
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }

    /// The files in use. Settings name them, but cannot be saved in read-only mode and lose them
    /// when they are reset.
    pub fn paths(&self) -> Paths {
        if let Some(paths) = &self.options.from_flags {
            return paths.clone();
        }
        let paths = configured_paths(&self.store);
        if is_empty(&paths) { lock(&self.current).files.paths.clone() } else { paths }
    }

    pub fn is_self_signed(&self) -> bool {
        self.certs.is_generated(&self.paths())
    }

    pub fn set_by_flags(&self) -> bool {
        self.options.from_flags.is_some()
    }

    fn cert_ips(&self) -> Vec<IpAddr> {
        crate::net::cert_ips(&self.options.bind_hosts)
    }

    // ----- changes from the web UI

    pub fn check_changeable(&self) -> Result<(), ChangeError> {
        if self.store.read_only() {
            return Err(ChangeError::ReadOnly);
        }
        if self.set_by_flags() {
            return Err(ChangeError::SetByFlags);
        }
        Ok(())
    }

    pub fn upload(&self, cert_pem: &[u8], key_pem: &[u8]) -> Result<(), ChangeError> {
        self.change(|certs| {
            let paths = certs.save_uploaded(cert_pem, key_pem)?;
            tracing::info!("Uploaded HTTPS certificate saved: {}", paths.0.display());
            Ok(paths)
        })
    }

    pub fn use_files(&self, cert: &Path, key: &Path) -> Result<(), ChangeError> {
        self.change(|_| {
            let paths = (super::certs::clean_path(cert), super::certs::clean_path(key));
            Pair::load(&paths.0, &paths.1)?;
            Ok(paths)
        })
    }

    /// Goes back to the self-signed certificate. An existing one is reused, as devices may
    /// already trust it.
    pub fn use_self_signed(&self) -> Result<(), ChangeError> {
        self.change(|certs| Ok(certs.ensure(&certs.generated(), &self.cert_ips())?))
    }

    pub fn regenerate(&self) -> Result<(), ChangeError> {
        self.change(|certs| {
            if !certs.is_generated(&self.paths()) {
                return Err(ChangeError::NotSelfSigned);
            }
            Ok(certs.generate(&self.cert_ips())?)
        })
    }

    fn change(&self, prepare: impl FnOnce(&CertDir) -> Result<Paths, ChangeError>) -> Result<(), ChangeError> {
        self.check_changeable()?;
        let _guard = lock(&self.changes);
        let before = self.paths();
        let paths = prepare(&self.certs)?;
        save_paths(&self.store, &paths);
        if self.certs.is_uploaded(&before)
            && !self.certs.is_uploaded(&paths)
            && let Err(err) = self.certs.remove_uploaded()
        {
            tracing::warn!("Error removing uploaded certificate: {err}");
        }
        self.reload_if_changed();
        Ok(())
    }

    // ----- reloading

    /// Loads the files again if they changed. A broken file is reported once, and the previous
    /// certificate stays in use.
    fn reload_if_changed(&self) {
        let paths = self.paths();
        let mut current = lock(&self.current);
        current.checked = Instant::now();
        let files = FileState::of(paths);
        if files == current.files {
            return;
        }
        match Pair::load(&files.paths.0, &files.paths.1) {
            Ok(pair) => {
                tracing::info!(
                    "TLS certificate reloaded: {} expires: {}",
                    files.paths.0.display(),
                    super::certs::rfc3339(pair.leaf.not_after)
                );
                (current.key, current.files, current.refused) = (pair.key, files, None);
            }
            Err(err) => {
                if current.refused.as_ref() != Some(&files) {
                    tracing::error!("TLS certificate reload failed, keeping previous certificate: {err}");
                }
                current.refused = Some(files);
            }
        }
    }

    fn certificate(&self) -> Arc<CertifiedKey> {
        if lock(&self.current).checked.elapsed() >= CHECK_INTERVAL {
            self.reload_if_changed();
        }
        Arc::clone(&lock(&self.current).key)
    }

    fn renew_self_signed(&self) {
        let _guard = lock(&self.changes);
        let paths = self.paths();
        if !self.certs.is_generated(&paths) {
            return;
        }
        match self.certs.ensure(&paths, &self.cert_ips()) {
            Ok(_) => self.reload_if_changed(),
            Err(err) => tracing::error!("Self-signed certificate renewal failed: {err}"),
        }
    }

    /// Renews the self-signed certificate in time, until `stop`.
    pub async fn keep_valid(self: Arc<Self>, stop: CancellationToken) {
        while stop.run_until_cancelled(tokio::time::sleep(RENEW_INTERVAL)).await.is_some() {
            let tls = Arc::clone(&self);
            let _ = tokio::task::spawn_blocking(move || tls.renew_self_signed()).await;
        }
    }
}

pub fn configured_paths(store: &Store) -> Paths {
    let sets = store.sets();
    (PathBuf::from(&sets.ssl_cert), PathBuf::from(&sets.ssl_key))
}

fn is_empty(paths: &Paths) -> bool {
    paths.0.as_os_str().is_empty() || paths.1.as_os_str().is_empty()
}

fn save_paths(store: &Arc<Store>, paths: &Paths) {
    let sets = store.sets();
    let (ssl_cert, ssl_key) = (paths.0.to_string_lossy().into_owned(), paths.1.to_string_lossy().into_owned());
    if sets.ssl_cert != ssl_cert || sets.ssl_key != ssl_key {
        store.use_sets(BtSets { ssl_cert, ssl_key, ..(*sets).clone() });
    }
}

#[derive(Debug)]
struct Resolver(Arc<Tls>);

impl std::fmt::Debug for Tls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tls").field("paths", &self.paths()).finish_non_exhaustive()
    }
}

impl ResolvesServerCert for Resolver {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.certificate())
    }
}

/// Reports a client's failed handshakes once per quiet period: a browser that does not accept a
/// self-signed certificate retries every second.
#[derive(Default)]
pub struct HandshakeErrors(Mutex<HashMap<IpAddr, Instant>>);

const QUIET_PERIOD: Duration = Duration::from_secs(600);
/// Bounds the memory that port scanners can take up.
const MAX_CLIENTS: usize = 1024;

impl HandshakeErrors {
    pub fn report(&self, client: IpAddr, error: &std::io::Error) {
        if !self.is_first(client, Instant::now()) {
            return;
        }
        let reason = error.to_string();
        let hint = if reason.to_lowercase().contains("certificate") || reason.contains("UnknownCA") {
            " (the client does not trust the certificate; with a self-signed cert accept it in the browser, \
             or use --sslcert/--sslkey with a trusted one)"
        } else {
            ""
        };
        tracing::info!(
            "TLS handshake failed from {client}: {reason}{hint}; further handshake errors from this client are hidden for 10m"
        );
    }

    fn is_first(&self, client: IpAddr, now: Instant) -> bool {
        let mut seen = lock(&self.0);
        if seen.get(&client).is_some_and(|last| now.duration_since(*last) < QUIET_PERIOD) {
            return false;
        }
        if seen.len() >= MAX_CLIENTS {
            seen.clear();
        }
        seen.insert(client, now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::certs::tests::valid_user_cert;
    use super::*;
    use crate::config::StoreOptions;
    use std::fs;

    fn start(dir: &Path, from_flags: Option<Paths>) -> Arc<Tls> {
        let store = Store::open(StoreOptions { dir: dir.to_owned(), ..Default::default() }).unwrap();
        Tls::start(store, TlsOptions { from_flags, bind_hosts: vec!["127.0.0.1".to_owned()] }).unwrap()
    }

    fn served(tls: &Tls) -> Vec<u8> {
        lock(&tls.current).key.cert[0].to_vec()
    }

    #[test]
    fn switches_between_certificates() {
        let dir = tempfile::tempdir().unwrap();
        let tls = start(dir.path(), None);
        let own = served(&tls);
        assert!(tls.is_self_signed());

        let (cert, key) = valid_user_cert("example.com");
        tls.upload(cert.as_bytes(), key.as_bytes()).unwrap();
        assert_ne!(served(&tls), own);
        assert!(matches!(tls.regenerate(), Err(ChangeError::NotSelfSigned)));
        assert!(tls.upload(b"bad", b"bad").is_err());
        assert_eq!(super::super::certs::CertDir::new(dir.path()).inspect(&tls.paths()).dns_names, ["example.com"], "a bad upload changes nothing");

        tls.use_self_signed().unwrap();
        assert_eq!(served(&tls), own, "the existing one is reused");
        assert!(!dir.path().join("ssl/uploaded.key").exists());
        tls.regenerate().unwrap();
        assert_ne!(served(&tls), own);
    }

    #[test]
    fn a_changed_file_is_used_unless_it_is_broken() {
        let dir = tempfile::tempdir().unwrap();
        let paths = (dir.path().join("c.pem"), dir.path().join("k.pem"));
        let (cert, key) = valid_user_cert("one.example");
        fs::write(&paths.0, cert).unwrap();
        fs::write(&paths.1, &key).unwrap();
        let tls = start(dir.path(), Some(paths.clone()));
        let first = served(&tls);
        assert!(matches!(tls.use_self_signed(), Err(ChangeError::SetByFlags)));

        fs::write(&paths.0, "broken").unwrap();
        tls.reload_if_changed();
        assert_eq!(served(&tls), first);

        let (cert, key) = valid_user_cert("two.example");
        fs::write(&paths.0, cert).unwrap();
        fs::write(&paths.1, key).unwrap();
        tls.certificate();
        assert_eq!(served(&tls), first, "it was checked a moment ago");
        lock(&tls.current).checked -= CHECK_INTERVAL;
        tls.certificate();
        assert_ne!(served(&tls), first);
    }

    #[test]
    fn files_that_could_not_be_used_are_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let paths = (dir.path().join("c.pem"), dir.path().join("k.pem"));
        // as after a change of rights, the time of the file tells nothing
        let time = SystemTime::now() + Duration::from_secs(60);
        let write = |path: &Path, text: &str| {
            fs::write(path, text).unwrap();
            fs::File::options().append(true).open(path).unwrap().set_modified(time).unwrap();
        };
        let (cert, key) = valid_user_cert("one.example");
        write(&paths.0, &cert);
        write(&paths.1, &key);
        let tls = start(dir.path(), Some(paths.clone()));
        let first = served(&tls);
        let (cert, key) = valid_user_cert("two.example");
        fs::write(&paths.0, cert).unwrap();
        write(&paths.1, "broken");
        for _ in 0..2 {
            tls.reload_if_changed();
            assert_eq!(served(&tls), first);
        }
        write(&paths.1, &key);
        tls.reload_if_changed();
        assert_ne!(served(&tls), first);
        assert!(lock(&tls.current).refused.is_none());
    }

    #[test]
    fn repeated_handshake_errors_are_hidden() {
        let errors = HandshakeErrors::default();
        let (a, b) = ("10.0.0.1".parse().unwrap(), "::1".parse().unwrap());
        let now = Instant::now();
        assert!(errors.is_first(a, now) && errors.is_first(b, now));
        assert!(!errors.is_first(a, now + QUIET_PERIOD / 2));
        assert!(errors.is_first(a, now + QUIET_PERIOD));
    }
}
