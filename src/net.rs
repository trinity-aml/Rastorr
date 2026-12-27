//! Listening sockets and local addresses.

use socket2::{Domain, Protocol, SockAddr, SockRef, Socket, TcpKeepalive, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, ToSocketAddrs};
use std::time::Duration;

const BACKLOG: i32 = 4096;
const KEEPALIVE: Duration = Duration::from_secs(15);

/// The addresses to bind for `--ip`: no duplicates, and just one wildcard if any is given.
fn bind_addresses(hosts: &[String], port: u16) -> io::Result<Vec<SocketAddr>> {
    let mut addresses = Vec::new();
    for host in hosts {
        let host = host.trim().trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return Ok(vec![wildcard(port)]);
        }
        let resolved: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
        // like Go, prefer IPv4 when a name has both
        let address = resolved.iter().find(|addr| addr.is_ipv4()).or(resolved.first());
        let address = *address.ok_or_else(|| io::Error::other(format!("{host}: no address found")))?;
        if address.ip().is_unspecified() {
            return Ok(vec![wildcard(port)]);
        }
        if !addresses.contains(&address) {
            addresses.push(address);
        }
    }
    if addresses.is_empty() {
        addresses.push(wildcard(port));
    }
    Ok(addresses)
}

fn wildcard(port: u16) -> SocketAddr {
    (Ipv6Addr::UNSPECIFIED, port).into()
}

/// Binds a port on all `hosts`, or on every interface if there are none.
pub fn listen(hosts: &[String], port: u16) -> io::Result<Vec<TcpListener>> {
    let with_address = |address: SocketAddr| {
        move |err: io::Error| io::Error::new(err.kind(), format!("listen tcp {address}: {err}"))
    };
    let mut listeners = Vec::new();
    for address in bind_addresses(hosts, port)? {
        let listener = match bind(address) {
            // the system has no IPv6: every interface then means IPv4 only
            Err(err) if address == wildcard(port) && err.kind() != io::ErrorKind::AddrInUse => {
                let address = (Ipv4Addr::UNSPECIFIED, port).into();
                bind(address).map_err(with_address(address))
            }
            other => other.map_err(with_address(address)),
        };
        listeners.push(listener?);
    }
    Ok(listeners)
}

fn bind(address: SocketAddr) -> io::Result<TcpListener> {
    // The protocol is always plain TCP, never MPTCP: the Go server turns MPTCP off as well, as it
    // exposes the kernel to CVE-2026-98432.
    let socket = Socket::new(Domain::for_address(address), Type::STREAM, Some(Protocol::TCP))?;
    if address.is_ipv6() {
        // `::` also accepts IPv4 clients, `::1` and the like are IPv6 anyway
        socket.set_only_v6(!address.ip().is_unspecified())?;
    }
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.bind(&SockAddr::from(address))?;
    socket.listen(BACKLOG)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// Every connection counts as an open file, and some systems allow only 256 of them unless a program
/// asks for more. Go does this by itself.
pub fn allow_many_sockets() {
    #[cfg(unix)]
    if let Err(err) = raise_file_limit() {
        tracing::warn!("Cannot raise the limit of open files: {err}");
    }
}

#[cfg(unix)]
fn raise_file_limit() -> io::Result<()> {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `limit` is valid, and the call only writes to it
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // programs that this one starts get the same limit, and some close every file up to it
    #[cfg_attr(not(target_vendor = "apple"), expect(unused_mut))]
    let mut wanted = limit.rlim_max.min(1 << 20);
    // it may say that there is no limit, but does not accept that
    #[cfg(target_vendor = "apple")]
    {
        let (mut most, mut size) = (0 as libc::c_int, size_of::<libc::c_int>());
        // SAFETY: the name ends with a zero, and `most` has room for `size` bytes
        let result = unsafe {
            libc::sysctlbyname(c"kern.maxfilesperproc".as_ptr(), (&raw mut most).cast(), &raw mut size, std::ptr::null_mut(), 0)
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        wanted = wanted.min(most.try_into().unwrap_or_default());
    }
    if wanted <= limit.rlim_cur {
        return Ok(());
    }
    limit.rlim_cur = wanted;
    // SAFETY: the call only reads `limit`
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Names of the interfaces with an IPv4 address that other computers can use.
pub fn ipv4_interfaces() -> Vec<String> {
    let mut names = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        if interface.ip().is_ipv4() && is_public(interface.ip()) && !names.contains(&interface.name) {
            names.push(interface.name);
        }
    }
    names
}

/// Socket options of an accepted connection: no delay for small writes, and keepalive probes, so
/// a player that disappeared does not hold its stream forever.
pub fn tune(stream: &tokio::net::TcpStream) {
    let socket = SockRef::from(stream);
    let _ = socket.set_tcp_nodelay(true);
    let _ = socket.set_tcp_keepalive(&TcpKeepalive::new().with_time(KEEPALIVE).with_interval(KEEPALIVE));
}

/// Addresses of this host other than loopback and link-local ones, sorted as text.
pub fn local_ips() -> Vec<IpAddr> {
    let mut ips: Vec<IpAddr> = match if_addrs::get_if_addrs() {
        Ok(interfaces) => interfaces.iter().map(|interface| interface.ip()).collect(),
        Err(err) => {
            tracing::warn!("Error get local IPs: {err}");
            Vec::new()
        }
    };
    ips.retain(|ip| is_public(*ip));
    ips.sort_by_cached_key(IpAddr::to_string);
    ips.dedup();
    ips
}

/// Addresses the self-signed certificate must cover: those given by `--ip`, or all local ones if
/// the server listens everywhere.
pub fn cert_ips(hosts: &[String]) -> Vec<IpAddr> {
    let given: Option<Vec<IpAddr>> =
        hosts.iter().map(|host| host.parse().ok().filter(|ip: &IpAddr| !ip.is_unspecified())).collect();
    given.filter(|ips| !ips.is_empty()).unwrap_or_else(local_ips)
}

/// Whether other computers can use the address.
pub fn is_public(ip: IpAddr) -> bool {
    !ip.is_loopback() && !is_link_local(ip)
}

#[cfg(target_os = "linux")]
pub fn has_multicast(interface: &str) -> bool {
    const IFF_MULTICAST: u32 = 0x1000;
    let flags = std::fs::read_to_string(format!("/sys/class/net/{interface}/flags")).ok();
    let flags = flags.and_then(|flags| u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).ok());
    flags.is_none_or(|flags| flags & IFF_MULTICAST != 0)
}

/// Joining the group fails if it has not.
#[cfg(not(target_os = "linux"))]
pub fn has_multicast(_: &str) -> bool {
    true
}

pub fn is_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unicast_link_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn as_many_files_as_possible_may_be_open() {
        let limit = || {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            // SAFETY: `limit` is valid
            assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) }, 0);
            limit
        };
        // enough for the tests that run at the same time
        let low = libc::rlimit { rlim_cur: 10_000.min(limit().rlim_max - 1), ..limit() };
        // SAFETY: as above
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const low) }, 0);
        raise_file_limit().unwrap();
        assert!(limit().rlim_cur > low.rlim_cur, "{}", limit().rlim_cur);
        assert_eq!(limit().rlim_max, low.rlim_max);
    }

    fn hosts(list: &[&str]) -> Vec<String> {
        list.iter().map(|host| (*host).to_owned()).collect()
    }

    #[test]
    fn hosts_are_normalised() {
        let addresses = |list: &[&str]| bind_addresses(&hosts(list), 80).unwrap();
        assert_eq!(addresses(&[]), [wildcard(80)]);
        assert_eq!(addresses(&["127.0.0.1", "0.0.0.0"]), [wildcard(80)]);
        assert_eq!(addresses(&["127.0.0.1", "127.0.0.1", "[::1]"]), ["127.0.0.1:80".parse().unwrap(), "[::1]:80".parse().unwrap()]);
        assert!(bind_addresses(&hosts(&["not a host"]), 80).is_err());
    }

    #[test]
    fn wildcard_accepts_ipv4_and_a_taken_port_is_reported() {
        let listeners = listen(&[], 0).unwrap();
        let port = listeners[0].local_addr().unwrap().port();
        std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let err = listen(&[], port).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
        assert!(err.to_string().contains(&port.to_string()), "{err}");
    }

    #[test]
    fn local_addresses_are_told_apart() {
        let public = ["192.168.1.2", "2a00::1", "169.254.1.1", "fe80::1", "127.0.0.1", "::1"].map(|ip| is_public(ip.parse().unwrap()));
        assert_eq!(public, [true, true, false, false, false, false]);
    }

    /// See the note in `bind`. `SO_PROTOCOL` tells what the kernel really made.
    #[cfg(target_os = "linux")]
    #[test]
    fn listeners_do_not_use_mptcp() {
        for list in [&[][..], &["127.0.0.1"]] {
            for listener in listen(&hosts(list), 0).unwrap() {
                assert_eq!(SockRef::from(&listener).protocol().unwrap(), Some(Protocol::TCP));
            }
        }
    }
}
