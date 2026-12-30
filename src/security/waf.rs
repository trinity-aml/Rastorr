//! Access lists for HTTP clients: allowed and blocked IPs, and blocked sites (by `Referer`,
//! `Origin` and `X-Lampa-Origin`). Changes made through `POST /waf` apply at once.

use crate::config::{Store, StoreError, WafConfig};
use crate::logging::WebLog;
use axum::http::HeaderMap;
use serde::Serialize;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use utoipa::ToSchema;

/// Always blocked, also for clients in the whitelist.
pub const DEFAULT_BLOCKED_REFERERS: [&str; 13] = [
    "abhq.ru",
    "abmsx.tech",
    "akter.black",
    "bylampa.online",
    "lampa.click",
    "lampa.land",
    "lampa1.ru",
    "line.pm",
    "nnmtv.pw",
    "tvigl.info",
    "uspeh.sbs",
    "usph.xyz",
    "xabb.ru",
];

const MAX_LINE: usize = 1024 * 1024;

/// A rule that was ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = waf::Warning)]
pub struct Warning {
    pub list: &'static str,
    #[serde(skip_serializing_if = "is_zero")]
    pub line: usize,
    pub code: &'static str,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IpRange {
    first: IpAddr,
    last: IpAddr,
    description: String,
}

impl IpRange {
    fn contains(&self, ip: IpAddr) -> bool {
        self.first.is_ipv4() == ip.is_ipv4() && self.first <= ip && ip <= self.last
    }
}

/// The lists as text, for the settings page, and compiled.
#[derive(Clone, Debug, Default)]
pub struct Rules {
    pub whitelist: String,
    pub blacklist: String,
    pub referers: String,
    /// Whether the sites known to the server are blocked
    pub blocks_defaults: bool,
    pub warnings: Vec<Warning>,
    white: Vec<IpRange>,
    black: Vec<IpRange>,
    blocked_hosts: Vec<String>,
    /// The lists could not be read. Nobody knows who was meant to be kept out, so only the home network gets in
    is_unknown: bool,
}

impl Rules {
    fn compile(config: &WafConfig) -> Self {
        let mut warnings = Vec::new();
        let mut warn = |list, line, code| warnings.push(Warning { list, line, code });
        let mut ranges = |list, rules: &[String]| {
            let mut ranges = Vec::new();
            for (number, line) in lines(rules) {
                match line.and_then(parse_range) {
                    Ok(range) => ranges.extend(range),
                    Err(code) => warn(list, number, code),
                }
            }
            ranges
        };
        let white = ranges("whitelist", &config.whitelist);
        let black = ranges("blacklist", &config.blacklist);
        let known = if config.disable_default_referers { &[][..] } else { &DEFAULT_BLOCKED_REFERERS };
        let mut blocked_hosts: Vec<String> = known.iter().map(|host| (*host).to_owned()).collect();
        for (number, line) in lines(&config.referers) {
            match line {
                Ok(line) if line.is_empty() || line.starts_with('#') => {}
                Ok(line) => match normalize_referer(line) {
                    Some(host) if blocked_hosts.contains(&host) => {}
                    Some(host) => blocked_hosts.push(host),
                    None => warn("referers", number, "invalid_referer"),
                },
                Err(code) => warn("referers", number, code),
            }
        }
        Self {
            whitelist: config.whitelist.join("\n"),
            blacklist: config.blacklist.join("\n"),
            referers: config.referers.join("\n"),
            blocks_defaults: !config.disable_default_referers,
            warnings,
            white,
            black,
            blocked_hosts,
            is_unknown: false,
        }
    }

    pub fn ip_enabled(&self) -> bool {
        self.is_unknown || !self.white.is_empty() || !self.black.is_empty()
    }

    pub fn referer_enabled(&self) -> bool {
        !self.blocked_hosts.is_empty()
    }

    /// Why a request must be refused, or `None` if it may pass.
    pub fn verdict(&self, headers: &HeaderMap, client: IpAddr) -> Option<String> {
        // `X-Lampa-Origin` is set by the Android app itself, so it names the page even if a
        // plugin fakes the other two
        for name in ["referer", "origin", "x-lampa-origin"] {
            let value = headers.get(name).map(|value| String::from_utf8_lossy(value.as_bytes()));
            if let Some(host) = value.and_then(|value| host_of(&value))
                && self.blocked_hosts.iter().any(|blocked| is_host_or_subdomain(&host, blocked))
            {
                return Some(format!("Block referer: {host}"));
            }
        }
        let client = client.to_canonical();
        if self.is_unknown && !is_at_home(client) {
            return Some(format!("Block ip, the lists could not be read: {client}"));
        }
        if !self.white.is_empty() && !self.white.iter().any(|range| range.contains(client)) {
            return Some(format!("Block ip, not in white list {client}"));
        }
        let range = self.black.iter().find(|range| range.contains(client))?;
        Some(format!(
            "Block ip, in black list: {client} in range {} : {} - {}",
            range.description, range.first, range.last
        ))
    }
}

fn is_at_home(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// Numbered, trimmed lines. An item can hold several lines if the file was edited by hand.
fn lines(rules: &[String]) -> impl Iterator<Item = (usize, Result<&str, &'static str>)> {
    let lines = rules.iter().flat_map(|rule| rule.split('\n'));
    lines.enumerate().map(|(i, line)| (i + 1, if line.len() > MAX_LINE { Err("line_too_long") } else { Ok(line.trim()) }))
}

/// `ip`, `first-last` or `cidr`, optionally as `description:rule`. Comments and blank lines give
/// `Ok(None)`.
fn parse_range(line: &str) -> Result<Option<IpRange>, &'static str> {
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    // an IPv6 address has colons too, so first try the line as it is
    let range = parse_spec(line).map(|spec| (spec, "")).or_else(|| {
        let (description, spec) = line.split_once(':')?;
        let description = description.trim();
        (!description.is_empty()).then_some(())?;
        Some((parse_spec(spec.trim())?, description))
    });
    let ((first, last), description) = range.ok_or("invalid_ip_range")?;
    Ok(Some(IpRange { first, last, description: description.to_owned() }))
}

fn parse_ip(text: &str) -> Option<IpAddr> {
    text.trim().parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
}

fn parse_spec(spec: &str) -> Option<(IpAddr, IpAddr)> {
    if let Some((ip, bits)) = spec.split_once('/') {
        return cidr(ip.parse().ok()?, bits.parse().ok()?);
    }
    if let Some((first, last)) = spec.split_once('-') {
        let (first, last) = (parse_ip(first)?, parse_ip(last)?);
        return (first.is_ipv4() == last.is_ipv4() && first <= last).then_some((first, last));
    }
    parse_ip(spec).map(|ip| (ip, ip))
}

fn cidr(ip: IpAddr, bits: u32) -> Option<(IpAddr, IpAddr)> {
    match ip {
        IpAddr::V4(ip) => {
            let host = u32::MAX.checked_shr(bits).unwrap_or(0);
            let first = u32::from(ip) & !host;
            (bits <= 32).then(|| (IpAddr::V4(first.into()), IpAddr::V4((first | host).into())))
        }
        IpAddr::V6(ip) => {
            let host = u128::MAX.checked_shr(bits).unwrap_or(0);
            let first = u128::from(ip) & !host;
            let range = (IpAddr::V6(first.into()).to_canonical(), IpAddr::V6((first | host).into()).to_canonical());
            // `::ffff:0:0/90` would start as IPv6 and end as IPv4
            (bits <= 128 && range.0.is_ipv4() == range.1.is_ipv4()).then_some(range)
        }
    }
}

/// The host of a rule: a bare host or an `http(s)` address without a path.
fn normalize_referer(rule: &str) -> Option<String> {
    if rule.contains('*') {
        return None;
    }
    let authority = match rule.split_once("://") {
        Some((scheme, rest)) => {
            if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
                return None;
            }
            rest.strip_suffix('/').unwrap_or(rest)
        }
        None => rule,
    };
    if authority.contains(['/', '?', '#', '@']) {
        return None;
    }
    let host = clean_host(strip_port(authority));
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(ip.to_canonical().to_string());
    }
    let valid_label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    (host.len() <= 253 && host.split('.').all(valid_label)).then(|| to_punycode(&host))
}

/// The host of a `Referer` or `Origin` header.
fn host_of(url: &str) -> Option<String> {
    let (_, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = clean_host(strip_port(host));
    if host.is_empty() {
        return None;
    }
    Some(host.parse::<IpAddr>().map_or_else(|_| to_punycode(&host), |ip| ip.to_canonical().to_string()))
}

/// `host:80` -> `host`, `[::1]:80` -> `[::1]`; a bare IPv6 address stays whole.
fn strip_port(authority: &str) -> &str {
    match authority.rsplit_once(':') {
        Some((host, _)) if host.ends_with(']') || !host.contains(':') => host,
        _ => authority,
    }
}

fn clean_host(host: &str) -> String {
    let host = host.trim();
    host.strip_suffix('.').unwrap_or(host).trim_start_matches('[').trim_end_matches(']').to_lowercase()
}

/// Browsers send international names in punycode, while rules are often typed in Unicode.
fn to_punycode(host: &str) -> String {
    let label = |label: &str| match label.is_ascii() {
        true => label.to_owned(),
        false => idna::punycode::encode_str(label).map_or_else(|| label.to_owned(), |code| format!("xn--{code}")),
    };
    host.split('.').map(label).collect::<Vec<_>>().join(".")
}

fn is_host_or_subdomain(host: &str, blocked: &str) -> bool {
    host.strip_suffix(blocked).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

pub struct Waf {
    store: Arc<Store>,
    rules: RwLock<Arc<Rules>>,
    updates: Mutex<()>,
    web_log: Option<Arc<WebLog>>,
}

impl Waf {
    pub fn load(store: Arc<Store>, web_log: Option<Arc<WebLog>>) -> Self {
        let rules = Arc::new(load_rules(&store));
        Self { store, rules: RwLock::new(rules), updates: Mutex::new(()), web_log }
    }

    pub fn rules(&self) -> Arc<Rules> {
        self.rules.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Saves new lists and starts using them. If saving fails, the old ones stay in force.
    pub fn update(&self, config: WafConfig) -> Result<Arc<Rules>, StoreError> {
        let _guard = self.updates.lock().unwrap_or_else(PoisonError::into_inner);
        self.store.set_waf_config(config.clone())?;
        let rules = Arc::new(compile(&config, false));
        *self.rules.write().unwrap_or_else(PoisonError::into_inner) = Arc::clone(&rules);
        Ok(rules)
    }

    pub fn allows(&self, headers: &HeaderMap, client: IpAddr) -> bool {
        let Some(reason) = self.rules().verdict(headers, client) else { return true };
        if let Some(log) = &self.web_log {
            log.line(format_args!("{reason}"));
        }
        false
    }
}

fn load_rules(store: &Store) -> Rules {
    let (config, failed) = match store.waf_config() {
        Ok(config) => (config.unwrap_or_default(), false),
        Err(err) => {
            tracing::error!("WAF: load config: {err}");
            tracing::error!("WAF: only the home network has access until the lists are saved again");
            (WafConfig::default(), true)
        }
    };
    compile(&config, failed)
}

fn compile(config: &WafConfig, is_unknown: bool) -> Rules {
    let mut rules = Rules { is_unknown, ..Rules::compile(config) };
    if is_unknown {
        rules.warnings.insert(0, Warning { list: "storage", line: 0, code: "read_failed" });
    }
    for warning in &rules.warnings {
        tracing::warn!("WAF warning: {} line {}: {}", warning.list, warning.line, warning.code);
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(whitelist: &str, blacklist: &str, referers: &str) -> WafConfig {
        let list = |text: &str| text.lines().map(str::to_owned).collect();
        WafConfig { whitelist: list(whitelist), blacklist: list(blacklist), referers: list(referers), ..Default::default() }
    }

    fn refused(rules: &Rules, headers: &[(&'static str, &str)], client: &str) -> bool {
        let headers = headers.iter().map(|(name, value)| ((*name).parse().unwrap(), value.as_bytes().try_into().unwrap())).collect();
        rules.verdict(&headers, client.parse().unwrap()).is_some()
    }

    /// The table of the Go test `TestParseLine`.
    #[test]
    fn parses_lines_like_go() {
        let ok = [
            ("127.0.0.1", "127.0.0.1", "127.0.0.1", ""),
            ("127.0.0.0-127.0.0.255", "127.0.0.0", "127.0.0.255", ""),
            ("local:127.0.0.1", "127.0.0.1", "127.0.0.1", "local"),
            ("local:127.0.0.0-127.0.0.255", "127.0.0.0", "127.0.0.255", "local"),
            ("10.0.0.0/8", "10.0.0.0", "10.255.255.255", ""),
            ("lan:10.1.2.3/8", "10.0.0.0", "10.255.255.255", "lan"),
            ("2001:db8::1", "2001:db8::1", "2001:db8::1", ""),
            ("local:2001:db8::1", "2001:db8::1", "2001:db8::1", "local"),
            ("2001:db8::1-2001:db8::ff", "2001:db8::1", "2001:db8::ff", ""),
            ("2001:db8::/32", "2001:db8::", "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff", ""),
            ("0.0.0.0/0", "0.0.0.0", "255.255.255.255", ""),
            ("::ffff:1.2.3.4", "1.2.3.4", "1.2.3.4", ""),
        ];
        for (line, first, last, description) in ok {
            let want = IpRange { first: first.parse().unwrap(), last: last.parse().unwrap(), description: description.into() };
            assert_eq!(parse_range(line), Ok(Some(want)), "{line}");
        }
        assert_eq!(parse_range(""), Ok(None));
        assert_eq!(parse_range("# comment"), Ok(None));
        for bad in ["not-an-ip", "bad:not-an-ip", "10.0.0.0/33", "10.0.0.9-10.0.0.1", "1.1.1.1-::1", ":1.1.1.1", "x:"] {
            assert_eq!(parse_range(bad), Err("invalid_ip_range"), "{bad}");
        }
    }

    /// The table of the Go test `TestNormalizeRefererRule`.
    #[test]
    fn normalises_referer_rules_like_go() {
        for (rule, want) in [
            ("Example.COM.", Some("example.com")),
            ("example.com:443", Some("example.com")),
            ("https://Example.COM/", Some("example.com")),
            ("http://example.com:8080", Some("example.com")),
            ("127.0.0.1", Some("127.0.0.1")),
            ("[2001:db8::1]:443", Some("2001:db8::1")),
            ("2001:0db8::0001", Some("2001:db8::1")),
            ("пример.рф", Some("xn--e1afmkfd.xn--p1ai")),
            ("https://example.com/path", None),
            ("ftp://example.com", None),
            ("*.example.com", None),
            ("example.com/path", None),
            ("user@example.com", None),
            ("-bad.example", None),
            ("bad_.example", None),
        ] {
            assert_eq!(normalize_referer(rule).as_deref(), want, "{rule}");
        }
    }

    #[test]
    fn blocks_sites_by_any_of_the_headers() {
        let rules = Rules::compile(&config("127.0.0.1", "", "пример.рф\n2001:0db8::0001\nexample.com"));
        for (name, value) in [
            ("referer", "https://zerkalo.bylampa.online/player"),
            ("origin", "https://bylampa.online"),
            ("x-lampa-origin", "http://lampa.land:80"),
            ("referer", "http://xn--e1afmkfd.xn--p1ai/"),
            ("origin", "http://[2001:DB8:0:0:0:0:0:1]:8090"),
            ("referer", "https://user@Example.COM.:443/path"),
        ] {
            assert!(refused(&rules, &[(name, value)], "127.0.0.1"), "{name}: {value}");
        }
        for value in ["https://notbylampa.online", "https://bylampa.online.evil.com", "https://myserver.local/stream", "null", ""] {
            assert!(!refused(&rules, &[("referer", value)], "127.0.0.1"), "{value}");
        }
    }

    #[test]
    fn whitelist_and_blacklist() {
        let rules = Rules::compile(&config("10.0.0.0/8\n2001:db8::/32", "bad:10.0.0.5", ""));
        assert!(rules.ip_enabled());
        for (client, refuse) in [
            ("10.1.1.1", false),
            ("::ffff:10.1.1.1", false),
            ("10.0.0.5", true),
            ("192.168.1.1", true),
            ("2001:db8::7", false),
            ("::1", true),
        ] {
            assert_eq!(refused(&rules, &[], client), refuse, "{client}");
        }
        assert!(!Rules::compile(&config("# only a comment", "", "")).ip_enabled());
    }

    #[test]
    fn only_the_home_network_gets_in_if_the_lists_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), r#"{"waf": "damaged"}"#).unwrap();
        let store = Store::open(crate::config::StoreOptions::from_env(dir.path(), false)).unwrap();
        let waf = Waf::load(store, None);
        let allows = |client: &str| waf.allows(&HeaderMap::new(), client.parse().unwrap());
        assert_eq!(waf.rules().warnings[0].code, "read_failed");
        assert!(["127.0.0.1", "::1", "192.168.1.7", "::ffff:10.0.0.1", "fd00::5", "fe80::1"].iter().all(|client| allows(client)));
        assert!(!allows("8.8.8.8") && !allows("2a00::1"));
        // new lists are used as they were given
        waf.update(config("", "8.8.8.8", "")).unwrap();
        assert!(allows("2a00::1") && !allows("8.8.8.8") && waf.rules().warnings.is_empty());
    }

    #[test]
    fn reports_ignored_rules_with_their_line() {
        let mut lists = config("1.1.1.1\n\nnope", "", "example.com\n*.bad.example\nhttps://good.example/");
        lists.blacklist = vec!["a".repeat(MAX_LINE + 1)];
        let warning = |list, line, code| Warning { list, line, code };
        assert_eq!(
            Rules::compile(&lists).warnings,
            [
                warning("whitelist", 3, "invalid_ip_range"),
                warning("blacklist", 1, "line_too_long"),
                warning("referers", 2, "invalid_referer"),
            ]
        );
    }
}
