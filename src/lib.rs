//! Rastorr: a torrent streaming server, compatible with TorrServer, which is written in Go.

pub mod app;
pub mod cli;
pub mod config;
#[cfg(feature = "dlna")]
pub mod dlna;
mod dns;
pub mod embedded;
pub mod engine;
pub mod ffprobe;
#[cfg(has_fuse)]
pub mod fuse;
pub mod gojson;
#[cfg(feature = "gst")]
pub mod gst;
mod http_client;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))] // the C library calls it only there
mod ifaddrs;
pub mod library;
pub mod logging;
pub mod mcp;
pub mod mdns;
pub mod memory;
pub mod net;
pub mod search;
pub mod security;
pub mod startup;
pub mod subs;
#[cfg(feature = "telegram")]
mod telegram;
#[cfg(any(has_fuse, feature = "webdav"))]
pub mod torrfs;
pub mod web;
#[cfg(feature = "webdav")]
pub mod webdav;
#[cfg(any(feature = "dlna", feature = "webdav"))]
#[cfg_attr(not(all(feature = "dlna", feature = "webdav")), allow(dead_code))] // each needs a part of it
mod xml;

/// The name of the server. Scripts, clients and saved data rely on some places with the name of the original, so it
/// stays there: the program, `_torrserver._tcp` in mDNS, the files of a torrent in the database, the library for iOS.
pub const NAME: &str = "Rastorr";

/// Shown by `/echo`, `--version` and mDNS. Set `TS_VERSION` at build time to change it.
pub const VERSION: &str = env!("TS_VERSION");
