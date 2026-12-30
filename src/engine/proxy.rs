//! The proxy for torrent traffic: `--proxyurl` and `--proxymode`.

use super::stream::{Route, Stream};
use crate::cli::ProxyMode;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use percent_encoding::percent_decode_str;
use reqwest::Url;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_socks::tcp::{Socks4Stream, Socks5Stream};

const MAX_ANSWER: usize = 8 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Http,
    Https,
    Socks4,
    Socks5,
}

#[derive(Clone, Debug)]
pub struct Proxy {
    kind: Kind,
    url: Url,
    pub mode: ProxyMode,
}

impl Proxy {
    pub fn parse(url: &str, mode: ProxyMode) -> Result<Self, String> {
        let url = Url::parse(url).map_err(|err| format!("invalid proxy URL: {err}"))?;
        let kind = match url.scheme() {
            "http" => Kind::Http,
            "https" => Kind::Https,
            "socks4" | "socks4a" => Kind::Socks4,
            "socks5" | "socks5h" => Kind::Socks5,
            other => {
                return Err(format!(
                    "unsupported proxy protocol: {other} (supported: http, https, socks4, socks4a, socks5, socks5h)"
                ));
            }
        };
        if url.host_str().is_none_or(str::is_empty) {
            return Err("invalid proxy URL: no host".to_owned());
        }
        Ok(Self { kind, url, mode })
    }

    /// What the log may show: without the password.
    pub fn name(&self) -> String {
        format!("{}://{}:{}", self.url.scheme(), self.url.host_str().unwrap_or_default(), self.port())
    }

    /// The proxy looks up the names of hosts, as local name servers may be blocked. The Go server
    /// makes no difference between `socks5` and `socks5h` either.
    pub fn for_http(&self) -> reqwest::Result<reqwest::Proxy> {
        let mut url = self.url.clone();
        if url.scheme() == "socks5" {
            let _ = url.set_scheme("socks5h");
        }
        reqwest::Proxy::all(url)
    }

    fn port(&self) -> u16 {
        self.url.port_or_known_default().unwrap_or(1080)
    }

    /// Connects to a peer through the proxy.
    pub async fn connect(&self, target: SocketAddr) -> io::Result<Stream> {
        let host = self.url.host_str().unwrap_or_default();
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let socket = TcpStream::connect(&*crate::dns::lookup(host, self.port()).await?).await?;
        let _ = socket.set_nodelay(true);
        let route = Route { local: socket.local_addr().ok(), is_utp: false };
        let decode = |text: &str| percent_decode_str(text).decode_utf8_lossy().into_owned();
        let user = decode(self.url.username());
        let password = decode(self.url.password().unwrap_or_default());
        let stream = match self.kind {
            Kind::Socks4 if user.is_empty() => Stream::new(Socks4Stream::connect_with_socket(socket, target).await.map_err(io::Error::other)?),
            Kind::Socks4 => {
                Stream::new(Socks4Stream::connect_with_userid_and_socket(socket, target, &user).await.map_err(io::Error::other)?)
            }
            Kind::Socks5 if user.is_empty() => Stream::new(Socks5Stream::connect_with_socket(socket, target).await.map_err(io::Error::other)?),
            Kind::Socks5 => Stream::new(
                Socks5Stream::connect_with_password_and_socket(socket, target, &user, &password).await.map_err(io::Error::other)?,
            ),
            Kind::Http => tunnel(Stream::new(socket), target, &user, &password).await?,
            Kind::Https => {
                let name = rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
                let connector = tokio_rustls::TlsConnector::from(Arc::new(crate::http_client::tls_config(true)));
                tunnel(Stream::new(connector.connect(name, socket).await?), target, &user, &password).await?
            }
        };
        Ok(stream.over(route))
    }
}

/// Asks an HTTP proxy for a tunnel.
async fn tunnel(mut stream: Stream, target: SocketAddr, user: &str, password: &str) -> io::Result<Stream> {
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if !user.is_empty() {
        request += &format!("Proxy-Authorization: Basic {}\r\n", BASE64.encode(format!("{user}:{password}")));
    }
    request += "\r\n";
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;
    // what follows the answer belongs to the peer, so it is read byte by byte
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() == MAX_ANSWER {
            return Err(io::Error::other("the answer of the proxy is too long"));
        }
        answer.push(stream.read_u8().await?);
    }
    let line = String::from_utf8_lossy(answer.split(|byte| *byte == b'\r').next().unwrap_or_default()).into_owned();
    if line.split(' ').nth(1).is_some_and(|status| status.len() == 3 && status.starts_with('2')) {
        Ok(stream)
    } else {
        Err(io::Error::other(format!("the proxy answered {line:?}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn urls_are_checked() {
        let proxy = Proxy::parse("socks5h://us%40er:pass@host", ProxyMode::Peers).unwrap();
        assert_eq!((proxy.kind, proxy.name()), (Kind::Socks5, "socks5h://host:1080".to_owned()));
        assert_eq!(Proxy::parse("http://host", ProxyMode::Full).unwrap().name(), "http://host:80");
        assert!(Proxy::parse("ftp://host", ProxyMode::Full).unwrap_err().contains("unsupported proxy protocol: ftp"));
        assert!(Proxy::parse("host:1080", ProxyMode::Full).is_err());
        assert!(Proxy::parse("", ProxyMode::Full).is_err());
    }

    #[test]
    fn names_of_trackers_are_left_to_the_proxy() {
        for (url, scheme) in [("socks5://u:p@host:1", "socks5h"), ("socks5h://host", "socks5h"), ("socks4://host", "socks4"), ("http://host", "http")] {
            let proxy = Proxy::parse(url, ProxyMode::Tracker).unwrap().for_http().unwrap();
            assert!(format!("{proxy:?}").contains(&format!("scheme: {scheme:?}")), "{proxy:?}");
        }
    }

    /// Plays a proxy: checks what it is sent and answers, step by step.
    async fn through(scheme: &str, steps: Vec<(Vec<u8>, &'static [u8])>) -> io::Result<String> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("{scheme}://user:p%3Ass@{}", listener.local_addr()?);
        let proxy = Proxy::parse(&url, ProxyMode::Peers).unwrap();
        let serve = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            for (expected, answer) in steps {
                let mut request = vec![0; expected.len()];
                socket.read_exact(&mut request).await.unwrap();
                assert_eq!(String::from_utf8_lossy(&request), String::from_utf8_lossy(&expected));
                socket.write_all(answer).await.unwrap();
            }
        };
        let connect = async {
            let mut text = String::new();
            proxy.connect("1.2.3.4:5".parse().unwrap()).await?.read_to_string(&mut text).await?;
            Ok(text)
        };
        tokio::join!(connect, serve).0
    }

    #[tokio::test]
    async fn tunnels_reach_the_peer() {
        let request = "CONNECT 1.2.3.4:5 HTTP/1.1\r\nHost: 1.2.3.4:5\r\nProxy-Authorization: Basic dXNlcjpwOnNz\r\n\r\n";
        let accepted = b"HTTP/1.1 200 OK\r\nX: y\r\n\r\npeer";
        assert_eq!(through("http", vec![(request.into(), accepted)]).await.unwrap(), "peer");
        let refused = through("http", vec![(request.into(), b"HTTP/1.1 403 Forbidden\r\n\r\n")]).await.unwrap_err();
        assert!(refused.to_string().contains("403"), "{refused}");
        let socks5 = vec![
            (b"\x05\x02\x00\x02".to_vec(), &b"\x05\x02"[..]),
            (b"\x01\x04user\x04p:ss".to_vec(), b"\x01\x00"),
            (b"\x05\x01\x00\x01\x01\x02\x03\x04\x00\x05".to_vec(), b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00peer"),
        ];
        assert_eq!(through("socks5", socks5).await.unwrap(), "peer");
        let socks4 = vec![(b"\x04\x01\x00\x05\x01\x02\x03\x04user\x00".to_vec(), &b"\x00\x5a\x00\x00\x00\x00\x00\x00peer"[..])];
        assert_eq!(through("socks4", socks4).await.unwrap(), "peer");
    }
}
