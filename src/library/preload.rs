//! Fills the cache before playback starts.

use super::Library;
use super::entry::Entry;
use super::status::{Stat, format_bytes};
use crate::engine::cache::ReaderKind;
use crate::engine::metainfo::TorrentFile;
use crate::ffprobe;
use futures_util::FutureExt;
use std::io;
use std::sync::Arc;
use std::time::Duration;

/// Loaded from the end of a file, where some formats keep their index, if pieces are smaller
const FILE_END: u64 = 8 << 20;

/// How long a player waits for the cache
const PATIENCE: Duration = Duration::from_secs(120);

impl Library {
    /// Loads as much of a file as the settings say. It goes on if the client leaves.
    pub async fn preload(self: &Arc<Self>, entry: &Arc<Entry>, file: Option<usize>) {
        let Some(size) = self.preload_size() else { return };
        let (library, entry) = (Arc::clone(self), Arc::clone(entry));
        let _ = tokio::spawn(async move { library.fill(&entry, file, size, true).await }).await;
    }

    /// Fills the cache before the first file of a torrent is played, if the settings say so. After
    /// that streams start at once, so that seeking and the next episode do not have to wait. Only a
    /// player that has lost its patience and asks for the same file again waits for the same work.
    pub async fn preload_first(self: &Arc<Self>, entry: &Arc<Entry>, file: usize) {
        if !self.store.sets().preload_on_play {
            return;
        }
        let length = entry.info().and_then(|info| Some(info.file(file)?.length));
        let is_playable = length.is_some_and(|length| self.max_size().is_none_or(|limit| length <= limit));
        let Some(size) = self.preload_size().filter(|_| is_playable) else { return };
        let work = entry.first_play(file, || {
            let (library, entry) = (Arc::clone(self), Arc::clone(entry));
            tokio::spawn(async move { library.fill(&entry, Some(file), size, false).await }).map(drop).boxed()
        });
        if let Some(work) = work
            && tokio::time::timeout(PATIENCE, work).await.is_err()
        {
            tracing::warn!("Preload of {} takes too long, playback starts without it", entry.hash());
        }
    }

    fn preload_size(&self) -> Option<u64> {
        let sets = self.store.sets();
        // in f32, as Go does it: clients see the result
        let size = (sets.cache_size as f32 / 100.0 * sets.preload_cache as f32) as i64;
        u64::try_from(size.min(sets.cache_size)).ok().filter(|size| *size > 0)
    }

    async fn fill(&self, entry: &Arc<Entry>, file: Option<usize>, size: u64, probe: bool) {
        entry.set_preload_size(size);
        if entry.stat() == Stat::GettingInfo && !entry.ready().await {
            return;
        }
        let Some(info) = entry.info() else { return };
        if !entry.switch(Stat::Working, Stat::Preload) {
            return;
        }
        let state = Preloading(entry);
        let index = file.filter(|index| info.file(*index).is_some()).unwrap_or(1);
        let Some(file) = info.file(index) else { return };
        let work = async {
            if probe {
                self.probe(entry, index).await;
            }
            let size = size.min(file.length);
            let edge = info.piece_length.max(FILE_END);
            // the rest of the size is for the end of the file
            let start_end = size.checked_sub(edge).unwrap_or(size);
            let end_start = file.length.saturating_sub(edge);
            let start = read(entry, file, 0, start_end);
            let end = async {
                match end_start > start_end {
                    true => read(entry, file, end_start, file.length).await,
                    false => Ok(()),
                }
            };
            for result in <[_; 2]>::from(tokio::join!(start, end)) {
                if let Err(err) = result {
                    tracing::error!("Error preload: {err}");
                }
            }
        };
        tokio::select! {
            () = work => {}
            () = self.report(entry) => {}
        }
        if entry.stat() == Stat::Preload {
            let status = entry.status();
            tracing::info!("End preload: {} Peers: {} / {} [ Seeds: {} ]", status.hash, status.active_peers, status.total_peers, status.connected_seeders);
        }
        drop(state);
    }

    /// Logs the progress until the preload is cancelled.
    async fn report(&self, entry: &Entry) {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if entry.stat() != Stat::Preload {
                return tracing::info!("Preload cancelled");
            }
            let status = entry.status();
            tracing::info!(
                "Preload: {} {} / {} Speed: {} Peers: {} / {} [ Seeds: {} ]",
                status.hash,
                format_bytes(status.preloaded_bytes as f64),
                format_bytes(status.preload_size as f64),
                format_bytes(status.download_speed),
                status.active_peers,
                status.total_peers,
                status.connected_seeders,
            );
            entry.extend(self.disconnect_timeout().min(Duration::from_secs(60)));
        }
    }

    /// Finds out bit rate and duration, which clients show while they wait.
    async fn probe(&self, entry: &Entry, index: usize) {
        if !ffprobe::exists() {
            return;
        }
        if let Ok(media) = ffprobe::probe(&format!("{}/play/{}/{index}", self.own_url, entry.hash())).await {
            let format = media.format.unwrap_or_default();
            entry.set_media(format.bit_rate, format.duration.parse().unwrap_or(0.0));
        }
    }
}

/// Reads a part of the file, so that it gets into the cache.
async fn read(entry: &Entry, file: &TorrentFile, start: u64, end: u64) -> io::Result<()> {
    let kind = ReaderKind::Preload { end: file.offset + end };
    let mut reader = entry.torrent.reader_at(file, kind, start).ok_or(io::ErrorKind::NotConnected)?;
    let mut left = end - start;
    while left > 0 {
        let data = reader.next_chunk(usize::try_from(left).unwrap_or(usize::MAX).min(1 << 20)).await?;
        if data.is_empty() {
            break;
        }
        left -= data.len() as u64;
    }
    Ok(())
}

/// Resets the state when the preload is over.
struct Preloading<'a>(&'a Entry);

impl Drop for Preloading<'_> {
    fn drop(&mut self) {
        self.0.switch(Stat::Preload, Stat::Working);
        self.0.set_media(String::new(), 0.0);
    }
}
