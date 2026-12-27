//! Server log and web access log, in the line format of the Go server.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::fmt::format::{FormatEvent, FormatFields, Writer};
use tracing_subscriber::fmt::writer::BoxMakeWriter;
use tracing_subscriber::fmt::{FmtContext, MakeWriter};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, filter};

/// A log that has grown to this size is started anew.
const MAX_LOG_SIZE: u64 = 100 * 1024 * 1024;
const TIME_FORMAT: &str = "%Y/%m/%d %H:%M:%S";

static DEBUG: AtomicBool = AtomicBool::new(false);

/// Follows the `EnableDebug` setting.
pub fn set_debug(enabled: bool) {
    DEBUG.store(enabled, Ordering::Relaxed);
}

/// The web access log (`--weblogpath`).
pub struct WebLog(Mutex<File>);

impl WebLog {
    pub fn line(&self, text: fmt::Arguments<'_>) {
        let line = format!(" {} {text}\n", chrono::Local::now().format(TIME_FORMAT));
        // one write call, so lines stay whole when both logs share a file
        let _ = self.0.lock().unwrap_or_else(PoisonError::into_inner).write_all(line.as_bytes());
    }
}

/// Starts logging to `log_path`, or to stderr without one. A file that cannot be opened is
/// reported and logging goes on without it.
pub fn init(log_path: Option<&Path>, web_log_path: Option<&Path>) -> Option<WebLog> {
    let open = |path: &Path, what: &str| {
        open_log(path).inspect_err(|err| eprintln!("Error create {what} file {}: {err}", path.display())).ok()
    };
    let web_log = web_log_path.and_then(|path| open(path, "web log"));
    let log = log_path.and_then(|path| open(path, "log"));
    let to_file = log.is_some();
    let writer = match log {
        Some(file) => {
            if let Err(err) = redirect_std_streams(&file) {
                eprintln!("Error redirect stdout/stderr: {err}");
            }
            BoxMakeWriter::new(LogFile(Arc::new(file)))
        }
        None => BoxMakeWriter::new(io::stderr),
    };
    let layer = tracing_subscriber::fmt::layer().with_writer(writer).event_format(GoFormat { to_file });
    let layer = match EnvFilter::try_from_default_env() {
        Ok(env) => layer.with_filter(env).boxed(),
        Err(_) => layer.with_filter(filter::dynamic_filter_fn(|meta, _| enabled(meta.target(), *meta.level()))).boxed(),
    };
    // fails only if a subscriber is already set, e.g. by another test
    let _ = tracing_subscriber::registry().with(layer).try_init();
    web_log.map(|file| WebLog(Mutex::new(file)))
}

fn enabled(target: &str, level: Level) -> bool {
    let limit = match (target.starts_with("torrserver"), DEBUG.load(Ordering::Relaxed)) {
        (true, true) => Level::DEBUG,
        (true, false) | (false, true) => Level::INFO,
        // they warn about every peer that disconnects, and about requests that need no answer
        (false, false) if ["mtorrent", "fuser"].iter().any(|name| target.starts_with(name)) => Level::ERROR,
        (false, false) => Level::WARN,
    };
    level <= limit
}

fn open_log(path: &Path) -> io::Result<File> {
    if path.metadata().is_ok_and(|meta| meta.len() >= MAX_LOG_SIZE) {
        std::fs::remove_file(path)?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Sends stdout and stderr to the log as well, so panics and messages of native libraries are
/// not lost.
#[cfg(unix)]
fn redirect_std_streams(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    for target in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: both descriptors are open, and dup2 leaves `file` usable
        if unsafe { libc::dup2(file.as_raw_fd(), target) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn redirect_std_streams(_: &File) -> io::Result<()> {
    Ok(())
}

/// Starts logging to files in a program that goes on without the server: its own output stays where it
/// is, and the next server may log elsewhere.
pub fn init_embedded(log_path: &Path, web_log_path: &Path) -> io::Result<WebLog> {
    static FIRST: Once = Once::new();
    let web_log = open_log(web_log_path)?;
    *EMBEDDED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(open_log(log_path)?));
    FIRST.call_once(|| {
        let layer = tracing_subscriber::fmt::layer().with_writer(|| EmbeddedLog).event_format(GoFormat { to_file: true });
        let layer = layer.with_filter(filter::dynamic_filter_fn(|meta, _| enabled(meta.target(), *meta.level())));
        let _ = tracing_subscriber::registry().with(layer).try_init();
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            tracing::error!("{info}");
            usual(info);
        }));
    });
    Ok(WebLog(Mutex::new(web_log)))
}

static EMBEDDED: Mutex<Option<Arc<File>>> = Mutex::new(None);

struct EmbeddedLog;

impl Write for EmbeddedLog {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let file = EMBEDDED.lock().unwrap_or_else(PoisonError::into_inner).clone();
        file.map_or(Ok(data.len()), |file| (&*file).write(data))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct LogFile(Arc<File>);

impl<'a> MakeWriter<'a> for LogFile {
    type Writer = &'a File;
    fn make_writer(&'a self) -> Self::Writer {
        &self.0
    }
}

/// `2026/12/25 21:36:35 message`. In a file the time is in UTC and marked `UTC0`.
struct GoFormat {
    to_file: bool,
}

impl<S, N> FormatEvent<S, N> for GoFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut out: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        if self.to_file {
            write!(out, "{} UTC0 ", chrono::Utc::now().format(TIME_FORMAT))?;
        } else {
            write!(out, "{} ", chrono::Local::now().format(TIME_FORMAT))?;
        }
        let level = *event.metadata().level();
        if level != Level::INFO {
            write!(out, "{level} ")?;
        }
        ctx.field_format().format_fields(out.by_ref(), event)?;
        writeln!(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_log_lines_look_like_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("web.log");
        let log = WebLog(Mutex::new(open_log(&path).unwrap()));
        log.line(format_args!("{:3} | {:>12} |", 200, "127.0.0.1"));
        let text = std::fs::read_to_string(&path).unwrap();
        let (time, rest) = text.split_at(21);
        assert!(chrono::NaiveDateTime::parse_from_str(time.trim(), TIME_FORMAT).is_ok(), "{time:?}");
        assert_eq!(rest, "200 |    127.0.0.1 |\n");
    }

    #[test]
    fn oversized_log_is_started_anew() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        File::create(&path).unwrap().set_len(MAX_LOG_SIZE).unwrap();
        assert_eq!(open_log(&path).unwrap().metadata().unwrap().len(), 0);
    }
}
