//! The `blocklist` file: address ranges that are not connected to, in the format of PeerGuardian.

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

/// Ranges from the first to the last address, sorted and without overlaps. IPv4 is kept as
/// IPv4-mapped IPv6.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Blocklist(Vec<(u128, u128)>);

impl Blocklist {
    /// Reads the file from the configuration directory; without one nothing is blocked.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("blocklist");
        let data = match std::fs::read(&path) {
            Ok(data) => data,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                tracing::error!("Cannot read {}: {err}", path.display());
                return Self::default();
            }
        };
        tracing::info!("Read block list...");
        let (list, bad_lines) = Self::parse(&data);
        if let [first, ..] = bad_lines[..] {
            tracing::warn!("{}: {} lines are not address ranges, the first is line {first}", path.display(), bad_lines.len());
        }
        tracing::info!("Readed ranges: {}", list.0.len());
        list
    }

    /// Returns the list and the numbers of lines it could not read.
    fn parse(data: &[u8]) -> (Self, Vec<usize>) {
        let (mut ranges, mut bad_lines) = (Vec::new(), Vec::new());
        for (i, line) in data.split(|byte| *byte == b'\n').enumerate() {
            // descriptions may be in any encoding
            let line = String::from_utf8_lossy(line);
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match parse_line(line) {
                Some(range) => ranges.push(range),
                None => bad_lines.push(i + 1),
            }
        }
        ranges.sort_unstable();
        ranges.dedup_by(|next, previous| {
            let overlaps = next.0 <= previous.1;
            if overlaps {
                previous.1 = previous.1.max(next.1);
            }
            overlaps
        });
        (Self(ranges), bad_lines)
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = number(ip);
        let after = self.0.partition_point(|range| range.0 <= ip);
        after > 0 && self.0[after - 1].1 >= ip
    }
}

fn number(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(ip) => ip.to_ipv6_mapped().to_bits(),
        IpAddr::V6(ip) => ip.to_bits(),
    }
}

/// `description:first-last`; the description may have colons and hyphens of its own.
fn parse_line(line: &str) -> Option<(u128, u128)> {
    let (first, last) = match line.rsplit_once(':')?.1.split_once('-') {
        Some((first, last)) if first.contains('.') => (parse_ip(first)?, parse_ip(last)?),
        // IPv6 has colons itself: the first address begins after the first colon that leaves one
        _ => {
            let (start, last) = line.rsplit_once('-')?;
            let first = start.match_indices(':').find_map(|(i, _)| start[i + 1..].trim().parse().ok())?;
            (first, last.trim().parse().ok()?)
        }
    };
    (first.is_ipv4() == last.is_ipv4() && number(first) <= number(last)).then(|| (number(first), number(last)))
}

/// Some lists pad the numbers with zeros: `001.002.003.004`.
fn parse_ip(text: &str) -> Option<IpAddr> {
    let mut parts = text.trim().split('.').map(|part| part.parse::<u8>().ok());
    let ip = [parts.next()??, parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then(|| Ipv4Addr::from(ip).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_the_listed_ranges() {
        let text = b"# list\n\nBad: guys-1:1.2.3.0-1.2.3.255\r\n\xff\xfe:001.002.003.128-001.002.004.010\nx:10.0.0.1-10.0.0.1\n\
            v6:2001:db8::1-2001:db8::ff\nno range\ny:2.0.0.2-2.0.0.1\nz:1.2.3-4.5.6.7\n";
        let (list, bad_lines) = Blocklist::parse(text);
        assert_eq!(bad_lines, [7, 8, 9]);
        assert_eq!(list.0.len(), 3);
        for (ip, blocked) in [
            ("1.2.2.255", false), ("1.2.3.0", true), ("1.2.4.10", true), ("1.2.4.11", false), ("10.0.0.1", true), ("10.0.0.2", false),
            ("::ffff:10.0.0.1", true), ("2001:db8::", false), ("2001:db8::ff", true), ("2001:db8::100", false), ("0.0.0.0", false),
        ] {
            assert_eq!(list.contains(ip.parse().unwrap()), blocked, "{ip}");
        }
        assert!(!Blocklist::default().contains("1.2.3.4".parse().unwrap()));
    }

    #[test]
    fn a_missing_file_blocks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Blocklist::load(dir.path()), Blocklist::default());
        std::fs::write(dir.path().join("blocklist"), "a:1.1.1.1-1.1.1.2").unwrap();
        assert!(Blocklist::load(dir.path()).contains("1.1.1.2".parse().unwrap()));
    }
}
