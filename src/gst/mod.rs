//! Films for browsers: GStreamer repacks or encodes them, and they are sent as HLS.
//!
//! GStreamer is loaded when it is first needed, so the server also runs without it. The parts
//! from top to bottom: [`http`] answers requests, [`service`] knows the tasks (one for each film
//! and viewer), [`task`] decides whether to go on or to jump, [`runner`] controls the pipeline
//! that [`pipeline`] describes, and [`mp4`] cuts its output into segments.

mod config;
mod cues;
mod discover;
mod encoder;
mod external;
mod ffi;
mod film;
pub mod http;
mod mp4;
mod pads;
mod pipeline;
mod playlist;
mod runner;
pub mod runtime;
mod service;
mod subtitles;
mod task;

pub use config::Config;
pub use service::Service;

use std::process::ExitStatus;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("bad gstreamer source")]
    Source,
    #[error("unsupported container; only Matroska/WebM is supported: {0}")]
    Container(String),
    #[error("unsupported video codec")]
    Video,
    #[error("HDR tone mapping requires a PQ or HLG base layer")]
    Transfer,
    #[error("gst-discoverer returned no stream info")]
    NoStreams,
    #[error("{} not found", discover::PROGRAM)]
    NoDiscoverer,
    #[error("{0}")]
    Discoverer(ExitStatus),
    /// Finding out what a film consists of has taken too long.
    #[error("context deadline exceeded")]
    Deadline,
    #[error("gstreamer runtime is unavailable\n{0}")]
    Runtime(String),
    #[error("HDR tone mapping backend is not available")]
    NoToneMapping,
    #[error("{0}")]
    Pipeline(String),
    #[error("gstreamer reached EOS before the expected end: position={position:.3}s threshold={earliest:.3}s duration={duration:.3}s")]
    EarlyEnd { position: f64, earliest: f64, duration: f64 },
    #[error("mp4 parser: {0}")]
    Mp4(#[from] mp4::Mp4Error),
    #[error("segment is not ready")]
    NotReady,
    /// There has been no data for a while, but there may be later.
    #[error("no data in time")]
    Timeout,
    #[error("gstreamer end of stream is exhausted")]
    Exhausted,
    #[error("gstreamer task not found")]
    NotFound,
    #[error("invalid gstreamer task id")]
    InvalidId,
    #[error("gstreamer service is closed")]
    Closed,
    /// The client has left, or the task has been removed.
    #[error("canceled")]
    Cancelled,
    #[error("{0}")]
    Io(String),
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use crate::web::content;
    use axum::Router;
    use axum::extract::Request;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use hyper::server::conn::http1;
    use hyper_util::rt::TokioIo;
    use hyper_util::service::TowerToHyperService;
    use std::sync::Arc;

    /// Starts a web server that answers every request with what the function returns for its
    /// address.
    pub async fn serve_with(answer: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> String {
        let answer = Arc::new(answer);
        start(Router::new().fallback(async move |request: Request| {
            let (status, body) = answer(request.uri().path_and_query().map_or("", |path| path.as_str()));
            (StatusCode::from_u16(status).unwrap(), body)
        }))
        .await
    }

    /// Starts a web server with one file. It answers requests for parts of it.
    pub async fn serve(data: Vec<u8>) -> String {
        let data = bytes::Bytes::from(data);
        start(Router::new().fallback(async move |request: Request| {
            let meta = content::Meta { name: "film.mkv", modified: 0, headers: Default::default() };
            content::serve(request.method(), request.headers(), meta, content::InMemory::new(data)).await.into_response()
        }))
        .await
    }

    async fn start(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let service = TowerToHyperService::new(router.clone());
                tokio::spawn(http1::Builder::new().serve_connection(TokioIo::new(stream), service));
            }
        });
        url
    }
}
