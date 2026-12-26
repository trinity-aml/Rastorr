//! Listening ports and connections.

use super::middleware::Peer;
use crate::net;
use crate::security::redirect;
use crate::security::tls::HandshakeErrors;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tower::Service;

/// How long a new connection may stay silent, and how long a TLS handshake may take.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Limits the time between requests and for receiving headers. There is no limit for bodies:
/// streams stay open for hours.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// How long open requests may go on when the server stops.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// The first byte of every TLS connection.
const TLS_HANDSHAKE: u8 = 0x16;

/// What a port serves.
#[derive(Clone)]
pub enum Site {
    Everything(Router),
    /// Redirects to HTTPS, except for media if `media` is set
    RedirectToHttps { https_port: u16, media: Option<Router> },
}

impl Site {
    async fn respond(&self, request: Request<Incoming>) -> Response<Body> {
        let router = match self {
            Self::Everything(router) => router,
            Self::RedirectToHttps { media: Some(router), .. } if redirect::is_media_path(request.uri().path()) => router,
            Self::RedirectToHttps { https_port, .. } => return redirect::to_https(&request, *https_port),
        };
        match router.clone().call(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        }
    }
}

/// Serves ports until the token is cancelled.
pub struct Server {
    stop: CancellationToken,
    connections: TaskTracker,
}

impl Server {
    pub fn new(stop: CancellationToken) -> Self {
        Self { stop, connections: TaskTracker::new() }
    }

    /// Serves plain HTTP on already bound sockets.
    pub fn serve_http(&self, listeners: Vec<std::net::TcpListener>, site: Site) -> io::Result<()> {
        for listener in listeners {
            self.accept(TcpListener::from_std(listener)?, Protocols { plain: site.clone(), tls: None });
        }
        Ok(())
    }

    /// Serves HTTPS. Plain HTTP sent to the same port gets a redirect.
    pub fn serve_https(&self, listeners: Vec<std::net::TcpListener>, acceptor: TlsAcceptor, https_port: u16, router: Router) -> io::Result<()> {
        let tls = Some((acceptor, Site::Everything(router), Arc::new(HandshakeErrors::default())));
        let protocols = Protocols { plain: Site::RedirectToHttps { https_port, media: None }, tls };
        for listener in listeners {
            self.accept(TcpListener::from_std(listener)?, protocols.clone());
        }
        Ok(())
    }

    fn accept(&self, listener: TcpListener, protocols: Protocols) {
        let (stop, connections) = (self.stop.clone(), self.connections.clone());
        self.connections.spawn(async move {
            loop {
                let accepted = tokio::select! {
                    () = stop.cancelled() => return,
                    accepted = listener.accept() => accepted,
                };
                match accepted {
                    Ok((stream, addr)) => {
                        let (protocols, stop) = (protocols.clone(), stop.clone());
                        connections.spawn(async move { protocols.serve(stream, addr, stop).await });
                    }
                    Err(err) => {
                        tracing::error!("accept error: {err}");
                        sleep(Duration::from_millis(50)).await; // e.g. out of file descriptors
                    }
                }
            }
        });
    }

    /// Waits until the server is stopped and its connections are closed.
    pub async fn wait(self) {
        self.stop.cancelled().await;
        self.connections.close();
        self.connections.wait().await;
    }
}

/// How to serve the connections of one port.
#[derive(Clone)]
struct Protocols {
    plain: Site,
    tls: Option<(TlsAcceptor, Site, Arc<HandshakeErrors>)>,
}

impl Protocols {
    async fn serve(self, stream: TcpStream, addr: SocketAddr, stop: CancellationToken) {
        net::tune(&stream);
        let mut first = [0];
        let is_open = tokio::select! {
            () = stop.cancelled() => return,
            peeked = timeout(START_TIMEOUT, stream.peek(&mut first)) => matches!(peeked, Ok(Ok(1))),
        };
        if !is_open {
            return;
        }
        match self.tls {
            Some((acceptor, site, errors)) if first[0] == TLS_HANDSHAKE => {
                let stream = tokio::select! {
                    () = stop.cancelled() => return,
                    result = timeout(START_TIMEOUT, acceptor.accept(stream)) => result,
                };
                match stream.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into())) {
                    Ok(stream) => serve_connection(stream, Peer { addr, tls: true }, site, stop).await,
                    Err(err) => errors.report(addr.ip().to_canonical(), &err),
                }
            }
            _ => serve_connection(stream, Peer { addr, tls: false }, self.plain, stop).await,
        }
    }
}

async fn serve_connection<S>(stream: S, peer: Peer, site: Site, stop: CancellationToken)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let site = Arc::new(site);
    let service = service_fn(move |mut request: Request<Incoming>| {
        request.extensions_mut().insert(peer);
        let site = Arc::clone(&site);
        async move { Ok::<_, Infallible>(site.respond(request).await) }
    });
    let mut builder = auto::Builder::new(TokioExecutor::new());
    // Go writes header names as `Content-Type`, and some players compare them that way
    builder.http1().title_case_headers(true).timer(TokioTimer::new()).header_read_timeout(IDLE_TIMEOUT);
    if !peer.tls {
        builder = builder.http1_only();
    }
    let mut connection = pin!(builder.serve_connection(TokioIo::new(stream), service));
    let result = tokio::select! {
        result = connection.as_mut() => result,
        () = stop.cancelled() => {
            connection.as_mut().graceful_shutdown();
            timeout(SHUTDOWN_TIMEOUT, connection).await.unwrap_or(Ok(()))
        }
    };
    if let Err(err) = result {
        // mostly players that closed the connection in the middle of a stream
        tracing::debug!("connection from {}: {err}", peer.addr);
    }
}
