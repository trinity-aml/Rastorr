//! The server as a part of another program. Apps on iOS cannot start programs, so they get a library:
//! `build/ios.sh` makes it.

use crate::cli::{Args, DEFAULT_PORT};
use crate::{logging, startup};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How long the server may take to stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// The last server that was started.
static SERVER: Mutex<Option<Embedded>> = Mutex::new(None);
static IS_RUNNING: AtomicBool = AtomicBool::new(false);

struct Embedded {
    stop: CancellationToken,
    /// Disconnected once the thread of the server has ended
    ended: Receiver<()>,
}

impl Embedded {
    fn has_ended(&self) -> bool {
        self.ended.try_recv() == Err(TryRecvError::Disconnected)
    }
}

/// The options of an embedded server. It keeps everything in `dir`, its logs too.
pub fn args(port: i64, dir: PathBuf) -> Args {
    let port = if port > 0 { port } else { DEFAULT_PORT.into() };
    let dir = if dir.as_os_str().is_empty() { std::env::current_dir().unwrap_or(dir) } else { dir };
    Args {
        port: Some(port.to_string()),
        log_path: Some(dir.join("torrserver.log")),
        web_log_path: Some(dir.join("web.log")),
        path: Some(dir),
        search_wa: true,
        ..Args::default()
    }
}

/// Starts the server in threads of its own and returns when it answers. Needs [`args`].
pub fn start(args: Args) -> Result<(), String> {
    let mut server = SERVER.lock().unwrap_or_else(PoisonError::into_inner);
    if server.as_ref().is_some_and(|server| !server.has_ended()) {
        return Err("server is already running".to_owned());
    }
    let (Some(port), Some(dir), Some(log), Some(web_log)) = (&args.port, &args.path, &args.log_path, &args.web_log_path) else {
        return Err("no port or no folder is given".to_owned());
    };
    std::fs::create_dir_all(dir).map_err(|err| format!("failed to create data directory: {err}"))?;
    let number = port.parse().map_err(|_| format!("{port} is not a port number"))?;
    TcpListener::bind(("127.0.0.1", number)).map_err(|err| format!("port {port} is already in use: {err}"))?;
    let web_log = logging::init_embedded(log, web_log).map_err(|err| format!("failed to create the log: {err}"))?;
    tracing::info!("=========== START ===========");
    tracing::info!("{} {}, embedded", crate::NAME, crate::VERSION);

    let (thread_ended, ended) = channel();
    let (ready, is_ready) = channel();
    let stop = CancellationToken::new();
    let token = stop.clone();
    let run = move || {
        let _running = Running(thread_ended);
        let started = |_: &_| {
            IS_RUNNING.store(true, Ordering::SeqCst);
            let _ = ready.send(Ok(()));
        };
        if let Err(err) = startup::run(args, Some(web_log), token, started) {
            tracing::error!("{err:#}");
            let _ = ready.send(Err(format!("{err:#}")));
        }
    };
    std::thread::Builder::new().name("torrserver".to_owned()).spawn(run).map_err(|err| format!("cannot start: {err}"))?;
    is_ready.recv().unwrap_or_else(|_| Err("the server has crashed, see its log".to_owned()))?;
    *server = Some(Embedded { stop, ended });
    Ok(())
}

/// Belongs to the thread of a server.
struct Running(#[expect(dead_code, reason = "dropping it is the message")] Sender<()>);

impl Drop for Running {
    fn drop(&mut self) {
        IS_RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Stops the server, if there is one, and waits for its end.
pub fn stop() -> Result<(), String> {
    let mut server = SERVER.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(running) = &*server else { return Ok(()) };
    running.stop.cancel();
    if running.ended.recv_timeout(STOP_TIMEOUT) == Err(RecvTimeoutError::Timeout) {
        return Err("server shutdown timed out".to_owned());
    }
    *server = None;
    Ok(())
}

pub fn is_running() -> bool {
    IS_RUNNING.load(Ordering::SeqCst)
}

/// What `build/ios/TorrServerKit.m` calls.
#[cfg(target_os = "ios")]
mod c {
    use std::ffi::{CStr, CString, c_char};
    use std::ptr::null_mut;

    /// Null, or a message for [`torrserver_free`].
    fn message(result: Result<(), String>) -> *mut c_char {
        match result {
            Ok(()) => null_mut(),
            Err(message) => CString::new(message.replace('\0', "")).unwrap_or_default().into_raw(),
        }
    }

    /// # Safety
    /// `dir` is null or a text that ends with a zero.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn torrserver_start(port: i64, dir: *const c_char) -> *mut c_char {
        // SAFETY: the caller guarantees it
        let dir = if dir.is_null() { "".into() } else { unsafe { CStr::from_ptr(dir) }.to_string_lossy() };
        message(super::start(super::args(port, dir.as_ref().into())))
    }

    #[unsafe(no_mangle)]
    extern "C" fn torrserver_stop() -> *mut c_char {
        message(super::stop())
    }

    #[unsafe(no_mangle)]
    extern "C" fn torrserver_is_running() -> bool {
        super::is_running()
    }

    /// # Safety
    /// `text` comes from one of the functions here and is not used again.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn torrserver_free(text: *mut c_char) {
        // SAFETY: the caller guarantees it
        drop(unsafe { CString::from_raw(text) });
    }
}
