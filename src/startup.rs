//! From command line options to a running server.

use crate::app::{App, Ports};
use crate::cli::{Args, DEFAULT_PORT, DEFAULT_SSL_PORT};
use crate::config::{BtSets, Store, StoreOptions};
use crate::dns;
use crate::library::Library;
use crate::logging::WebLog;
use crate::mdns::Mdns;
use crate::net;
use crate::search::rutor::Rutor;
use crate::security::auth::Auth;
use crate::security::tls::{Tls, TlsOptions};
use crate::security::waf::Waf;
use crate::web;
use crate::web::msx::StartPage;
use crate::web::server::{Server, Site};
use anyhow::{Context, Result, anyhow, bail};
use std::net::{IpAddr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

/// Runs the server until `stop` is cancelled. `started` is called once its ports are open.
pub fn run(args: Args, web_log: Option<WebLog>, stop: CancellationToken, started: impl FnOnce(&Arc<App>)) -> Result<()> {
    net::allow_many_sockets();
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().context("cannot start")?;
    let result = runtime.block_on(async {
        let (app, server) = start(args, web_log, stop)?;
        started(&app);
        server.wait().await;
        app.shutdown().await;
        tracing::info!("Server stopped");
        Ok(())
    });
    // file work that is still going on must not hold up the exit
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

/// Opens the settings, binds the ports and starts serving until `stop` is cancelled. Must run inside a
/// Tokio runtime.
pub fn start(mut args: Args, web_log: Option<WebLog>, stop: CancellationToken) -> Result<(Arc<App>, Server)> {
    args.validate()?;
    let dir = match &args.path {
        Some(path) => path.clone(),
        None => std::env::current_dir().context("no --path given, and the current directory is unknown")?,
    };
    if args.http_auth {
        tracing::info!("Use HTTP Auth file {}", dir.join("accs.db").display());
    }
    if args.rdb {
        tracing::info!("Running in Read-only DB mode!");
    }
    warn_about_missing_parts(&args);

    let store = Store::open(StoreOptions::from_env(&dir, args.rdb)).with_context(|| format!("open settings in {}", dir.display()))?;
    let mut https = if args.ssl { bind_https(&args, &store)? } else { Vec::new() };
    let http = if args.ssl && args.https_only { Vec::new() } else { bind_http(&args)? };
    let ips = net::local_ips();
    if !ips.is_empty() {
        tracing::info!("Local IPs: {}", list(&ips));
    }

    let tls = args.ssl.then(|| {
        let options = TlsOptions { from_flags: args.cert_from_flags(), bind_hosts: args.ips.clone() };
        Tls::start(Arc::clone(&store), options)
    });
    let tls = match tls {
        None => None,
        Some(Ok(tls)) => Some(tls),
        Some(Err(err)) => {
            let advice = "fix --sslcert/--sslkey or clear them in settings to use a self-signed cert";
            if args.https_only {
                return Err(anyhow::Error::from(err).context(format!("Cannot start HTTPS ({advice})")));
            }
            // players in the home network can do without it, and nothing may point to a closed port
            tracing::error!("Cannot start HTTPS, only HTTP is available ({advice}): {err}");
            args.ssl = false;
            https.clear();
            None
        }
    };

    // without it the server's own requests go to the public ports
    let internal = net::listen(&["127.0.0.1".to_owned()], 0)
        .inspect_err(|err| tracing::warn!("Internal loopback listener unavailable, self-requests use the public ports: {err}"))
        .unwrap_or_default();
    let port_of = |listeners: &[TcpListener]| listeners.first().and_then(|l| l.local_addr().ok()).map(|addr| addr.port());
    let ports = Ports {
        http: port_of(&http).or_else(|| args.port.as_ref()?.parse().ok()).unwrap_or(DEFAULT_PORT),
        https: port_of(&https).unwrap_or_default(),
        internal: port_of(&internal),
    };

    let web_log = web_log.map(Arc::new);
    if !args.offline {
        dns::start(stop.clone());
    }
    let library = Library::start(args.clone(), Arc::clone(&store), ports.own_url(&args), stop.clone());
    let app = Arc::new(App {
        #[cfg(feature = "gst")]
        gst: crate::gst::Service::start(Arc::clone(&library), Arc::clone(&store), ports.own_url(&args)),
        library,
        rutor: Rutor::new(&dir, args.offline),
        mdns: Mdns::default(),
        #[cfg(feature = "dlna")]
        dlna: Default::default(),
        #[cfg(has_fuse)]
        fuse: Default::default(),
        auth: Auth::load(args.http_auth, &dir),
        waf: Waf::load(Arc::clone(&store), web_log.clone()),
        msx_start: StartPage::default(),
        web_log,
        tls,
        ports,
        stop,
        store,
        args,
    });
    #[cfg(has_fuse)]
    if let Some(path) = &app.args.fuse_path {
        app.fuse.start(&app.library, path).with_context(|| format!("Failed to auto-mount FUSE filesystem at {}", path.display()))?;
    }
    let server = serve(&app, http, https, internal)?;
    tokio::spawn({
        let app = Arc::clone(&app);
        async move { app.apply_settings().await }
    });
    #[cfg(feature = "telegram")]
    if let Some(token) = app.args.tg_token.clone().filter(|token| !token.is_empty()) {
        tokio::spawn(crate::telegram::run(Arc::clone(&app), token));
    }
    Ok((app, server))
}

fn serve(app: &Arc<App>, http: Vec<TcpListener>, https: Vec<TcpListener>, internal: Vec<TcpListener>) -> Result<Server> {
    let (args, ports) = (&app.args, app.ports);
    let router = web::router(app);
    let server = Server::new(app.stop.clone());
    if let Some(tls) = &app.tls {
        let acceptor = TlsAcceptor::from(tls.server_config()?);
        log_addresses("Start https server at", &https);
        server.serve_https(https, acceptor, ports.https, router.clone())?;
        tokio::spawn(Arc::clone(tls).keep_valid(app.stop.clone()));
    }
    if let Some(port) = ports.internal {
        tracing::info!("Internal loopback listener at 127.0.0.1:{port} (own requests only)");
        server.serve_http(internal, Site::Everything(router.clone()))?;
    }
    if !app.http_enabled() {
        tracing::info!("HTTPS only: the plain HTTP port {} is not opened", ports.http);
        warn_if_self_signed(app, "--https-only");
        return Ok(server);
    }
    let site = if args.ssl && args.force_https {
        if args.http_media {
            log_addresses("Start http server (media only, everything else redirects to https) at", &http);
            tracing::warn!(
                "--http-media serves stream URLs over plain HTTP; they and Basic auth credentials travel unencrypted. \
                 Don't expose the HTTP port to the internet."
            );
        } else {
            log_addresses("Start http server (redirect to https) at", &http);
            warn_if_self_signed(app, "--force-https");
        }
        Site::RedirectToHttps { https_port: ports.https, media: args.http_media.then_some(router) }
    } else {
        log_addresses("Start http server at", &http);
        Site::Everything(router)
    };
    server.serve_http(http, site)?;
    Ok(server)
}

fn bind_http(args: &Args) -> Result<Vec<TcpListener>> {
    let port = args.port.clone().unwrap_or_else(|| DEFAULT_PORT.to_string());
    tracing::info!("Check web port {port} on {:?}", args.ips);
    let bound = parse_port(&port).and_then(|number| Ok(net::listen(&args.ips, number)?));
    bound.map_err(|err| anyhow!("cannot bind HTTP port {port}: {err}"))
}

/// The port comes from `--sslport`, which is also saved, or from the settings.
fn bind_https(args: &Args, store: &Arc<Store>) -> Result<Vec<TcpListener>> {
    let sets = store.sets();
    let port = match (&args.ssl_port, sets.ssl_port) {
        (Some(port), _) => {
            tracing::info!("HTTPS port {port} (from --sslport, saved to settings)");
            port.clone()
        }
        (None, 0) => {
            tracing::info!("HTTPS port {DEFAULT_SSL_PORT} (default)");
            DEFAULT_SSL_PORT.to_string()
        }
        (None, port) => {
            tracing::info!("HTTPS port {port} (from settings; override with --sslport)");
            port.to_string()
        }
    };
    let number = parse_port(&port).with_context(|| format!("cannot bind HTTPS port {port}"))?;
    let listeners = net::listen(&args.ips, number).map_err(|err| match err.kind() {
        std::io::ErrorKind::AddrInUse => {
            anyhow!("port {port} already in use! Please set different ssl port for HTTPS")
        }
        _ => anyhow!("cannot bind HTTPS port {port}: {err}"),
    })?;
    if args.ssl_port.is_some() && sets.ssl_port != i64::from(number) {
        store.use_sets(BtSets { ssl_port: i64::from(number), ..(*sets).clone() });
    }
    Ok(listeners)
}

fn parse_port(port: &str) -> Result<u16> {
    match port.parse() {
        Ok(number) => Ok(number),
        Err(_) => bail!("not a port number"),
    }
}

fn log_addresses(message: &str, listeners: &[TcpListener]) {
    for address in listeners.iter().filter_map(|listener| listener.local_addr().ok()) {
        tracing::info!("{message} {address}");
    }
}

fn list(ips: &[IpAddr]) -> String {
    ips.iter().map(IpAddr::to_string).collect::<Vec<_>>().join(" ")
}

/// Players that get media only over HTTPS cannot be told to accept such a certificate.
fn warn_if_self_signed(app: &App, flag: &str) {
    if app.tls.as_ref().is_some_and(|tls| tls.is_self_signed()) {
        tracing::warn!(
            "{flag} with a self-signed certificate: media players and TVs usually reject it and won't play. \
             Use a trusted certificate (see README, HTTPS) or, on a trusted network, --force-https --http-media."
        );
    }
}

/// Options that are accepted, so that existing start scripts work, but do nothing in this build.
fn warn_about_missing_parts(args: &Args) {
    let given = [
        ("--webdav", args.webdav && !cfg!(feature = "webdav")),
        ("--fusepath", args.fuse_path.is_some() && !cfg!(has_fuse)),
        ("--tgtoken", args.tg_token.is_some() && !cfg!(feature = "telegram")),
    ];
    let names: Vec<&str> = given.iter().filter(|(_, given)| *given).map(|(name, _)| *name).collect();
    if !names.is_empty() {
        tracing::warn!("Not available in this version, ignored: {}", names.join(", "));
    }
}

impl Args {
    /// The certificate and key given on the command line, if both are.
    pub fn cert_from_flags(&self) -> Option<(PathBuf, PathBuf)> {
        let given = |path: &Option<String>| path.as_ref().filter(|path| !path.is_empty()).map(PathBuf::from);
        Some((given(&self.ssl_cert)?, given(&self.ssl_key)?))
    }
}
