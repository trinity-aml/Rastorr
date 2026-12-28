use std::sync::Arc;
use std::time::Duration;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use torrserver::app::App;
use torrserver::cli::Args;
use torrserver::{NAME, VERSION, logging, memory, security, startup};

/// How long the server may take to stop after a signal.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

fn main() {
    memory::configure();
    let args = Args::from_process();
    let web_log = logging::init(args.log_path.as_deref(), args.web_log_path.as_deref(), args.logging());
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    tracing::info!("=========== START ===========");
    tracing::info!("{NAME} {VERSION}, CPU Num: {cpus}");
    // SAFETY: no thread has been started yet
    if let Some(message) = unsafe { security::caroots::configure() } {
        tracing::info!("{message}");
    }
    #[cfg(feature = "gst")]
    {
        use torrserver::{config, gst};
        let dir = args.path.clone().or_else(|| std::env::current_dir().ok());
        let config = gst::Config::from_stored(dir.and_then(|dir| config::gstreamer_in(&dir)));
        // SAFETY: as above
        unsafe { gst::runtime::configure(&config.gst_path) };
    }
    // before anything that has to be undone at the end, such as ports opened on the router
    let stop = CancellationToken::new();
    if let Err(err) = handle_signals(args.dont_kill, stop.clone()) {
        tracing::error!("Signals are not handled: {err}");
    }
    let result = startup::run(args, web_log, stop, |app| {
        if app.args.ui {
            tokio::spawn(open_browser(Arc::clone(app)));
        }
    });
    exit(match result {
        Ok(()) => 0,
        Err(err) => {
            tracing::error!("{err:#}");
            1
        }
    })
}

/// Ends the process at once. The usual way out waits on FreeBSD until its system library has found the
/// addresses it is looking for, which takes half a minute without a working DNS server.
fn exit(code: i32) -> ! {
    #[cfg(target_os = "freebsd")]
    {
        _ = std::io::Write::flush(&mut std::io::stdout());
        // SAFETY: nothing of this process runs after it
        unsafe { libc::_exit(code) }
    }
    #[cfg(not(target_os = "freebsd"))]
    std::process::exit(code)
}

async fn open_browser(app: Arc<App>) {
    sleep(Duration::from_secs(1)).await;
    let url = match app.args.ssl {
        true => format!("https://127.0.0.1:{}", app.ports.https),
        false => format!("http://127.0.0.1:{}", app.ports.http),
    };
    if let Err(err) = open::that_detached(&url) {
        tracing::warn!("Cannot open {url} in a browser: {err}");
    }
}

/// Waits for signals in a thread of its own, as the server may still be starting when one comes.
fn handle_signals(dont_kill: bool, stop: CancellationToken) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let mut signals = {
        let _guard = runtime.enter();
        Signals::new()?
    };
    let handle = async move {
        loop {
            let name = signals.next().await;
            if dont_kill {
                tracing::info!("Signal catched: {name}");
                tracing::info!("To stop server, close it from web / api");
                continue;
            }
            tracing::info!("Signal catched: {name}, stopping server...");
            stop.cancel();
            sleep(STOP_TIMEOUT).await;
            tracing::error!("Server stop timeout, exiting forcefully");
            exit(1);
        }
    };
    std::thread::Builder::new().name("signals".to_owned()).spawn(move || runtime.block_on(handle))?;
    Ok(())
}

#[cfg(unix)]
struct Signals([(&'static str, tokio::signal::unix::Signal); 4]);

#[cfg(unix)]
impl Signals {
    fn new() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self([
            ("hangup", signal(SignalKind::hangup())?),
            ("interrupt", signal(SignalKind::interrupt())?),
            ("terminated", signal(SignalKind::terminate())?),
            ("quit", signal(SignalKind::quit())?),
        ]))
    }

    async fn next(&mut self) -> &'static str {
        let [hangup, interrupt, terminate, quit] = &mut self.0;
        tokio::select! {
            _ = hangup.1.recv() => hangup.0,
            _ = interrupt.1.recv() => interrupt.0,
            _ = terminate.1.recv() => terminate.0,
            _ = quit.1.recv() => quit.0,
        }
    }
}

#[cfg(windows)]
struct Signals(tokio::signal::windows::CtrlC, tokio::signal::windows::CtrlClose);

#[cfg(windows)]
impl Signals {
    fn new() -> std::io::Result<Self> {
        Ok(Self(tokio::signal::windows::ctrl_c()?, tokio::signal::windows::ctrl_close()?))
    }

    async fn next(&mut self) -> &'static str {
        tokio::select! {
            _ = self.0.recv() => "interrupt",
            _ = self.1.recv() => "close",
        }
    }
}
