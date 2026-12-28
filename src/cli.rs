//! Command line of the Go server (`go-arg` rules) and the `TS_*` variables of its Docker image.

use crate::logging::{self, Level};
use clap::Parser;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;

pub const DEFAULT_PORT: u16 = 8090;
pub const DEFAULT_SSL_PORT: u16 = 8091;

#[derive(Clone, Debug, Default, Parser, PartialEq, Eq)]
#[command(name = "torrserver", version = crate::VERSION, disable_version_flag = true, args_override_self = true, about = "TorrServer-RS: torrent streaming server")]
pub struct Args {
    /// web server port (default 8090)
    #[arg(short, long)]
    pub port: Option<String>,
    /// web server bind addr (repeatable; default empty binds all interfaces)
    #[arg(short, long = "ip", value_name = "IP")]
    pub ips: Vec<String>,
    /// Bonjour/mDNS hostname (without .local; default system hostname)
    #[arg(long = "mdns-hostname", value_name = "NAME")]
    pub mdns_hostname: Option<String>,
    /// network interface(s) for Bonjour/mDNS advertisements (repeatable; default auto-select)
    #[arg(long = "mdns-interface", value_name = "NAME")]
    pub mdns_interfaces: Vec<String>,
    /// enables https
    #[arg(long)]
    pub ssl: bool,
    /// web server ssl port, if not set, will be set to default 8091 or taken from db (if stored previously). Accepted if --ssl enabled
    #[arg(long = "sslport", value_name = "PORT")]
    pub ssl_port: Option<String>,
    /// path to ssl cert file. If not set, will be taken from db (if stored previously) or default self-signed certificate/key will be generated. Accepted if --ssl enabled
    #[arg(long = "sslcert", value_name = "FILE")]
    pub ssl_cert: Option<String>,
    /// path to ssl key file. If not set, will be taken from db (if stored previously) or default self-signed certificate/key will be generated. Accepted if --ssl enabled
    #[arg(long = "sslkey", value_name = "FILE")]
    pub ssl_key: Option<String>,
    /// database and config dir path
    #[arg(short = 'd', long, value_name = "DIR")]
    pub path: Option<PathBuf>,
    /// server log file path
    #[arg(short = 'l', long = "logpath", value_name = "FILE")]
    pub log_path: Option<PathBuf>,
    /// web access log file path
    #[arg(short = 'w', long = "weblogpath", value_name = "FILE")]
    pub web_log_path: Option<PathBuf>,
    /// server log level: debug, info (default), warn, error or none. The debug switch in the settings does not change it then
    #[arg(long = "loglevel", value_name = "LEVEL", ignore_case = true, hide_possible_values = true)]
    pub log_level: Option<Level>,
    /// size in MiB at which a log file becomes <FILE>.1 and a new one is started (default 50)
    #[arg(long = "logmaxsize", value_name = "MIB", value_parser = clap::value_parser!(u32).range(1..))]
    pub log_max_size: Option<u32>,
    /// how many older log files are kept (default 3)
    #[arg(long = "logkeep", value_name = "N")]
    pub log_keep: Option<u8>,
    /// start in read-only DB mode
    #[arg(short, long)]
    pub rdb: bool,
    /// enable http auth on all requests
    #[arg(short = 'a', long = "httpauth")]
    pub http_auth: bool,
    /// don't kill server on signal
    #[arg(short = 'k', long = "dontkill")]
    pub dont_kill: bool,
    /// don't serve /shutdown: nobody can stop the server over HTTP
    #[arg(long = "disable-shutdown")]
    pub disable_shutdown: bool,
    /// open torrserver page in browser
    #[arg(short, long)]
    pub ui: bool,
    /// autoload torrents from dir
    #[arg(short, long = "torrentsdir", value_name = "DIR")]
    pub torrents_dir: Option<PathBuf>,
    /// Torrent client address, like 127.0.0.1:1337 (default :PeersListenPort)
    #[arg(long = "torrentaddr", value_name = "ADDR")]
    pub torrent_addr: Option<String>,
    /// set public IPv4 addr
    #[arg(short = '4', long = "pubipv4", value_name = "IP")]
    pub pub_ipv4: Option<String>,
    /// set public IPv6 addr
    #[arg(short = '6', long = "pubipv6", value_name = "IP")]
    pub pub_ipv6: Option<String>,
    /// search without auth
    #[arg(short, long = "searchwa")]
    pub search_wa: bool,
    /// stream play and m3u without auth (auto-add torrents for external players)
    #[arg(long = "streamwa")]
    pub stream_wa: bool,
    /// max allowed stream size (in Bytes)
    #[arg(short, long = "maxsize", value_name = "BYTES")]
    pub max_size: Option<String>,
    /// telegram bot token
    #[arg(short = 'T', long = "tgtoken", value_name = "TOKEN")]
    pub tg_token: Option<String>,
    /// fuse mount path
    #[arg(short, long = "fusepath", value_name = "DIR")]
    pub fuse_path: Option<PathBuf>,
    /// web dav enable
    #[arg(long)]
    pub webdav: bool,
    /// proxy URL for BitTorrent traffic (http, socks4, socks5, socks5h), e.g. socks5://user:password@127.0.0.1:8080
    #[arg(long = "proxyurl", value_name = "URL")]
    pub proxy_url: Option<String>,
    /// proxy mode: tracker (only HTTP trackers, default), peers (only peer connections), or full (all traffic)
    #[arg(long = "proxymode", value_name = "MODE")]
    pub proxy_mode: Option<String>,
    /// redirect all HTTP requests to HTTPS (requires --ssl)
    #[arg(long = "force-https")]
    pub force_https: bool,
    /// with --ssl, don't open the plain HTTP port (--port): everything is served over HTTPS only. Players and TVs need a trusted certificate
    #[arg(long = "https-only")]
    pub https_only: bool,
    /// with --force-https, keep serving media URLs (/stream, /play, playlists) over plain HTTP for players and TVs that can't use HTTPS. Stream URLs and Basic auth credentials then travel unencrypted: use on trusted networks only
    #[arg(long = "http-media")]
    pub http_media: bool,
    /// Not an option of the command line. Tests use it so that they do not open ports on the
    /// router, join the DHT or load tracker lists.
    #[arg(skip)]
    pub offline: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ArgsError {
    #[error("--force-https requires --ssl")]
    ForceHttpsWithoutSsl,
    #[error("--https-only requires --ssl")]
    HttpsOnlyWithoutSsl,
    #[error("--https-only and --http-media can't be combined (--https-only doesn't open the HTTP port)")]
    HttpsOnlyWithHttpMedia,
    #[error("--http-media requires --force-https (without it, media is already served over HTTP)")]
    HttpMediaWithoutForceHttps,
}

/// Which traffic goes through `--proxyurl`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProxyMode {
    /// Only HTTP trackers
    #[default]
    Tracker,
    /// Only peer connections
    Peers,
    Full,
}

impl Args {
    /// Parses the process arguments and environment. Prints help, the version or an error and
    /// exits where Go does.
    pub fn from_process() -> Self {
        let given: Vec<OsString> = std::env::args_os().collect();
        if given.iter().skip(1).take_while(|arg| *arg != "--").any(|arg| arg == "--version") {
            println!("{} {}", crate::NAME, crate::VERSION);
            std::process::exit(0);
        }
        let mut args = Self::parse_from(go_arguments(given));
        args.apply_env(&std::env::vars().collect());
        args
    }

    /// Fills options that were not given from the variables of the Docker image. Switches are on
    /// only when the variable is `1`, as in `docker-entrypoint.sh`.
    pub fn apply_env(&mut self, env: &HashMap<String, String>) {
        let value = |name: &str| env.get(name).filter(|value| !value.is_empty()).cloned();
        let is_on = |name: &str| env.get(name).is_some_and(|value| value == "1");

        for (option, name) in [
            (&mut self.port, "TS_PORT"),
            (&mut self.ssl_port, "TS_SSL_PORT"),
            (&mut self.ssl_cert, "TS_SSL_CERT_PATH"),
            (&mut self.ssl_key, "TS_SSL_KEY_PATH"),
            (&mut self.torrent_addr, "TS_TORR_ADDR"),
            (&mut self.pub_ipv4, "TS_PUBLIC_IPV4_ADDR"),
            (&mut self.pub_ipv6, "TS_PUBLIC_IPV6_ADDR"),
            (&mut self.max_size, "TS_MAX_SIZE"),
            (&mut self.tg_token, "TS_TELEGRAM_TOKEN"),
            (&mut self.proxy_url, "TS_PROXYURL"),
            (&mut self.proxy_mode, "TS_PROXYMODE"),
        ] {
            if option.is_none() {
                *option = value(name);
            }
        }
        for (option, name) in [
            (&mut self.path, "TS_CONF_PATH"),
            (&mut self.log_path, "TS_LOG_PATH"),
            (&mut self.web_log_path, "TS_WEB_LOG_PATH"),
            (&mut self.torrents_dir, "TS_TORR_DIR"),
            (&mut self.fuse_path, "TS_FUSE_PATH"),
        ] {
            if option.is_none() {
                *option = value(name).map(PathBuf::from);
            }
        }
        fn read<T>(option: &mut Option<T>, name: &str, value: Option<String>, parse: impl Fn(&str) -> Option<T>) {
            if let (None, Some(value)) = (&option, value) {
                *option = parse(&value);
                if option.is_none() {
                    eprintln!("{name} is ignored: {value:?} makes no sense");
                }
            }
        }
        read(&mut self.log_level, "TS_LOG_LEVEL", value("TS_LOG_LEVEL"), Level::parse);
        read(&mut self.log_max_size, "TS_LOG_MAX_SIZE", value("TS_LOG_MAX_SIZE"), |text| text.parse().ok().filter(|size| *size > 0));
        read(&mut self.log_keep, "TS_LOG_KEEP", value("TS_LOG_KEEP"), |text| text.parse().ok());
        for (switch, name) in [
            (&mut self.http_auth, "TS_HTTPAUTH"),
            (&mut self.rdb, "TS_RDB"),
            (&mut self.dont_kill, "TS_DONTKILL"),
            (&mut self.disable_shutdown, "TS_DISABLE_SHUTDOWN"),
            (&mut self.ssl, "TS_SSL_ENABLE"),
            (&mut self.search_wa, "TS_SEARCH_WA_ENABLE"),
            (&mut self.stream_wa, "TS_STREAM_WA_ENABLE"),
            (&mut self.webdav, "TS_WEBDAV_ENABLE"),
            (&mut self.force_https, "TS_FORCE_HTTPS_ENABLE"),
            (&mut self.http_media, "TS_HTTP_MEDIA_ENABLE"),
            (&mut self.https_only, "TS_HTTPS_ONLY_ENABLE"),
        ] {
            *switch |= is_on(name);
        }
        if self.ips.is_empty() {
            // the entrypoint does not quote the value, so several `--ip` fit in it
            let given = value("TS_IP").unwrap_or_default();
            self.ips = given.split_whitespace().filter(|part| *part != "--ip" && *part != "-i").map(str::to_owned).collect();
        }
    }

    pub fn logging(&self) -> logging::Options {
        let usual = logging::Limits::default();
        let limits = logging::Limits {
            size: self.log_max_size.map_or(usual.size, |size| u64::from(size) << 20),
            keep: self.log_keep.unwrap_or(usual.keep),
        };
        logging::Options { level: self.log_level, limits }
    }

    pub fn validate(&self) -> Result<(), ArgsError> {
        if self.force_https && !self.ssl {
            return Err(ArgsError::ForceHttpsWithoutSsl);
        }
        if self.https_only && !self.ssl {
            return Err(ArgsError::HttpsOnlyWithoutSsl);
        }
        if self.https_only && self.http_media {
            return Err(ArgsError::HttpsOnlyWithHttpMedia);
        }
        if self.http_media && !self.force_https {
            return Err(ArgsError::HttpMediaWithoutForceHttps);
        }
        Ok(())
    }

    /// An unknown mode falls back to the default, as in Go.
    pub fn proxy_mode(&self) -> ProxyMode {
        match self.proxy_mode.as_deref() {
            Some("peers") => ProxyMode::Peers,
            Some("full") => ProxyMode::Full,
            Some("tracker") | None => ProxyMode::Tracker,
            Some(_) => {
                tracing::warn!("Invalid proxy mode, using default 'tracker'");
                ProxyMode::Tracker
            }
        }
    }
}

/// Rewrites arguments that Go accepts and clap does not: `-port 80`, `--p 80`, `--ssl=false`.
fn go_arguments(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    use clap::CommandFactory;
    let options: Vec<(Option<char>, String, bool)> = Args::command()
        .get_arguments()
        .filter_map(|arg| Some((arg.get_short(), arg.get_long()?.to_owned(), arg.get_action().takes_values())))
        .collect();

    let mut args = args.into_iter();
    let mut out: Vec<OsString> = args.next().into_iter().collect();
    while let Some(arg) = args.next() {
        if arg == "--" {
            out.push(arg);
            break;
        }
        let known = arg.to_str().and_then(|text| {
            let (name, value) = match text.strip_prefix('-')?.trim_start_matches('-').split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (text.trim_start_matches('-'), None),
            };
            let short = |short: Option<char>| short.is_some_and(|c| name.chars().eq([c]));
            let option = options.iter().find(|(s, long, _)| long == name || short(*s))?;
            Some((option, value.map(str::to_owned)))
        });
        match known {
            None => out.push(arg),
            Some(((_, long, true), Some(value))) if !value.is_empty() => out.push(format!("--{long}={value}").into()),
            Some(((_, long, true), _)) => {
                // the next argument is the value even if it is empty
                out.push(format!("--{long}").into());
                out.extend(args.next());
            }
            Some(((_, long, false), value)) => match value.as_deref() {
                None | Some("" | "1" | "t" | "T" | "true" | "TRUE" | "True") => out.push(format!("--{long}").into()),
                Some("0" | "f" | "F" | "false" | "FALSE" | "False") => {}
                Some(_) => out.push(arg),
            },
        }
    }
    out.extend(args);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Args {
        let args = std::iter::once("torrserver").chain(line.split_whitespace()).map(OsString::from);
        Args::try_parse_from(go_arguments(args)).unwrap()
    }

    #[test]
    fn accepts_every_flag_of_the_go_server() {
        let short = parse("-p 1 -i 10.0.0.1 -i ::1 -d /c -l /l -w /w -r -a -k -u -t /t -4 1.1.1.1 -6 ::2 -s -m 5 -T tok -f /f");
        let long = parse(
            "--port 1 --ip 10.0.0.1 --ip ::1 --path /c --logpath /l --weblogpath /w --rdb --httpauth --dontkill --ui \
             --torrentsdir /t --pubipv4 1.1.1.1 --pubipv6 ::2 --searchwa --maxsize 5 --tgtoken tok --fusepath /f",
        );
        assert_eq!(short, long);
        assert_eq!(short.ips, ["10.0.0.1", "::1"]);
        let rest = parse(
            "--mdns-hostname h --mdns-interface a --mdns-interface b --ssl --sslport 2 --sslcert c --sslkey k \
             --torrentaddr :1 --webdav --proxyurl socks5h://u:p@h:1 --proxymode full --force-https --https-only --http-media",
        );
        assert_eq!(rest.mdns_interfaces, ["a", "b"]);
        assert_eq!(rest.proxy_mode(), ProxyMode::Full);
        assert!(rest.ssl && rest.webdav && rest.force_https && rest.https_only && rest.http_media);
    }

    #[test]
    fn accepts_go_arg_spellings() {
        assert_eq!(parse("-port 1 --p=1 -httpauth --ssl=false --rdb=true"), Args { port: Some("1".into()), http_auth: true, rdb: true, ..Default::default() });
        let args = |list: &[&str]| Args::try_parse_from(go_arguments(list.iter().map(OsString::from)));
        assert!(args(&["torrserver", "--nope"]).is_err());
        assert!(args(&["torrserver", "extra"]).is_err());
        assert!(args(&["torrserver", "--port"]).is_err());
        assert!(args(&["torrserver", "--ssl=maybe"]).is_err());
    }

    #[test]
    fn docker_variables_fill_only_missing_options() {
        let env = |list: &[(&str, &str)]| list.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        let mut args = parse("--port 1000");
        args.apply_env(&env(&[
            ("TS_PORT", "2000"), ("TS_CONF_PATH", "/conf"), ("TS_RDB", "1"), ("TS_HTTPAUTH", "true"),
            ("TS_IP", "10.0.0.1 --ip ::1"), ("TS_PROXYURL", ""), ("TS_SSL_ENABLE", "0"),
        ]));
        assert_eq!(args.port.as_deref(), Some("1000"));
        assert_eq!(args.path, Some("/conf".into()));
        assert_eq!(args.ips, ["10.0.0.1", "::1"]);
        assert!(args.rdb && !args.http_auth && !args.ssl && args.proxy_url.is_none());
    }

    #[test]
    fn options_of_the_log() {
        let options = parse("--loglevel WARNING --logmaxsize 5 --logkeep 0").logging();
        assert_eq!((options.level, options.limits), (Some(Level::Warn), logging::Limits { size: 5 << 20, keep: 0 }));
        let mut args = parse("--logkeep 7");
        let env = [("TS_LOG_LEVEL", "none"), ("TS_LOG_MAX_SIZE", "0"), ("TS_LOG_KEEP", "1")];
        args.apply_env(&env.map(|(name, value)| (name.to_owned(), value.to_owned())).into());
        assert_eq!((args.log_level, args.log_max_size, args.log_keep), (Some(Level::None), None, Some(7)));
        for wrong in ["--loglevel=loud", "--logmaxsize=0", "--logkeep=-1"] {
            assert!(Args::try_parse_from(go_arguments(["torrserver", wrong].map(OsString::from))).is_err(), "{wrong}");
        }
    }

    #[test]
    fn https_modes_are_validated() {
        for (line, want) in [
            ("--force-https", Err(ArgsError::ForceHttpsWithoutSsl)),
            ("--https-only", Err(ArgsError::HttpsOnlyWithoutSsl)),
            ("--ssl --https-only --http-media", Err(ArgsError::HttpsOnlyWithHttpMedia)),
            ("--ssl --http-media", Err(ArgsError::HttpMediaWithoutForceHttps)),
            ("--ssl --force-https --http-media", Ok(())),
            ("--ssl --force-https --https-only", Ok(())),
        ] {
            assert_eq!(parse(line).validate(), want, "{line}");
        }
    }
}
