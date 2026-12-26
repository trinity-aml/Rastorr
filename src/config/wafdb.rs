//! The `waf` object of `settings.json`, and the one-time import of `wip.txt` and `bip.txt`.

use super::jsondb::with_suffix;
use super::{Result, SETTINGS, Store, StoreError};
use crate::gojson::{self, GoFields};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::{fs, io};

const WAF: &str = "waf";
const VERSION: i64 = 1;
const LEGACY_WHITELIST: &str = "wip.txt";
const LEGACY_BLACKLIST: &str = "bip.txt";

/// Access lists as the user typed them, one rule or comment per item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WafConfig {
    pub version: i64,
    pub whitelist: Vec<String>,
    pub blacklist: Vec<String>,
    pub referers: Vec<String>,
    /// Lets the sites through that are blocked otherwise
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub disable_default_referers: bool,
}

impl Default for WafConfig {
    fn default() -> Self {
        Self { version: VERSION, whitelist: Vec::new(), blacklist: Vec::new(), referers: Vec::new(), disable_default_referers: false }
    }
}

impl GoFields for WafConfig {
    const FIELDS: &'static [&'static str] = &["version", "whitelist", "blacklist", "referers", "disable_default_referers"];
}

impl Store {
    /// The stored lists, or `None` if they were never saved. They are in `settings.json` even
    /// if the settings themselves are kept in `config.db`.
    pub fn waf_config(&self) -> Result<Option<WafConfig>> {
        let Some(value) = self.json.get(SETTINGS, WAF)? else { return Ok(None) };
        if !value.is_object() {
            return Err(StoreError::WafNotAnObject);
        }
        Ok(Some(WafConfig { version: VERSION, ..gojson::from_value(value)? }))
    }

    pub fn set_waf_config(&self, config: WafConfig) -> Result<()> {
        if self.read_only {
            return Err(StoreError::ReadOnly);
        }
        let value = serde_json::to_value(WafConfig { version: VERSION, ..config })?;
        Ok(self.json.set_strict(SETTINGS, WAF, value)?)
    }

    /// Imports the lists of old versions once; the files are then renamed to `*.bak`.
    pub(super) fn migrate_waf_lists(&self) {
        if self.read_only {
            return;
        }
        match self.waf_config() {
            Ok(None) => {}
            Ok(Some(_)) => return,
            Err(err) => return tracing::error!("WAF migrate: read config: {err}"),
        }
        let legacy = [LEGACY_WHITELIST, LEGACY_BLACKLIST].map(|name| self.dir.join(name));
        if !legacy.iter().any(|path| exists(path)) {
            return;
        }
        let [whitelist, blacklist] = match read_lists(&legacy) {
            Ok(lists) => lists,
            Err(err) => return tracing::error!("WAF migrate: {err}"),
        };
        let counts = (whitelist.len(), blacklist.len());
        if let Err(err) = self.set_waf_config(WafConfig { whitelist, blacklist, ..Default::default() }) {
            return tracing::error!("WAF migrate: write settings.json: {err}");
        }
        for path in legacy.iter().filter(|path| exists(path)) {
            if let Err(err) = fs::rename(path, with_suffix(path, ".bak")) {
                tracing::error!("WAF migrate: backup {}: {err}", path.display());
            }
        }
        tracing::info!(
            "WAF: migrated legacy {LEGACY_WHITELIST}/{LEGACY_BLACKLIST} ({} white, {} black) -> settings.json",
            counts.0,
            counts.1
        );
    }
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn read_lists(paths: &[PathBuf; 2]) -> io::Result<[Vec<String>; 2]> {
    let read = |path: &PathBuf| match exists(path) {
        true => Ok(text_to_list(&String::from_utf8_lossy(&fs::read(path)?))),
        false => Ok::<_, io::Error>(Vec::new()),
    };
    Ok([read(&paths[0])?, read(&paths[1])?])
}

/// Splits into lines and drops blank ones; comments stay.
pub fn text_to_list(text: &str) -> Vec<String> {
    let lines = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line));
    lines.filter(|line| !line.trim().is_empty()).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::super::StoreOptions;
    use super::*;
    use std::sync::Arc;

    fn open(dir: &Path) -> Arc<Store> {
        Store::open(StoreOptions { dir: dir.to_owned(), ..Default::default() }).unwrap()
    }

    #[test]
    fn legacy_lists_are_imported_once() {
        let dir = tempfile::tempdir().unwrap();
        let (wip, bip) = (dir.path().join("wip.txt"), dir.path().join("bip.txt"));
        fs::write(&wip, "# comment\r\nlocal:127.0.0.1\n\n10.0.0.0-10.0.0.255\n").unwrap();
        fs::write(&bip, "203.0.113.1\n").unwrap();
        fs::write(dir.path().join("wip.txt.bak"), "old backup").unwrap();
        let store = open(dir.path());
        let config = store.waf_config().unwrap().unwrap();
        assert_eq!(config.whitelist, ["# comment", "local:127.0.0.1", "10.0.0.0-10.0.0.255"]);
        assert_eq!(config.blacklist, ["203.0.113.1"]);
        assert!(!wip.exists() && !bip.exists() && dir.path().join("bip.txt.bak").exists());
        assert!(fs::read_to_string(dir.path().join("wip.txt.bak")).unwrap().starts_with("# comment"));
        drop(store);

        fs::write(&wip, "8.8.8.8\n").unwrap();
        let store = open(dir.path());
        assert_eq!(store.waf_config().unwrap().unwrap(), config);
        assert!(wip.exists(), "left alone once lists are saved");
    }

    #[test]
    fn rejects_wrong_types_and_keeps_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        assert_eq!(store.waf_config().unwrap(), None);
        store.set_waf_config(WafConfig { referers: vec!["example.com".into()], ..Default::default() }).unwrap();
        let path = dir.path().join("settings.json");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"BitTorr\"") && text.contains("\"version\": 1"));
        for bad in [r#"{"waf":{"whitelist":"127.0.0.1"}}"#, r#"{"waf":[]}"#, r#"{"waf":"#] {
            fs::write(&path, bad).unwrap();
            assert!(store.waf_config().is_err(), "{bad}");
        }
    }
}
