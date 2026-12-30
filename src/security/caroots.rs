//! Root certificates for outgoing HTTPS on systems that keep them in unusual places.
//!
//! Entware, used on routers such as Keenetic, installs them under `/opt/etc/ssl`. Android has a
//! folder of its own, which the TLS library does not know.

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
/// Since Android 14 the list comes with updates of the system, the old folder may be out of date
const ANDROID_DIRS: [&str; 2] = ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"];
/// Certificates added by the user
const ANDROID_ADDED: [&str; 1] = ["/data/misc/keychain/certs-added"];
const TERMUX_FILES: [&str; 1] = ["/data/data/com.termux/files/usr/etc/tls/cert.pem"];

#[derive(Debug, PartialEq, Eq)]
pub enum CaRoots {
    /// Nothing to do
    System,
    /// Values for `SSL_CERT_FILE` and `SSL_CERT_DIR`
    Elsewhere { file: Option<PathBuf>, dirs: Vec<PathBuf> },
    Missing,
}

/// Looks for root certificates below `root` (`/` outside of tests).
pub fn find(root: &Path) -> CaRoots {
    if first_file(root, &SYSTEM_FILES).is_some() || first_dir(root, &SYSTEM_DIRS).is_some() {
        return CaRoots::System;
    }
    match (first_file(root, &ENTWARE_FILES), first_dir(root, &ENTWARE_DIRS)) {
        (None, None) => CaRoots::Missing,
        (file, dir) => CaRoots::Elsewhere { file, dirs: dir.into_iter().collect() },
    }
}

/// The same on Android.
pub fn find_on_android(root: &Path) -> CaRoots {
    let file = first_file(root, &TERMUX_FILES);
    let dirs: Vec<_> = [first_dir(root, &ANDROID_DIRS), first_dir(root, &ANDROID_ADDED)].into_iter().flatten().collect();
    if file.is_none() && dirs.is_empty() { CaRoots::Missing } else { CaRoots::Elsewhere { file, dirs } }
}

fn first_file(root: &Path, paths: &[&str]) -> Option<PathBuf> {
    paths.iter().map(|path| root.join(&path[1..])).find(|path| path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0))
}

fn first_dir(root: &Path, paths: &[&str]) -> Option<PathBuf> {
    paths.iter().map(|path| root.join(&path[1..])).find(|path| {
        path.read_dir().is_ok_and(|entries| entries.flatten().any(|entry| entry.path().is_file()))
    })
}

/// Points TLS clients at the certificates if they are not in the usual places. Returns a message
/// for the log.
///
/// # Safety
/// Changes the environment, so no other thread may be running yet.
pub unsafe fn configure() -> Option<String> {
    let is_set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if !cfg!(any(target_os = "linux", target_os = "android")) || is_set("SSL_CERT_FILE") || is_set("SSL_CERT_DIR") {
        return None;
    }
    let find = if cfg!(target_os = "android") { find_on_android } else { find };
    match find(Path::new("/")) {
        CaRoots::System => None,
        CaRoots::Missing => Some(
            "Warning: no trusted root CA certificates found, outgoing HTTPS requests will fail. \
             Install ca-certificates or set SSL_CERT_FILE/SSL_CERT_DIR"
                .to_owned(),
        ),
        CaRoots::Elsewhere { file, dirs } => {
            let mut message = "Root CA certificates:".to_owned();
            let dirs = std::env::join_paths(dirs).expect("none of the names has a colon");
            for (name, value) in [("SSL_CERT_FILE", file.unwrap_or_default().into_os_string()), ("SSL_CERT_DIR", dirs)] {
                if !value.is_empty() {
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
        assert_eq!(find(root.path()), CaRoots::Elsewhere { file: Some(file), dirs: vec![dir] });
        write("etc/ssl/certs/root.pem", "pem");
        assert_eq!(find(root.path()), CaRoots::System);
    }

    #[test]
    fn certificates_of_android_are_found() {
        let root = tempfile::tempdir().unwrap();
        let write = |dir: &str| {
            let dir = root.path().join(dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("5ed36f99.0"), "pem").unwrap();
            dir
        };
        fs::create_dir_all(root.path().join("apex/com.android.conscrypt/cacerts")).unwrap();
        assert_eq!(find_on_android(root.path()), CaRoots::Missing);
        let old = write("system/etc/security/cacerts");
        assert_eq!(find_on_android(root.path()), CaRoots::Elsewhere { file: None, dirs: vec![old] });
        let new = write("apex/com.android.conscrypt/cacerts");
        let added = write("data/misc/keychain/certs-added");
        assert_eq!(find_on_android(root.path()), CaRoots::Elsewhere { file: None, dirs: vec![new, added] });
    }
}
