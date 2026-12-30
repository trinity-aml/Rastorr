//! Finds the addresses at which the Internet sees this computer.

use super::session::Config;
use crate::dns::{self, Kind};
use crate::http_client::{FetchError, builder, read_body};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until, timeout, timeout_at};

const TIMEOUT: Duration = Duration::from_secs(3);
/// Providers give new addresses from time to time
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// The network may not be up yet when the server starts with the system
const RETRY_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PublicIps {
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
}

impl PublicIps {
    pub fn contains(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(ip) => self.v4 == Some(ip),
            IpAddr::V6(ip) => self.v6 == Some(ip),
        }
    }
}

/// Known addresses; `None` until the first lookup has ended.
pub type Receiver = watch::Receiver<Option<PublicIps>>;
pub type Sender = watch::Sender<Option<PublicIps>>;

#[derive(Debug, thiserror::Error)]
enum LookupError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("no public address in the answer")]
    Answer,
    #[error("timeout")]
    Timeout,
}

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !(ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_multicast() || ip.is_unspecified() || ip.is_broadcast())
        }
        IpAddr::V6(ip) => {
            !(ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
                || ip.is_unspecified()
                || ip.to_ipv4_mapped().is_some())
        }
    }
}

/// What is known without asking anybody. The receiver is ready if nothing has to be asked.
pub fn channel(config: &Config) -> (Sender, Receiver) {
    let known = PublicIps { v4: config.public_ipv4, v6: config.public_ipv6 };
    watch::channel((!config.finds_public_ip).then_some(known))
}

/// Keeps the addresses up to date. Those from the command line are not looked up.
pub async fn watch(sender: Sender, fixed: PublicIps, ipv6: bool) {
    let (mut found, mut is_first) = (fixed, true);
    dns::ready().await;
    loop {
        let (v4, v6) = tokio::join!(
            async { if fixed.v4.is_some() { None } else { Some(find(false).await) } },
            async { if fixed.v6.is_some() || !ipv6 { None } else { Some(find(true).await) } },
        );
        let mut is_complete = true;
        for (version, result) in [(4, v4), (6, v6)] {
            match result {
                Some(Ok(ip)) => {
                    if !found.contains(ip) {
                        tracing::info!("PublicIp{version}: {ip}");
                    }
                    match ip {
                        IpAddr::V4(ip) => found.v4 = Some(ip),
                        IpAddr::V6(ip) => found.v6 = Some(ip),
                    }
                }
                Some(Err(err)) => {
                    is_complete = false;
                    // many networks have only one of the versions, so say it once
                    if is_first {
                        tracing::info!("Error getting public ipv{version} address: {err}");
                    }
                }
                None => {}
            }
        }
        is_first = false;
        // wakes up those who wait only if there is something new
        sender.send_if_modified(|current| current.replace(found) != Some(found));
        let is_known = found.v4.is_some() || found.v6.is_some();
        sleep(if is_complete || is_known { CHECK_INTERVAL } else { RETRY_INTERVAL }).await;
    }
}

/// Asks a web page and a name server at once, as either may be blocked. Providers that share
/// addresses among customers may use another one for UDP. Most peers connect over TCP, so the page
/// is preferred if it answers soon.
async fn find(ipv6: bool) -> Result<IpAddr, LookupError> {
    let end = Instant::now() + TIMEOUT;
    let page = async { timeout_at(end, ask_page(ipv6)).await.unwrap_or(Err(LookupError::Timeout)) };
    let name = async {
        let answer = timeout_at(end, ask_name_server(ipv6)).await.unwrap_or(Err(LookupError::Timeout));
        if answer.is_ok() {
            sleep_until(end - TIMEOUT / 2).await;
        }
        answer
    };
    tokio::pin!(page, name);
    tokio::select! {
        result = &mut page => match result {
            Ok(ip) => Ok(ip),
            Err(err) => name.await.map_err(|_| err),
        },
        result = &mut name => match result {
            Ok(ip) => Ok(ip),
            Err(_) => page.await,
        },
    }
}

fn check(ip: Option<IpAddr>, ipv6: bool) -> Result<IpAddr, LookupError> {
    ip.filter(|ip| ip.is_ipv6() == ipv6 && is_public(*ip)).ok_or(LookupError::Answer)
}

fn any_address(ipv6: bool) -> IpAddr {
    if ipv6 { Ipv6Addr::UNSPECIFIED.into() } else { Ipv4Addr::UNSPECIFIED.into() }
}

async fn ask_page(ipv6: bool) -> Result<IpAddr, LookupError> {
    let url = if ipv6 { "https://ipv6.icanhazip.com" } else { "https://ipv4.icanhazip.com" };
    // the local address makes it connect over the same version of IP
    let client = builder().no_proxy().local_address(any_address(ipv6)).build().map_err(FetchError::from)?;
    let response = client.get(url).send().await.map_err(FetchError::from)?;
    let body = read_body(response, 100).await?;
    check(std::str::from_utf8(&body).ok().and_then(|text| text.trim().parse().ok()), ipv6)
}

/// `myip.opendns.com` has the address of whoever asks.
async fn ask_name_server(ipv6: bool) -> Result<IpAddr, LookupError> {
    let server = dns::lookup("resolver1.opendns.com", 53).await?.into_iter().find(|server| server.is_ipv6() == ipv6);
    let socket = UdpSocket::bind(SocketAddr::new(any_address(ipv6), 0)).await?;
    socket.connect(server.ok_or_else(|| io::Error::from(io::ErrorKind::AddrNotAvailable))?).await?;
    let id: [u8; 2] = rand::random();
    let query = dns::query(id, "myip.opendns.com", if ipv6 { Kind::Aaaa } else { Kind::A }).expect("the name is valid");
    let mut answer = [0; 512];
    loop {
        socket.send(&query).await?;
        if let Ok(length) = timeout(Duration::from_secs(1), socket.recv(&mut answer)).await {
            return check(dns::read_answer(&answer[..length?], id).and_then(|answer| answer.ips.first().copied()), ipv6);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_count() {
        for ip in ["8.8.8.8", "100.64.0.1", "2a00::1"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["127.0.0.1", "192.168.1.1", "10.0.0.1", "169.254.1.1", "0.0.0.0", "::1", "fe80::1", "fd00::1", "::", "::ffff:8.8.8.8"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(check(Some([8, 8, 8, 8].into()), true).is_err());
    }

    /// Needs the Internet: `cargo test public_ip -- --ignored`
    #[tokio::test]
    #[ignore = "asks servers on the Internet"]
    async fn both_ways_work() {
        for ipv6 in [false, true] {
            let (page, name) = tokio::join!(ask_page(ipv6), ask_name_server(ipv6));
            println!("{page:?} {name:?}");
            page.unwrap();
            name.unwrap();
            find(ipv6).await.unwrap();
        }
    }
}
