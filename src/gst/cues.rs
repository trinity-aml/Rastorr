//! The index of a Matroska film: when its key frames are. Segments that are cut there start
//! exactly where the playlist says.

use crate::http_client;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_RANGE, RANGE};
use std::ops::Range;
use std::time::Duration;

const EBML: u64 = 0x1A45_DFA3;
const SEGMENT: u64 = 0x1853_8067;
const SEEK_HEAD: u64 = 0x114D_9B74;
const SEEK: u64 = 0x4DBB;
const SEEK_ID: u64 = 0x53AB;
const SEEK_POSITION: u64 = 0x53AC;
const INFO: u64 = 0x1549_A966;
const TIMESTAMP_SCALE: u64 = 0x2A_D7B1;
const TRACKS: u64 = 0x1654_AE6B;
const TRACK_ENTRY: u64 = 0xAE;
const TRACK_NUMBER: u64 = 0xD7;
const TRACK_TYPE: u64 = 0x83;
const CUES: u64 = 0x1C53_BB6B;
const CUE_POINT: u64 = 0xBB;
const CUE_TIME: u64 = 0xB3;
const CUE_TRACK_POSITIONS: u64 = 0xB7;
const CUE_TRACK: u64 = 0xF7;
const CUE_CLUSTER_POSITION: u64 = 0xF1;

const VIDEO: u64 = 1;
const DEFAULT_SCALE: u64 = 1_000_000;
/// How much of the start of a film is read
const START: u64 = 4 << 20;
const MAX_METADATA: u64 = 8 << 20;
const MAX_CUES: u64 = 64 << 20;
const MAX_POINTS: usize = 1_000_000;
const TIMEOUT: Duration = Duration::from_secs(45);

/// Segments between the key frames of a film, in nanoseconds
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timeline {
    pub segments: Vec<Range<u64>>,
    /// The duration of the longest segment
    pub longest: u64,
    /// How exact the times are
    pub scale: u64,
}

impl Timeline {
    /// Makes segments of the times of key frames.
    fn new(mut times: Vec<u64>, scale: u64, duration: u64) -> Option<Self> {
        if times.len() < 2 {
            return None;
        }
        times.push(duration);
        times.sort_unstable();
        times.dedup();
        let segments: Vec<_> = times.windows(2).map(|pair| pair[0]..pair[1]).collect();
        let longest = segments.iter().map(|part| part.end - part.start).max()?;
        Some(Self { segments, longest, scale })
    }
}

const WARM_START: u64 = 512 << 10;
const WARM_END: u64 = 256 << 10;
const WARM_LIMIT: Duration = Duration::from_secs(45);

/// Reads the index of a film, if it has one. `size` may be 0 if it is not known.
pub async fn read(url: &str, size: u64, duration: u64) -> Option<Timeline> {
    if duration == 0 {
        return None;
    }
    tokio::time::timeout(TIMEOUT, File { url, size }.timeline(duration)).await.ok()?
}

/// Reads the start and the end of a film, where it says what it consists of. That makes the
/// torrent load them first. Returns whether there is anything.
pub async fn warm_up(url: &str, size: u64) -> bool {
    let read = async {
        let file = File { url, size };
        let is_there = file.range(0, if size > 0 { WARM_START.min(size) } else { WARM_START }).await.is_some_and(|data| !data.is_empty());
        if is_there && size > WARM_START + WARM_END {
            let _ = file.range(size - WARM_END, WARM_END).await;
        }
        is_there
    };
    tokio::time::timeout(WARM_LIMIT, read).await.unwrap_or(false)
}

struct File<'a> {
    url: &'a str,
    size: u64,
}

impl File<'_> {
    async fn timeline(&self, duration: u64) -> Option<Timeline> {
        let start = self.range(0, if self.size > 0 { START.min(self.size) } else { START }).await?;
        let (segment, facts) = Facts::read(&start)?;
        let (mut video, mut scale) = (facts.video, facts.scale);
        if let (None, Some(position)) = (video, facts.position(TRACKS)) {
            video = self.element(segment, position, TRACKS, MAX_METADATA).await.and_then(|data| video_track(&data));
        }
        if let Some(position) = facts.position(INFO) {
            let info = self.element(segment, position, INFO, MAX_METADATA).await;
            scale = info.and_then(|data| timestamp_scale(&data)).or(scale);
        }
        let cues = self.element(segment, facts.position(CUES)?, CUES, MAX_CUES).await?;
        timeline(&cues, video?, scale.unwrap_or(DEFAULT_SCALE), duration)
    }

    /// The content of an element. Positions in Matroska count from the start of the segment.
    async fn element(&self, segment: u64, position: u64, id: u64, limit: u64) -> Option<Vec<u8>> {
        let start = segment.checked_add(position)?;
        let left = if self.size > 0 { self.size.checked_sub(start)? } else { u64::MAX };
        let header = Header::read(&self.range(start, left.min(16)).await?)?;
        let size = header.size.filter(|size| *size <= limit && header.id == id)?;
        let total = header.len as u64 + size;
        if total > left {
            return None;
        }
        let mut data = self.range(start, total).await?;
        (data.len() as u64 == total).then(|| data.split_off(header.len))
    }

    /// Reads a part of the film. It is shorter if the film ends there.
    async fn range(&self, start: u64, len: u64) -> Option<Vec<u8>> {
        let end = start.checked_add(len.checked_sub(1)?)?;
        let request = http_client::shared().get(self.url).header(ACCEPT_ENCODING, "identity");
        let mut response = request.header(RANGE, format!("bytes={start}-{end}")).send().await.ok()?;
        let is_right = match response.status() {
            StatusCode::PARTIAL_CONTENT => {
                let range = response.headers().get(CONTENT_RANGE).and_then(|value| value.to_str().ok());
                range.is_some_and(|range| range.starts_with(&format!("bytes {start}-")))
            }
            StatusCode::OK => start == 0,
            _ => false,
        };
        let len = usize::try_from(len).ok().filter(|_| is_right)?;
        let mut data = Vec::new();
        while data.len() < len {
            // the end of the film, if its size is not known
            let Some(chunk) = response.chunk().await.ok()? else { break };
            data.extend_from_slice(&chunk[..chunk.len().min(len - data.len())]);
        }
        Some(data)
    }
}

/// What the start of a film tells
#[derive(Default)]
struct Facts {
    positions: Vec<(u64, u64)>,
    scale: Option<u64>,
    /// The number of the video track
    video: Option<u64>,
}

impl Facts {
    /// Also returns where the content of the segment starts.
    fn read(data: &[u8]) -> Option<(u64, Self)> {
        let ebml = Header::read(data).filter(|header| header.id == EBML)?;
        let start = ebml.len + usize::try_from(ebml.size?).ok()?;
        let segment = Header::read(data.get(start..)?).filter(|header| header.id == SEGMENT)?;
        let start = start + segment.len;
        let mut facts = Self::default();
        for (id, content) in known(&data[start..]) {
            match id {
                SEEK_HEAD => facts.add_positions(content),
                INFO => facts.scale = timestamp_scale(content).or(facts.scale),
                TRACKS => facts.video = video_track(content),
                _ => {}
            }
        }
        Some((start as u64, facts))
    }

    fn add_positions(&mut self, data: &[u8]) {
        for (_, seek) in known(data).filter(|(id, _)| *id == SEEK) {
            let (mut target, mut position) = (None, None);
            for (id, content) in known(seek) {
                match id {
                    SEEK_ID if content.len() <= 4 => target = unsigned(content),
                    SEEK_POSITION => position = unsigned(content),
                    _ => {}
                }
            }
            self.positions.extend(target.zip(position));
        }
    }

    fn position(&self, id: u64) -> Option<u64> {
        self.positions.iter().find(|(target, _)| *target == id).map(|(_, position)| *position)
    }
}

fn timestamp_scale(info: &[u8]) -> Option<u64> {
    let (_, content) = known(info).find(|(id, _)| *id == TIMESTAMP_SCALE)?;
    unsigned(content).filter(|scale| *scale > 0)
}

fn video_track(tracks: &[u8]) -> Option<u64> {
    known(tracks).filter(|(id, _)| *id == TRACK_ENTRY).find_map(|(_, entry)| {
        let field = |name: u64| known(entry).filter(|(id, _)| *id == name).last().and_then(|(_, content)| unsigned(content));
        field(TRACK_NUMBER).filter(|number| *number > 0 && field(TRACK_TYPE) == Some(VIDEO))
    })
}

fn timeline(cues: &[u8], video: u64, scale: u64, duration: u64) -> Option<Timeline> {
    let mut times = Vec::new();
    for element in elements(cues) {
        let (id, point) = element?;
        let time = if id == CUE_POINT { cue_time(point, video) } else { None };
        times.extend(time.and_then(|time| time.checked_mul(scale)).filter(|time| *time < duration));
        if times.len() > MAX_POINTS {
            return None;
        }
    }
    Timeline::new(times, scale, duration)
}

/// The time of a point, if it is one of the video track.
fn cue_time(point: &[u8], video: u64) -> Option<u64> {
    let (mut time, mut is_video) = (None, false);
    for element in elements(point) {
        match element? {
            (CUE_TIME, content) => time = unsigned(content),
            (CUE_TRACK_POSITIONS, content) => is_video |= is_position_of(content, video).unwrap_or(false),
            _ => {}
        }
    }
    time.filter(|_| is_video)
}

fn is_position_of(positions: &[u8], video: u64) -> Option<bool> {
    let (mut track, mut cluster) = (None, None);
    for element in elements(positions) {
        match element? {
            (CUE_TRACK, content) => track = unsigned(content),
            (CUE_CLUSTER_POSITION, content) => cluster = unsigned(content),
            _ => {}
        }
    }
    Some(track == Some(video) && cluster.is_some())
}

// ----- EBML

struct Header {
    id: u64,
    len: usize,
    /// `None` if the element goes on to an unknown end
    size: Option<u64>,
}

impl Header {
    fn read(data: &[u8]) -> Option<Self> {
        let id_len = number_len(*data.first()?, 4)?;
        let id = unsigned(data.get(..id_len)?)?;
        let size_len = number_len(*data.get(id_len)?, 8)?;
        let mask = (1 << (7 * size_len)) - 1;
        let size = unsigned(data.get(id_len..id_len + size_len)?)? & mask;
        Some(Self { id, len: id_len + size_len, size: (size != mask).then_some(size) })
    }
}

/// The zeros at the start of a number tell its length.
fn number_len(first: u8, max: usize) -> Option<usize> {
    Some(first.leading_zeros() as usize + 1).filter(|len| *len <= max)
}

fn unsigned(data: &[u8]) -> Option<u64> {
    let is_number = (1..=8).contains(&data.len());
    is_number.then(|| data.iter().fold(0, |value, byte| value << 8 | u64::from(*byte)))
}

/// The elements in some data. The first that is damaged or not complete is `None` and the last.
fn elements(mut data: &[u8]) -> impl Iterator<Item = Option<(u64, &[u8])>> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let element = split_element(data);
        data = element.map_or(&[], |(_, _, rest)| rest);
        Some(element.map(|(id, content, _)| (id, content)))
    })
}

fn split_element(data: &[u8]) -> Option<(u64, &[u8], &[u8])> {
    let header = Header::read(data)?;
    let (content, rest) = data.get(header.len..)?.split_at_checked(usize::try_from(header.size?).ok()?)?;
    Some((header.id, content, rest))
}

/// The elements up to the first that is damaged or not complete.
fn known(data: &[u8]) -> impl Iterator<Item = (u64, &[u8])> {
    elements(data).map_while(|element| element)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::{serve, serve_with};

    fn element(id: u64, content: &[u8]) -> Vec<u8> {
        let id: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|byte| *byte == 0).collect();
        let size = 1 << 28 | u32::try_from(content.len()).unwrap();
        [&id, &size.to_be_bytes()[..], content].concat()
    }

    fn number(id: u64, value: u32) -> Vec<u8> {
        element(id, &value.to_be_bytes())
    }

    fn point(time: u32, track: u32) -> Vec<u8> {
        let positions = [number(CUE_TRACK, track), number(CUE_CLUSTER_POSITION, 0)].concat();
        element(CUE_POINT, &[number(CUE_TIME, time), element(CUE_TRACK_POSITIONS, &positions)].concat())
    }

    /// A film whose index is at its end, behind `gap` bytes of something else. The tracks are
    /// there too if `is_far`.
    fn film(gap: usize, is_far: bool) -> Vec<u8> {
        let audio = element(TRACK_ENTRY, &[number(TRACK_NUMBER, 1), number(TRACK_TYPE, 2)].concat());
        let video = element(TRACK_ENTRY, &[number(TRACK_NUMBER, 2), number(TRACK_TYPE, 1)].concat());
        let tracks = element(TRACKS, &[audio, video].concat());
        let info = element(INFO, &number(TIMESTAMP_SCALE, 1_000_000));
        // the track with number 1 is not the video, and the order does not matter
        let cues = [point(4000, 2), point(1000, 1), point(0, 2), point(1500, 2), point(99_000, 2)].concat();
        let cues = element(CUES, &cues);
        let seek = |id: u64, position: usize| {
            let id = u32::try_from(id).unwrap();
            element(SEEK, &[number(SEEK_ID, id), number(SEEK_POSITION, u32::try_from(position).unwrap())].concat())
        };
        let head_len = element(SEEK_HEAD, &[seek(CUES, 0), seek(TRACKS, 0)].concat()).len();
        let near = if is_far { info.clone() } else { [info.clone(), tracks.clone()].concat() };
        let end = head_len + near.len() + element(0xEC, &vec![0; gap]).len();
        let head = element(SEEK_HEAD, &[seek(CUES, end), seek(TRACKS, end + cues.len())].concat());
        let content = [head, near, element(0xEC, &vec![0; gap]), cues, tracks].concat();
        [element(EBML, b"head"), element(SEGMENT, &content)].concat()
    }

    fn expected() -> Timeline {
        let second = 1_000_000_000;
        Timeline { segments: vec![0..1_500_000_000, 1_500_000_000..4 * second, 4 * second..10 * second], longest: 6 * second, scale: 1_000_000 }
    }

    #[tokio::test]
    async fn finds_the_index_at_the_end() {
        for (gap, is_far) in [(0, false), (100, true), (5 << 20, false), (5 << 20, true)] {
            let film = film(gap, is_far);
            let size = film.len() as u64;
            let url = serve(film).await;
            for size in [size, 0] {
                assert_eq!(read(&url, size, 10_000_000_000).await, Some(expected()), "{gap} {is_far} {size}");
            }
            assert_eq!(read(&url, size, 0).await, None);
            assert_eq!(read(&url, size - 200, 10_000_000_000).await, None, "the file is shorter than its index");
        }
    }

    #[tokio::test]
    async fn the_start_and_the_end_are_loaded() {
        use std::sync::{Arc, Mutex};
        let asked = Arc::new(Mutex::new(0));
        let count = Arc::clone(&asked);
        let url = serve_with(move |_| {
            *count.lock().unwrap() += 1;
            (200, "x".repeat(100))
        })
        .await;
        assert!(warm_up(&url, 100).await && *asked.lock().unwrap() == 1, "a small film is read at once");
        assert!(warm_up(&url, 10 << 20).await && *asked.lock().unwrap() == 3);
        let url = serve_with(|_| (503, String::new())).await;
        assert!(!warm_up(&url, 0).await);
    }

    #[tokio::test]
    async fn films_without_an_index() {
        let whole = film(0, false);
        for data in [b"RIFF".to_vec(), whole[..100].to_vec(), vec![]] {
            let size = data.len() as u64;
            assert_eq!(read(&serve(data).await, size, 10_000_000_000).await, None);
        }
        assert_eq!(read("http://127.0.0.1:1/", 0, 1).await, None);
    }

    #[test]
    fn damaged_indexes_are_not_used() {
        let cues = [point(0, 1), point(1000, 1)].concat();
        assert_eq!(timeline(&cues, 1, 1000, 5_000_000).unwrap().segments, [0..1_000_000, 1_000_000..5_000_000]);
        assert_eq!(timeline(&cues, 2, 1000, 5_000_000), None, "of another track");
        assert_eq!(timeline(&cues[..cues.len() - 1], 1, 1000, 5_000_000), None, "cut off");
        assert_eq!(timeline(&cues, 1, 1000, 900_000), None, "all but one are after the end");
        assert_eq!(timeline(&cues, 1, u64::MAX, 5_000_000), None, "the time is too large");
    }

    #[test]
    fn numbers_of_any_length() {
        let header = |data: &[u8]| Header::read(data).map(|header| (header.id, header.len, header.size));
        assert_eq!(header(&[0xBB, 0x85]), Some((0xBB, 2, Some(5))));
        assert_eq!(header(&[0x4D, 0xBB, 0x40, 0x05]), Some((0x4DBB, 4, Some(5))));
        assert_eq!(header(&[0xBB, 0xFF]), Some((0xBB, 2, None)), "an unknown size");
        assert_eq!(header(&[0xBB, 1, 0, 0, 0, 0, 0, 0, 7]), Some((0xBB, 9, Some(7))));
        assert_eq!(header(&[0xBB, 1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]), Some((0xBB, 9, None)));
        assert_eq!(header(&[0x08, 0, 0, 0, 0, 0x81]), None, "a name has at most four bytes");
        assert_eq!(header(&[0xBB, 0, 1]), None);
    }
}
