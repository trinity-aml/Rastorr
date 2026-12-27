//! What a torrent has kept in memory goes back to the system when it is closed.
#![cfg(target_os = "linux")]

use sha1::{Digest, Sha1};
use std::sync::{Arc, Barrier};
use std::time::Duration;
use tokio::runtime::Handle;
use torrserver::engine::cache::{BLOCK, Limits, Pace, ReaderKind};
use torrserver::engine::metainfo::{Info, Spec};
use torrserver::engine::torrent::{CacheSettings, Torrent};

const MB: usize = 1 << 20;
const SIZE: usize = 100 * MB;

/// Megabytes of this process, without those of files
fn memory() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|line| line.strip_prefix("RssAnon:")).unwrap();
    line.trim().trim_end_matches(" kB").parse::<usize>().unwrap() / 1024
}

/// All pieces are alike, so the film itself does not take memory.
fn film(piece: usize) -> Spec {
    let hash = Sha1::digest(vec![7; piece]);
    let mut info = format!("d6:lengthi{SIZE}e4:name1:a12:piece lengthi{piece}e6:pieces{}:", SIZE / piece * 20).into_bytes();
    info.extend(hash.iter().copied().cycle().take(SIZE / piece * 20));
    info.push(b'e');
    let info = Info::parse(info.into()).unwrap();
    Spec { hash: info.hash, info: Some(Arc::new(info)), ..Spec::default() }
}

async fn assert_is_back(before: usize, full: usize) {
    let is_back = async {
        while memory() > before + 20 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let result = tokio::time::timeout(Duration::from_secs(10), is_back).await;
    assert!(result.is_ok(), "{} MB are left of {full} MB, {before} MB before", memory());
}

/// Closes torrents that have filled their caches.
async fn torrents(before: usize) {
    // the first round teaches glibc to keep what is freed; small pieces it keeps always
    for piece in [4 * MB, 4 * MB, 64 << 10] {
        let limits = Limits { capacity: 2 * SIZE as u64, ahead: 95, connections: 10_000, on_disk: false };
        let settings = CacheSettings { limits, path: None, remove_on_drop: false };
        let (torrent, _events) = Torrent::new(film(piece), settings, Handle::current());
        let file = torrent.info().unwrap().files[0].clone();
        // stays, like that of a player on pause
        let _reader = torrent.reader(&file, ReaderKind::Preload { end: SIZE as u64 }).unwrap();
        while torrent.downloaded() < SIZE as u64 {
            for id in torrent.pick(|_| true, |_| false, 1000, &Pace::default()) {
                torrent.receive(1, id, &[7; BLOCK as usize]);
            }
            tokio::task::yield_now().await;
        }
        let full = memory();
        assert!(full > before + 90, "{full} MB, {before} MB before");
        torrent.close();
        assert_is_back(before, full).await;
    }
}

/// Uses memory in threads that stay, as those of GStreamer do.
async fn threads(before: usize) {
    // after something large, such as a picture of a film, glibc keeps even more
    drop(vec![7_u8; 30 * MB]);
    let (is_full, is_free, end) = (Arc::new(Barrier::new(5)), Arc::new(Barrier::new(5)), Arc::new(Barrier::new(5)));
    for _ in 0..4 {
        let (is_full, is_free, end) = (Arc::clone(&is_full), Arc::clone(&is_free), Arc::clone(&end));
        std::thread::spawn(move || {
            let data: Vec<_> = (0..1000).map(|_| vec![7_u8; 30_000]).collect();
            is_full.wait();
            drop(data);
            is_free.wait();
            end.wait();
        });
    }
    is_full.wait();
    let full = memory();
    assert!(full > before + 90, "{full} MB, {before} MB before");
    is_free.wait();
    torrserver::memory::give_back(&Handle::current());
    assert_is_back(before, full).await;
    end.wait();
}

// all in one test: others at the same time would change the numbers
#[test]
fn memory_goes_back_to_the_system() {
    torrserver::memory::configure();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let before = memory();
        torrents(before).await;
        threads(before).await;
    });
}
