//! HTTP Basic authentication (`--httpauth`) with the accounts from `accs.db`.

use axum::http::HeaderMap;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// Requests look whether `accs.db` has changed, but not more often than this.
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// What a request is allowed to see, stored in the request's extensions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    /// Set only if there are accounts to check against. Streams use it: without `accs.db` they
    /// stay open even with `--httpauth`, while the API is closed.
    pub auth_required: bool,
    pub user: Option<String>,
}

/// User names and the exact `Authorization` header each of them sends
type Accounts = Vec<(String, String)>;

pub struct Auth {
    /// `accs.db`, with `--httpauth` only
    path: Option<PathBuf>,
    current: Mutex<Current>,
}

/// The accounts and the state of their file when it was last looked at.
struct Current {
    accounts: Option<Arc<Accounts>>,
    file: FileState,
    checked: Instant,
}

/// Time and size; `None` if there is no file
type FileState = Option<(Option<SystemTime>, u64)>;

impl Auth {
    pub fn load(enabled: bool, dir: &Path) -> Self {
        let path = enabled.then(|| dir.join("accs.db"));
        let file = path.as_deref().and_then(state_of);
        let accounts = path.as_deref().and_then(|path| match read_accounts(path) {
            Ok(accounts) => Some(Arc::new(accounts)),
            Err(err) => {
                tracing::error!("{err}. The API refuses all requests until there are accounts");
                None
            }
        });
        Self { path, current: Mutex::new(Current { accounts, file, checked: Instant::now() }) }
    }

    fn accounts(&self) -> Option<Arc<Accounts>> {
        let path = self.path.as_deref()?;
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if current.checked.elapsed() >= CHECK_INTERVAL {
            current.look_again(path);
        }
        current.accounts.clone()
    }

    pub fn identify(&self, authorization: Option<&[u8]>) -> Identity {
        let Some(accounts) = self.accounts() else { return Identity::default() };
        let given = authorization.unwrap_or_default();
        let mut user = None;
        // look at every account, so the time does not tell which one matched
        for (name, header) in accounts.iter() {
            if same(header.as_bytes(), given) {
                user = Some(name.clone());
            }
        }
        Identity { auth_required: true, user }
    }

    /// Whether API and pages are open to this request.
    pub fn allows(&self, identity: &Identity) -> bool {
        self.path.is_none() || identity.user.is_some()
    }
}

impl Current {
    /// Reads the accounts again if their file has changed. Without a usable file the old ones stay: streams
    /// would be open to everybody otherwise.
    fn look_again(&mut self, path: &Path) {
        self.checked = Instant::now();
        let file = state_of(path);
        if file == self.file {
            return;
        }
        self.file = file;
        match read_accounts(path) {
            Ok(accounts) => {
                tracing::info!("accs.db has changed, accounts: {}", accounts.len());
                self.accounts = Some(Arc::new(accounts));
            }
            Err(err) if self.accounts.is_some() => tracing::error!("{err}. The accounts stay as they were"),
            Err(err) => tracing::error!("{err}"),
        }
    }
}

fn state_of(path: &Path) -> FileState {
    path.metadata().ok().map(|meta| (meta.modified().ok(), meta.len()))
}

/// Whether the browser should ask for name and password. Scripts of a page handle the refusal
/// themselves.
pub fn wants_prompt(headers: &HeaderMap) -> bool {
    let is = |name: &str, fits: fn(&str) -> bool| headers.get(name).is_some_and(|value| fits(&String::from_utf8_lossy(value.as_bytes()).to_lowercase()));
    let is_script = is("accept", |kinds| kinds.contains("application/json") || kinds.contains("+json"))
        || is("x-requested-with", |value| !value.is_empty())
        || is("sec-fetch-mode", |mode| mode == "cors");
    !is_script
}

/// Compares in a time that depends only on the lengths.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| std::hint::black_box(diff | (x ^ y))) == 0
}

fn read_accounts(path: &Path) -> Result<Accounts, String> {
    let data = std::fs::read(path).map_err(|err| format!("Cannot read {}: {err}", path.display()))?;
    let accounts = match serde_json::from_slice(&data) {
        Ok(Value::Object(accounts)) => accounts,
        Ok(_) => return Err("Error parse accs.db: expected an object like {\"User\": \"Password\"}".to_owned()),
        Err(err) => return Err(format!("Error parse accs.db: {err}")),
    };
    let accounts = accounts.into_iter().filter_map(|(user, password)| match password {
        Value::String(password) => {
            let header = format!("Basic {}", BASE64.encode(format!("{user}:{password}")));
            Some((user, header))
        }
        _ => {
            tracing::error!("Error parse accs.db: the password of {user:?} is not a string");
            None
        }
    });
    Ok(accounts.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(enabled: bool, accounts: Option<&str>) -> Auth {
        let dir = tempfile::tempdir().unwrap();
        if let Some(text) = accounts {
            std::fs::write(dir.path().join("accs.db"), text).unwrap();
        }
        Auth::load(enabled, dir.path())
    }

    #[test]
    fn checks_the_exact_header() {
        let auth = load(true, Some(r#"{"User":"Pass","юзер":"пароль","bad":5}"#));
        let user = |header: &str| auth.identify(Some(header.as_bytes())).user;
        assert_eq!(user("Basic VXNlcjpQYXNz").as_deref(), Some("User"));
        assert_eq!(user(&format!("Basic {}", BASE64.encode("юзер:пароль"))).as_deref(), Some("юзер"));
        for wrong in ["", "Basic", "Basic VXNlcjpQYXNx", "VXNlcjpQYXNz", "Basic VXNlcjpQYXNzMQ=="] {
            assert_eq!(user(wrong), None, "{wrong}");
        }
        assert!(!auth.allows(&auth.identify(None)));
        assert!(auth.identify(None).auth_required);
    }

    #[test]
    fn scripts_are_not_asked_for_a_password() {
        let asks = |name: &'static str, value: &'static str| wants_prompt(&HeaderMap::from_iter([(name.parse().unwrap(), value.parse().unwrap())]));
        assert!(wants_prompt(&HeaderMap::new()));
        assert!(asks("accept", "text/html,*/*") && asks("sec-fetch-mode", "navigate") && asks("x-requested-with", ""));
        assert!(!asks("accept", "text/plain, Application/JSON") && !asks("accept", "application/problem+json"));
        assert!(!asks("x-requested-with", "XMLHttpRequest") && !asks("sec-fetch-mode", "cors"));
    }

    #[test]
    fn without_accounts_the_api_is_closed_and_streams_are_open() {
        for accounts in [None, Some("{"), Some("[]")] {
            let auth = load(true, accounts);
            let identity = auth.identify(Some(b"Basic VXNlcjpQYXNz"));
            assert_eq!(identity, Identity::default());
            assert!(!auth.allows(&identity));
        }
        // an empty object is a list of accounts, just without anybody in it
        assert!(load(true, Some("{}")).identify(None).auth_required);
        let off = load(false, Some(r#"{"User":"Pass"}"#));
        assert!(off.allows(&off.identify(None)));
    }
}
