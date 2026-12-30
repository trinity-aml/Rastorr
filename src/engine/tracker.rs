//! Asks trackers for peers. The clients of mtorrent are not used: that for HTTP supports neither
//! proxies nor a user agent of our choice, and that for UDP asks over only one version of IP and
//! does not tell the public address.

use super::bencode::{BencodeError, Dict, Value};
use crate::config::InfoHash;
use crate::dns;
use crate::http_client::{FetchError, read_body};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_encode};
use reqwest::{Client, Url};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::{Instant, timeout, timeout_at};

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ANSWER: usize = 1 << 20;
const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// What trackers are told.
#[derive(Clone, Debug)]
pub struct Announce {
    pub hash: InfoHash,
    pub peer_id: [u8; 20],
    pub key: i32,
    pub port: u16,
    pub uploaded: u64,
    pub downloaded: u64,
    pub left: u64,
    pub ipv4: Option<Ipv4Addr>,
    pub ipv6: Option<Ipv6Addr>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub interval: Duration,
    pub peers: Vec<SocketAddr>,
}

#[derive(Debug, thiserror::Error)]
pub enum TrackerError {
    #[error("bad URL: {0}")]
    Url(String),
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("response from tracker: {0}")]
    Status(reqwest::StatusCode),
    #[error("error decoding the answer: {0}")]
    Decode(#[from] BencodeError),
    #[error("the answer is not a dictionary")]
    NotDict,
    #[error("the answer is too short")]
    Short,
    #[error("tracker gave failure reason: {0:?}")]
    Refused(String),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("the tracker has no IPv{0} address")]
    NoAddress(u8),
    #[error("no answer")]
    Timeout,
    #[error("unknown scheme")]
    Scheme,
}

/// Adds the parameters to the address of a tracker. The original ones stay first, as some
/// private trackers require.
fn announce_url(url: &str, announce: &Announce) -> Result<Url, TrackerError> {
    let mut url = Url::parse(url).map_err(|err| TrackerError::Url(err.to_string()))?;
    let encode = |bytes: &[u8]| percent_encode(bytes, UNRESERVED).to_string();
    let mut query = url.query().filter(|query| !query.is_empty()).map(|query| format!("{query}&")).unwrap_or_default();
    query += &format!(
        "compact=1&downloaded={}&info_hash={}&key={}&left={}&peer_id={}&port={}&supportcrypto=1&uploaded={}",
        announce.downloaded,
        encode(&announce.hash.0),
        announce.key,
        announce.left,
        encode(&announce.peer_id),
        announce.port,
        announce.uploaded,
    );
    if let Some(ip) = announce.ipv4 {
        query += &format!("&ip={ip}&ipv4={ip}");
    }
    if let Some(ip) = announce.ipv6 {
        let ip = encode(ip.to_string().as_bytes());
        query += &format!("&ip={ip}&ipv6={ip}");
    }
    url.set_query(Some(&query));
    Ok(url)
}

pub async fn announce(client: &Client, url: &str, announce: &Announce) -> Result<Answer, TrackerError> {
    let request = client.get(announce_url(url, announce)?).timeout(TIMEOUT);
    let response = request.send().await.map_err(FetchError::from)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(TrackerError::Status(response.status()));
    }
    parse_answer(&read_body(response, MAX_ANSWER).await?)
}

fn parse_answer(data: &[u8]) -> Result<Answer, TrackerError> {
    let answer = Value::parse(data)?;
    let answer = answer.as_dict().ok_or(TrackerError::NotDict)?;
    if let Some(reason) = answer.bytes("failure reason").filter(|reason| !reason.is_empty()) {
        return Err(TrackerError::Refused(String::from_utf8_lossy(reason).into_owned()));
    }
    let mut peers = Vec::new();
    match answer.get("peers") {
        Some(Value::Bytes(compact)) => peers.extend(compact_v4(compact)),
        Some(Value::List(list)) => peers.extend(list.iter().filter_map(Value::as_dict).filter_map(peer_from_dict)),
        _ => {}
    }
    peers.extend(compact_v6(answer.bytes("peers6").unwrap_or_default()));
    let interval = u64::try_from(answer.int("interval").unwrap_or(0)).unwrap_or(0);
    Ok(Answer { interval: Duration::from_secs(interval.min(24 * 60 * 60)), peers })
}

fn peer_from_dict(peer: &Dict<'_>) -> Option<SocketAddr> {
    let ip: IpAddr = std::str::from_utf8(peer.bytes("ip")?).ok()?.parse().ok()?;
    Some(SocketAddr::new(ip, u16::try_from(peer.int("port")?).ok()?))
}

// ---- UDP: https://www.bittorrent.org/beps/bep_0015.html ----

const CONNECT: u32 = 0;
const ANNOUNCE: u32 = 1;
const ERROR: u32 = 3;
const PROTOCOL_ID: u64 = 0x417_2710_1980;
const NUM_WANT: i32 = 200;

/// Asks a UDP tracker over one version of IP. Peers it returns have addresses of the same version.
pub async fn announce_udp(
    url: &str,
    ipv6: bool,
    announce: &Announce,
    is_allowed: impl Fn(IpAddr) -> bool,
) -> Result<Answer, TrackerError> {
    let url = Url::parse(url).map_err(|err| TrackerError::Url(err.to_string()))?;
    let host = url.host_str().unwrap_or_default().trim_start_matches('[').trim_end_matches(']');
    let addresses = timeout(TIMEOUT, dns::lookup(host, url.port().unwrap_or(80))).await.map_err(|_| TrackerError::Timeout)??;
    let mut addresses = addresses.into_iter().filter(|address| address.is_ipv6() == ipv6 && is_allowed(address.ip()));
    let address = addresses.next().ok_or(TrackerError::NoAddress(if ipv6 { 6 } else { 4 }))?;
    let any = if ipv6 { SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)) } else { SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)) };
    let socket = UdpSocket::bind(any).await?;
    socket.connect(address).await?;

    let connection = ask_udp(&socket, &PROTOCOL_ID.to_be_bytes(), CONNECT, &[]).await?;
    let connection = connection.get(..8).ok_or(TrackerError::Short)?;
    let answer = ask_udp(&socket, connection, ANNOUNCE, &udp_announcement(&url, ipv6, announce)).await?;
    parse_udp_answer(&answer, ipv6).ok_or(TrackerError::Short)
}

/// What follows the header of the request.
fn udp_announcement(url: &Url, ipv6: bool, announce: &Announce) -> Vec<u8> {
    let mut body = [&announce.hash.0[..], &announce.peer_id].concat();
    for bytes in [announce.downloaded, announce.left, announce.uploaded] {
        body.extend_from_slice(&bytes.to_be_bytes());
    }
    // no event
    body.extend_from_slice(&[0; 4]);
    // the field has no room for IPv6
    body.extend_from_slice(&announce.ipv4.filter(|_| !ipv6).map_or([0; 4], |ip| ip.octets()));
    body.extend_from_slice(&announce.key.to_be_bytes());
    body.extend_from_slice(&NUM_WANT.to_be_bytes());
    body.extend_from_slice(&announce.port.to_be_bytes());
    // private trackers know users by the path: https://www.bittorrent.org/beps/bep_0041.html
    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    for part in path.as_bytes().chunks(255) {
        body.extend_from_slice(&[2, part.len() as u8]);
        body.extend_from_slice(part);
    }
    body
}

/// Sends a request until there is an answer, and returns what follows its header.
async fn ask_udp(socket: &UdpSocket, connection: &[u8], action: u32, body: &[u8]) -> Result<Vec<u8>, TrackerError> {
    let transaction: [u8; 4] = rand::random();
    let request = [connection, &action.to_be_bytes(), &transaction, body].concat();
    let mut answer = vec![0; 4 << 10];
    for seconds in [3, 6, 15] {
        socket.send(&request).await?;
        let end = Instant::now() + Duration::from_secs(seconds);
        while let Ok(length) = timeout_at(end, socket.recv(&mut answer)).await {
            let Some((head, rest)) = answer[..length?].split_first_chunk::<8>() else { continue };
            let [kind @ .., a, b, c, d] = *head;
            if [a, b, c, d] != transaction {
                continue;
            }
            match u32::from_be_bytes(kind) {
                ERROR => return Err(TrackerError::Refused(String::from_utf8_lossy(rest).into_owned())),
                kind if kind == action => return Ok(rest.to_vec()),
                _ => {}
            }
        }
    }
    Err(TrackerError::Timeout)
}

fn parse_udp_answer(data: &[u8], ipv6: bool) -> Option<Answer> {
    // the interval, leechers, seeders
    let (head, peers) = data.split_first_chunk::<12>()?;
    let interval = u32::from_be_bytes(*head.first_chunk()?);
    let peers = if ipv6 { compact_v6(peers).collect() } else { compact_v4(peers).collect() };
    Some(Answer { interval: Duration::from_secs(u64::from(interval).min(24 * 60 * 60)), peers })
}

fn compact_v4(data: &[u8]) -> impl Iterator<Item = SocketAddr> {
    let peers = data.as_chunks::<6>().0.iter();
    peers.map(|[a, b, c, d, port @ ..]| SocketAddr::from((Ipv4Addr::new(*a, *b, *c, *d), u16::from_be_bytes(*port))))
}

fn compact_v6(data: &[u8]) -> impl Iterator<Item = SocketAddr> {
    data.as_chunks::<18>().0.iter().filter_map(|peer| {
        let (ip, port) = peer.split_first_chunk::<16>()?;
        Some(SocketAddr::from((Ipv6Addr::from(*ip), u16::from_be_bytes(port.try_into().ok()?))))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_follow_those_of_the_tracker() {
        let announce = Announce {
            hash: InfoHash(*b"\x00\xffabcdefghijklmnop +"),
            peer_id: *b"-qB4390-ABCDEFGHIJKL",
            key: -5,
            port: 7,
            uploaded: 1,
            downloaded: 2,
            left: 3,
            ipv4: Some(Ipv4Addr::new(1, 2, 3, 4)),
            ipv6: None,
        };
        let url = announce_url("http://host/ann?pk=a%20b", &announce).unwrap();
        assert_eq!(
            url.as_str(),
            "http://host/ann?pk=a%20b&compact=1&downloaded=2&info_hash=%00%FFabcdefghijklmnop%20%2B&key=-5&left=3\
             &peer_id=-qB4390-ABCDEFGHIJKL&port=7&supportcrypto=1&uploaded=1&ip=1.2.3.4&ipv4=1.2.3.4"
        );
        assert!(announce_url("http://host/ann", &announce).unwrap().as_str().contains("/ann?compact=1"));
        assert!(announce_url("not a url", &announce).is_err());
    }

    /// Plays a tracker that loses the first packet.
    async fn udp_tracker(socket: UdpSocket, peers: &[u8], reason: Option<&str>) -> (Vec<u8>, SocketAddr) {
        let mut packet = [0; 500];
        socket.recv_from(&mut packet).await.unwrap();
        let (length, from) = socket.recv_from(&mut packet).await.unwrap();
        assert_eq!((length, &packet[..12]), (16, &b"\0\0\x04\x17\x27\x10\x19\x80\0\0\0\0"[..]));
        // an answer to somebody else comes first
        socket.send_to(b"\0\0\0\0none12345678", from).await.unwrap();
        socket.send_to(&[&[0; 4], &packet[12..16], b"connect!"].concat(), from).await.unwrap();
        let (length, from) = socket.recv_from(&mut packet).await.unwrap();
        assert_eq!(&packet[..12], b"connect!\0\0\0\x01");
        let answer = match reason {
            Some(reason) => [&[0, 0, 0, 3], &packet[12..16], reason.as_bytes()].concat(),
            None => [&[0, 0, 0, 1], &packet[12..16], &[0, 0, 3, 0x84, 0, 0, 0, 1, 0, 0, 0, 2], peers].concat(),
        };
        socket.send_to(&answer, from).await.unwrap();
        (packet[16..length].to_vec(), from)
    }

    #[tokio::test]
    async fn udp_trackers_are_asked_over_both_versions_of_ip() {
        let announce = Announce {
            hash: InfoHash([1; 20]),
            peer_id: [2; 20],
            key: 3,
            port: 4,
            uploaded: 5,
            downloaded: 6,
            left: 7,
            ipv4: Some(Ipv4Addr::new(9, 8, 7, 6)),
            ipv6: Some(Ipv6Addr::LOCALHOST),
        };
        let v6_peer = [&[0x20, 1][..], &[0; 13], &[1, 0, 9]].concat();
        let v4 = (IpAddr::from(Ipv4Addr::LOCALHOST), &[1, 2, 3, 4, 0, 5][..], "1.2.3.4:5", [9, 8, 7, 6]);
        let v6 = (IpAddr::from(Ipv6Addr::LOCALHOST), &v6_peer[..], "[2001::1]:9", [0; 4]);
        let check = async |(ip, compact, peer, own_ip): (IpAddr, &[u8], &str, [u8; 4])| {
            let socket = UdpSocket::bind((ip, 0)).await.unwrap();
            let url = format!("udp://{}/announce?pk=1", socket.local_addr().unwrap());
            let (answer, (sent, from)) =
                tokio::join!(announce_udp(&url, ip.is_ipv6(), &announce, |_| true), udp_tracker(socket, compact, None));
            assert_eq!(answer.unwrap(), Answer { interval: Duration::from_secs(900), peers: vec![peer.parse().unwrap()] });
            assert_eq!(from.ip(), ip);
            assert_eq!(sent[..40], [[1; 20], [2; 20]].concat());
            assert_eq!(sent[40..64], [0, 0, 0, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 5]);
            assert_eq!((&sent[64..68], &sent[68..72]), (&[0; 4][..], &own_ip[..]));
            assert_eq!(sent[72..82], [0, 0, 0, 3, 0, 0, 0, 200, 0, 4]);
            assert_eq!(sent[82..], *b"\x02\x0e/announce?pk=1");
        };
        let refuse = async {
            let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let url = format!("udp://{}", socket.local_addr().unwrap());
            let (answer, _) = tokio::join!(announce_udp(&url, false, &announce, |_| true), udp_tracker(socket, &[], Some("go away")));
            assert!(matches!(answer, Err(TrackerError::Refused(reason)) if reason == "go away"));
            assert!(matches!(announce_udp(&url, true, &announce, |_| true).await, Err(TrackerError::NoAddress(6))));
            assert!(matches!(announce_udp(&url, false, &announce, |_| false).await, Err(TrackerError::NoAddress(4))));
        };
        tokio::join!(check(v4), check(v6), refuse);
    }

    #[test]
    fn both_forms_of_peer_lists_are_read() {
        let compact = b"d8:intervali900e5:peers12:\x01\x02\x03\x04\x00\x05\x06\x07\x08\x09\x01\x00\
            6:peers618:\x20\x01\x0d\xb8\0\0\0\0\0\0\0\0\0\0\0\x01\x00\x09e";
        let answer = parse_answer(compact).unwrap();
        assert_eq!(answer.interval, Duration::from_secs(900));
        let peers: Vec<_> = answer.peers.iter().map(SocketAddr::to_string).collect();
        assert_eq!(peers, ["1.2.3.4:5", "6.7.8.9:256", "[2001:db8::1]:9"]);
        let list = b"d5:peersld2:ip7:1.2.3.44:porti5eed2:ip4:host4:porti5eed2:ip7:1.2.3.44:porti99999eeee";
        assert_eq!(parse_answer(list).unwrap().peers, ["1.2.3.4:5".parse().unwrap()]);
        assert_eq!(parse_answer(b"d14:failure reason3:bade").unwrap_err().to_string(), "tracker gave failure reason: \"bad\"");
        assert!(parse_answer(b"<html>").is_err() && parse_answer(b"le").is_err());
    }
}
