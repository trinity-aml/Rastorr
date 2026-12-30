//! Looks up the addresses of names.
//!
//! Some providers send wrong addresses, and the programs for Linux find no name server on Android, which has no
//! `/etc/resolv.conf`. So the server checks at the start whether the system finds a well-known name. If not, all
//! names are looked up at a public name server. The Go server does the same.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket, lookup_host};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

const CHECKED_NAME: &str = "themoviedb.org";
/// Quad9, Google, Cloudflare, OpenDNS and Verisign
const PUBLIC_SERVERS: [Ipv4Addr; 5] = [
    Ipv4Addr::new(9, 9, 9, 9),
    Ipv4Addr::new(8, 8, 8, 8),
    Ipv4Addr::new(1, 1, 1, 1),
    Ipv4Addr::new(208, 67, 222, 222),
    Ipv4Addr::new(64, 6, 64, 6),
];
const TIMEOUT: Duration = Duration::from_secs(5);
const RESEND_INTERVAL: Duration = Duration::from_millis(1500);
/// The network may not be up yet when the server starts with the system
const RETRY_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// Lookups wait until it is known who to ask
    Checking,
    System,
    Server(SocketAddr),
}

static WAY: LazyLock<watch::Sender<Way>> = LazyLock::new(|| watch::Sender::new(Way::System));

/// Finds out in the background who to ask for names. Without it that is the system.
pub fn start(stop: CancellationToken) {
    WAY.send_replace(Way::Checking);
    tokio::spawn(async move {
        let servers = PUBLIC_SERVERS.map(|ip| SocketAddr::from((ip, 53)));
        let way = stop.run_until_cancelled(choose(&servers)).await;
        WAY.send_replace(way.unwrap_or(Way::System));
    });
}

async fn choose(servers: &[SocketAddr]) -> Way {
    let mut is_first = true;
    loop {
        match check_system().await {
            Ok(()) => {
                tracing::info!("System DNS check passed");
                return Way::System;
            }
            Err(err) if is_first => tracing::warn!("System DNS check failed: {err}"),
            Err(_) => {}
        }
        if let Some(server) = first_to_answer(servers).await {
            tracing::info!("Using DNS server: {server}");
            return Way::Server(server);
        }
        if is_first {
            tracing::warn!("No DNS server from the list answered, keeping system resolver");
        }
        is_first = false;
        WAY.send_replace(Way::System);
        sleep(RETRY_INTERVAL).await;
    }
}

async fn check_system() -> io::Result<()> {
    // the C library would wait for an answer of this computer
    if cfg!(target_os = "linux") && !Path::new("/etc/resolv.conf").exists() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "there is no /etc/resolv.conf"));
    }
    let found = timeout(TIMEOUT, lookup_host((CHECKED_NAME, 0))).await.map_err(|_| timed_out())??;
    check(&found.map(|address| address.ip()).collect::<Vec<_>>())
}

/// Whether these can be the addresses of a public site.
fn check(ips: &[IpAddr]) -> io::Result<()> {
    let is_wrong = |ip: &IpAddr| match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() || ip.octets()[..2] == [192, 168],
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unspecified(),
    };
    match ips.iter().find(|ip| is_wrong(ip)) {
        Some(ip) => Err(io::Error::other(format!("{CHECKED_NAME} is said to have the address {ip}"))),
        None if ips.is_empty() => Err(io::ErrorKind::NotFound.into()),
        None => Ok(()),
    }
}

async fn first_to_answer(servers: &[SocketAddr]) -> Option<SocketAddr> {
    let ask = |server| async move { ask(server, CHECKED_NAME).await.and_then(|ips| check(&ips)).is_ok().then_some(server) };
    let mut asked: JoinSet<_> = servers.iter().copied().map(ask).collect();
    while let Some(answer) = asked.join_next().await {
        if let Ok(Some(server)) = answer {
            return Some(server);
        }
    }
    None
}

/// Waits until it is known who to ask. For work at the start that has little time for each lookup.
pub async fn ready() {
    chosen().await;
}

async fn chosen() -> Way {
    WAY.subscribe().wait_for(|way| *way != Way::Checking).await.map_or(Way::System, |way| *way)
}

/// Finds the addresses of a host.
pub async fn lookup(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    look_up_at(chosen().await, host, port).await
}

async fn look_up_at(way: Way, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    if let Way::Server(server) = way
        && !is_local(host)
    {
        let ips = match in_hosts_file(host) {
            ips if !ips.is_empty() => Ok(ips),
            _ => ask(server, host).await,
        };
        match ips {
            // this computer may be in another network now
            Err(err) if err.kind() == io::ErrorKind::TimedOut => {}
            ips => return Ok(ips?.into_iter().map(|ip| SocketAddr::new(ip, port)).collect()),
        }
    }
    Ok(lookup_host((host, port)).await?.collect())
}

/// The same for a text like `example.com:6881`.
pub async fn lookup_with_port(address: &str) -> io::Result<Vec<SocketAddr>> {
    if let Ok(address) = address.parse() {
        return Ok(vec![address]);
    }
    let (host, port) = address.rsplit_once(':').ok_or(io::ErrorKind::InvalidInput)?;
    lookup(host, port.parse().map_err(|_| io::ErrorKind::InvalidInput)?).await
}

/// Whether public name servers cannot know this name. They need not hear of it either.
fn is_local(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let zones = [".local", ".localhost", ".localdomain", ".lan", ".home", ".internal", ".home.arpa"];
    !host.contains('.') || host.parse::<IpAddr>().is_ok() || zones.iter().any(|zone| host.ends_with(zone))
}

fn in_hosts_file(host: &str) -> Vec<IpAddr> {
    let path = match std::env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => PathBuf::from(root).join("System32/drivers/etc/hosts"),
        _ => "/etc/hosts".into(),
    };
    std::fs::read(path).map(|text| find_in_hosts(&String::from_utf8_lossy(&text), host)).unwrap_or_default()
}

fn find_in_hosts(text: &str, host: &str) -> Vec<IpAddr> {
    let host = host.trim_end_matches('.');
    let lines = text.lines().map(|line| line.split('#').next().unwrap_or_default().split_whitespace());
    lines.filter_map(|mut words| Some((words.next()?.parse().ok()?, words)))
        .filter_map(|(ip, mut names)| names.any(|name| name.eq_ignore_ascii_case(host)).then_some(ip))
        .collect()
}

/// For reqwest.
pub struct Resolver;

impl reqwest::dns::Resolve for Resolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let found = lookup(name.as_str(), 0).await?;
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

impl Resolver {
    pub fn shared() -> Arc<Self> {
        Arc::new(Self)
    }
}

// ---- https://www.rfc-editor.org/rfc/rfc1035 ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    A = 1,
    Aaaa = 28,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// 0 if nothing went wrong
    pub error: u8,
    /// It does not fit into a datagram
    pub is_cut: bool,
    pub ips: Vec<IpAddr>,
}

const NO_SUCH_NAME: u8 = 3;

/// Asks a name server for all addresses of a name, IPv4 first.
async fn ask(server: SocketAddr, host: &str) -> io::Result<Vec<IpAddr>> {
    let both = async { tokio::join!(ask_for(server, host, Kind::A), ask_for(server, host, Kind::Aaaa)) };
    let (v4, v6) = timeout(TIMEOUT, both).await.map_err(|_| timed_out())?;
    let ips = match (v4, v6) {
        (Ok(v4), Ok(v6)) => [v4, v6].concat(),
        (Ok(ips), Err(_)) | (Err(_), Ok(ips)) if !ips.is_empty() => ips,
        (Err(err), _) | (_, Err(err)) => return Err(err),
    };
    if ips.is_empty() { Err(io::Error::new(io::ErrorKind::NotFound, format!("{host} has no address"))) } else { Ok(ips) }
}

async fn ask_for(server: SocketAddr, host: &str, kind: Kind) -> io::Result<Vec<IpAddr>> {
    let id = rand::random();
    let query = query(id, host, kind).ok_or(io::ErrorKind::InvalidInput)?;
    let mut answer = ask_over_udp(server, &query, id).await?;
    if answer.is_cut {
        answer = ask_over_tcp(server, &query, id).await?;
    }
    match answer.error {
        0 => Ok(answer.ips),
        NO_SUCH_NAME => Err(io::Error::new(io::ErrorKind::NotFound, format!("{host}: no such host"))),
        error => Err(io::Error::other(format!("{host}: the DNS server {server} answered with error {error}"))),
    }
}

async fn ask_over_udp(server: SocketAddr, query: &[u8], id: [u8; 2]) -> io::Result<Answer> {
    let any: SocketAddr = if server.is_ipv6() { ([0; 16], 0).into() } else { ([0; 4], 0).into() };
    let socket = UdpSocket::bind(any).await?;
    socket.connect(server).await?;
    let mut data = [0; 1500];
    loop {
        socket.send(query).await?;
        let answer = async {
            loop {
                let length = socket.recv(&mut data).await?;
                // others are not for this query
                if let Some(answer) = read_answer(&data[..length], id) {
                    return Ok(answer);
                }
            }
        };
        if let Ok(answer) = timeout(RESEND_INTERVAL, answer).await {
            return answer;
        }
    }
}

async fn ask_over_tcp(server: SocketAddr, query: &[u8], id: [u8; 2]) -> io::Result<Answer> {
    let mut stream = TcpStream::connect(server).await?;
    stream.write_all(&[&(query.len() as u16).to_be_bytes(), query].concat()).await?;
    let mut data = vec![0; stream.read_u16().await?.into()];
    stream.read_exact(&mut data).await?;
    read_answer(&data, id).ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// The message that asks for addresses, or nothing if the name cannot be one.
pub fn query(id: [u8; 2], host: &str, kind: Kind) -> Option<Vec<u8>> {
    // recursion desired, one question
    let mut query = [&id[..], &[1, 0, 0, 1, 0, 0, 0, 0, 0, 0]].concat();
    for label in host.trim_end_matches('.').split('.') {
        let length = u8::try_from(label.len()).ok().filter(|length| (1..64).contains(length))?;
        query.push(length);
        query.extend_from_slice(label.as_bytes());
    }
    query.extend_from_slice(&[0, 0, kind as u8, 0, 1]);
    (query.len() <= 12 + 255 + 4).then_some(query)
}

/// Reads the answer to the query with this ID.
pub fn read_answer(data: &[u8], id: [u8; 2]) -> Option<Answer> {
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

    if data.len() < 12 || data[..2] != id || data[2] & 0x80 == 0 {
        return None;
    }
    let mut answer = Answer { error: data[3] & 0x0f, is_cut: data[2] & 2 != 0, ips: Vec::new() };
    if answer.is_cut || answer.error != 0 {
        return Some(answer);
    }
    let mut at = 12;
    for _ in 0..number(data, 4)? {
        at = skip_name(data, at)? + 4;
    }
    for _ in 0..number(data, 6)? {
        at = skip_name(data, at)?;
        let (kind, length) = (number(data, at)?, number(data, at + 8)?);
        let value = data.get(at + 10..at + 10 + length)?;
        if kind == Kind::A as usize {
            answer.ips.extend(<[u8; 4]>::try_from(value).map(IpAddr::from));
        } else if kind == Kind::Aaaa as usize {
            answer.ips.extend(<[u8; 16]>::try_from(value).map(IpAddr::from));
        }
        at += 10 + length;
    }
    Some(answer)
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "no answer in time")
}

#[cfg(test)]
mod tests {
    use super::*;

    const V4: &[u8] = b"\xc0\x0c\0\x01\0\x01\0\0\0\0\0\x04\x08\x08\x04\x04";
    const ALIAS: &[u8] = b"\xc0\x0c\0\x05\0\x01\0\0\0\0\0\x02\xc0\x0c";

    fn answer_to(query: &[u8], records: &[&[u8]]) -> Vec<u8> {
        let mut answer = query.to_vec();
        answer[2] = 0x81;
        answer[7] = records.len() as u8;
        records.iter().for_each(|record| answer.extend_from_slice(record));
        answer
    }

    fn v6() -> Vec<u8> {
        [b"\xc0\x0c\0\x1c\0\x01\0\0\0\0\0\x10\x20\x01", &[0; 13][..], b"\x01"].concat()
    }

    #[test]
    fn answers_of_name_servers_are_read() {
        let query = query([7, 8], "myip.opendns.com", Kind::A).unwrap();
        assert_eq!(query, b"\x07\x08\x01\0\0\x01\0\0\0\0\0\0\x04myip\x07opendns\x03com\0\0\x01\0\x01");
        let ips = |data: &[u8], id| read_answer(data, id).map(|answer| answer.ips);
        let full = answer_to(&query, &[ALIAS, V4, &v6()]);
        assert_eq!(ips(&full, [7, 8]), Some(vec![[8, 8, 4, 4].into(), "2001::1".parse().unwrap()]));
        assert_eq!(ips(&answer_to(&query, &[]), [7, 8]), Some(vec![]));

        // the wrong ID, a question and damaged ones
        assert_eq!(read_answer(&full, [7, 9]), None);
        assert_eq!(read_answer(&query, [7, 8]), None);
        (0..full.len()).for_each(|length| assert_eq!(read_answer(&full[..length], [7, 8]), None));

        let mut unknown = answer_to(&query, &[]);
        unknown[3] = NO_SUCH_NAME;
        assert_eq!(read_answer(&unknown, [7, 8]).unwrap().error, NO_SUCH_NAME);
        let mut cut = full[..40].to_vec();
        cut[2] |= 2;
        assert!(read_answer(&cut, [7, 8]).unwrap().is_cut);
    }

    #[test]
    fn names_that_cannot_be_are_not_asked_for() {
        for host in ["", "a..b", &"a".repeat(64), &"abc.".repeat(64)] {
            assert_eq!(query([0; 2], host, Kind::A), None, "{host}");
        }
        assert_eq!(query([0; 2], "a.b.", Kind::A), query([0; 2], "a.b", Kind::A));
    }

    #[test]
    fn wrong_addresses_of_the_checked_name_are_noticed() {
        let check = |ips: &[&str]| check(&ips.iter().map(|ip| ip.parse().unwrap()).collect::<Vec<_>>()).is_ok();
        assert!(check(&["3.165.1.1", "2600:9000::1"]));
        // some networks give out such addresses and send the connections through a tunnel
        assert!(check(&["10.1.2.3"]) && check(&["198.18.0.5"]));
        assert!(!check(&[]));
        for ip in ["127.0.0.1", "0.0.0.0", "192.168.1.1", "169.254.1.1", "::1", "::", "::ffff:127.0.0.1"] {
            assert!(!check(&["3.165.1.1", ip]), "{ip}");
        }
    }

    #[test]
    fn local_names_are_left_to_the_system() {
        for host in ["localhost", "nas", "NAS.local", "jackett.lan.", "192.168.1.5", "::1", "tv.home.arpa"] {
            assert!(is_local(host), "{host}");
        }
        for host in ["themoviedb.org", "local.example.com", "example.com."] {
            assert!(!is_local(host), "{host}");
        }
        let hosts = "127.0.0.1 localhost\n# 9.9.9.9 a.example\n1.2.3.4\tb.example A.example # note\n::5 a.example\nbad a.example";
        assert_eq!(find_in_hosts(hosts, "a.example"), ["1.2.3.4".parse::<IpAddr>().unwrap(), "::5".parse().unwrap()]);
        assert_eq!(find_in_hosts(hosts, "note"), Vec::<IpAddr>::new());
    }

    /// A name server that has both addresses for every name, but no `unknown.example`. The first datagram gets
    /// lost, and long answers are given only over TCP.
    async fn name_server(is_long: bool) -> SocketAddr {
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let udp = UdpSocket::bind(address).await.unwrap();
        fn answer(query: &[u8]) -> Vec<u8> {
            let is_v4 = query[query.len() - 3] == Kind::A as u8;
            let mut answer = if is_v4 { answer_to(query, &[ALIAS, V4]) } else { answer_to(query, &[&v6()]) };
            if query[12..].starts_with(b"\x07unknown") {
                answer[3] = NO_SUCH_NAME;
            }
            answer
        }
        tokio::spawn(async move {
            let mut data = [0; 512];
            let mut is_first = true;
            loop {
                let (length, from) = udp.recv_from(&mut data).await.unwrap();
                if std::mem::take(&mut is_first) {
                    continue;
                }
                let mut answer = answer(&data[..length]);
                answer[2] |= if is_long { 2 } else { 0 };
                udp.send_to(b"something else", from).await.unwrap();
                udp.send_to(&answer, from).await.unwrap();
            }
        });
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = tcp.accept().await.unwrap();
                let mut query = vec![0; stream.read_u16().await.unwrap().into()];
                stream.read_exact(&mut query).await.unwrap();
                let answer = answer(&query);
                stream.write_u16(answer.len() as u16).await.unwrap();
                stream.write_all(&answer).await.unwrap();
            }
        });
        address
    }

    #[tokio::test]
    async fn another_name_server_is_asked() {
        // nobody answers at the first one
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (short, long) = (name_server(false).await, name_server(true).await);
        assert_eq!(first_to_answer(&[silent.local_addr().unwrap(), short]).await, Some(short));
        for server in [short, long] {
            let found = look_up_at(Way::Server(server), "some.example", 80).await.unwrap();
            assert_eq!(found, ["8.8.4.4:80".parse().unwrap(), "[2001::1]:80".parse().unwrap()]);
            let err = look_up_at(Way::Server(server), "unknown.example", 80).await.unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
            let local = look_up_at(Way::Server(server), "127.0.0.1", 80).await.unwrap();
            assert_eq!(local, ["127.0.0.1:80".parse().unwrap()]);
        }
    }

    #[tokio::test]
    async fn addresses_with_ports_are_read() {
        assert_eq!(lookup_with_port("[::1]:5").await.unwrap(), ["[::1]:5".parse().unwrap()]);
        assert_eq!(lookup_with_port("127.0.0.1:5").await.unwrap(), ["127.0.0.1:5".parse().unwrap()]);
        assert!(lookup_with_port("example.com").await.is_err());
    }
}
