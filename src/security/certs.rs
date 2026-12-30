//! Certificate files: loading and checking them, and the server's own self-signed certificate.
//!
//! A certificate supplied by the user is never replaced, not even one copied over the default
//! location: whether the server may rewrite a file is decided by what is in it.

use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, SanType,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
use rustls::sign::CertifiedKey;
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use utoipa::ToSchema;
use x509_parser::prelude::{FromDer, GeneralName, X509Certificate, X509Name};

/// Largest certificate or key file accepted for upload.
pub const MAX_PEM_SIZE: usize = 1 << 20;

const RENEW_BEFORE: Duration = Duration::days(30);
const SELF_SIGNED_VALIDITY: Duration = Duration::days(365);
/// How many addresses of the previous certificate a renewed one keeps.
const MAX_KEPT_IPS: usize = 16;
/// Older versions and the original have made theirs with the second name
const ORGANIZATIONS: [&str; 2] = [crate::NAME, "TorrServer"];

#[derive(Debug, thiserror::Error)]
pub enum CertError {
    #[error("{path}: {source}", path = path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("no certificate found")]
    NoCertificate,
    #[error("no private key found")]
    NoKey,
    #[error("malformed PEM: {0}")]
    Pem(#[from] rustls::pki_types::pem::Error),
    #[error("malformed certificate")]
    Malformed,
    #[error("certificate and key don't form a valid pair: {0}")]
    Pair(#[from] rustls::Error),
    #[error("certificate is not valid until {}", rfc3339(*.0))]
    NotYetValid(OffsetDateTime),
    #[error("certificate has expired on {}", rfc3339(*.0))]
    Expired(OffsetDateTime),
    #[error("both a certificate and a private key are required")]
    Empty,
    #[error("private key is not PEM encoded")]
    KeyNotPem,
    #[error("private key is password protected; upload it unencrypted")]
    KeyEncrypted,
    #[error("generate certificate: {0}")]
    Generate(#[from] rcgen::Error),
    #[error("invalid ssl cert {cert:?} / key {key:?}: {source}{hint}")]
    UserCertificate { cert: PathBuf, key: PathBuf, source: Box<CertError>, hint: &'static str },
    #[error("refusing to overwrite {0:?} / {1:?}: not a certificate that this server has made")]
    NotOwned(PathBuf, PathBuf),
}

const DEFAULT_LOCATION_HINT: &str =
    " (this server has not made it, so it is left untouched; delete both files to have a new one generated)";

type Result<T> = std::result::Result<T, CertError>;

pub fn rfc3339(time: OffsetDateTime) -> String {
    time.format(&Rfc3339).unwrap_or_default()
}

/// What the server needs to know about a certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub subject: String,
    pub issuer: String,
    pub dns_names: Vec<String>,
    pub ips: Vec<IpAddr>,
    pub not_before: OffsetDateTime,
    pub not_after: OffsetDateTime,
    /// Made by this server, an older version or the original
    own: bool,
}

impl Leaf {
    pub fn parse(der: &[u8]) -> Result<Self> {
        let (_, cert) = X509Certificate::from_der(der).map_err(|_| CertError::Malformed)?;
        let time = |t: x509_parser::time::ASN1Time| OffsetDateTime::from_unix_timestamp(t.timestamp()).map_err(|_| CertError::Malformed);
        let (mut dns_names, mut ips) = (Vec::new(), Vec::new());
        if let Ok(Some(names)) = cert.subject_alternative_name() {
            for name in &names.value.general_names {
                match name {
                    GeneralName::DNSName(name) => dns_names.push((*name).to_owned()),
                    GeneralName::IPAddress(ip) => ips.extend(ip_from_bytes(ip)),
                    _ => {}
                }
            }
        }
        let organizations: Vec<_> = cert.subject().iter_organization().map(|o| o.as_str().unwrap_or_default()).collect();
        let own = cert.subject().as_raw() == cert.issuer().as_raw()
            && matches!(organizations[..], [name] if ORGANIZATIONS.contains(&name))
            && cert.verify_signature(None).is_ok();
        Ok(Self {
            subject: name_to_string(cert.subject()),
            issuer: name_to_string(cert.issuer()),
            dns_names,
            ips,
            not_before: time(cert.validity().not_before)?,
            not_after: time(cert.validity().not_after)?,
            own,
        })
    }

    fn check_time(&self) -> Result<()> {
        let now = OffsetDateTime::now_utc();
        if now < self.not_before {
            return Err(CertError::NotYetValid(self.not_before));
        }
        if now > self.not_after {
            return Err(CertError::Expired(self.not_after));
        }
        Ok(())
    }
}

fn ip_from_bytes(bytes: &[u8]) -> Option<IpAddr> {
    match bytes.len() {
        4 => Some(IpAddr::from(<[u8; 4]>::try_from(bytes).ok()?)),
        16 => Some(IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?).to_canonical()),
        _ => None,
    }
}

/// The RFC 2253 form Go prints: last component first, `CN=name,O=org`.
fn name_to_string(name: &X509Name<'_>) -> String {
    let rdns: Vec<String> = name
        .iter_rdn()
        .map(|rdn| {
            let attributes: Vec<String> = rdn
                .iter()
                .map(|attribute| {
                    let oid = attribute.attr_type().to_id_string();
                    let kind = match oid.as_str() {
                        "2.5.4.3" => "CN",
                        "2.5.4.5" => "SERIALNUMBER",
                        "2.5.4.6" => "C",
                        "2.5.4.7" => "L",
                        "2.5.4.8" => "ST",
                        "2.5.4.9" => "STREET",
                        "2.5.4.10" => "O",
                        "2.5.4.11" => "OU",
                        "2.5.4.17" => "POSTALCODE",
                        _ => oid.as_str(),
                    };
                    match attribute.as_str() {
                        Ok(value) => format!("{kind}={}", escape_name(value)),
                        Err(_) => format!("{kind}=#{}", hex::encode(attribute.as_slice())),
                    }
                })
                .collect();
            attributes.join("+")
        })
        .collect();
    rdns.into_iter().rev().collect::<Vec<_>>().join(",")
}

fn escape_name(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for (i, ch) in value.char_indices() {
        let at_edge = i == 0 || i + 1 == value.len();
        if matches!(ch, ',' | '+' | '"' | '\\' | '<' | '>' | ';') || (ch == ' ' && at_edge) || (ch == '#' && i == 0) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// A certificate chain with its private key, checked to match and to be valid now.
#[derive(Clone, Debug)]
pub struct Pair {
    pub key: std::sync::Arc<CertifiedKey>,
    pub leaf: Leaf,
}

impl Pair {
    pub fn parse(cert_pem: &[u8], key_pem: &[u8]) -> Result<Self> {
        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem).collect::<std::result::Result<_, _>>()?;
        let leaf = Leaf::parse(chain.first().ok_or(CertError::NoCertificate)?)?;
        let key = PrivateKeyDer::from_pem_slice(key_pem).map_err(|err| match err {
            rustls::pki_types::pem::Error::NoItemsFound => CertError::NoKey,
            other => other.into(),
        })?;
        let key = CertifiedKey::from_der(chain, key, &super::crypto_provider())?;
        leaf.check_time()?;
        Ok(Self { key: key.into(), leaf })
    }

    pub fn load(cert: &Path, key: &Path) -> Result<Self> {
        Self::parse(&read(cert)?, &read(key)?)
    }

    /// Whether the chain leads to a root certificate this system trusts.
    fn is_trusted(&self) -> bool {
        let native = rustls_native_certs::load_native_certs();
        let anchors: Vec<_> = native.certs.iter().filter_map(|der| webpki::anchor_from_trusted_cert(der).ok()).collect();
        let Some((leaf, intermediates)) = self.key.cert.split_first() else { return false };
        let Ok(leaf) = webpki::EndEntityCert::try_from(leaf) else { return false };
        let usage = webpki::KeyUsage::server_auth();
        leaf.verify_for_usage(webpki::ALL_VERIFICATION_ALGS, &anchors, intermediates, UnixTime::now(), usage, None, None).is_ok()
    }
}

/// The certificates of a PEM file. Such a file may hold the private key too, which must not get
/// out.
pub fn certificates_only(pem: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in pem.lines() {
        inside |= line.trim() == "-----BEGIN CERTIFICATE-----";
        if inside {
            out += line.trim();
            out.push('\n');
        }
        inside &= line.trim() != "-----END CERTIFICATE-----";
    }
    out
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|source| CertError::Io { path: path.to_owned(), source })
}

fn read_leaf(path: &Path) -> Option<Leaf> {
    let der = CertificateDer::pem_slice_iter(&fs::read(path).ok()?).next()?.ok()?;
    Leaf::parse(&der).ok()
}

/// Where the certificate in use comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// Nothing is configured yet
    None,
    /// Generated and renewed by the server
    SelfSigned,
    /// Uploaded from the web UI
    Uploaded,
    /// Files given by path
    User,
}

/// A certificate as shown in the web UI. Never contains key material.
#[derive(Debug, Serialize, ToSchema)]
pub struct Info {
    pub source: Source,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cert_file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key_file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub subject: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub issuer: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dns_names: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ips: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_after: Option<String>,
    /// Whether this system's root certificates vouch for it
    pub trusted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The certificate and key paths in use.
pub type Paths = (PathBuf, PathBuf);

/// Certificate files kept in the config directory.
#[derive(Clone, Debug)]
pub struct CertDir(PathBuf);

impl CertDir {
    pub fn new(config_dir: &Path) -> Self {
        Self(clean_path(config_dir))
    }

    /// `server.pem` and `server.key`, the self-signed certificate.
    pub fn generated(&self) -> Paths {
        (self.0.join("server.pem"), self.0.join("server.key"))
    }

    /// A fixed place, so a new upload replaces the previous one.
    pub fn uploaded(&self) -> Paths {
        (self.0.join("ssl/uploaded.crt"), self.0.join("ssl/uploaded.key"))
    }

    fn is_at(paths: &Paths, place: &Paths) -> bool {
        clean_path(&paths.0) == place.0 && clean_path(&paths.1) == place.1
    }

    /// The server's own certificate, or the place for it while it does not exist.
    pub fn is_generated(&self, paths: &Paths) -> bool {
        Self::is_at(paths, &self.generated()) && self.owns_generated()
    }

    pub fn is_uploaded(&self, paths: &Paths) -> bool {
        Self::is_at(paths, &self.uploaded())
    }

    pub fn source(&self, paths: &Paths) -> Source {
        if paths.0.as_os_str().is_empty() || paths.1.as_os_str().is_empty() {
            Source::None
        } else if self.is_generated(paths) {
            Source::SelfSigned
        } else if self.is_uploaded(paths) {
            Source::Uploaded
        } else {
            Source::User
        }
    }

    /// Whether the default location may be written to: it holds the server's certificate, or
    /// neither file exists. A key without a certificate may be the user's.
    fn owns_generated(&self) -> bool {
        let (cert, key) = self.generated();
        let missing = |path: &Path| matches!(path.metadata(), Err(err) if err.kind() == io::ErrorKind::NotFound);
        if missing(&cert) { missing(&key) } else { read_leaf(&cert).is_some_and(|leaf| leaf.own) }
    }

    pub fn inspect(&self, paths: &Paths) -> Info {
        let source = self.source(paths);
        let mut info = Info {
            source,
            cert_file: paths.0.to_string_lossy().into_owned(),
            key_file: paths.1.to_string_lossy().into_owned(),
            subject: String::new(),
            issuer: String::new(),
            dns_names: Vec::new(),
            ips: Vec::new(),
            not_before: None,
            not_after: None,
            trusted: false,
            error: None,
        };
        if source == Source::None {
            return info;
        }
        let leaf = match Pair::load(&paths.0, &paths.1) {
            Ok(pair) => {
                info.trusted = pair.is_trusted();
                Some(pair.leaf)
            }
            Err(err) => {
                info.error = Some(err.to_string());
                read_leaf(&paths.0)
            }
        };
        if let Some(leaf) = leaf {
            info.subject = leaf.subject;
            info.issuer = leaf.issuer;
            info.dns_names = leaf.dns_names;
            info.ips = leaf.ips.iter().map(IpAddr::to_string).collect();
            info.not_before = Some(rfc3339(leaf.not_before));
            info.not_after = Some(rfc3339(leaf.not_after));
        }
        info
    }

    /// Makes sure there is a usable certificate for `paths` and returns where it is.
    ///
    /// With empty paths a self-signed certificate is generated. It is renewed when it is
    /// damaged, about to expire, or lacks a current address or host name.
    pub fn ensure(&self, paths: &Paths, ips: &[IpAddr]) -> Result<Paths> {
        let generated = self.generated();
        if self.source(paths) == Source::None {
            if self.owns_generated() {
                return self.generate(ips);
            }
            let pair = Self::load_user(&generated, DEFAULT_LOCATION_HINT)?;
            tracing::info!("Using existing certificate at the default location: {} ({})", generated.0.display(), pair.leaf.subject);
            return Ok(generated);
        }
        if !self.is_generated(paths) {
            if self.is_uploaded(paths) {
                self.finish_upload();
            }
            let hint = if Self::is_at(paths, &generated) { DEFAULT_LOCATION_HINT } else { "" };
            Self::load_user(paths, hint)?;
            return Ok(paths.clone());
        }
        let leaf = match Pair::load(&paths.0, &paths.1) {
            Ok(pair) => pair.leaf,
            Err(err) => {
                tracing::warn!("Self-signed certificate is invalid, regenerating: {err}");
                return self.generate(ips);
            }
        };
        restrict_key(&paths.1);
        match renewal_reason(&leaf, ips) {
            None => Ok(paths.clone()),
            Some(reason) => {
                tracing::info!("Renewing self-signed certificate: {reason}");
                self.generate(&merge_ips(&leaf.ips, ips))
            }
        }
    }

    fn load_user(paths: &Paths, hint: &'static str) -> Result<Pair> {
        Pair::load(&paths.0, &paths.1).map_err(|err| CertError::UserCertificate {
            cert: paths.0.clone(),
            key: paths.1.clone(),
            source: Box::new(err),
            hint,
        })
    }

    /// Writes a new self-signed certificate.
    pub fn generate(&self, ips: &[IpAddr]) -> Result<Paths> {
        let (cert_path, key_path) = self.generated();
        if !self.owns_generated() {
            return Err(CertError::NotOwned(cert_path, key_path));
        }
        let now = OffsetDateTime::now_utc();
        // clocks of TVs and boxes are often a little behind
        let (cert, key) = self_signed(ips, now - Duration::hours(1), SELF_SIGNED_VALIDITY)?;
        // The certificate goes first: after a crash in between there is a certificate without a
        // key, which is regenerated, and not a lone key, which would look like the user's.
        write_file(&cert_path, cert.as_bytes(), 0o644)?;
        write_file(&key_path, key.as_bytes(), 0o600)?;
        tracing::info!("Self-signed certificate and private key generated successfully.");
        Ok((cert_path, key_path))
    }

    /// Checks and stores a certificate uploaded from the web UI.
    pub fn save_uploaded(&self, cert_pem: &[u8], key_pem: &[u8]) -> Result<Paths> {
        if cert_pem.is_empty() || key_pem.is_empty() {
            return Err(CertError::Empty);
        }
        let key_text = String::from_utf8_lossy(key_pem);
        if !key_text.contains("-----BEGIN ") {
            return Err(CertError::KeyNotPem);
        }
        if key_text.contains("DEK-Info:") || key_text.contains("BEGIN ENCRYPTED PRIVATE KEY") {
            return Err(CertError::KeyEncrypted);
        }
        Pair::parse(cert_pem, key_pem)?;
        let ((cert, key), (new_cert, new_key)) = (self.uploaded(), self.incoming());
        create_private_dir(&self.0.join("ssl"))?;
        self.finish_upload();
        let old_key = fs::read(&key).ok();
        // both are on the disk before one of them takes the place of the old one
        let result = write_new(&new_key, key_pem, 0o600)
            .and_then(|()| write_new(&new_cert, cert_pem, 0o644))
            .and_then(|()| rename(&new_key, &key))
            .and_then(|()| rename(&new_cert, &cert));
        if result.is_err() {
            if let Some(old_key) = old_key.filter(|old| fs::read(&key).is_ok_and(|now| now != *old)) {
                let _ = write_file(&key, &old_key, 0o600);
            }
            self.finish_upload();
        }
        result.map(|()| (cert, key))
    }

    /// The files of an upload until they take the place of the old ones.
    fn incoming(&self) -> Paths {
        (self.0.join("ssl/uploaded.crt.new"), self.0.join("ssl/uploaded.key.new"))
    }

    /// Ends an upload that was cut short. If only the key is in its place, the certificate follows.
    fn finish_upload(&self) {
        let ((cert, key), (new_cert, new_key)) = (self.uploaded(), self.incoming());
        if !new_key.exists() && Pair::load(&new_cert, &key).is_ok() {
            if let Err(err) = rename(&new_cert, &cert) {
                tracing::error!("An uploaded certificate cannot be put in its place: {err}");
            }
            return;
        }
        for path in [new_key, new_cert] {
            let _ = fs::remove_file(path);
        }
    }

    pub fn remove_uploaded(&self) -> Result<()> {
        let ((cert, key), (new_cert, new_key)) = (self.uploaded(), self.incoming());
        for path in [cert, key, new_cert, new_key] {
            match fs::remove_file(&path) {
                Err(source) if source.kind() != io::ErrorKind::NotFound => return Err(CertError::Io { path, source }),
                _ => {}
            }
        }
        Ok(())
    }
}

fn renewal_reason(leaf: &Leaf, ips: &[IpAddr]) -> Option<String> {
    if leaf.not_after - OffsetDateTime::now_utc() < RENEW_BEFORE {
        return Some(format!("expires on {}", rfc3339(leaf.not_after)));
    }
    if let Some(ip) = ips.iter().find(|ip| !is_volatile(**ip) && !leaf.ips.contains(ip)) {
        return Some(format!("missing IP {ip}"));
    }
    let name = local_dns_names().into_iter().find(|name| !leaf.dns_names.contains(name))?;
    Some(format!("missing hostname {name}"))
}

/// Global IPv6 addresses: privacy extensions replace them every few hours, so a missing one is
/// no reason to make a new certificate. Local ones (`fc00::/7`) are stable.
fn is_volatile(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(_) => false,
        IpAddr::V6(ip) => !ip.is_loopback() && !ip.is_unique_local() && !ip.is_unicast_link_local(),
    }
}

/// Current addresses and some stable ones of the previous certificate, so an interface that comes
/// and goes (VPN, Docker) does not cause a new certificate every time.
fn merge_ips(old: &[IpAddr], current: &[IpAddr]) -> Vec<IpAddr> {
    let kept = old.iter().filter(|ip| !ip.is_loopback() && !is_volatile(**ip) && !current.contains(ip));
    current.iter().chain(kept.take(MAX_KEPT_IPS)).copied().collect()
}

fn local_dns_names() -> Vec<String> {
    let mut names = vec!["localhost".to_owned()];
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    let host = host.strip_suffix(".local").unwrap_or(&host);
    // a certificate can hold only ASCII names
    if !host.is_empty() && host.is_ascii() {
        names.push(host.to_owned());
        names.push(format!("{host}.local"));
    }
    names
}

/// PEM of a new certificate and its key.
fn self_signed(ips: &[IpAddr], not_before: OffsetDateTime, validity: Duration) -> Result<(String, String)> {
    self_signed_by(crate::NAME, ips, not_before, validity)
}

fn self_signed_by(name: &str, ips: &[IpAddr], not_before: OffsetDateTime, validity: Duration) -> Result<(String, String)> {
    let mut all_ips = vec![IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)];
    for ip in ips {
        if !all_ips.contains(ip) {
            all_ips.push(*ip);
        }
    }
    let mut params = CertificateParams::new(local_dns_names())?;
    params.subject_alt_names.extend(all_ips.into_iter().map(SanType::IpAddress));
    params.distinguished_name = DistinguishedName::new();
    params.distinguished_name.push(DnType::OrganizationName, name);
    params.distinguished_name.push(DnType::CommonName, name);
    params.not_before = not_before;
    params.not_after = not_before + validity;
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let key = KeyPair::generate()?;
    let cert = params.self_signed(&key)?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// Replaces a file atomically, so a crash never leaves a truncated one.
fn write_file(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".tmp{}", std::process::id()));
    let tmp = path.with_file_name(name);
    write_new(&tmp, data, mode).and_then(|()| rename(&tmp, path)).inspect_err(|_| _ = fs::remove_file(&tmp))
}

fn write_new(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let result = create_with_mode(path, mode).and_then(|mut file| file.write_all(data).and_then(|()| file.sync_all()));
    result.map_err(|source| CertError::Io { path: path.to_owned(), source })
}

fn rename(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to).map_err(|source| CertError::Io { path: to.to_owned(), source })
}

#[cfg(unix)]
fn create_with_mode(path: &Path, mode: u32) -> io::Result<File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(path)?;
    // a leftover of an interrupted write keeps its old mode
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    Ok(file)
}

#[cfg(not(unix))]
fn create_with_mode(path: &Path, _: u32) -> io::Result<File> {
    OpenOptions::new().write(true).create(true).truncate(true).open(path)
}

fn create_private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path).map_err(|source| CertError::Io { path: path.to_owned(), source })
}

/// Old versions left the key readable by everyone.
fn restrict_key(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o077 != 0)
            && let Err(err) = fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        {
            tracing::warn!("Error restricting private key permissions: {err}");
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// An absolute path without `.` and `..`. Symlinks stay, so renewals through them are seen.
pub fn clean_path(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const LAN: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));

    /// A certificate of somebody else, with a key that matches.
    pub fn user_cert(name: &str, not_before: OffsetDateTime, validity: Duration) -> (String, String) {
        let mut params = CertificateParams::new(vec![name.to_owned()]).unwrap();
        params.distinguished_name.push(DnType::CommonName, name);
        params.not_before = not_before;
        params.not_after = not_before + validity;
        let key = KeyPair::generate().unwrap();
        (params.self_signed(&key).unwrap().pem(), key.serialize_pem())
    }

    pub fn valid_user_cert(name: &str) -> (String, String) {
        user_cert(name, OffsetDateTime::now_utc() - Duration::days(1), Duration::days(10))
    }

    fn setup() -> (tempfile::TempDir, CertDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let certs = CertDir::new(dir.path());
        let paths = certs.generated();
        (dir, certs, paths)
    }

    fn put(paths: &Paths, (cert, key): &(String, String)) {
        fs::write(&paths.0, cert).unwrap();
        fs::write(&paths.1, key).unwrap();
    }

    fn empty() -> Paths {
        Paths::default()
    }

    #[test]
    fn generates_a_certificate_when_nothing_is_configured() {
        let (_dir, certs, paths) = setup();
        assert_eq!(certs.ensure(&empty(), &[LAN]).unwrap(), paths);
        let info = certs.inspect(&paths);
        assert_eq!((info.source, info.error, info.trusted), (Source::SelfSigned, None, false));
        assert_eq!((info.subject.as_str(), info.issuer.as_str()), ("CN=Rastorr,O=Rastorr", "CN=Rastorr,O=Rastorr"));
        assert_eq!(info.ips, ["127.0.0.1", "::1", "192.168.1.10"]);
        assert_eq!(info.dns_names, local_dns_names());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(paths.1.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            fs::set_permissions(&paths.1, fs::Permissions::from_mode(0o644)).unwrap();
            certs.ensure(&paths, &[LAN]).unwrap();
            assert_eq!(paths.1.metadata().unwrap().permissions().mode() & 0o777, 0o600, "tightened");
        }
    }

    #[test]
    fn renews_its_own_certificate_only_when_needed() {
        let (_dir, certs, paths) = setup();
        certs.ensure(&empty(), &[LAN]).unwrap();
        let read = || fs::read(&paths.0).unwrap();
        let first = read();
        let global: IpAddr = "2001:4860::1".parse().unwrap();
        certs.ensure(&paths, &[LAN, global]).unwrap();
        assert_eq!(read(), first, "a rotating IPv6 address is no reason to renew");

        let other: IpAddr = "10.8.0.2".parse().unwrap();
        certs.ensure(&paths, &[other]).unwrap();
        let leaf = read_leaf(&paths.0).unwrap();
        assert!(leaf.ips.contains(&other) && leaf.ips.contains(&LAN), "keeps the old address: {:?}", leaf.ips);

        // close to expiry, expired, damaged, and without a key
        let now = OffsetDateTime::now_utc();
        for days in [29, -1] {
            put(&paths, &self_signed(&[LAN], now - Duration::days(300), Duration::days(300 + days)).unwrap());
            certs.ensure(&paths, &[LAN]).unwrap();
            assert!(read_leaf(&paths.0).unwrap().not_after - now > Duration::days(300));
        }
        fs::remove_file(&paths.1).unwrap();
        certs.ensure(&paths, &[LAN]).unwrap();
        Pair::load(&paths.0, &paths.1).unwrap();
    }

    #[test]
    fn a_certificate_of_the_original_is_its_own_too() {
        let (_dir, certs, paths) = setup();
        let now = OffsetDateTime::now_utc();
        let made_by = |name: &str, days: i64| self_signed_by(name, &[LAN], now - Duration::days(300), Duration::days(300 + days)).unwrap();
        put(&paths, &made_by("TorrServer", 60));
        let before = fs::read(&paths.0).unwrap();
        certs.ensure(&paths, &[LAN]).unwrap();
        assert_eq!((certs.source(&paths), fs::read(&paths.0).unwrap() == before), (Source::SelfSigned, true), "it stays");
        put(&paths, &made_by("TorrServer", 29));
        certs.ensure(&paths, &[LAN]).unwrap();
        assert_eq!(certs.inspect(&paths).subject, "CN=Rastorr,O=Rastorr", "it is renewed");
        put(&paths, &made_by("Somebody", 60));
        assert_eq!(certs.source(&paths), Source::User);
    }

    #[test]
    fn never_replaces_a_user_certificate() {
        let (dir, certs, default) = setup();
        let own = (dir.path().join("my.crt"), dir.path().join("my.key"));
        let now = OffsetDateTime::now_utc();
        for paths in [&own, &default] {
            put(paths, &valid_user_cert("example.com"));
            assert_eq!(certs.ensure(paths, &[LAN]).unwrap(), *paths);
            assert_eq!(certs.source(paths), Source::User);

            put(paths, &user_cert("example.com", now - Duration::days(9), Duration::days(5)));
            let before = fs::read(&paths.0).unwrap();
            let err = certs.ensure(paths, &[LAN]).unwrap_err().to_string();
            assert!(err.contains("certificate has expired on"), "{err}");
            assert_eq!(fs::read(&paths.0).unwrap(), before);
        }
        assert!(matches!(certs.ensure(&empty(), &[]), Err(CertError::UserCertificate { .. })));
        assert!(matches!(certs.generate(&[]), Err(CertError::NotOwned(..))));
        put(&default, &valid_user_cert("example.com"));
        assert_eq!(certs.ensure(&empty(), &[]).unwrap(), default, "adopted on the first start");
        fs::write(&default.0, "garbage").unwrap();
        assert!(certs.ensure(&default, &[]).is_err());
        fs::remove_file(&default.0).unwrap();
        assert!(certs.ensure(&default, &[]).is_err(), "a lone key may be the user's");
    }

    #[test]
    fn uploads_are_checked() {
        let (_dir, certs, _) = setup();
        let (cert, key) = valid_user_cert("example.com");
        let (_, other_key) = valid_user_cert("example.com");
        let encrypted = key.replace("PRIVATE KEY", "ENCRYPTED PRIVATE KEY");
        let expired = user_cert("a", OffsetDateTime::now_utc() - Duration::days(9), Duration::days(1));
        for (cert, key, want) in [
            (cert.as_str(), other_key.as_str(), "don't form a valid pair"),
            (&cert, "", "are required"),
            (&cert, "nonsense", "not PEM encoded"),
            (&cert, &encrypted, "password protected"),
            ("nonsense", &key, "no certificate found"),
            (&expired.0, &expired.1, "has expired"),
        ] {
            let err = certs.save_uploaded(cert.as_bytes(), key.as_bytes()).unwrap_err().to_string();
            assert!(err.contains(want), "{err:?} should contain {want:?}");
        }
        let paths = certs.save_uploaded(cert.as_bytes(), key.as_bytes()).unwrap();
        assert_eq!(certs.source(&paths), Source::Uploaded);
        assert_eq!(certs.inspect(&paths).dns_names, ["example.com"]);
        certs.remove_uploaded().unwrap();
        certs.remove_uploaded().unwrap();
        assert!(certs.inspect(&paths).error.is_some());
    }

    #[test]
    fn a_failed_upload_leaves_a_certificate_that_works() {
        let (_dir, certs, _) = setup();
        let (first, second) = (valid_user_cert("first.example"), valid_user_cert("second.example"));
        let save = |(cert, key): &(String, String)| certs.save_uploaded(cert.as_bytes(), key.as_bytes());
        let paths = save(&first).unwrap();
        let name = || certs.ensure(&paths, &[]).map(|paths| certs.inspect(&paths).dns_names);
        let (new_cert, new_key) = certs.incoming();

        // the certificate cannot be written
        fs::create_dir(&new_cert).unwrap();
        save(&second).unwrap_err();
        assert_eq!(name().unwrap(), ["first.example"]);
        fs::remove_dir(&new_cert).unwrap();

        // the server ended before, between and after the two files
        fs::write(&new_key, &second.1).unwrap();
        fs::write(&new_cert, &second.0).unwrap();
        assert_eq!(name().unwrap(), ["first.example"]);
        assert!(!new_key.exists() && !new_cert.exists());
        fs::write(&new_cert, &second.0).unwrap();
        fs::write(&paths.1, &second.1).unwrap();
        assert_eq!(name().unwrap(), ["second.example"]);
        assert!(!new_cert.exists());
        save(&first).unwrap();
        assert_eq!(name().unwrap(), ["first.example"]);
    }

    #[test]
    fn a_combined_file_does_not_leak_its_key() {
        let (cert, key) = valid_user_cert("example.com");
        assert_eq!(certificates_only(&format!("{key}{cert}{key}{cert}")), format!("{cert}{cert}").replace("\r\n", "\n"));
        assert_eq!(certificates_only(&key), "");
    }

    #[test]
    fn kept_addresses_are_bounded() {
        let old: Vec<IpAddr> = (0..40).map(|i| IpAddr::V4(Ipv4Addr::new(10, 0, 0, i))).collect();
        assert_eq!(merge_ips(&old, &[LAN]).len(), 1 + MAX_KEPT_IPS);
        assert_eq!(merge_ips(&["127.0.0.1".parse().unwrap(), "2a00::1".parse().unwrap(), LAN], &[LAN]), [LAN]);
    }

    #[test]
    fn names_are_escaped() {
        assert_eq!(escape_name(" a,b+c "), "\\ a\\,b\\+c\\ ");
        assert_eq!(escape_name("#1#"), "\\#1#");
    }
}
