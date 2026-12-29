//! Announces the server on the local network (mDNS, or Bonjour), so that clients find it without
//! knowing its address.

use crate::app::App;
use crate::net::{has_multicast, is_public};
use if_addrs::Interface;
use mdns_sd::{DaemonEvent, IfKind, IfPredicate, ServiceDaemon, ServiceInfo};
use std::time::Duration;
use tokio::sync::Mutex;

/// Clients look for this one, so it has the name of the original
const TORRSERVER: &str = "_torrserver._tcp.local.";
const HTTP: &str = "_http._tcp.local.";
const HTTPS: &str = "_https._tcp.local.";

const DEFAULT_NAME: &str = crate::NAME;
const DEFAULT_HOST: &str = "rastorr";
/// Longest part of a DNS name
const MAX_LABEL: usize = 63;
/// How long the last messages may take when the server stops
const GOODBYE: Duration = Duration::from_secs(1);

/// Virtual and point-to-point interfaces, which no player is behind.
const EXCLUDED: &[&str] = &[
    "utun", "awdl", "llw", "ap", "bridge", "anpi", "gif", "stf", "vmnet", "veth", "docker", "br-", "cni", "flannel",
];

#[derive(Default)]
pub struct Mdns(Mutex<Option<Running>>);

struct Running {
    daemon: ServiceDaemon,
    announcement: Announcement,
    names: Vec<String>,
}

/// What is announced.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Announcement {
    name: String,
    host: String,
    services: Vec<Service>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Service {
    kind: &'static str,
    port: u16,
    /// Told to those who only look at one of the services
    https_port: Option<u16>,
}

impl Announcement {
    fn new(app: &App) -> Option<Self> {
        let sets = app.store.sets();
        if !sets.enable_bonjour || app.args.offline {
            return None;
        }
        let https_port = app.args.ssl.then_some(app.ports.https);
        let mut services = Vec::new();
        if app.http_enabled() {
            services.push(Service { kind: TORRSERVER, port: app.ports.http, https_port });
            services.push(Service { kind: HTTP, port: app.ports.http, https_port });
        } else {
            services.push(Service { kind: TORRSERVER, port: app.ports.https, https_port });
        }
        services.extend(https_port.map(|port| Service { kind: HTTPS, port, https_port: None }));
        let host = app.args.mdns_hostname.clone().filter(|host| !host.is_empty());
        let host = host.unwrap_or_else(|| gethostname::gethostname().to_string_lossy().into_owned());
        Some(Self { name: instance_name(&sets.friendly_name), host: host_name(&host), services })
    }
}

impl Mdns {
    /// Announces what the settings say now, or nothing.
    pub async fn apply(&self, app: &App) {
        let announcement = Announcement::new(app);
        let mut running = self.0.lock().await;
        // a change of addresses is noticed without this
        if running.as_ref().map(|running| &running.announcement) == announcement.as_ref() {
            return;
        }
        if let Some(old) = running.take() {
            old.stop().await;
        }
        let Some(announcement) = announcement else { return };
        let Some(interfaces) = Interfaces::new(&app.args.mdns_interfaces) else {
            return tracing::error!("mDNS: --mdns-interface requires a non-empty interface name");
        };
        match Running::start(announcement, interfaces) {
            Ok(started) => *running = Some(started),
            Err(err) => tracing::error!("mDNS: {err}"),
        }
    }

    /// Tells the network that the server is gone.
    pub async fn stop(&self) {
        if let Some(running) = self.0.lock().await.take() {
            running.stop().await;
        }
    }
}

impl Running {
    fn start(announcement: Announcement, interfaces: Interfaces) -> mdns_sd::Result<Self> {
        interfaces.warn();
        let daemon = ServiceDaemon::new()?;
        daemon.disable_interface(IfKind::All)?;
        daemon.enable_interface(IfKind::Predicate(IfPredicate::new(move |interface| interfaces.allow(interface))))?;
        tokio::spawn(log_changes(daemon.monitor()?));
        let Announcement { name, host, services } = &announcement;
        let mut names = Vec::new();
        for Service { kind, port, https_port } in services {
            let https_port = https_port.map(|port| port.to_string());
            let mut properties = vec![("version", crate::VERSION), ("path", "/")];
            properties.extend(https_port.as_deref().map(|port| ("https", port)));
            let service = ServiceInfo::new(kind, name, &format!("{host}.local."), "", *port, &properties[..])?;
            names.push(service.get_fullname().to_owned());
            daemon.register(service.enable_addr_auto())?;
            tracing::info!("mDNS: announcing {name:?} as {kind} on {host}.local:{port}");
        }
        Ok(Self { daemon, announcement, names })
    }

    async fn stop(self) {
        let goodbyes = self.names.iter().filter_map(|name| self.daemon.unregister(name).ok());
        for goodbye in goodbyes.collect::<Vec<_>>() {
            let _ = tokio::time::timeout(GOODBYE, goodbye.recv_async()).await;
        }
        if let Ok(done) = self.daemon.shutdown() {
            let _ = tokio::time::timeout(GOODBYE, done.recv_async()).await;
        }
        tracing::info!("mDNS: stopped");
    }
}

async fn log_changes(events: mdns_sd::Receiver<DaemonEvent>) {
    while let Ok(event) = events.recv_async().await {
        match event {
            DaemonEvent::NameChange(change) => {
                tracing::warn!("mDNS: {} is taken on {}, using {}", change.original, change.intf_name, change.new_name);
            }
            DaemonEvent::Error(err) => tracing::warn!("mDNS: {err}"),
            _ => {}
        }
    }
}

/// Which network interfaces are used: those from `--mdns-interface`, or all but virtual ones.
struct Interfaces(Vec<String>);

impl Interfaces {
    fn new(names: &[String]) -> Option<Self> {
        let wanted: Vec<String> = names.iter().map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).collect();
        (names.is_empty() || !wanted.is_empty()).then_some(Self(wanted))
    }

    fn allow(&self, interface: &Interface) -> bool {
        self.allow_name(&interface.name) && is_public(interface.ip()) && has_multicast(&interface.name)
    }

    fn allow_name(&self, name: &str) -> bool {
        match &*self.0 {
            [] => !EXCLUDED.iter().any(|prefix| name.to_lowercase().starts_with(prefix)),
            wanted => wanted.iter().any(|wanted| wanted == name),
        }
    }

    fn warn(&self) {
        let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
        let is_usable = |interface: &&Interface| self.allow(interface) && interface.is_oper_up() && !interface.is_p2p();
        for name in &self.0 {
            if !interfaces.iter().any(|interface| interface.name == *name) {
                tracing::warn!("mDNS: selected interface not found: {name}");
            } else if !interfaces.iter().filter(is_usable).any(|interface| interface.name == *name) {
                tracing::warn!("mDNS: selected interface is down, has no multicast or no suitable address: {name}");
            }
        }
        if self.0.is_empty() && !interfaces.iter().any(|interface| is_usable(&interface)) {
            tracing::warn!("mDNS: no suitable network interface yet");
        }
    }
}

/// A name people see, made from `FriendlyName`.
fn instance_name(name: &str) -> String {
    let name = without_local(name.trim()).replace('.', "-");
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = shorten(&name).trim();
    if name.is_empty() { DEFAULT_NAME } else { name }.to_owned()
}

fn host_name(name: &str) -> String {
    let allowed = |char: char| if char.is_alphanumeric() { char } else { '-' };
    let name: String = without_local(name).chars().map(allowed).collect();
    let name = shorten(&name).trim_matches('-');
    if name.is_empty() { DEFAULT_HOST } else { name }.to_owned()
}

fn shorten(name: &str) -> &str {
    let mut end = name.len().min(MAX_LABEL);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

fn without_local(name: &str) -> &str {
    let name = name.strip_suffix('.').unwrap_or(name);
    let name = match name.len().checked_sub(".local".len()).and_then(|at| name.split_at_checked(at)) {
        Some((name, end)) if end.eq_ignore_ascii_case(".local") => name,
        _ => name,
    };
    name.strip_suffix('.').unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned() {
        for (name, want) in [
            ("", "Rastorr"), ("  ", "Rastorr"), ("My Server", "My Server"), ("My.Server.local", "My-Server"),
            ("My.Server.LOCAL", "My-Server"), ("Living \t Room", "Living Room"), ("Room.local.", "Room"), ("Кино", "Кино"),
        ] {
            assert_eq!(instance_name(name), want, "{name}");
        }
        assert_eq!(instance_name(&"ы".repeat(40)), "ы".repeat(31));
        for (name, want) in [
            ("MacBook-Pro-16---Pavel.local", "MacBook-Pro-16---Pavel"), ("host.LOCAL.", "host"), ("plain", "plain"),
            ("a_b.example.com", "a-b-example-com"), ("--", "rastorr"), ("", "rastorr"),
        ] {
            assert_eq!(host_name(name), want, "{name}");
        }
    }

    #[test]
    fn interfaces_are_chosen() {
        let any = Interfaces::new(&[]).unwrap();
        let allowed: Vec<&str> = ["eth0", "wlan0", "enp3s0", "docker0", "br-1a2b", "vethab", "UTUN3"].into_iter().filter(|name| any.allow_name(name)).collect();
        assert_eq!(allowed, ["eth0", "wlan0", "enp3s0"]);
        let one = Interfaces::new(&[" docker0 ".to_owned(), String::new()]).unwrap();
        assert!(one.allow_name("docker0") && !one.allow_name("eth0"));
        assert!(Interfaces::new(&[" ".to_owned()]).is_none());
    }
}
