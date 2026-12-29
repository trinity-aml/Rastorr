//! Server log and web access log, in the line format of the Go server.

mod file;
pub mod recent;
mod secrets;

pub use file::Limits;

use clap::ValueEnum;
use file::LogFile;
use serde::Serialize;
use std::fmt::{self, Write as _};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, filter};
use utoipa::ToSchema;

const TIME_FORMAT: &str = "%Y/%m/%d %H:%M:%S";

/// How much is logged: this and everything more important.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, ToSchema, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[value(aliases = ["off", "disabled", "mute"])]
    None,
    Error,
    #[value(alias = "warning")]
    Warn,
    Info,
    Debug,
}

impl Level {
    pub fn parse(text: &str) -> Option<Self> {
        Self::from_str(text.trim(), true).ok()
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }
}

impl From<tracing::Level> for Level {
    fn from(level: tracing::Level) -> Self {
        match level {
            tracing::Level::ERROR => Self::Error,
            tracing::Level::WARN => Self::Warn,
            tracing::Level::INFO => Self::Info,
            _ => Self::Debug,
        }
    }
}

static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);
/// The setting `EnableDebug`
static DEBUG: AtomicBool = AtomicBool::new(false);
/// `--loglevel` is given: the setting does not count
static IS_GIVEN: AtomicBool = AtomicBool::new(false);
/// The variable `RUST_LOG` decides what is logged
static HAS_ENV_FILTER: AtomicBool = AtomicBool::new(false);

pub fn level() -> Level {
    let level = LEVEL.load(Ordering::Relaxed);
    Level::value_variants().iter().copied().find(|known| *known as u8 == level).unwrap_or(Level::Info)
}

/// Changes the level until the server is restarted or `EnableDebug` is switched. Fails if the variable
/// `RUST_LOG` decides about it.
pub fn set_level(level: Level) -> bool {
    LEVEL.store(level as u8, Ordering::Relaxed);
    !HAS_ENV_FILTER.load(Ordering::Relaxed)
}

/// Follows the `EnableDebug` setting. Settings are saved for other reasons too: only a change of it counts.
pub fn set_debug(enabled: bool) {
    if DEBUG.swap(enabled, Ordering::Relaxed) != enabled && !IS_GIVEN.load(Ordering::Relaxed) {
        LEVEL.store(if enabled { Level::Debug } else { Level::Info } as u8, Ordering::Relaxed);
    }
}

/// The web access log (`--weblogpath`).
pub struct WebLog(Arc<LogFile>);

impl WebLog {
    pub fn line(&self, text: fmt::Arguments<'_>) {
        self.0.write(format!(" {} {text}\n", chrono::Local::now().format(TIME_FORMAT)).as_bytes());
    }
}

/// What `--loglevel`, `--logmaxsize` and `--logkeep` say.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub level: Option<Level>,
    pub limits: Limits,
}

/// Starts logging to `log_path`, or to stderr without one. A file that cannot be opened is
/// reported and logging goes on without it.
pub fn init(log_path: Option<&Path>, web_log_path: Option<&Path>, options: Options) -> Option<WebLog> {
    if let Some(level) = options.level {
        set_level(level);
        IS_GIVEN.store(true, Ordering::Relaxed);
    }
    let open = |path: &Path, what: &str| {
        let log = LogFile::open(path, options.limits, what == "log");
        log.map(Arc::new).inspect_err(|err| eprintln!("Error create {what} file {}: {err}", path.display())).ok()
    };
    let log = log_path.and_then(|path| open(path, "log"));
    let web_log = match (&log, web_log_path) {
        // both in one file: it must be moved for both at once
        (Some(log), Some(path)) if log_path == Some(path) => Some(Arc::clone(log)),
        (_, path) => path.and_then(|path| open(path, "web log")),
    };
    let output = Output(log.map_or(Target::Stderr, Target::File));
    let layer = match EnvFilter::try_from_default_env() {
        Ok(env) => {
            HAS_ENV_FILTER.store(true, Ordering::Relaxed);
            output.with_filter(env).boxed()
        }
        Err(_) => output.with_filter(filter::dynamic_filter_fn(|meta, _| is_enabled(level(), meta.target(), *meta.level()))).boxed(),
    };
    // fails only if a subscriber is already set, e.g. by another test
    let _ = tracing_subscriber::registry().with(layer).try_init();
    web_log.map(WebLog)
}

fn is_enabled(limit: Level, target: &str, level: tracing::Level) -> bool {
    let limit = match (limit, target.starts_with("torrserver")) {
        (Level::None, _) => return false,
        (Level::Error, _) => tracing::Level::ERROR,
        (Level::Debug, true) => tracing::Level::DEBUG,
        (Level::Info, true) | (Level::Debug, false) => tracing::Level::INFO,
        // they warn about every peer that disconnects, and about requests that need no answer
        (Level::Info | Level::Warn, false) if ["mtorrent", "fuser"].iter().any(|name| target.starts_with(name)) => tracing::Level::ERROR,
        (Level::Info | Level::Warn, _) => tracing::Level::WARN,
    };
    level <= limit
}

/// Starts logging to files in a program that goes on without the server: its own output stays where it
/// is, and the next server may log elsewhere.
pub fn init_embedded(log_path: &Path, web_log_path: &Path) -> io::Result<WebLog> {
    static FIRST: Once = Once::new();
    let open = |path| LogFile::open(path, Limits::default(), false).map(Arc::new);
    let web_log = open(web_log_path)?;
    *EMBEDDED.lock().unwrap_or_else(PoisonError::into_inner) = Some(open(log_path)?);
    FIRST.call_once(|| {
        let layer = Output(Target::Embedded).with_filter(filter::dynamic_filter_fn(|meta, _| is_enabled(level(), meta.target(), *meta.level())));
        let _ = tracing_subscriber::registry().with(layer).try_init();
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            tracing::error!("{info}");
            usual(info);
        }));
    });
    Ok(WebLog(web_log))
}

static EMBEDDED: Mutex<Option<Arc<LogFile>>> = Mutex::new(None);

enum Target {
    Stderr,
    File(Arc<LogFile>),
    /// The file in [`EMBEDDED`]
    Embedded,
}

/// Writes lines such as `2026/12/25 21:36:35 message`. In a file the time is in UTC and marked `UTC0`.
struct Output(Target);

impl<S: Subscriber> Layer<S> for Output {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut text = Text::default();
        event.record(&mut text);
        let (time, level) = (chrono::Utc::now(), *event.metadata().level());
        let msg = secrets::hide(&(text.message + &text.fields)).into_owned();
        let mut line = match self.0 {
            Target::Stderr => time.with_timezone(&chrono::Local).format(TIME_FORMAT).to_string(),
            Target::File(_) | Target::Embedded => format!("{} UTC0", time.format(TIME_FORMAT)),
        };
        if level != tracing::Level::INFO {
            let _ = write!(line, " {level}");
        }
        let _ = writeln!(line, " {msg}");
        match &self.0 {
            Target::Stderr => {
                let _ = io::stderr().write_all(line.as_bytes());
            }
            Target::File(file) => file.write(line.as_bytes()),
            Target::Embedded => {
                let file = EMBEDDED.lock().unwrap_or_else(PoisonError::into_inner).clone();
                if let Some(file) = file {
                    file.write(line.as_bytes());
                }
            }
        }
        line.truncate(line.trim_end().len());
        let sub = part_of_server(text.target.as_deref().unwrap_or(event.metadata().target())).to_owned();
        recent::add(recent::Entry { time, level: level.into(), sub, msg, line });
    }
}

/// `engine` for `torrserver::engine::swarm`, `mtorrent` for `mtorrent_dht::kademlia`.
fn part_of_server(target: &str) -> &str {
    let mut names = target.split("::");
    match (names.next().unwrap_or_default(), names.next()) {
        ("torrserver", part) => part.unwrap_or("server"),
        (name, _) => name.split_once('_').map_or(name, |(start, _)| start),
    }
}

/// What an event says.
#[derive(Default)]
struct Text {
    message: String,
    fields: String,
    /// Where it is from, if a library uses another way of logging
    target: Option<String>,
}

impl Visit for Text {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message.push_str(value),
            "log.target" => self.target = Some(value.to_owned()),
            _ => self.record_debug(field, &value),
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let _ = match field.name() {
            "message" => write!(self.message, "{value:?}"),
            name if name.starts_with("log.") => Ok(()),
            name => write!(self.fields, " {name}={value:?}"),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_log_lines_look_like_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("web.log");
        let log = WebLog(Arc::new(LogFile::open(&path, Limits::default(), false).unwrap()));
        log.line(format_args!("{:3} | {:>12} |", 200, "127.0.0.1"));
        let text = std::fs::read_to_string(&path).unwrap();
        let (time, rest) = text.split_at(21);
        assert!(chrono::NaiveDateTime::parse_from_str(time.trim(), TIME_FORMAT).is_ok(), "{time:?}");
        assert_eq!(rest, "200 |    127.0.0.1 |\n");
    }

    #[test]
    fn server_log_lines_look_like_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let file = Arc::new(LogFile::open(&path, Limits::default(), false).unwrap());
        tracing::subscriber::with_default(tracing_subscriber::registry().with(Output(Target::File(file))), || {
            tracing::info!("Local IPs: {}", "10.0.0.1");
            tracing::error!(code = 5, name = "x", "Tracker http://t.org/SECRET");
        });
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().map(|line| line.split_at(20).1).collect();
        assert_eq!(lines, ["UTC0 Local IPs: 10.0.0.1", "UTC0 ERROR Tracker http://t.org/… code=5 name=\"x\""]);
        let found = recent::find(&recent::Filter { level: Some(Level::Error), sub: "logging", text: "code=5", limit: 1 });
        assert_eq!(found[0].msg, "Tracker http://t.org/… code=5 name=\"x\"");
        assert_eq!(found[0].line, text.lines().last().unwrap());
    }

    #[test]
    fn libraries_say_less_than_the_server() {
        use tracing::Level as L;
        let most = |limit, target| [L::ERROR, L::WARN, L::INFO, L::DEBUG, L::TRACE].into_iter().take_while(|level| is_enabled(limit, target, *level)).last();
        for (limit, own, library, peers) in [
            (Level::None, None, None, None),
            (Level::Error, Some(L::ERROR), Some(L::ERROR), Some(L::ERROR)),
            (Level::Warn, Some(L::WARN), Some(L::WARN), Some(L::ERROR)),
            (Level::Info, Some(L::INFO), Some(L::WARN), Some(L::ERROR)),
            (Level::Debug, Some(L::DEBUG), Some(L::INFO), Some(L::INFO)),
        ] {
            let found = [most(limit, "torrserver::web"), most(limit, "rustls::conn"), most(limit, "mtorrent_base::pwp")];
            assert_eq!(found, [own, library, peers], "{limit:?}");
        }
        assert_eq!([" Warning", "OFF", "debug", "loud", ""].map(Level::parse), [Some(Level::Warn), Some(Level::None), Some(Level::Debug), None, None]);
        assert_eq!(["torrserver::engine::swarm", "torrserver", "mtorrent_dht::kademlia", "rustls::conn"].map(part_of_server), ["engine", "server", "mtorrent", "rustls"]);
    }
}
