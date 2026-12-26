//! What is watched and changed inside of a pipeline while data flows.

use super::discover::VideoCodec;
use super::ffi::{Caps, Event, NO_TIME, Object, PROBE_BUFFER, PROBE_EVENT_DOWNSTREAM, Passing, Probe, Verdict};
use super::film::Film;
use portable_atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

fn find_pad(pipeline: &Object, element: &str, pad: &str) -> Option<Object> {
    pipeline.child(element)?.pad(pad)
}

/// Finds out where the video really starts after a jump: that is seldom exactly where it was
/// meant to.
pub struct VideoStart {
    found: Arc<AtomicU64>,
    _probe: Probe,
}

struct Start {
    earliest: u64,
    found: Arc<AtomicU64>,
}

impl VideoStart {
    pub fn watch(pipeline: &Object, film: &Film, requested: u64) -> Option<Self> {
        let found = Arc::new(AtomicU64::new(NO_TIME));
        // what is further back is left over from before the jump
        let state = Start { earliest: requested.saturating_sub(film.longest_segment()), found: Arc::clone(&found) };
        let probe = find_pad(pipeline, "mq", "src_0")?.add_probe(PROBE_EVENT_DOWNSTREAM | PROBE_BUFFER, find_start, state)?;
        Some(Self { found, _probe: probe })
    }

    /// The time in nanoseconds, once
    pub fn take(&self) -> Option<u64> {
        Some(self.found.swap(NO_TIME, Ordering::AcqRel)).filter(|time| *time != NO_TIME)
    }
}

fn find_start(state: &Start, passing: &mut Passing<'_>) -> Verdict {
    let event = passing.event();
    let time = match &event {
        Some(Event::Segment { start, time }) => Some(if *time == NO_TIME { *start } else { *time }).filter(|time| *time != NO_TIME),
        Some(_) => None,
        None => passing.time(),
    };
    match time.filter(|time| *time >= state.earliest) {
        Some(time) => {
            state.found.store(time, Ordering::Release);
            // the first picture is exact, there is nothing more to learn
            if event.is_none() { Verdict::Remove } else { Verdict::Pass }
        }
        None => Verdict::Pass,
    }
}

struct Clip {
    /// Where the video has to start, or [`NO_TIME`]
    requested: u64,
    start: AtomicU64,
}

/// Drops pictures from before a jump. They belong to a segment that was not asked for, and only
/// decoders can do without showing them. `is_exact` if the film has an index.
pub fn clip_video(pipeline: &Object, film: &Film, requested: u64, is_exact: bool) -> Option<Probe> {
    if film.is_transcoded() || !matches!(film.probe.video_codec(), Some(VideoCodec::H264 | VideoCodec::H265)) {
        return None;
    }
    let requested = if is_exact { requested } else { NO_TIME };
    let state = Clip { requested, start: AtomicU64::new(requested) };
    find_pad(pipeline, "video_timestamper", "src")?.add_probe(PROBE_EVENT_DOWNSTREAM | PROBE_BUFFER, clip, state)
}

fn clip(state: &Clip, passing: &mut Passing<'_>) -> Verdict {
    match passing.event() {
        Some(Event::FlushStart) => state.start.store(state.requested, Ordering::Release),
        Some(Event::Segment { start, .. }) => {
            let start = if state.requested == NO_TIME { start } else { start.max(state.requested) };
            state.start.store(start, Ordering::Release);
        }
        Some(_) => {}
        None => {
            let start = state.start.load(Ordering::Acquire);
            if start != NO_TIME && passing.shown_at().is_some_and(|time| time < start) {
                return Verdict::Drop;
            }
        }
    }
    Verdict::Pass
}

/// Keeps what the start of the film says about HDR. Later pictures can say less, and the muxer
/// would start a new file then.
pub fn keep_hdr(pipeline: &Object) -> Option<Probe> {
    find_pad(pipeline, "video_timestamper", "src")?.add_probe(PROBE_EVENT_DOWNSTREAM, copy_hdr, Mutex::new(None))
}

fn copy_hdr(first: &Mutex<Option<Caps>>, passing: &mut Passing<'_>) -> Verdict {
    if !matches!(passing.event(), Some(Event::Caps)) {
        return Verdict::Pass;
    }
    let Some(mut caps) = passing.caps() else { return Verdict::Pass };
    let mut first = first.lock().unwrap_or_else(PoisonError::into_inner);
    match &*first {
        None => *first = Some(caps),
        Some(first) => {
            for field in [c"mastering-display-info", c"content-light-level"] {
                caps.copy_field(field, first);
            }
            passing.replace_caps(&caps);
        }
    }
    Verdict::Pass
}
