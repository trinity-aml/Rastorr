//! `getifaddrs` for Android 5 and 6, whose C library does not have it. The crates that look for the
//! addresses of this computer need it, and without it the program would not even start there.
//!
//! Newer versions of Android use their own.

use libc::{c_char, c_int, c_void, ifaddrs, sockaddr, sockaddr_in, sockaddr_in6, sockaddr_storage};
use std::collections::HashMap;
use std::ffi::CString;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr::null_mut;
use std::sync::OnceLock;

type Get = unsafe extern "C" fn(*mut *mut ifaddrs) -> c_int;
type Free = unsafe extern "C" fn(*mut ifaddrs);

/// The functions of the system, if it has them.
fn of_system() -> Option<(Get, Free)> {
    static FOUND: OnceLock<Option<(Get, Free)>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        // SAFETY: both functions have had these types since they exist
        unsafe {
            let library = libc::dlopen(c"libc.so".as_ptr(), libc::RTLD_NOW);
            if library.is_null() {
                return None;
            }
            let (get, free) = (libc::dlsym(library, c"getifaddrs".as_ptr()), libc::dlsym(library, c"freeifaddrs".as_ptr()));
            (!get.is_null() && !free.is_null()).then(|| (std::mem::transmute::<*mut c_void, Get>(get), std::mem::transmute::<*mut c_void, Free>(free)))
        }
    })
}

/// # Safety
/// As `getifaddrs` of the C library: `list` can be written to.
#[cfg_attr(target_os = "android", unsafe(no_mangle))]
unsafe extern "C" fn getifaddrs(list: *mut *mut ifaddrs) -> c_int {
    if let Some((get, _)) = of_system() {
        return unsafe { get(list) };
    }
    match addresses() {
        Ok(found) => {
            unsafe { *list = link(found) };
            0
        }
        Err(error) => {
            // SAFETY: the place of `errno` is always valid
            #[cfg(target_os = "android")]
            unsafe {
                *libc::__errno() = error.raw_os_error().unwrap_or(libc::EIO);
            }
            let _ = error;
            -1
        }
    }
}

/// # Safety
/// As `freeifaddrs` of the C library: `list` comes from `getifaddrs`.
#[cfg_attr(target_os = "android", unsafe(no_mangle))]
unsafe extern "C" fn freeifaddrs(list: *mut ifaddrs) {
    match of_system() {
        Some((_, free)) => unsafe { free(list) },
        None => unsafe { unlink(list) },
    }
}

/// An address of a network interface.
#[derive(Debug)]
struct Address {
    interface: String,
    index: u32,
    flags: u32,
    ip: IpAddr,
    prefix: u8,
    broadcast: Option<Ipv4Addr>,
}

/// An element of the list. `entry` comes first, so its address is that of the whole.
#[repr(C)]
struct Link {
    entry: ifaddrs,
    name: CString,
    address: sockaddr_storage,
    netmask: sockaddr_storage,
    broadcast: sockaddr_storage,
}

fn link(found: Vec<Address>) -> *mut ifaddrs {
    let mut next = null_mut();
    for address in found.into_iter().rev() {
        let netmask = match address.ip {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::from(u32::MAX.checked_shl(32 - u32::from(address.prefix.min(32))).unwrap_or(0))),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::from(u128::MAX.checked_shl(128 - u32::from(address.prefix.min(128))).unwrap_or(0))),
        };
        let link = Box::leak(Box::new(Link {
            // SAFETY: these are plain numbers and pointers that may be null
            entry: unsafe { std::mem::zeroed() },
            name: CString::new(address.interface).unwrap_or_default(),
            address: socket_address(address.ip, address.index),
            netmask: socket_address(netmask, 0),
            broadcast: socket_address(IpAddr::V4(address.broadcast.unwrap_or(Ipv4Addr::UNSPECIFIED)), 0),
        }));
        link.entry.ifa_next = next;
        link.entry.ifa_name = link.name.as_ptr().cast::<c_char>().cast_mut();
        link.entry.ifa_flags = address.flags;
        link.entry.ifa_addr = (&raw mut link.address).cast::<sockaddr>();
        link.entry.ifa_netmask = (&raw mut link.netmask).cast::<sockaddr>();
        if address.broadcast.is_some() {
            link.entry.ifa_ifu = (&raw mut link.broadcast).cast::<sockaddr>();
        }
        next = std::ptr::from_mut(link).cast::<ifaddrs>();
    }
    next
}

/// # Safety
/// `list` comes from [`link`] and is not used any more.
unsafe fn unlink(mut list: *mut ifaddrs) {
    while !list.is_null() {
        let link = unsafe { Box::from_raw(list.cast::<Link>()) };
        list = link.entry.ifa_next;
    }
}

fn socket_address(ip: IpAddr, interface: u32) -> sockaddr_storage {
    // SAFETY: all of these are plain numbers, and the storage has room for every kind of address
    unsafe {
        let mut storage: sockaddr_storage = std::mem::zeroed();
        match ip {
            IpAddr::V4(ip) => {
                let address = &mut *(&raw mut storage).cast::<sockaddr_in>();
                address.sin_family = libc::AF_INET as _;
                address.sin_addr.s_addr = u32::from_ne_bytes(ip.octets());
            }
            IpAddr::V6(ip) => {
                let address = &mut *(&raw mut storage).cast::<sockaddr_in6>();
                address.sin6_family = libc::AF_INET6 as _;
                address.sin6_addr.s6_addr = ip.octets();
                address.sin6_scope_id = if ip.is_unicast_link_local() { interface } else { 0 };
            }
        }
        storage
    }
}

/// Asks the kernel for the interfaces and their addresses.
fn addresses() -> io::Result<Vec<Address>> {
    let mut interfaces = HashMap::new();
    for message in ask(libc::RTM_GETLINK)? {
        // struct ifinfomsg
        if let (Some(index), Some(flags), Some(attributes)) = (number(&message, 4), number(&message, 8), message.get(16..)) {
            let name = attribute(attributes, libc::IFLA_IFNAME).unwrap_or_default();
            let name = String::from_utf8_lossy(name).trim_end_matches('\0').to_owned();
            interfaces.insert(index, (name, flags));
        }
    }
    let mut found = Vec::new();
    for message in ask(libc::RTM_GETADDR)? {
        // struct ifaddrmsg
        let (Some(&prefix), Some(index), Some(attributes)) = (message.get(1), number(&message, 4), message.get(8..)) else { continue };
        let Some((interface, flags)) = interfaces.get(&index) else { continue };
        // for a connection to one other computer the first is the address here, the second that of the other
        let Some(ip) = [libc::IFA_LOCAL, libc::IFA_ADDRESS].iter().find_map(|kind| ip(attribute(attributes, *kind)?)) else { continue };
        let broadcast = match attribute(attributes, libc::IFA_BROADCAST).and_then(self::ip) {
            Some(IpAddr::V4(ip)) => Some(ip),
            _ => None,
        };
        found.push(Address { interface: interface.clone(), index, flags: *flags, ip, prefix, broadcast });
    }
    Ok(found)
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn ip(bytes: &[u8]) -> Option<IpAddr> {
    <[u8; 4]>::try_from(bytes).map(IpAddr::from).or_else(|_| <[u8; 16]>::try_from(bytes).map(IpAddr::from)).ok()
}

/// The value of an attribute in a row of them: length and kind in 16 bits each, then the value,
/// filled up to a multiple of 4 bytes.
fn attribute(mut row: &[u8], wanted: u16) -> Option<&[u8]> {
    loop {
        let (length, kind) = (half(row, 0)?, half(row, 2)?);
        let value = row.get(4..usize::from(length))?;
        if kind == wanted {
            return Some(value);
        }
        row = row.get(usize::from(length).next_multiple_of(4)..)?;
    }
}

fn half(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// Sends a request for a whole table to the kernel. Returns the messages of the answer without
/// their headers.
fn ask(what: u16) -> io::Result<Vec<Vec<u8>>> {
    const HEADER: usize = 16; // struct nlmsghdr
    let check = |result: isize| if result < 0 { Err(io::Error::last_os_error()) } else { Ok(result as usize) };
    // SAFETY: the descriptor is new and belongs to nobody else
    let socket = unsafe {
        let socket = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE);
        check(socket as isize)?;
        OwnedFd::from_raw_fd(socket)
    };
    // the header, then an empty struct ifinfomsg or ifaddrmsg, which starts with the kind of address: any
    let mut request = Vec::with_capacity(32);
    request.extend_from_slice(&32u32.to_ne_bytes());
    request.extend_from_slice(&what.to_ne_bytes());
    request.extend_from_slice(&((libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16).to_ne_bytes());
    request.resize(32, 0);
    // SAFETY: the pointer and the length belong to `request`
    check(unsafe { libc::send(socket.as_raw_fd(), request.as_ptr().cast(), request.len(), 0) } as isize)?;

    let mut messages = Vec::new();
    let mut buffer = vec![0u8; 64 << 10];
    loop {
        // SAFETY: the pointer and the length belong to `buffer`
        let length = check(unsafe { libc::recv(socket.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len(), 0) } as isize)?;
        let mut rest = &buffer[..length];
        while let (Some(size), Some(kind)) = (number(rest, 0), half(rest, 4)) {
            let size = size as usize;
            let Some(message) = rest.get(HEADER..size) else { break };
            match c_int::from(kind) {
                libc::NLMSG_DONE => return Ok(messages),
                libc::NLMSG_ERROR => {
                    let code = number(message, 0).map_or(libc::EIO, |code| -(code as i32));
                    return Err(io::Error::from_raw_os_error(code));
                }
                _ => messages.push(message.to_vec()),
            }
            rest = rest.get(size.next_multiple_of(4)..).unwrap_or_default();
        }
        if length == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::ffi::CStr;

    /// Reads a list as the crates do.
    unsafe fn read(mut list: *mut ifaddrs) -> BTreeSet<(String, IpAddr, IpAddr, u32, Option<IpAddr>)> {
        unsafe fn ip(address: *const sockaddr) -> Option<IpAddr> {
            unsafe {
                match c_int::from(address.as_ref()?.sa_family) {
                    libc::AF_INET => Some(IpAddr::from((*address.cast::<sockaddr_in>()).sin_addr.s_addr.to_ne_bytes())),
                    libc::AF_INET6 => Some(IpAddr::from((*address.cast::<sockaddr_in6>()).sin6_addr.s6_addr)),
                    _ => None,
                }
            }
        }
        let mut found = BTreeSet::new();
        while let Some(entry) = unsafe { list.as_ref() } {
            unsafe {
                if let (Some(address), Some(netmask)) = (ip(entry.ifa_addr), ip(entry.ifa_netmask)) {
                    let broadcast = if entry.ifa_flags & libc::IFF_BROADCAST as u32 != 0 { ip(entry.ifa_ifu) } else { None };
                    found.insert((CStr::from_ptr(entry.ifa_name).to_str().unwrap().to_owned(), address, netmask, entry.ifa_flags, broadcast.filter(|_| address.is_ipv4())));
                }
            }
            list = entry.ifa_next;
        }
        found
    }

    #[test]
    fn the_addresses_are_those_the_system_finds() {
        unsafe {
            let ours = link(addresses().unwrap());
            let mut theirs = null_mut();
            assert_eq!(libc::getifaddrs(&mut theirs), 0);
            let (found, expected) = (read(ours), read(theirs));
            unlink(ours);
            libc::freeifaddrs(theirs);
            assert_eq!(found, expected);
            assert!(found.iter().any(|(_, ip, ..)| ip.is_loopback()), "{found:?}");
        }
    }

    #[test]
    fn broken_answers_of_the_kernel_are_no_problem() {
        assert_eq!(attribute(&[], 1), None);
        assert_eq!(attribute(&[0, 0, 0, 0, 0, 0, 0, 0], 1), None);
        let long = [200u16.to_ne_bytes(), 1u16.to_ne_bytes()].concat();
        assert_eq!(attribute(&long, 1), None);
    }
}
