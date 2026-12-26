//! Local peer discovery (BEP 14): finds peers in the home network.

use crate::config::InfoHash;
use crate::net::local_ips;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use tokio::net::UdpSocket;

const PORT: u16 = 6771;
const GROUP_V4: Ipv4Addr = Ipv4Addr::new(239, 192, 152, 143);
const GROUP_V6: Ipv6Addr = Ipv6Addr::new(0xff15, 0, 0, 0, 0, 0, 0xefc0, 0x988f);

/// The socket for one IP version.
pub struct Lpd {
    socket: UdpSocket,
    group: SocketAddr,
    /// Marks our own messages, which come back
    cookie: String,
}

impl Lpd {
    pub fn open(ipv6: bool) -> io::Result<Self> {
        let (group, any): (IpAddr, IpAddr) = match ipv6 {
            false => (GROUP_V4.into(), Ipv4Addr::UNSPECIFIED.into()),
            true => (GROUP_V6.into(), Ipv6Addr::UNSPECIFIED.into()),
        };
        let socket = Socket::new(Domain::for_address(SocketAddr::new(any, PORT)), Type::DGRAM, Some(Protocol::UDP))?;
        // other torrent clients on this host use the port as well
        socket.set_reuse_address(true)?;
        #[cfg(unix)]
        socket.set_reuse_port(true)?;
        if ipv6 {
            socket.set_only_v6(true)?;
        }
        socket.bind(&SockAddr::from(SocketAddr::new(any, PORT)))?;
        let joined = match ipv6 {
            true => socket.join_multicast_v6(&GROUP_V6, 0).is_ok(),
            false => {
                let interfaces = local_ips().into_iter().filter_map(|ip| match ip {
                    IpAddr::V4(ip) => Some(ip),
                    IpAddr::V6(_) => None,
                });
                // no short circuit: all of them are joined
                interfaces.filter(|ip| socket.join_multicast_v4(&GROUP_V4, ip).is_ok()).count() > 0
            }
        };
        if !joined {
            return Err(io::Error::other("no network interface for multicast"));
        }
        socket.set_nonblocking(true)?;
        let socket = UdpSocket::from_std(socket.into())?;
        Ok(Self { socket, group: SocketAddr::new(group, PORT), cookie: format!("{:08x}", rand::random::<u32>()) })
    }

    pub async fn announce(&self, hash: InfoHash, port: u16) {
        if let Err(err) = self.socket.send_to(self.message(hash, port).as_bytes(), self.group).await {
            tracing::debug!("LPD announce to {}: {err}", self.group);
        }
    }

    fn message(&self, hash: InfoHash, port: u16) -> String {
        format!(
            "BT-SEARCH * HTTP/1.1\r\nHost: {}\r\nPort: {port}\r\nInfohash: {hash}\r\ncookie: {}\r\n\r\n\r\n",
            self.group, self.cookie
        )
    }

    /// Waits for an announcement of another client.
    pub async fn receive(&self) -> io::Result<(SocketAddr, Vec<InfoHash>)> {
        let mut data = [0; 1500];
        loop {
            let (length, from) = self.socket.recv_from(&mut data).await?;
            if let Some((port, hashes)) = std::str::from_utf8(&data[..length]).ok().and_then(|text| parse(text, &self.cookie)) {
                return Ok((SocketAddr::new(from.ip(), port), hashes));
            }
        }
    }
}

fn parse(text: &str, own_cookie: &str) -> Option<(u16, Vec<InfoHash>)> {
    let mut lines = text.split("\r\n");
    lines.next().filter(|line| line.starts_with("BT-SEARCH"))?;
    let (mut port, mut hashes) = (0, Vec::new());
    for (name, value) in lines.filter_map(|line| line.split_once(':')) {
        let value = value.trim();
        match &*name.trim().to_ascii_lowercase() {
            "port" => port = value.parse().ok()?,
            "infohash" => hashes.extend(value.parse::<InfoHash>()),
            "cookie" if value == own_cookie => return None,
            _ => {}
        }
    }
    (port != 0 && !hashes.is_empty()).then_some((port, hashes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_read() {
        let hash = InfoHash([0xab; 20]);
        let text = format!("BT-SEARCH * HTTP/1.1\r\nHost: x\r\nPORT: 5\r\nInfohash: {hash}\r\nInfohash: zz\r\ncookie: me\r\n\r\n\r\n");
        assert_eq!(parse(&text, "other"), Some((5, vec![hash])));
        assert_eq!(parse(&text, "me"), None);
        assert_eq!(parse("GET / HTTP/1.1\r\nPort: 5\r\n\r\n", ""), None);
        assert_eq!(parse("BT-SEARCH * HTTP/1.1\r\nPort: 5\r\n\r\n", ""), None);
    }
}
