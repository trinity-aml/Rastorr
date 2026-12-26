//! A DLNA media server: TVs and players find the torrents on the local network without any
//! settings. It has its own port and needs no account, like every such server.
//!
//! What it answers follows `github.com/anacrolix/dms`, which the Go server uses; the service
//! descriptions in `scpd` are taken from there.

mod control;
mod device;
mod directory;
mod ssdp;

use crate::app::App;
use crate::net;
use crate::web::server::{Server, Site};
use device::Device;
use md5::{Digest, Md5};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// The next free port is taken if it is in use
const FIRST_PORT: u16 = 9080;

#[derive(Default)]
pub struct Dlna {
    running: Mutex<Option<Running>>,
    changed: Arc<Notify>,
}

struct Running {
    name: String,
    address: SocketAddr,
    stop: CancellationToken,
    tasks: JoinSet<()>,
}

impl Dlna {
    /// Starts, stops or renames the server as the settings say.
    pub async fn apply(&self, app: &Arc<App>) {
        let sets = app.store.sets();
        let name = sets.enable_dlna.then(|| if sets.friendly_name.is_empty() { default_name() } else { sets.friendly_name.clone() });
        let mut running = self.running.lock().await;
        if running.as_ref().map(|running| &running.name) == name.as_ref() || app.stop.is_cancelled() {
            return;
        }
        if let Some(old) = running.take() {
            old.stop().await;
        }
        let Some(name) = name else { return };
        match Running::start(app, name, Arc::clone(&self.changed)) {
            Ok(started) => *running = Some(started),
            Err(err) => tracing::error!("DLNA: {err}"),
        }
    }

    /// Has TVs read the list of torrents again.
    pub fn announce_again(&self) {
        self.changed.notify_one();
    }

    /// Tells the network that the server is gone.
    pub async fn stop(&self) {
        if let Some(running) = self.running.lock().await.take() {
            running.stop().await;
        }
    }

    /// Where it can be reached, if it runs.
    pub async fn address(&self) -> Option<SocketAddr> {
        self.running.lock().await.as_ref().map(|running| running.address)
    }
}

impl Running {
    fn start(app: &Arc<App>, name: String, changed: Arc<Notify>) -> io::Result<Self> {
        let listeners = listen(&app.args.ips)?;
        let addresses = listeners.iter().map(std::net::TcpListener::local_addr).collect::<io::Result<Vec<_>>>()?;
        let address = *addresses.first().ok_or(io::ErrorKind::AddrNotAvailable)?;
        let stop = app.stop.child_token();
        let device = Device::new(Arc::clone(app), &name, uuid(&Md5::digest(&name).into()));
        let mut tasks = JoinSet::new();
        if !app.args.offline {
            let reachable: Vec<IpAddr> = addresses.iter().map(SocketAddr::ip).filter(|ip| !ip.is_unspecified()).collect();
            let announcer = ssdp::Announcer::new(device.uuid().to_owned(), address.port(), reachable);
            tasks.spawn(announcer.run(changed, stop.clone()));
        }
        let server = Server::new(stop.clone());
        server.serve_http(listeners, Site::Everything(device.router()))?;
        tasks.spawn(server.wait());
        tracing::info!("DLNA: serving {name:?} at port {}", address.port());
        Ok(Self { name, address, stop, tasks })
    }

    async fn stop(self) {
        self.stop.cancel();
        self.tasks.join_all().await;
        tracing::info!("DLNA: stopped");
    }
}

fn listen(ips: &[String]) -> io::Result<Vec<std::net::TcpListener>> {
    let mut port = FIRST_PORT;
    loop {
        match net::listen(ips, port) {
            Err(err) if err.kind() == io::ErrorKind::AddrInUse && port < u16::MAX => port += 1,
            result => return result,
        }
    }
}

fn uuid(bytes: &[u8; 16]) -> String {
    let part = |range: std::ops::Range<usize>| hex::encode(&bytes[range]);
    format!("uuid:{}-{}-{}-{}-{}", part(0..4), part(4..6), part(6..8), part(8..10), part(10..16))
}

/// The name without `FriendlyName` in the settings. TVs know the server by it.
fn default_name() -> String {
    static NAME: OnceLock<String> = OnceLock::new();
    let host = || gethostname::gethostname().to_string_lossy().into_owned();
    NAME.get_or_init(|| name_of(&user_name().unwrap_or_default(), &host(), &net::local_ips())).clone()
}

fn name_of(user: &str, host: &str, ips: &[IpAddr]) -> String {
    let ip = ips.iter().find(|ip| ip.is_ipv4());
    match (user, host) {
        ("", "") => "TorrServer".to_owned(),
        // that name says nothing
        ("", "localhost") if ip.is_some() => format!("TorrServer {}", ip.map(IpAddr::to_string).unwrap_or_default()),
        ("", host) => format!("TorrServer: @{host}"),
        (user, "") => format!("TorrServer: {user}@"),
        (user, host) if user == host => format!("TorrServer: {user}"),
        (user, host) => format!("TorrServer: {user} on {host}"),
    }
}

/// The full name of the user the server runs as.
#[cfg(unix)]
fn user_name() -> Option<String> {
    // Like in Go without cgo, only local users count
    let uid = unsafe { libc::getuid() }.to_string();
    let users = std::fs::read_to_string("/etc/passwd").ok()?;
    let user = users.lines().map(|line| line.split(':').collect::<Vec<_>>()).find(|fields| fields.get(2) == Some(&&*uid))?;
    Some(user.get(4)?.split(',').next()?.to_owned())
}

#[cfg(windows)]
fn user_name() -> Option<String> {
    std::env::var("USERNAME").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_names_are_those_of_go() {
        let ips = ["fd00::1", "192.168.1.5"].map(|ip| ip.parse().unwrap());
        for (user, host, name) in [
            ("", "", "TorrServer"),
            ("Ann", "nas", "TorrServer: Ann on nas"),
            ("nas", "nas", "TorrServer: nas"),
            ("", "nas", "TorrServer: @nas"),
            ("Ann", "", "TorrServer: Ann@"),
            ("", "localhost", "TorrServer 192.168.1.5"),
        ] {
            assert_eq!(name_of(user, host, &ips), name);
        }
        assert_eq!(name_of("", "localhost", &[]), "TorrServer: @localhost");
        assert_eq!(uuid(&Md5::digest("Дом & <TV> \"1\"").into()), "uuid:96285047-6a1b-7c9c-da2f-6e0ac238606b");
    }
}
