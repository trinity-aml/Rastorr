//! Finds the addresses at which the Internet sees this computer.

use super::session::Config;
use crate::http_client::{FetchError, builder, read_body};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::{UdpSocket, lookup_host};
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
pub fn channel(config: &Config) -> (watch::Sender<Option<PublicIps>>, Receiver) {
    let known = PublicIps { v4: config.public_ipv4, v6: config.public_ipv6 };
    watch::channel((!config.finds_public_ip).then_some(known))
}

/// Keeps the addresses up to date. Those from the command line are not looked up.
pub async fn watch(sender: watch::Sender<Option<PublicIps>>, fixed: PublicIps, ipv6: bool) {
    let (mut found, mut is_first) = (fixed, true);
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

const TYPE_A: u16 = 1;
const TYPE_AAAA: u16 = 28;

/// `myip.opendns.com` has the address of whoever asks.
async fn ask_name_server(ipv6: bool) -> Result<IpAddr, LookupError> {
    let server = lookup_host("resolver1.opendns.com:53").await?.find(|server| server.is_ipv6() == ipv6);
    let socket = UdpSocket::bind(SocketAddr::new(any_address(ipv6), 0)).await?;
    socket.connect(server.ok_or_else(|| io::Error::from(io::ErrorKind::AddrNotAvailable))?).await?;
    let id: [u8; 2] = rand::random();
    let mut answer = [0; 512];
    loop {
        socket.send(&dns_query(id, if ipv6 { TYPE_AAAA } else { TYPE_A })).await?;
        if let Ok(length) = timeout(Duration::from_secs(1), socket.recv(&mut answer)).await {
            return check(parse_dns_answer(&answer[..length?], id), ipv6);
        }
    }
}

fn dns_query(id: [u8; 2], kind: u16) -> Vec<u8> {
    // recursion desired, one question
    let mut query = [&id[..], &[1, 0, 0, 1, 0, 0, 0, 0, 0, 0]].concat();
    query.extend_from_slice(b"\x04myip\x07opendns\x03com\x00");
    query.extend_from_slice(&kind.to_be_bytes());
    query.extend_from_slice(&[0, 1]);
    query
}

/// The first address in the answer.
fn parse_dns_answer(data: &[u8], id: [u8; 2]) -> Option<IpAddr> {
    fn number(data: &[u8], at: usize) -> Option<usize> {
        data.get(at..at + 2).map(|bytes| usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
    }
    /// Returns the position after a name.
    fn skip_name(data: &[u8], mut at: usize) -> Option<usize> {
        loop {
            match *data.get(at)? {
                0 => return Some(at + 1),
                // a reference to another name ends this one
                length if length & 0xc0 == 0xc0 => return Some(at + 2),
                length => at += 1 + usize::from(length),
            }
        }
    }

    let is_success = data.get(..2)? == id && data.get(2)? & 0x80 != 0 && data.get(3)? & 0x0f == 0;
    if !is_success {
        return None;
    }
    let mut at = 12;
    for _ in 0..number(data, 4)? {
        at = skip_name(data, at)? + 4;
    }
    for _ in 0..number(data, 6)? {
        at = skip_name(data, at)?;
        let (kind, length) = (number(data, at)?, number(data, at + 8)?);
        let value = data.get(at + 10..at + 10 + length)?;
        if kind == usize::from(TYPE_A) {
            return <[u8; 4]>::try_from(value).ok().map(IpAddr::from);
        } else if kind == usize::from(TYPE_AAAA) {
            return <[u8; 16]>::try_from(value).ok().map(IpAddr::from);
        }
        at += 10 + length;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_name_servers_are_read() {
        let query = dns_query([7, 8], TYPE_A);
        assert_eq!(query, b"\x07\x08\x01\0\0\x01\0\0\0\0\0\0\x04myip\x07opendns\x03com\0\0\x01\0\x01");
        let answer = |records: &[&[u8]]| {
            let mut answer = query.clone();
            answer[2] = 0x81;
            answer[7] = records.len() as u8;
            records.iter().for_each(|record| answer.extend_from_slice(record));
            answer
        };
        let alias = b"\xc0\x0c\0\x05\0\x01\0\0\0\0\0\x02\xc0\x0c";
        let v4 = b"\xc0\x0c\0\x01\0\x01\0\0\0\0\0\x04\x08\x08\x04\x04";
        assert_eq!(parse_dns_answer(&answer(&[alias, v4]), [7, 8]), Some([8, 8, 4, 4].into()));
        let v6 = [b"\xc0\x0c\0\x1c\0\x01\0\0\0\0\0\x10\x20\x01", &[0; 13][..], b"\x01"].concat();
        assert_eq!(parse_dns_answer(&answer(&[&v6]), [7, 8]), "2001::1".parse().ok());

        // the wrong ID, a question, no records, and damaged ones
        assert_eq!(parse_dns_answer(&answer(&[v4]), [7, 9]), None);
        assert_eq!(parse_dns_answer(&query, [7, 8]), None);
        assert_eq!(parse_dns_answer(&answer(&[]), [7, 8]), None);
        let full = answer(&[alias, v4]);
        (0..full.len()).for_each(|length| assert_eq!(parse_dns_answer(&full[..length], [7, 8]), None));
    }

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
