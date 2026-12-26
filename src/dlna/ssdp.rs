//! Announces the media server on the local network and answers those who look for one (SSDP).

use super::device::{CONNECTIONS, DESCRIPTION, DIRECTORY, REGISTRAR, SERVER};
use crate::net::{has_multicast, is_link_local};
use if_addrs::{IfAddr, Interface};
use socket2::{Domain, InterfaceIndexOrAddress, Protocol, Socket, Type};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{Notify, Semaphore};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_util::sync::CancellationToken;

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const PORT: u16 = 1900;
const TTL: u32 = 2;
const INTERVAL: Duration = Duration::from_secs(30);
/// Seconds after which players forget the server
const MAX_AGE: u64 = 75;
/// Messages are spread over this time
const SPREAD: Duration = Duration::from_millis(100);
/// Longest delay of an answer that a player may ask for, in seconds
const MAX_DELAY: u64 = 10;
/// Answers waiting to be sent
const MAX_PENDING: usize = 100;

const ALIVE: &str = "ssdp:alive";
const GOODBYE: &str = "ssdp:byebye";

pub struct Announcer {
    uuid: String,
    port: u16,
    /// Addresses the media server listens on; all if there are none
    reachable: Vec<IpAddr>,
}

/// A network the server is announced in.
struct Network {
    interface: Vec<IfAddr>,
    socket: Arc<UdpSocket>,
    /// Ends the task that answers
    _stop: tokio_util::sync::DropGuard,
}

impl Announcer {
    pub fn new(uuid: String, port: u16, reachable: Vec<IpAddr>) -> Self {
        Self { uuid, port, reachable }
    }

    /// Works until it is stopped. Networks may come and go.
    pub async fn run(self, changed: Arc<Notify>, stop: CancellationToken) {
        let this = Arc::new(self);
        let mut networks: HashMap<String, Network> = HashMap::new();
        loop {
            this.update(&mut networks);
            for network in networks.values() {
                this.greet(network).await;
            }
            tokio::select! {
                () = stop.cancelled() => break,
                () = sleep(INTERVAL) => {}
                // players forget what they have read when a server leaves
                () = changed.notified() => this.leave(&networks).await,
            }
        }
        this.leave(&networks).await;
    }

    fn update(self: &Arc<Self>, networks: &mut HashMap<String, Network>) {
        let interfaces = interfaces();
        networks.retain(|name, network| interfaces.get(name) == Some(&network.interface));
        for (name, interface) in interfaces {
            if networks.contains_key(&name) {
                continue;
            }
            let Some(address) = interface.iter().find_map(|address| if let IfAddr::V4(address) = address { Some(address.ip) } else { None }) else {
                continue;
            };
            match open(address) {
                Ok(socket) => {
                    let (socket, stop) = (Arc::new(socket), CancellationToken::new());
                    tokio::spawn(stop.clone().run_until_cancelled_owned(Arc::clone(self).answer(Arc::clone(&socket), interface.clone())));
                    tracing::info!("DLNA: announcing on {name}");
                    networks.insert(name, Network { interface, socket, _stop: stop.drop_guard() });
                }
                Err(err) => tracing::warn!("DLNA: cannot announce on {name}: {err}"),
            }
        }
    }

    /// What the server is: a root device, itself, a media server and three services.
    fn types(&self) -> [&str; 6] {
        ["upnp:rootdevice", &self.uuid, "urn:schemas-upnp-org:device:MediaServer:1", DIRECTORY, CONNECTIONS, REGISTRAR]
    }

    fn name_of(&self, kind: &str) -> String {
        if kind == self.uuid { kind.to_owned() } else { format!("{}::{kind}", self.uuid) }
    }

    fn location(&self, ip: IpAddr) -> Option<String> {
        let is_reachable = self.reachable.is_empty() || self.reachable.contains(&ip);
        is_reachable.then(|| format!("http://{}{DESCRIPTION}", SocketAddr::new(ip, self.port)))
    }

    fn notification(&self, kind: &str, event: &str, more: &str) -> String {
        format!(
            "NOTIFY * HTTP/1.1\r\nHOST: {GROUP}:{PORT}\r\nNT: {kind}\r\nNTS: {event}\r\nSERVER: {SERVER}\r\nUSN: {}\r\n{more}\r\n",
            self.name_of(kind)
        )
    }

    async fn greet(&self, network: &Network) {
        let mut messages = Vec::new();
        // link-local addresses confuse VLC
        for location in network.interface.iter().map(IfAddr::ip).filter(|ip| !is_link_local(*ip)).filter_map(|ip| self.location(ip)) {
            let more = format!("CACHE-CONTROL: max-age={MAX_AGE}\r\nLOCATION: {location}\r\n");
            messages.extend(self.types().map(|kind| self.notification(kind, ALIVE, &more)));
        }
        send_within(&network.socket, messages, (GROUP, PORT).into(), SPREAD).await;
    }

    async fn leave(&self, networks: &HashMap<String, Network>) {
        for network in networks.values() {
            for kind in self.types() {
                send(&network.socket, &self.notification(kind, GOODBYE, ""), (GROUP, PORT).into()).await;
            }
        }
    }

    /// Answers searches that come through one network.
    async fn answer(self: Arc<Self>, socket: Arc<UdpSocket>, interface: Vec<IfAddr>) {
        let pending = Arc::new(Semaphore::new(MAX_PENDING));
        let mut buffer = vec![0; 1 << 16];
        loop {
            let (length, sender) = match socket.recv_from(&mut buffer).await {
                Ok(received) => received,
                Err(err) => {
                    tracing::debug!("DLNA: {err}");
                    sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            // every socket gets the searches of all networks
            let Some(ip) = interface.iter().find(|address| contains(address, sender.ip())).map(IfAddr::ip) else { continue };
            let Some(search) = Search::parse(&String::from_utf8_lossy(&buffer[..length])) else { continue };
            let (Some(location), Ok(permit)) = (self.location(ip), Arc::clone(&pending).try_acquire_owned()) else { continue };
            let wanted = self.types().into_iter().filter(|kind| search.target == "ssdp:all" || search.target == *kind);
            let messages: Vec<String> = wanted.map(|kind| self.found(kind, &location)).collect();
            let socket = Arc::clone(&socket);
            tokio::spawn(async move {
                send_within(&socket, messages, sender, search.delay).await;
                drop(permit);
            });
        }
    }

    fn found(&self, kind: &str, location: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={MAX_AGE}\r\nEXT: \r\nLOCATION: {location}\r\nSERVER: {SERVER}\r\nST: {kind}\r\nUSN: {}\r\n\
             CONTENT-LENGTH: 0\r\n\r\n",
            self.name_of(kind)
        )
    }
}

/// A search of a player.
#[derive(Debug, PartialEq, Eq)]
struct Search {
    target: String,
    /// The answers are to be spread over this time
    delay: Duration,
}

impl Search {
    fn parse(message: &str) -> Option<Self> {
        let mut lines = message.lines();
        let mut start = lines.next()?.splitn(3, ' ');
        let is_search = start.next() == Some("M-SEARCH") && start.next() == Some("*") && start.next()?.trim().starts_with("HTTP/");
        let headers: Vec<(&str, &str)> = lines.take_while(|line| !line.is_empty()).filter_map(|line| line.split_once(':')).collect();
        let header = |name: &str| headers.iter().find(|(given, _)| given.trim().eq_ignore_ascii_case(name)).map_or("", |(_, value)| value.trim());
        if !is_search || header("man") != "\"ssdp:discover\"" {
            return None;
        }
        // one that is sent to this server alone needs no delay
        let is_multicast = header("host") == format!("{GROUP}:{PORT}");
        let seconds = if is_multicast { header("mx").parse().ok()? } else { 1 };
        Some(Self { target: header("st").to_owned(), delay: Duration::from_secs(u64::clamp(seconds, 1, MAX_DELAY)) })
    }
}

/// Networks where players may be, by the names of their interfaces.
fn interfaces() -> BTreeMap<String, Vec<IfAddr>> {
    let found = if_addrs::get_if_addrs().inspect_err(|err| tracing::warn!("DLNA: {err}")).unwrap_or_default();
    let mut interfaces: BTreeMap<String, Vec<IfAddr>> = BTreeMap::new();
    let is_usable = |interface: &Interface| !interface.is_loopback() && interface.is_oper_up() && has_multicast(&interface.name);
    for interface in found.into_iter().filter(is_usable) {
        interfaces.entry(interface.name).or_default().push(interface.addr);
    }
    interfaces
}

fn contains(address: &IfAddr, ip: IpAddr) -> bool {
    match (address, ip) {
        (IfAddr::V4(address), IpAddr::V4(ip)) => {
            let mask = address.netmask.to_bits();
            address.ip.to_bits() & mask == ip.to_bits() & mask
        }
        _ => false,
    }
}

fn open(address: Ipv4Addr) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // other media servers and players use the port too
    socket.set_reuse_address(true)?;
    #[cfg(any(target_vendor = "apple", target_os = "freebsd"))]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)).into())?;
    socket.join_multicast_v4_n(&GROUP, &InterfaceIndexOrAddress::Address(address))?;
    socket.set_multicast_if_v4(&address)?;
    socket.set_multicast_ttl_v4(TTL)?;
    // players on this computer
    socket.set_multicast_loop_v4(true)?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}

async fn send(socket: &UdpSocket, message: &str, to: SocketAddr) {
    if let Err(err) = socket.send_to(message.as_bytes(), to).await {
        tracing::debug!("DLNA: cannot send to {to}: {err}");
    }
}

/// Sends messages at random moments, so that the servers of a network do not all speak at once.
async fn send_within(socket: &UdpSocket, messages: Vec<String>, to: SocketAddr, limit: Duration) {
    let now = Instant::now();
    let mut messages: Vec<(Instant, String)> = messages.into_iter().map(|message| (now + limit.mul_f64(rand::random()), message)).collect();
    messages.sort();
    for (time, message) in messages {
        sleep_until(time).await;
        send(socket, &message, to).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_are_read() {
        let search = |more: &str| Search::parse(&format!("M-SEARCH * HTTP/1.1\r\nMan: \"ssdp:discover\"\r\nst: ssdp:all\r\n{more}\r\n"));
        let found = |seconds| Some(Search { target: "ssdp:all".to_owned(), delay: Duration::from_secs(seconds) });
        assert_eq!(search("Host: 192.168.1.5:1900\r\n"), found(1));
        for (mx, want) in [("3", found(3)), ("0", found(1)), ("600", found(10)), ("", None), ("x", None)] {
            assert_eq!(search(&format!("HOST:239.255.255.250:1900\r\nMX: {mx}\r\n")), want, "{mx}");
        }
        for wrong in ["", "NOTIFY * HTTP/1.1\r\nMAN: \"ssdp:discover\"\r\n\r\n", "M-SEARCH * HTTP/1.1\r\n\r\n", "M-SEARCH / HTTP/1.1\r\nMAN: \"ssdp:discover\"\r\n\r\n"] {
            assert_eq!(Search::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn messages_name_the_server_and_where_it_is() {
        let announcer = Announcer::new("uuid:1".to_owned(), 9080, vec!["192.168.1.5".parse().unwrap()]);
        assert_eq!(announcer.location("10.0.0.1".parse().unwrap()), None);
        let location = announcer.location("192.168.1.5".parse().unwrap()).unwrap();
        assert_eq!(location, "http://192.168.1.5:9080/rootDesc.xml");
        assert_eq!(
            announcer.notification("uuid:1", GOODBYE, ""),
            "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nNT: uuid:1\r\nNTS: ssdp:byebye\r\nSERVER: Linux/3.4 DLNADOC/1.50 UPnP/1.0 dms/1\r\n\
             USN: uuid:1\r\n\r\n"
        );
        assert!(announcer.found(DIRECTORY, &location).contains("\r\nUSN: uuid:1::urn:schemas-upnp-org:service:ContentDirectory:1\r\n"));
        let everywhere = Announcer::new(String::new(), 1, Vec::new());
        assert_eq!(everywhere.location("fd00::1".parse().unwrap()).unwrap(), "http://[fd00::1]:1/rootDesc.xml");
    }
}
