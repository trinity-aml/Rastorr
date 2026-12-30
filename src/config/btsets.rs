//! Server settings: the `BitTorr` object of `settings.json` and of `POST /settings`.

use crate::gojson::GoFields;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Built-in mirrors of the remote trackers list, tried in order.
pub const DEFAULT_TRACKERS_LIST_URLS: [&str; 4] = [
    "https://raw.githubusercontent.com/ngosang/trackerslist/master/trackers_best_ip.txt",
    "https://ngosang.github.io/trackerslist/trackers_best_ip.txt",
    "https://cdn.jsdelivr.net/gh/ngosang/trackerslist@master/trackers_best_ip.txt",
    "https://raw.githack.com/ngosang/trackerslist/master/trackers_best_ip.txt",
];

pub const DEFAULT_TRACKERS: &str = "http://retracker.local/announce
http://bt4.t-ru.org/ann?magnet
http://retracker.mgts.by:80/announce
http://tracker.city9x.com:2710/announce
http://tracker.electro-torrent.pl:80/announce
http://tracker.internetwarriors.net:1337/announce
http://tracker2.itzmx.com:6961/announce
udp://opentor.org:2710
udp://public.popcorn-tracker.org:6969/announce
udp://tracker.opentrackr.org:1337/announce
http://bt.svao-ix.ru/announce
udp://explodie.org:6969/announce
wss://tracker.btorrent.xyz
wss://tracker.openwebtorrent.com";

const MB: i64 = 1024 * 1024;
/// Peers per torrent
const CONNECTIONS_LIMIT: i64 = 50;
/// Peers of a torrent that are tried at the same time
const HALF_OPEN_LIMIT: i64 = 500;

/// A Torznab indexer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct TorznabConfig {
    pub host: String,
    pub key: String,
    pub name: String,
    pub categories: String,
    /// `default`, `manual` or `all`
    pub cat_type: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct TmdbConfig {
    #[serde(rename = "APIKey")]
    pub api_key: String,
    /// Base API URL (default: https://api.themoviedb.org)
    #[serde(rename = "APIURL")]
    pub api_url: String,
    /// Image URL (default: https://image.tmdb.org)
    #[serde(rename = "ImageURL")]
    pub image_url: String,
    /// Image URL for Russian users (default: https://imagetmdb.com)
    #[serde(rename = "ImageURLRu")]
    pub image_url_ru: String,
}

impl TmdbConfig {
    pub fn standard() -> Self {
        Self {
            api_key: String::new(),
            api_url: "https://api.themoviedb.org".into(),
            image_url: "https://image.tmdb.org".into(),
            image_url_ru: "https://imagetmdb.com".into(),
        }
    }
}

/// The field order is the one Go writes. `Default` is Go's zero value, which is what a field
/// missing from a request means; the defaults of a new install are in [`BtSets::standard`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct BtSets {
    /// Cache size in bytes
    pub cache_size: i64,
    /// Part of the cache ahead of the read position, 5-100 percent
    pub reader_read_a_head: i64,
    /// Part of the cache to fill before playback starts, in percent
    pub preload_cache: i64,
    /// Fill it also if the player does not ask for that, before the first file of a torrent is played
    pub preload_on_play: bool,

    pub use_disk: bool,
    pub torrents_save_path: String,
    pub remove_cache_on_drop: bool,

    pub force_encrypt: bool,
    /// 0 - don't add, 1 - add, 2 - remove, 3 - replace
    pub retrackers_mode: i64,
    /// Custom trackers list, tried before the built-in mirrors
    #[serde(rename = "TrackersListURL")]
    pub trackers_list_url: String,
    /// Announce URLs, one per line, used as the local and fallback list
    pub default_trackers: String,
    /// In seconds
    pub torrent_disconnect_timeout: i64,
    pub enable_debug: bool,

    #[serde(rename = "EnableDLNA")]
    pub enable_dlna: bool,
    pub enable_bonjour: bool,
    /// Name shown by DLNA and Bonjour
    pub friendly_name: String,

    pub enable_rutor_search: bool,
    /// Address of the RuTor list. The standard ones are used if it is empty or does not work
    #[serde(rename = "RutorListURL")]
    pub rutor_list_url: String,

    pub enable_torznab_search: bool,
    pub torznab_urls: Option<Vec<TorznabConfig>>,

    #[serde(rename = "EnableJacRedSearch")]
    pub enable_jacred_search: bool,
    /// Address of a JacRed server
    #[serde(rename = "JacRedUrl")]
    pub jacred_url: String,
    /// Only if the server wants one
    #[serde(rename = "JacRedKey")]
    pub jacred_key: String,

    #[serde(rename = "TMDBSettings")]
    pub tmdb_settings: TmdbConfig,

    #[serde(rename = "EnableIPv6")]
    pub enable_ipv6: bool,
    #[serde(rename = "DisableTCP")]
    pub disable_tcp: bool,
    #[serde(rename = "DisableUTP")]
    pub disable_utp: bool,
    #[serde(rename = "DisableUPNP")]
    pub disable_upnp: bool,
    #[serde(rename = "DisableDHT")]
    pub disable_dht: bool,
    #[serde(rename = "DisablePEX")]
    pub disable_pex: bool,
    pub disable_upload: bool,
    /// In KB/s, 0 - no limit
    pub download_rate_limit: i64,
    /// In KB/s, 0 - no limit
    pub upload_rate_limit: i64,
    pub connections_limit: i64,
    /// How many peers of a torrent are tried at the same time until one of them answers or not
    pub half_open_limit: i64,
    pub peers_listen_port: i64,

    #[serde(rename = "EnableLPD")]
    pub enable_lpd: bool,
    #[serde(rename = "LPDIPv6")]
    pub lpd_ipv6: bool,

    pub ssl_port: i64,
    pub ssl_cert: String,
    pub ssl_key: String,

    /// Hand data to the player before its piece is complete
    pub responsive_mode: bool,

    #[serde(rename = "ShowFSActiveTorr")]
    pub show_fs_active_torr: bool,

    pub store_settings_in_json: bool,
    pub store_viewed_in_json: bool,

    /// Keep the playback position in the viewed list
    pub track_timecode: bool,

    #[serde(rename = "MergeAllM3U")]
    pub merge_all_m3u: bool,
}

impl GoFields for BtSets {
    const FIELDS: &'static [&'static str] = &[
        "CacheSize", "ReaderReadAHead", "PreloadCache", "PreloadOnPlay", "UseDisk", "TorrentsSavePath", "RemoveCacheOnDrop",
        "ForceEncrypt", "RetrackersMode", "TrackersListURL", "DefaultTrackers", "TorrentDisconnectTimeout",
        "EnableDebug", "EnableDLNA", "EnableBonjour", "FriendlyName", "EnableRutorSearch", "RutorListURL", "EnableTorznabSearch",
        "TorznabUrls", "EnableJacRedSearch", "JacRedUrl", "JacRedKey", "TMDBSettings", "EnableIPv6", "DisableTCP", "DisableUTP", "DisableUPNP", "DisableDHT",
        "DisablePEX", "DisableUpload", "DownloadRateLimit", "UploadRateLimit", "ConnectionsLimit", "HalfOpenLimit", "PeersListenPort",
        "EnableLPD", "LPDIPv6", "SslPort", "SslCert", "SslKey", "ResponsiveMode", "ShowFSActiveTorr",
        "StoreSettingsInJson", "StoreViewedInJson", "TrackTimecode", "MergeAllM3U",
        // TorznabConfig
        "Host", "Key", "Name", "Categories", "CatType",
        // TmdbConfig
        "APIKey", "APIURL", "ImageURL", "ImageURLRu",
    ];
}

impl BtSets {
    /// Settings of a new install, also restored by the `def` action.
    pub fn standard() -> Self {
        Self {
            cache_size: 64 * MB,
            preload_cache: 50,
            connections_limit: CONNECTIONS_LIMIT,
            half_open_limit: HALF_OPEN_LIMIT,
            retrackers_mode: 1,
            default_trackers: DEFAULT_TRACKERS.into(),
            torrent_disconnect_timeout: 30,
            reader_read_a_head: 95,
            responsive_mode: true,
            show_fs_active_torr: true,
            store_settings_in_json: true,
            enable_lpd: true,
            enable_bonjour: true,
            tmdb_settings: TmdbConfig::standard(),
            ..Self::default()
        }
    }

    /// Replaces unusable values, as every save does.
    pub fn sanitize(&mut self) {
        if self.cache_size == 0 {
            self.cache_size = 64 * MB;
        }
        if self.connections_limit == 0 {
            self.connections_limit = CONNECTIONS_LIMIT;
        }
        if self.half_open_limit <= 0 {
            self.half_open_limit = HALF_OPEN_LIMIT;
        }
        if self.torrent_disconnect_timeout == 0 {
            self.torrent_disconnect_timeout = 30;
        }
        self.reader_read_a_head = self.reader_read_a_head.clamp(5, 100);
        self.preload_cache = self.preload_cache.clamp(0, 100);
        if self.torrents_save_path.is_empty() {
            self.use_disk = false;
        }
        self.keep_one_transport();
    }

    /// Nothing can be downloaded without both, so TCP is switched on again.
    fn keep_one_transport(&mut self) {
        if self.disable_tcp && self.disable_utp {
            tracing::warn!("Both TCP and uTP are switched off, TCP stays on");
            self.disable_tcp = false;
        }
    }

    /// Fills in what configs written by older versions lack. `raw` is the stored JSON.
    pub fn upgrade(&mut self, raw: &serde_json::Value) {
        self.reader_read_a_head = self.reader_read_a_head.max(5);
        self.keep_one_transport();
        if self.tmdb_settings.api_url.is_empty() {
            self.tmdb_settings = TmdbConfig::standard();
        }
        if self.half_open_limit <= 0 {
            self.half_open_limit = HALF_OPEN_LIMIT;
        }
        if raw.get("EnableBonjour").is_none() {
            self.enable_bonjour = true;
        }
        // an empty list can be the choice of the user
        if raw.get("DefaultTrackers").is_none() {
            self.default_trackers = DEFAULT_TRACKERS.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gojson;

    #[test]
    fn field_names_match_the_declared_list() {
        let sets = BtSets { torznab_urls: Some(vec![TorznabConfig::default()]), ..BtSets::standard() };
        let json = serde_json::to_value(&sets).unwrap();
        let mut names: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        names.extend(json["TorznabUrls"][0].as_object().unwrap().keys().map(String::as_str));
        names.extend(json["TMDBSettings"].as_object().unwrap().keys().map(String::as_str));
        names.sort_unstable();
        let mut declared = BtSets::FIELDS.to_vec();
        declared.sort_unstable();
        assert_eq!(names, declared);
    }

    #[test]
    fn missing_fields_are_zero_and_names_ignore_case() {
        let sets: BtSets = gojson::decode(br#"{"cachesize":5,"TorznabUrls":[{"host":"h"}],"UseDisk":null}"#).unwrap();
        let want = BtSets {
            cache_size: 5,
            torznab_urls: Some(vec![TorznabConfig { host: "h".into(), ..Default::default() }]),
            ..Default::default()
        };
        assert_eq!(sets, want);
    }

    #[test]
    fn sanitize_limits_values() {
        let mut sets = BtSets { reader_read_a_head: 1, preload_cache: 500, use_disk: true, ..Default::default() };
        sets.sanitize();
        assert_eq!((sets.cache_size, sets.connections_limit, sets.torrent_disconnect_timeout), (64 * MB, 50, 30));
        assert_eq!(sets.half_open_limit, HALF_OPEN_LIMIT);
        // what an older version has saved
        let mut old = BtSets::default();
        old.upgrade(&serde_json::Value::Null);
        assert_eq!(old.half_open_limit, HALF_OPEN_LIMIT);
        assert_eq!((sets.reader_read_a_head, sets.preload_cache, sets.use_disk), (5, 100, false));
    }

    #[test]
    fn one_way_to_reach_peers_is_always_left() {
        let off = |disable_tcp, disable_utp| BtSets { disable_tcp, disable_utp, ..Default::default() };
        for (given, want) in [((true, true), (false, true)), ((true, false), (true, false)), ((false, true), (false, true))] {
            let (mut saved, mut stored) = (off(given.0, given.1), off(given.0, given.1));
            saved.sanitize();
            stored.upgrade(&serde_json::Value::Null);
            assert_eq!((saved.disable_tcp, saved.disable_utp), want);
            assert_eq!((stored.disable_tcp, stored.disable_utp), want);
        }
    }
}
