//! Runs the pipeline of a film and takes segments from it. Everything here may block.

use super::Error;
use super::ffi::{
    Change, MESSAGE_ASYNC_DONE, MESSAGE_EOS, MESSAGE_ERROR, NO_TIME, Notice, Object, Probe, SEEK_ACCURATE, SEEK_FLUSH, SEEK_KEY_UNIT,
    SEEK_SNAP_AFTER, State,
};
use super::film::Film;
use super::mp4::{Reader, Segment, Variant};
use super::pads::{VideoStart, clip_video, keep_hdr};
use super::runtime::{self, Runtime};
use super::subtitles::Store;
use super::{encoder, pipeline};
use bytes::Bytes;
use portable_atomic::AtomicU64;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

/// How long a request waits, for data and for the pipeline to get ready for them
const REQUEST_LIMIT: Duration = Duration::from_secs(45);
/// How long the pipeline that is there may take to jump. A new one may still manage it after that.
const REUSE_LIMIT: Duration = Duration::from_secs(10);
/// How long a jump waits to be told that it is done, before the state of the pipeline is asked
const MESSAGE_LIMIT: Duration = Duration::from_secs(5);
const PAUSE_LIMIT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(100);
/// A film that ends earlier than this before its end is damaged, or could not be loaded.
const TAIL: u64 = 120 * 1_000_000_000;
/// How much later than wanted an exact jump may end
const MAX_DRIFT: u64 = 500_000_000;
/// Differences of less than a millisecond are not worth a jump.
const SAME_TIME: u64 = 1_000_000;

/// Until when the work for a request may go on: as long as somebody waits for it, and not forever
pub struct Patience {
    cancel: CancellationToken,
    end: Instant,
}

impl Patience {
    pub fn new(cancel: CancellationToken) -> Self {
        Self { cancel, end: Instant::now() + REQUEST_LIMIT }
    }

    /// The same for a part of the work, which may not take longer than this.
    fn at_most(&self, limit: Duration) -> Self {
        Self { cancel: self.cancel.clone(), end: self.end.min(Instant::now() + limit) }
    }

    fn is_over(&self) -> bool {
        Instant::now() >= self.end
    }

    /// Repeats something that waits for a short time until it has a result. That may need data that
    /// the torrent does not have yet.
    fn wait<T>(&self, mut step: impl FnMut(Duration) -> Option<T>) -> Result<Option<T>, Error> {
        loop {
            if let Some(result) = step(POLL) {
                return Ok(Some(result));
            }
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if self.is_over() {
                return Ok(None);
            }
        }
    }
}

/// What requests need without waiting for the pipeline
#[derive(Default)]
pub struct Output {
    init: RwLock<Option<(Bytes, Option<Variant>)>>,
    subtitles: RwLock<HashMap<usize, Arc<Store>>>,
}

impl Output {
    /// The start of the MP4 file, and what it says about the video
    pub fn init(&self) -> Option<(Bytes, Option<Variant>)> {
        self.init.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn subtitles(&self, track: usize) -> Option<Arc<Store>> {
        self.subtitles.read().unwrap_or_else(PoisonError::into_inner).get(&track).cloned()
    }

    pub fn has_init(&self) -> bool {
        self.init.read().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    fn set_init(&self, init: Option<Bytes>) {
        let init = init.map(|data| {
            let variant = Variant::read(&data);
            (data, variant)
        });
        *self.init.write().unwrap_or_else(PoisonError::into_inner) = init;
    }

    fn set_subtitles(&self, stores: HashMap<usize, Arc<Store>>) {
        let previous = std::mem::replace(&mut *self.subtitles.write().unwrap_or_else(PoisonError::into_inner), stores);
        previous.values().for_each(|store| store.close());
    }
}

/// A pipeline has something to say while nobody may be asking.
pub struct Signal {
    /// Which run of the pipeline it is about
    run: u64,
    is_error: bool,
}

struct Pipeline {
    video_start: Option<VideoStart>,
    clip: Option<Probe>,
    _hdr: Option<Probe>,
    sink: Object,
    subtitles: Vec<(Object, Arc<Store>)>,
    bus: Object,
    element: Object,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.element.set_state(State::Null);
    }
}

pub struct Runner {
    film: Arc<Film>,
    output: Arc<Output>,
    runtime: &'static Runtime,
    signals: UnboundedSender<Signal>,
    /// Counts starts and jumps, so that signals from before can be told apart
    run: Arc<AtomicU64>,
    audio: i64,
    pipeline: Option<Pipeline>,
    reader: Reader,
    /// Whether the pipeline has been started, or the start has failed
    is_playing: bool,
    is_frozen: bool,
    /// Where in the film the last segment ended, in nanoseconds
    position: u64,
    /// Where the last jump went
    jump: u64,
    /// The last segment, and its number once somebody has asked for it
    ready: Option<(Option<usize>, Segment)>,
}

impl Runner {
    pub fn new(film: Arc<Film>, output: Arc<Output>, signals: UnboundedSender<Signal>) -> Result<Self, Error> {
        let runtime = runtime::load(&film.config).map_err(|err| Error::Runtime(err.to_owned()))?;
        if film.is_tone_mapped() && !runtime.api.has_element("hdrtonemap") {
            return Err(Error::NoToneMapping);
        }
        let mut runner = Self {
            audio: film.audio,
            reader: new_reader(&film),
            film,
            output,
            runtime,
            signals,
            run: Arc::default(),
            pipeline: None,
            is_playing: false,
            is_frozen: false,
            position: 0,
            jump: 0,
            ready: None,
        };
        runner.prepare();
        Ok(runner)
    }

    pub fn is_frozen(&self) -> bool {
        self.is_frozen
    }

    /// Whether this segment was the last one and is still there.
    pub fn has(&self, index: usize) -> bool {
        matches!(self.ready, Some((Some(ready), _)) if ready == index)
    }

    /// Makes places for the subtitles if there are none.
    fn prepare(&mut self) {
        let stores = &self.output.subtitles;
        if stores.read().unwrap_or_else(PoisonError::into_inner).is_empty() {
            self.output.set_subtitles(self.film.subtitles().map(|track| (track.index, Arc::default())).collect());
        }
    }

    fn for_subtitles(&self, function: impl Fn(&Store)) {
        self.output.subtitles.read().unwrap_or_else(PoisonError::into_inner).values().for_each(|store| function(store));
    }

    fn set_start(&mut self, time: u64) {
        self.reader.reset(time);
        self.position = time;
        self.jump = time;
        self.for_subtitles(|store| store.reset(time));
    }

    // ----- requests

    /// Goes to another time of the film.
    pub fn seek(&mut self, time: u64, patience: &Patience) -> Result<(), Error> {
        self.prepare();
        self.ready = None;
        self.for_subtitles(|store| store.reset(time));
        let id = &self.film.id;
        tracing::debug!("[GStreamer] {id}: seek to {:.3}s, reuse={}", seconds(time), self.pipeline.is_some());
        let reused = match &self.pipeline {
            // it may still wait for data that does not come
            Some(pipeline) if !pipeline.pause() => None,
            Some(_) => {
                let result = self.reuse(time, &patience.at_most(REUSE_LIMIT));
                result.inspect_err(|err| tracing::debug!("[GStreamer] {}: a new pipeline is needed: {err}", self.film.id)).ok()
            }
            None => None,
        };
        let result = match reused {
            Some(actual) => Ok(actual),
            None => {
                if self.pipeline.is_some() {
                    self.release();
                }
                self.start(time, patience)
            }
        };
        match result {
            Ok(actual) => {
                tracing::debug!("[GStreamer] {id}: seek to {:.3}s ended at {:.3}s", seconds(time), seconds(actual), id = self.film.id);
                self.set_start(actual);
                self.is_playing = true;
                self.is_frozen = false;
                Ok(())
            }
            Err(Error::Cancelled) => {
                self.freeze_at(time);
                Err(Error::Cancelled)
            }
            Err(err) => {
                tracing::error!("[GStreamer] {}: seek to {:.3}s failed: {err}", self.film.id, seconds(time));
                self.freeze_at(time);
                Err(Error::NotReady)
            }
        }
    }

    /// The first start
    fn begin(&mut self, time: u64, audio: i64, patience: &Patience) -> Result<(), Error> {
        self.audio = audio;
        self.is_playing = true;
        match self.start(time, patience) {
            Ok(actual) => {
                self.set_start(actual);
                Ok(())
            }
            Err(err) => {
                self.freeze_at(time);
                Err(err)
            }
        }
    }

    /// Waits for the start of the MP4 file, playing from a segment on.
    pub fn ensure_init(&mut self, audio: i64, index: usize, patience: &Patience) -> Result<(), Error> {
        self.prepare();
        let time = self.film.start_of(index);
        if self.is_frozen {
            self.seek(time, patience)?;
        } else if !self.is_playing {
            self.begin(time, audio, patience)?;
        } else if index > 0 && self.position.abs_diff(time) > SAME_TIME {
            self.seek(time, patience)?;
        }
        while !self.output.has_init() {
            let is_over = self.pull(patience);
            if is_over != Ok(false) {
                return Err(self.give_up(index, is_over.err().unwrap_or(Error::NotReady)));
            }
        }
        if self.ready.is_some() {
            self.complete(index);
        }
        Ok(())
    }

    /// The next segment. `index` is its number.
    pub fn segment(&mut self, index: usize, audio: i64, patience: &Patience) -> Result<Segment, Error> {
        self.prepare();
        if self.is_frozen {
            self.seek(self.position, patience)?;
        } else if !self.is_playing {
            self.begin(self.film.start_of(index), audio, patience)?;
        }
        if let Some((Some(ready), segment)) = &self.ready
            && *ready == index
        {
            return Ok(segment.clone());
        }
        self.ready = None;
        if let Some(cues) = &self.film.cues {
            let part = cues.segments.get(index).ok_or(Error::Exhausted)?;
            self.reader.set_target(part, self.film.cue_tolerance(cues.scale));
        }
        self.reader.set_last(self.film.is_last(index));
        // there may be enough data for it already
        let mut is_over = self.advance().map(|()| false);
        loop {
            match is_over {
                Err(err) => return Err(self.give_up(index, err)),
                Ok(true) => return self.last_segment(index),
                Ok(false) => {}
            }
            if let Some(segment) = self.complete(index) {
                return Ok(segment);
            }
            is_over = self.pull(patience);
        }
    }

    /// After an error the pipeline is of no use, but it is if only the client has gone or it takes
    /// too long.
    fn give_up(&mut self, index: usize, err: Error) -> Error {
        if !matches!(err, Error::Cancelled | Error::Timeout) {
            self.freeze_at(self.film.start_of(index));
        }
        if err == Error::Timeout { Error::NotReady } else { err }
    }

    fn last_segment(&mut self, index: usize) -> Result<Segment, Error> {
        let rest = self.reader.finish();
        self.take_init();
        match rest {
            Ok(Some(segment)) => {
                self.accept(segment);
                self.complete(index).ok_or(Error::Exhausted)
            }
            Ok(None) => Err(Error::Exhausted),
            Err(err) => {
                tracing::error!("[GStreamer] {}: the end of the film at segment {index}: {err}", self.film.id);
                Err(self.give_up(index, err.into()))
            }
        }
    }

    // ----- data

    /// Takes the next data from the pipeline. `true` if there will be no more.
    fn pull(&mut self, patience: &Patience) -> Result<bool, Error> {
        if patience.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        self.check_bus()?;
        self.drain_subtitles()?;
        if patience.is_over() {
            return Err(Error::Timeout);
        }
        let Some(pipeline) = &self.pipeline else { return Err(Error::Pipeline("gstreamer output is not available".to_owned())) };
        let Some(sample) = pipeline.sink.pull(POLL) else {
            let is_finished = pipeline.sink.is_finished();
            self.check_bus()?;
            if is_finished {
                self.check_end()?;
            }
            return Ok(is_finished);
        };
        if let Some(start) = pipeline.video_start.as_ref().and_then(VideoStart::take) {
            tracing::debug!("[GStreamer] {}: video starts at {:.3}s", self.film.id, seconds(start));
            self.reader.set_offset(start);
            self.position = start;
            self.jump = start;
        }
        sample.read(|data| self.reader.push(data)).map_err(Error::Pipeline)?;
        self.advance()?;
        self.check_bus()?;
        self.drain_subtitles()?;
        Ok(false)
    }

    /// Makes a segment of the data if there is enough.
    fn advance(&mut self) -> Result<(), Error> {
        if self.ready.is_none() {
            let next = self.reader.next();
            self.take_init();
            if let Some(segment) = next? {
                self.accept(segment);
            }
        }
        Ok(())
    }

    fn take_init(&mut self) {
        if let Some(init) = self.reader.take_init() {
            self.output.set_init(Some(init));
        }
    }

    fn accept(&mut self, segment: Segment) {
        self.position = segment.end_ns.max(segment.start_ns);
        self.ready = Some((None, segment));
    }

    /// Gives the segment that is ready a number.
    fn complete(&mut self, index: usize) -> Option<Segment> {
        let (number, segment) = self.ready.as_mut()?;
        *number = Some(index);
        let segment = segment.clone();
        // it has all subtitles with it, as they pass the pipeline together
        let end = self.film.range_of(index).end.max(segment.end_ns);
        self.for_subtitles(|store| store.advance(end));
        Some(segment)
    }

    fn check_bus(&self) -> Result<(), Error> {
        let message = self.pipeline.as_ref().and_then(|pipeline| pipeline.bus.next_message(Duration::ZERO, MESSAGE_ERROR));
        match message {
            Some(Notice::Error(text)) => Err(Error::Pipeline(text)),
            _ => Ok(()),
        }
    }

    /// Checks that the end of the data is the end of the film.
    fn check_end(&self) -> Result<(), Error> {
        let duration = u64::try_from(self.film.probe.duration_ns).unwrap_or(0);
        let earliest = duration.saturating_sub(TAIL);
        if self.position >= earliest {
            return Ok(());
        }
        Err(Error::EarlyEnd { position: seconds(self.position), earliest: seconds(earliest), duration: seconds(duration) })
    }

    fn drain_subtitles(&self) -> Result<(), Error> {
        let longest = self.film.longest_segment();
        for (sink, store) in self.pipeline.iter().flat_map(|pipeline| &pipeline.subtitles) {
            while let Some(sample) = sink.pull(Duration::ZERO) {
                sample.read(|data| store.add(&String::from_utf8_lossy(data), self.jump, longest)).map_err(Error::Pipeline)?;
            }
        }
        Ok(())
    }

    // ----- the pipeline

    /// Makes a pipeline that plays from a time on. Returns where it really starts.
    fn start(&mut self, time: u64, patience: &Patience) -> Result<u64, Error> {
        self.prepare();
        let encoder = |encoding| encoder::find(self.runtime, encoding);
        let description = pipeline::describe(&self.film, self.audio, self.runtime.version, encoder);
        tracing::debug!("[GStreamer] {}: start at {:.3}s: {description}", self.film.id, seconds(time));
        let element = self.runtime.api.parse(&description).map_err(Error::Pipeline)?;
        let missing = |name: &str| Error::Pipeline(format!("{name} is not available"));
        let subtitles = self.film.subtitles().filter_map(|track| {
            Some((element.child(&pipeline::subtitle_sink(track.index))?, self.output.subtitles(track.index)?))
        });
        let mut pipeline = Pipeline {
            video_start: None,
            clip: None,
            _hdr: None,
            sink: element.child("out").ok_or_else(|| missing("appsink element"))?,
            subtitles: subtitles.collect(),
            bus: element.bus().ok_or_else(|| missing("gstreamer bus"))?,
            element,
        };
        if self.film.probe.video_codec() == Some(super::discover::VideoCodec::H265) && !self.film.is_transcoded() {
            pipeline._hdr = Some(keep_hdr(&pipeline.element).ok_or_else(|| missing("HEVC HDR caps probe"))?);
        }
        let actual = if time > 0 {
            pipeline.change_state(State::Paused, patience)?;
            pipeline.jump(&self.film, time, patience)?
        } else {
            0
        };
        let (run, signals) = (Arc::clone(&self.run), self.signals.clone());
        run.fetch_add(1, Ordering::AcqRel);
        pipeline.bus.watch(Box::new(move |kind| {
            if kind == MESSAGE_ERROR || kind == MESSAGE_EOS {
                let _ = signals.send(Signal { run: run.load(Ordering::Acquire), is_error: kind == MESSAGE_ERROR });
            }
        }));
        pipeline.change_state(State::Playing, patience)?;
        self.pipeline = Some(pipeline);
        Ok(actual)
    }

    /// Jumps within the pipeline that is there. It is paused.
    fn reuse(&mut self, time: u64, patience: &Patience) -> Result<u64, Error> {
        self.run.fetch_add(1, Ordering::AcqRel);
        let is_transcoded = self.film.is_transcoded();
        let Some(pipeline) = &mut self.pipeline else { return Err(Error::NotReady) };
        let find = |name: &str| pipeline.element.child(name);
        let mux = find("mux").ok_or_else(|| Error::Pipeline("mp4 mux is not available for seek reset".to_owned()))?;
        let encoder = find("video_encoder").filter(|_| is_transcoded);
        if is_transcoded && encoder.is_none() {
            return Err(Error::Pipeline("video encoder is not available for seek reset".to_owned()));
        }
        // these would go on where they were: the muxer has to write a new start, and the others
        // remember times
        let timestamper = find("video_timestamper");
        let elements = [Some(&pipeline.sink), Some(&mux), timestamper.as_ref(), encoder.as_ref()];
        let reset = |element: Option<&Object>, state: State| element.is_none_or(|element| element.set_state(state) != Change::Failed);
        if !elements.into_iter().all(|element| reset(element, State::Ready))
            || !elements.into_iter().rev().all(|element| reset(element, State::Paused))
        {
            return Err(Error::Pipeline("elements cannot be reset before seek".to_owned()));
        }
        let actual = pipeline.jump(&self.film, time, patience)?;
        self.run.fetch_add(1, Ordering::AcqRel);
        pipeline.change_state(State::Playing, patience)?;
        Ok(actual)
    }

    /// Handles a signal. The pipeline is stopped at once if it cannot go on, not only when
    /// somebody asks for more.
    pub fn on_signal(&mut self, signal: &Signal) {
        if self.pipeline.is_none() || signal.run != self.run.load(Ordering::Acquire) {
            return;
        }
        let state = if signal.is_error { self.check_bus() } else { self.check_end() };
        if let Err(err) = state {
            tracing::error!("[GStreamer] {}: pipeline failed at {:.3}s: {err}", self.film.id, seconds(self.position));
            self.freeze();
        }
    }

    /// Releases everything. The next request starts where it was.
    pub fn freeze(&mut self) {
        self.freeze_at(self.position);
    }

    fn freeze_at(&mut self, time: u64) {
        if self.pipeline.is_some() {
            tracing::debug!("[GStreamer] {}: pipeline is stopped at {:.3}s", self.film.id, seconds(time));
            // the film may stay like this for long
            crate::memory::give_back(&tokio::runtime::Handle::current());
        }
        self.release();
        self.is_playing = false;
        self.is_frozen = true;
        self.position = time;
        self.jump = time;
    }

    fn release(&mut self) {
        self.run.fetch_add(1, Ordering::AcqRel);
        self.pipeline = None;
        self.ready = None;
        self.reader = new_reader(&self.film);
        self.output.set_subtitles(HashMap::new());
        self.output.set_init(None);
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.release();
    }
}

fn new_reader(film: &Film) -> Reader {
    // the encoder puts key frames where they are needed
    let max_lead = if film.is_transcoded() { 0 } else { film.config.segment_diff.unsigned_abs() };
    Reader::new(film.config.segment_seconds.unsigned_abs(), max_lead, film.cues.is_some())
}

fn seconds(time: u64) -> f64 {
    time as f64 / 1e9
}

impl Pipeline {
    /// `Async` if it takes too long. An error ends it, as the state alone may never tell that.
    fn settle(&self, patience: &Patience) -> Result<Change, Error> {
        let change = patience.wait(|limit| {
            if let Some(Notice::Error(text)) = self.bus.next_message(Duration::ZERO, MESSAGE_ERROR) {
                return Some(Err(Error::Pipeline(text)));
            }
            Some(Ok(self.element.wait_state(limit))).filter(|change| *change != Ok(Change::Async))
        })?;
        change.unwrap_or(Ok(Change::Async))
    }

    fn change_state(&self, state: State, patience: &Patience) -> Result<(), Error> {
        let change = match self.element.set_state(state) {
            Change::Failed => Change::Failed,
            Change::Done | Change::Async => self.settle(patience)?,
        };
        let failure = match change {
            Change::Done => return Ok(()),
            Change::Async => "timed out",
            Change::Failed => "failed",
        };
        Err(match self.bus.next_message(Duration::ZERO, MESSAGE_ERROR) {
            Some(Notice::Error(text)) => Error::Pipeline(text),
            _ => Error::Pipeline(format!("gstreamer state change to {state:?} {failure}")),
        })
    }

    /// Fails if the pipeline has nothing to show.
    fn pause(&self) -> bool {
        self.element.set_state(State::Paused) != Change::Failed && self.element.wait_state(PAUSE_LIMIT) == Change::Done
    }

    /// Jumps to a time while the pipeline is paused. Returns where that really is.
    fn jump(&mut self, film: &Film, time: u64, patience: &Patience) -> Result<u64, Error> {
        let failure = |text: &str| Error::Pipeline(format!("seek to {:.3}s: {text}", seconds(time)));
        let position = i64::try_from(time).map_err(|_| failure("invalid position"))?;
        let (is_exact, has_exact_start) = (film.cues.is_some(), film.has_exact_starts());
        let flags = match has_exact_start {
            true => SEEK_FLUSH | SEEK_ACCURATE,
            false => SEEK_FLUSH | SEEK_KEY_UNIT | SEEK_SNAP_AFTER | if is_exact { SEEK_ACCURATE } else { 0 },
        };
        self.video_start = None;
        self.clip = None;
        if !has_exact_start {
            self.video_start = VideoStart::watch(&self.element, film, time);
        }
        self.clip = clip_video(&self.element, film, time, is_exact);
        // this also removes messages from before
        if let Some(Notice::Error(text)) = self.bus.next_message(Duration::ZERO, MESSAGE_ERROR) {
            return Err(Error::Pipeline(text));
        }
        // the demuxer is before this pad: it jumps, and all branches follow
        let pad = self.element.child("mq").and_then(|queue| queue.pad("src_0"));
        if !pad.ok_or_else(|| failure("multiqueue video pad is not available"))?.send_seek(flags, position) {
            return Err(match self.bus.next_message(Duration::ZERO, MESSAGE_ERROR) {
                Some(Notice::Error(text)) => Error::Pipeline(text),
                _ => failure("the event was refused"),
            });
        }
        let kinds = MESSAGE_ASYNC_DONE | MESSAGE_EOS | MESSAGE_ERROR;
        match patience.at_most(MESSAGE_LIMIT).wait(|limit| self.bus.next_message(limit, kinds))? {
            Some(Notice::Error(text)) => return Err(Error::Pipeline(text)),
            Some(Notice::End) => return Err(failure("the film ended")),
            // without the message the state tells it
            Some(Notice::Other) | None => {}
        }
        if self.settle(patience)? != Change::Done {
            return Err(match self.bus.next_message(Duration::ZERO, MESSAGE_ERROR) {
                Some(Notice::Error(text)) => Error::Pipeline(text),
                _ => failure("the pipeline is not ready"),
            });
        }
        let reported = self.element.position().filter(|position| *position != NO_TIME).unwrap_or(time);
        // the decoder needs the key frame before, but shows nothing until the wanted time. A time
        // clearly after it means that the demuxer cannot do this
        let is_there = has_exact_start && reported <= time.saturating_add(MAX_DRIFT);
        Ok(if is_there { time } else { reported })
    }
}
