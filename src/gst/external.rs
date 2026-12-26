//! Subtitles in files next to the film. The server itself finds them and turns them into WebVTT,
//! see `/subs/`; here they become further tracks of the playlist.

use super::film::Film;
use super::playlist::subtitle_name;
use super::subtitles::Store;
use crate::http_client;
use reqwest::StatusCode;
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// Tracks inside of the film have small numbers.
const FIRST_INDEX: usize = 1000;
const MAX_TRACKS: usize = 16;
const MAX_LIST: usize = 1 << 20;
const MAX_FILE: usize = 4 << 20;
const TIMEOUT: Duration = Duration::from_secs(15);
/// How often files are tried again that may just not have been loaded yet
const MAX_ATTEMPTS: u32 = 3;

#[derive(Clone)]
pub struct Track {
    pub index: usize,
    pub name: String,
    pub language: String,
    pub store: Arc<Store>,
}

#[derive(Default)]
pub struct Loader {
    is_done: bool,
    failures: u32,
}

/// What `/subs/` says about a file
#[derive(Default, Deserialize)]
#[serde(default)]
struct Listed {
    index: i64,
    name: String,
    title: String,
    lang: String,
}

#[derive(Debug, thiserror::Error)]
enum LoadError {
    #[error("status {0}")]
    Status(StatusCode),
    #[error(transparent)]
    Fetch(#[from] http_client::FetchError),
    #[error("decode subtitle list: {0}")]
    List(#[from] serde_json::Error),
}

impl LoadError {
    /// Whether it would be the same the next time.
    fn is_final(&self) -> bool {
        match self {
            Self::Status(status) => {
                status.is_client_error() && !matches!(*status, StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS)
            }
            Self::Fetch(http_client::FetchError::TooLarge(_)) => true,
            Self::Fetch(_) | Self::List(_) => false,
        }
    }
}

impl Loader {
    /// Loads the tracks from the address of the list. `None` if there is nothing new.
    pub async fn load(&mut self, url: &str, film: &Film) -> Option<Vec<Track>> {
        if self.is_done {
            return None;
        }
        let loading = tokio::time::timeout(TIMEOUT, load(url));
        let (mut tracks, failed) = match loading.await {
            Ok(Ok(loaded)) => loaded,
            Ok(Err(err)) => {
                tracing::warn!("[GStreamer] external subtitles for {}/{}: {err}", film.id, film.file);
                return None;
            }
            Err(_) => {
                tracing::warn!("[GStreamer] external subtitles for {}/{}: timeout", film.id, film.file);
                return None;
            }
        };
        make_names_unique(&mut tracks, film.subtitles().map(subtitle_name).collect());
        self.failures += u32::from(failed > 0);
        self.is_done = failed == 0 || self.failures >= MAX_ATTEMPTS;
        if failed > 0 && self.is_done {
            tracing::warn!("[GStreamer] external subtitles for {}/{}: giving up on {failed} track(s)", film.id, film.file);
        }
        Some(tracks)
    }
}

async fn get(url: &str, limit: usize) -> Result<Vec<u8>, LoadError> {
    let answer = http_client::shared().get(url).send().await.map_err(http_client::FetchError::from)?;
    if answer.status() != StatusCode::OK {
        return Err(LoadError::Status(answer.status()));
    }
    Ok(http_client::read_body(answer, limit).await?)
}

/// Also tells how many tracks may be there the next time.
async fn load(url: &str) -> Result<(Vec<Track>, usize), LoadError> {
    let list: Option<Vec<Listed>> = serde_json::from_slice(&get(url, MAX_LIST).await?)?;
    let (mut tracks, mut failed) = (Vec::new(), 0);
    for (number, listed) in list.unwrap_or_default().into_iter().take(MAX_TRACKS).enumerate() {
        let vtt = match get(&format!("{url}?track={}&format=vtt", listed.index), MAX_FILE).await {
            Ok(vtt) => vtt,
            Err(err) => {
                tracing::warn!("[GStreamer] external subtitle {:?}: {err}", listed.name);
                failed += usize::from(!err.is_final());
                continue;
            }
        };
        let Some(store) = Store::complete(&String::from_utf8_lossy(&vtt)) else { continue };
        let names = [listed.title, listed.name].into_iter().find(|name| !name.is_empty());
        tracks.push(Track {
            index: FIRST_INDEX + number,
            name: names.unwrap_or_else(|| format!("Subtitle {}", number + 1)),
            language: listed.lang,
            store: Arc::new(store),
        });
    }
    Ok((tracks, failed))
}

/// Players tell tracks apart by their names.
fn make_names_unique(tracks: &mut [Track], mut used: HashSet<String>) {
    for track in tracks {
        if used.contains(&track.name) {
            let numbered = (2..).map(|number| format!("{} ({number})", track.name)).find(|name| !used.contains(name));
            track.name = numbered.unwrap_or_default();
        }
        used.insert(track.name.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::super::film::tests::film;
    use super::super::tests::serve_with;
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    const VTT: &str = "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nhello\n";

    fn names(tracks: &[Track]) -> Vec<(usize, &str, &str)> {
        tracks.iter().map(|track| (track.index, track.name.as_str(), track.language.as_str())).collect()
    }

    #[tokio::test]
    async fn loads_the_files_next_to_a_film() {
        let requests = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&requests);
        let url = serve_with(move |path| {
            counter.fetch_add(1, Ordering::Relaxed);
            let list = r#"[{"index":0,"name":"a.srt","title":"","lang":"ru"},{"index":1,"title":"Full \"text\"","format":"srt"},
                {"index":2,"name":"empty.srt"},{"index":3,"name":"picture.ass"},{"index":4,"title":"Full \"text\""},{"index":5}]"#;
            match path {
                "/subs/abc/2" => (200, list.to_owned()),
                "/subs/abc/2?track=2&format=vtt" => (200, "WEBVTT\n\n".to_owned()),
                "/subs/abc/2?track=3&format=vtt" => (422, String::new()),
                _ => (200, VTT.to_owned()),
            }
        })
        .await;
        let mut loader = Loader::default();
        let url = format!("{url}/subs/abc/2");
        let tracks = loader.load(&url, &film("H.264")).await.unwrap();
        let want = [(1000, "a.srt", "ru"), (1001, "Full \"text\" (2)", ""), (1004, "Full \"text\" (3)", ""), (1005, "Subtitle 6", "")];
        assert_eq!(names(&tracks), want);
        assert!(tracks[0].store.segment(&(0..3_000_000_000)).contains("hello"));
        assert!(tracks[0].store.wait(u64::MAX, Duration::ZERO).await);
        assert!(loader.load(&url, &film("H.264")).await.is_none(), "all has been loaded");
        assert_eq!(requests.load(Ordering::Relaxed), 7);
    }

    #[tokio::test]
    async fn tries_again_what_may_come_later() {
        let url = serve_with(|path| match path {
            "/list" => (200, r#"[{"index":0,"name":"late"},{"index":1,"name":"there"}]"#.to_owned()),
            "/list?track=0&format=vtt" => (503, String::new()),
            _ => (200, VTT.to_owned()),
        })
        .await;
        let mut loader = Loader::default();
        for _ in 0..MAX_ATTEMPTS {
            let tracks = loader.load(&format!("{url}/list"), &film("H.264")).await.unwrap();
            assert_eq!(names(&tracks), [(1001, "there", "")]);
        }
        assert!(loader.load(&format!("{url}/list"), &film("H.264")).await.is_none());

        // without a list it is asked for each time
        let mut loader = Loader::default();
        for _ in 0..=MAX_ATTEMPTS {
            assert!(loader.load("http://127.0.0.1:1/", &film("H.264")).await.is_none());
        }
        assert!(!loader.is_done);
    }

    #[test]
    fn which_failures_are_final() {
        let is_final = |status: u16| LoadError::Status(StatusCode::from_u16(status).unwrap()).is_final();
        assert_eq!([404, 422, 408, 429, 500, 503].map(is_final), [true, true, false, false, false, false]);
        assert!(LoadError::Fetch(http_client::FetchError::TooLarge(1)).is_final());
    }
}
