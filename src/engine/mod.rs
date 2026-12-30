//! The torrent engine: everything between a magnet link and the bytes of a file.

mod bencode;
mod blocklist;
pub mod cache;
pub mod disk;
mod encryption;
mod limiter;
mod lpd;
pub mod metainfo;
pub mod names;
mod peer;
mod proxy;
mod public_ip;
pub mod retrackers;
pub mod session;
mod status;
mod stream;
mod swarm;
pub mod torrent;
pub mod torrshash;
mod tracker;

#[cfg(test)]
mod tests;
