//! `tg.cfg`: which Telegram server to use and who may talk to the bot.

use crate::gojson::{self, GoFields};
use percent_encoding::percent_decode_str;
use reqwest::{Proxy, Url};
use serde::{Deserialize, Serialize};
use serde_json::ser::PrettyFormatter;
use std::io;
use std::path::Path;

pub const TELEGRAM: &str = "https://api.telegram.org";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Address of a Bot API server
    #[serde(rename = "HostTG")]
    pub host_tg: String,
    /// The server as the users reach it, for links; found out if empty
    #[serde(rename = "HostWeb")]
    pub host_web: String,
    #[serde(rename = "Socks5")]
    pub socks5: String,
    /// If there are any, only they may talk to the bot, and they are its admins
    #[serde(rename = "WhiteIds")]
    pub white_ids: Vec<i64>,
    #[serde(rename = "BlackIds")]
    pub black_ids: Vec<i64>,
}

impl Default for Config {
    fn default() -> Self {
        let nothing = String::new;
        Self { host_tg: TELEGRAM.to_owned(), host_web: nothing(), socks5: nothing(), white_ids: Vec::new(), black_ids: Vec::new() }
    }
}

impl GoFields for Config {
    const FIELDS: &'static [&'static str] = &["HostTG", "HostWeb", "Socks5", "WhiteIds", "BlackIds"];
}

impl Config {
    /// Reads the file, or writes one to fill in if there is none.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("tg.cfg");
        let mut config = match std::fs::read(&path) {
            Ok(data) => gojson::decode(&data).unwrap_or_else(|err| {
                tracing::error!("Cannot read {}: {err}", path.display());
                // whoever was listed there, nobody gets in by mistake
                Self { white_ids: vec![0], ..Self::default() }
            }),
            Err(err) => {
                let config = Self::default();
                if err.kind() == io::ErrorKind::NotFound {
                    if let Err(err) = config.write(&path) {
                        tracing::warn!("Cannot write {}: {err}", path.display());
                    }
                } else {
                    tracing::error!("Cannot read {}: {err}", path.display());
                }
                config
            }
        };
        if !["http://", "https://"].iter().any(|scheme| config.host_tg.starts_with(scheme)) {
            config.host_tg = TELEGRAM.to_owned();
        }
        config
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let mut data = Vec::new();
        self.serialize(&mut serde_json::Serializer::with_formatter(&mut data, PrettyFormatter::with_indent(b" ")))?;
        write_private(path, &data)
    }

    pub fn is_admin(&self, user: i64) -> bool {
        self.white_ids.contains(&user)
    }

    pub fn is_allowed(&self, user: i64) -> bool {
        (self.white_ids.is_empty() || self.is_admin(user)) && !self.black_ids.contains(&user)
    }

    /// The proxy for Telegram. It also looks up names.
    pub fn proxy(&self) -> Option<Proxy> {
        let given = self.socks5.trim();
        if given.is_empty() {
            return None;
        }
        let address = if given.contains("://") { given.to_owned() } else { format!("socks5://{given}") };
        match Url::parse(&address) {
            Ok(url) if url.scheme() == "socks5" && url.host_str().is_some_and(|host| !host.is_empty()) => {
                let host = format!("{}:{}", url.host_str().unwrap_or_default(), url.port().unwrap_or(1080));
                tracing::info!("Telegram bot: using SOCKS5 proxy {host}");
                let decoded = |text: &str| percent_decode_str(text).decode_utf8_lossy().into_owned();
                let proxy = Proxy::all(format!("socks5h://{host}")).ok()?;
                let (name, password) = (decoded(url.username()), decoded(url.password().unwrap_or_default()));
                Some(if name.is_empty() { proxy } else { proxy.basic_auth(&name, &password) })
            }
            Ok(url) => {
                tracing::error!("Telegram bot: only socks5 proxies are supported in tg.cfg, not {}. Going without", url.scheme());
                None
            }
            Err(err) => {
                tracing::error!("Telegram bot: wrong Socks5 in tg.cfg, going without: {err}");
                None
            }
        }
    }
}

/// Writes a file only the owner can read.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    io::Write::write_all(&mut options.open(path)?, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_file_is_written_as_by_the_go_server() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Config::load(dir.path()), Config::default());
        let written = std::fs::read_to_string(dir.path().join("tg.cfg")).unwrap();
        let expected = "{\n \"HostTG\": \"https://api.telegram.org\",\n \"HostWeb\": \"\",\n \"Socks5\": \"\",\n \"WhiteIds\": [],\n \"BlackIds\": []\n}";
        assert_eq!(written, expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(dir.path().join("tg.cfg").metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn users_are_let_in_by_the_lists() {
        let dir = tempfile::tempdir().unwrap();
        let load = |text: &str| {
            std::fs::write(dir.path().join("tg.cfg"), text).unwrap();
            Config::load(dir.path())
        };
        let open = load(r#"{"hosttg":"api.telegram.org","WhiteIds":null,"BlackIds":[3]}"#);
        assert_eq!(open.host_tg, TELEGRAM);
        assert_eq!([1, 3].map(|user| (open.is_allowed(user), open.is_admin(user))), [(true, false), (false, false)]);
        let closed = load(r#"{"HostTG":"http://127.0.0.1:8081","WhiteIds":[1,3],"BlackIds":[3]}"#);
        assert_eq!(closed.host_tg, "http://127.0.0.1:8081");
        assert_eq!([1, 2, 3].map(|user| closed.is_allowed(user)), [true, false, false]);
        // a mistake in the file must not open the server to everybody
        assert!(!load("{\"WhiteIds\":[1,}").is_allowed(1));
    }

    #[test]
    fn only_socks5_proxies_are_used() {
        let has_proxy = |socks5: &str| Config { socks5: socks5.to_owned(), ..Config::default() }.proxy().is_some();
        for good in ["127.0.0.1:1080", "socks5://user:p%40ss@[::1]:9050", " proxy.lan:1 "] {
            assert!(has_proxy(good), "{good}");
        }
        for bad in ["", "http://127.0.0.1:3128", "socks5://"] {
            assert!(!has_proxy(bad), "{bad}");
        }
    }
}
