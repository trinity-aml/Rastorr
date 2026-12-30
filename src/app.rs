//! The state shared by all requests.

use crate::cli::Args;
use crate::config::{BtSets, InfoHash, Store};
use crate::library::Library;
use crate::logging::WebLog;
use crate::mdns::Mdns;
use crate::search::rutor::Rutor;
use crate::security::auth::Auth;
use crate::security::tls::Tls;
use crate::security::waf::Waf;
use crate::web::msx::StartPage;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub struct App {
    pub args: Args,
    pub store: Arc<Store>,
    pub library: Arc<Library>,
    #[cfg(feature = "gst")]
    pub gst: Arc<crate::gst::Service>,
    pub rutor: Arc<Rutor>,
    pub mdns: Mdns,
    #[cfg(feature = "dlna")]
    pub dlna: crate::dlna::Dlna,
    #[cfg(has_fuse)]
    pub fuse: crate::fuse::Mount,
    pub auth: Auth,
    pub waf: Waf,
    pub msx_start: StartPage,
    pub web_log: Option<Arc<WebLog>>,
    /// Present if the server was started with `--ssl`
    pub tls: Option<Arc<Tls>>,
    pub ports: Ports,
    /// Cancelled to stop the server
    pub stop: CancellationToken,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Ports {
    /// Not open with `--https-only`
    pub http: u16,
    /// Open only with `--ssl`
    pub https: u16,
    /// Plain HTTP on 127.0.0.1 for requests of the server to itself (ffprobe, GStreamer). It
    /// works in every HTTPS mode and with any `--ip`; the port changes on every start.
    pub internal: Option<u16>,
}

impl Ports {
    pub fn own_url(&self, args: &Args) -> String {
        let is_http_open = !args.ssl || (!args.https_only && (!args.force_https || args.http_media));
        match self.internal {
            Some(port) => format!("http://127.0.0.1:{port}"),
            None if is_http_open => format!("http://127.0.0.1:{}", self.http),
            None => format!("https://127.0.0.1:{}", self.https),
        }
    }
}

impl App {
    /// Saves settings, or the defaults if there are none, and applies them everywhere. It goes on
    /// if the client leaves.
    pub async fn change_settings(self: &Arc<Self>, sets: Option<BtSets>) -> crate::config::Result<()> {
        let app = Arc::clone(self);
        let change = async move {
            app.library.change_settings(sets).await?;
            app.apply_settings().await;
            Ok(())
        };
        tokio::spawn(change).await.unwrap_or(Ok(()))
    }

    /// Starts and stops what the settings switch on and off, except for the engine.
    pub async fn apply_settings(self: &Arc<Self>) {
        let sets = self.store.sets();
        self.rutor.enable(sets.enable_rutor_search, &sets.rutor_list_url, &self.stop);
        self.mdns.apply(self).await;
        #[cfg(feature = "dlna")]
        self.dlna.apply(self).await;
    }

    /// Ends a torrent and what is made of it.
    pub async fn drop_torrent(&self, hash: InfoHash) {
        self.stop_converting(hash).await;
        self.library.drop_torrent(hash);
    }

    /// Ends a torrent and deletes it together with its cache.
    pub async fn remove_torrent(&self, hash: InfoHash) {
        self.stop_converting(hash).await;
        self.library.remove(hash).await;
        self.torrents_changed();
    }

    /// Tells it to those who show a list of the torrents.
    pub fn torrents_changed(&self) {
        #[cfg(feature = "dlna")]
        self.dlna.announce_again();
    }

    #[cfg_attr(not(feature = "gst"), expect(clippy::unused_async, unused_variables))]
    async fn stop_converting(&self, hash: InfoHash) {
        #[cfg(feature = "gst")]
        self.gst.remove_torrent(&hash.to_string()).await;
    }

    /// Ends what still works once the web server has stopped.
    pub async fn shutdown(&self) {
        // it reads from the torrents
        #[cfg(feature = "gst")]
        self.gst.shutdown().await;
        #[cfg(feature = "dlna")]
        self.dlna.stop().await;
        #[cfg(has_fuse)]
        self.fuse.stop().await;
        futures_util::join!(self.mdns.stop(), self.library.shutdown());
    }

    pub fn http_enabled(&self) -> bool {
        !(self.args.ssl && self.args.https_only)
    }

    /// Whether players can get streams without TLS.
    pub fn serves_media_over_http(&self) -> bool {
        self.http_enabled() && (!self.args.ssl || !self.args.force_https || self.args.http_media)
    }

    /// The address for requests of the server to itself.
    pub fn own_url(&self) -> String {
        self.ports.own_url(&self.args)
    }
}
