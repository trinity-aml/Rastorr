//! Root certificates for outgoing HTTPS on systems that keep them in unusual places.
//!
//! Entware, used on routers such as Keenetic, installs them under `/opt/etc/ssl`.

use std::path::{Path, PathBuf};

const SYSTEM_FILES: [&str; 6] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/pki/tls/cacert.pem",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/ssl/cert.pem",
];
const SYSTEM_DIRS: [&str; 2] = ["/etc/ssl/certs", "/etc/pki/tls/certs"];
const ENTWARE_FILES: [&str; 2] = ["/opt/etc/ssl/certs/ca-certificates.crt", "/opt/etc/ssl/cert.pem"];
const ENTWARE_DIRS: [&str; 1] = ["/opt/etc/ssl/certs"];

#[derive(Debug, PartialEq, Eq)]
pub enum CaRoots {
    /// Nothing to do
    System,
    /// Values for `SSL_CERT_FILE` and `SSL_CERT_DIR`
    Entware { file: Option<PathBuf>, dir: Option<PathBuf> },
    Missing,
}

/// Looks for root certificates below `root` (`/` outside of tests).
pub fn find(root: &Path) -> CaRoots {
    if first_file(root, &SYSTEM_FILES).is_some() || first_dir(root, &SYSTEM_DIRS).is_some() {
        return CaRoots::System;
    }
    match (first_file(root, &ENTWARE_FILES), first_dir(root, &ENTWARE_DIRS)) {
        (None, None) => CaRoots::Missing,
        (file, dir) => CaRoots::Entware { file, dir },
    }
}

fn first_file(root: &Path, paths: &[&str]) -> Option<PathBuf> {
    paths.iter().map(|path| root.join(&path[1..])).find(|path| path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0))
}

fn first_dir(root: &Path, paths: &[&str]) -> Option<PathBuf> {
    paths.iter().map(|path| root.join(&path[1..])).find(|path| {
        path.read_dir().is_ok_and(|entries| entries.flatten().any(|entry| entry.path().is_file()))
    })
}

/// Points TLS clients at Entware's certificates if the system has none. Returns a message for
/// the log.
///
/// # Safety
/// Changes the environment, so no other thread may be running yet.
pub unsafe fn configure() -> Option<String> {
    let is_set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if !cfg!(target_os = "linux") || is_set("SSL_CERT_FILE") || is_set("SSL_CERT_DIR") {
        return None;
    }
    match find(Path::new("/")) {
        CaRoots::System => None,
        CaRoots::Missing => Some(
            "Warning: no trusted root CA certificates found, outgoing HTTPS requests will fail. \
             Install ca-certificates or set SSL_CERT_FILE/SSL_CERT_DIR"
                .to_owned(),
        ),
        CaRoots::Entware { file, dir } => {
            let mut message = "Root CA certificates:".to_owned();
            for (name, value) in [("SSL_CERT_FILE", file), ("SSL_CERT_DIR", dir)] {
                if let Some(value) = value {
                    message += &format!(" {name}={}", value.display());
                    // SAFETY: the caller guarantees that this is the only thread
                    unsafe { std::env::set_var(name, value) };
                }
            }
            Some(message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn system_certificates_win_over_entware() {
        let root = tempfile::tempdir().unwrap();
        let write = |path: &str, data: &str| {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, data).unwrap();
            path
        };
        assert_eq!(find(root.path()), CaRoots::Missing);
        write("etc/ssl/cert.pem", "");
        assert_eq!(find(root.path()), CaRoots::Missing, "an empty bundle does not count");
        let file = write("opt/etc/ssl/certs/ca-certificates.crt", "pem");
        let dir = file.parent().unwrap().to_owned();
        assert_eq!(find(root.path()), CaRoots::Entware { file: Some(file), dir: Some(dir) });
        write("etc/ssl/certs/root.pem", "pem");
        assert_eq!(find(root.path()), CaRoots::System);
    }
}
