//! Turns the output of `mp4mux` into segments. The muxer writes a fragment for each track; a
//! segment has one `moof` for video and audio, starts with a key frame, and its audio is as long
//! as its video.

use super::boxes::{Header, Kind, name};
use super::fragment::{Fragment, Merged, read, write_header};
use super::init::{TrackInfo, tracks};
use super::{Mp4Error, Result};
use bytes::{BufMut, Bytes, BytesMut};
use std::ops::Range;

const SECOND: u64 = 1_000_000_000;
/// No box can be larger, because the places of samples are counted with 31 bits.
const MAX_BOX: u64 = i32::MAX as u64;
/// The muxer writes the audio at most a segment later than the video of the same time, so audio that
/// is behind by a segment and this many seconds has ended.
const MAX_AUDIO_LAG: u64 = 4;
/// What remains at the end goes with the last segment if it is not longer, in nanoseconds.
pub const SHORT_END: u64 = 400_000_000;
/// Memory for a box that is still coming is taken at once up to this size.
const MAX_RESERVED: usize = 256 * 1024 * 1024;
/// How much may wait for a key frame. No browser could take such a segment, and in a film without key
/// frames it would be all that follows.
const MAX_WAITING: usize = 512 * 1024 * 1024;

/// A part of a film that can be played on its own
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub parts: Vec<Bytes>,
    pub start_ns: u64,
    pub end_ns: u64,
}

impl Segment {
    pub fn len(&self) -> usize {
        self.parts.iter().map(Bytes::len).sum()
    }
}

struct Track {
    info: TrackInfo,
    /// How long a sample usually is, for the last sample of a fragment: that is not known until
    /// the next fragment comes
    usual_duration: u32,
    queue: Vec<Fragment>,
    /// How much data is in the queue
    size: usize,
    /// Where the last fragment ended, also if it is not in the queue any more
    end: u64,
}

impl Track {
    fn new(info: TrackInfo) -> Self {
        Self { info, usual_duration: 0, queue: Vec::new(), size: 0, end: 0 }
    }

    fn push(&mut self, fragment: Fragment) {
        self.end = fragment.end();
        self.size += fragment.data.len();
        self.queue.push(fragment);
    }

    /// Takes the first fragments out of the queue.
    fn remove(&mut self, range: Range<usize>) {
        self.size -= self.queue.drain(range).map(|fragment| fragment.data.len()).sum::<usize>();
    }

    fn end_ns(&self) -> Result<u64> {
        to_ns(self.end, self.info.timescale)
    }
}

/// How far the muxer is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Media,
    /// The index has been written, only the start is repeated after it
    Index,
    Finished,
}

pub struct Reader {
    segment_seconds: u64,
    /// By how many seconds segments may run ahead, 0 for any
    max_lead: u64,
    /// Whether segments go from one entry of the film's index to the next
    by_cues: bool,

    input: BytesMut,
    init: BytesMut,
    has_moov: bool,
    /// The start of the file once it is complete
    new_init: Option<Bytes>,
    stage: Stage,
    video: Option<Track>,
    audio: Option<Track>,
    /// A fragment that waits for its data, and how far from its start we are
    pending: Option<(Fragment, u64)>,
    styp: Bytes,
    /// Boxes that go before the next segment
    prefix: BytesMut,

    /// The time in the film at which the output starts
    offset_ns: u64,
    sequence: u32,
    /// Where in the output the last segment ended, and how many there were
    done: (u64, u64),
    /// The duration of the next segment and how exact that is
    target: Option<(u64, u64)>,
    /// The next segment is the last one that anybody will ask for
    is_last: bool,
    /// No more data will come
    is_over: bool,
    max_waiting: usize,
}

impl Reader {
    pub fn new(segment_seconds: u64, max_lead: u64, by_cues: bool) -> Self {
        Self {
            segment_seconds,
            max_lead,
            by_cues,
            input: BytesMut::new(),
            init: BytesMut::new(),
            has_moov: false,
            new_init: None,
            stage: Stage::Media,
            video: None,
            audio: None,
            pending: None,
            styp: Bytes::new(),
            prefix: BytesMut::new(),
            offset_ns: 0,
            sequence: 1,
            done: (0, 0),
            target: None,
            is_last: false,
            is_over: false,
            max_waiting: MAX_WAITING,
        }
    }

    /// Forgets everything: the output starts again, at another time in the film.
    pub fn reset(&mut self, offset_ns: u64) {
        *self = Self { offset_ns, ..Self::new(self.segment_seconds, self.max_lead, self.by_cues) };
    }

    /// Corrects the time at which the output starts.
    pub fn set_offset(&mut self, offset_ns: u64) {
        self.offset_ns = offset_ns;
    }

    /// Tells which part of the film the next segment is.
    pub fn set_target(&mut self, part: &Range<u64>, tolerance: u64) {
        self.target = Some((part.end.saturating_sub(part.start), tolerance.max(1)));
    }

    /// Tells whether the next segment is the last one. It gets what little remains after it.
    pub fn set_last(&mut self, is_last: bool) {
        self.is_last = is_last;
    }

    /// The start of the file if it has just been completed.
    pub fn take_init(&mut self) -> Option<Bytes> {
        self.new_init.take()
    }

    pub fn push(&mut self, data: &[u8]) {
        self.input.extend_from_slice(data);
    }

    /// The next segment if there is enough data for it.
    pub fn next(&mut self) -> Result<Option<Segment>> {
        if let Some(segment) = self.next_segment()? {
            return Ok(Some(segment));
        }
        while let Some((header, data)) = self.take_box()? {
            self.accept(header, data)?;
            if let (b"mdat", Some(segment)) = (&header.kind, self.next_segment()?) {
                return Ok(Some(segment));
            }
        }
        // a box tells its size before it is there
        let coming = Header::read(&self.input).map_or(0, |header| usize::try_from(header.size).unwrap_or(usize::MAX));
        let queued: usize = self.video.iter().chain(&self.audio).map(|track| track.size).sum();
        let waiting = coming.max(self.input.len()).saturating_add(queued);
        if waiting > self.max_waiting {
            return Err(Mp4Error::invalid(format!("{} MB without a complete segment, the film may have too few key frames", waiting >> 20)));
        }
        Ok(None)
    }

    /// The next segment when no more data will come, or `None` if there is nothing left.
    pub fn finish(&mut self) -> Result<Option<Segment>> {
        self.is_over = true;
        if let Some(segment) = self.next()? {
            return Ok(Some(segment));
        }
        let (video, audio) = (queued(&self.video), queued(&self.audio));
        if (video, audio) != (0, 0) && (!self.by_cues || self.target.is_some()) {
            let selected = if video > 0 { self.select_audio()? } else { self.select_only_audio()? };
            let segment = self.build(video, if selected > 0 { selected } else { audio })?;
            if let Some(audio) = &mut self.audio {
                let rest = match audio.queue.first() {
                    Some(first) => audio.end_ns()?.saturating_sub(to_ns(first.start, first.timescale)?),
                    None => 0,
                };
                // hardly anybody hears what is left after the picture, unless the film goes on with it
                if video > 0 && (self.by_cues || self.is_last || rest <= SHORT_END) {
                    audio.remove(0..audio.queue.len());
                }
            }
            return Ok(Some(segment));
        }
        if let Some((fragment, _)) = &self.pending {
            return Err(Mp4Error::Truncated(format!("moof for track_ID={} has no complete mdat", fragment.track)));
        }
        if !self.input.is_empty() {
            let kind = Header::read(&self.input).map_or_else(|| "?".to_owned(), |header| name(header.kind));
            return Err(Mp4Error::Truncated(format!("incomplete {kind} box of {} bytes", self.input.len())));
        }
        Ok(None)
    }

    // ----- boxes

    /// Takes the next box if it is complete.
    fn take_box(&mut self) -> Result<Option<(Header, Bytes)>> {
        let Some(header) = Header::read(&self.input) else { return Ok(None) };
        if header.size < header.len as u64 || header.size > MAX_BOX {
            return Err(Mp4Error::invalid(format!("mp4 box {} has a wrong size: {}", name(header.kind), header.size)));
        }
        if self.video.is_none() && matches!(&header.kind, b"styp" | b"moof") {
            self.finish_init()?;
        }
        self.check_order(header.kind)?;
        let size = header.size as usize;
        if let Some(missing) = size.checked_sub(self.input.len()).filter(|missing| *missing > 0) {
            self.input.reserve(missing.min(MAX_RESERVED));
            return Ok(None);
        }
        Ok(Some((header, self.input.split_to(size).freeze())))
    }

    fn finish_init(&mut self) -> Result<()> {
        if !self.has_moov {
            return Err(Mp4Error::invalid("incomplete mp4 initialization"));
        }
        let init = self.init.split().freeze();
        let (video, audio) = tracks(&init)?;
        self.video = Some(Track::new(video));
        self.audio = audio.map(Track::new);
        self.new_init = Some(init);
        Ok(())
    }

    fn check_order(&self, kind: Kind) -> Result<()> {
        let is_pending = self.pending.is_some();
        let is_expected = match (&kind, self.stage) {
            (b"mdat" | b"mfra", _) if self.video.is_none() => false,
            _ if self.video.is_none() => true,
            (b"moov", stage) => stage == Stage::Index,
            (_, Stage::Index | Stage::Finished) => false,
            (b"moof" | b"styp" | b"mfra", _) => !is_pending,
            (b"mdat", _) => is_pending,
            (b"sidx" | b"emsg" | b"free" | b"prft", _) => true,
            _ => false,
        };
        if is_expected { Ok(()) } else { Err(Mp4Error::invalid(format!("unexpected top-level mp4 box {}", name(kind)))) }
    }

    fn accept(&mut self, header: Header, mut data: Bytes) -> Result<()> {
        if self.video.is_none() {
            self.has_moov |= header.kind == *b"moov";
            self.init.extend_from_slice(&data);
            return Ok(());
        }
        match &header.kind {
            b"moof" => self.read_moof(&data[header.len..], header.size)?,
            b"mdat" => {
                if let Some((mut fragment, distance)) = self.pending.take() {
                    fragment.attach(data.split_off(header.len), distance + header.len as u64)?;
                    // after a jump to where the audio ends, the muxer writes the rest of it much later
                    if let Some(audio) = self.audio.as_ref().filter(|audio| audio.info.id == fragment.track) {
                        let sent = self.video.as_ref().map_or(Ok(0), |video| to_ns(self.done.0, video.info.timescale))?;
                        let (sent, mut end) = (to_units(sent, Some(audio)), fragment.start);
                        let late = fragment.samples().take_while(|sample| {
                            end = end.saturating_add(sample.duration.into());
                            end <= sent
                        });
                        match late.count() {
                            0 => {}
                            count if count == fragment.samples().count() => return Ok(()),
                            count => fragment = fragment.split_off(count),
                        }
                    }
                    let mut tracks = self.video.iter_mut().chain(&mut self.audio);
                    if let Some(track) = tracks.find(|track| track.info.id == fragment.track) {
                        track.push(fragment);
                    }
                }
            }
            b"styp" if self.styp.is_empty() => self.styp = data,
            b"mfra" => self.stage = Stage::Index,
            b"moov" => self.stage = Stage::Finished,
            kind => {
                if let Some((_, distance)) = &mut self.pending {
                    *distance += header.size;
                }
                if matches!(kind, b"emsg" | b"free" | b"prft") {
                    self.prefix.extend_from_slice(&data);
                }
            }
        }
        Ok(())
    }

    fn read_moof(&mut self, moof: &[u8], size: u64) -> Result<()> {
        let mut tracks: Vec<&mut Track> = self.video.iter_mut().chain(&mut self.audio).collect();
        let known: Vec<_> = tracks.iter().map(|track| (track.info, track.usual_duration)).collect();
        let fragment = read(moof, &known)?;
        if let Some(track) = tracks.iter_mut().find(|track| track.info.id == fragment.track) {
            if let Some(previous) = track.queue.last_mut().filter(|previous| previous.is_guessed()) {
                let exact = previous.end_at(fragment.start)?;
                if exact != 0 {
                    track.usual_duration = exact;
                }
            }
            let last = fragment.samples().map(|sample| sample.duration).filter(|duration| *duration != 0).last();
            if let (false, Some(duration)) = (fragment.is_guessed(), last) {
                track.usual_duration = duration;
            }
        }
        self.pending = Some((fragment, size));
        Ok(())
    }

    // ----- segments

    fn next_segment(&mut self) -> Result<Option<Segment>> {
        let count = self.select_video()?;
        if count == 0 {
            return Ok(None);
        }
        let Some(video) = &self.video else { return Ok(None) };
        let video_end = video.queue[count - 1].end();
        let mut audio_count = if self.audio.is_some() { self.select_audio_until(video_end)? } else { 0 };
        if let (Some(audio), 0) = (&self.audio, audio_count) {
            if !self.has_audio_ended()? {
                return Ok(None);
            }
            audio_count = audio.queue.len();
        }
        self.build(count, audio_count).map(Some)
    }

    /// Whether the audio ends before the video, or has a long gap. Without this all of the video would
    /// be kept until the film ends.
    fn has_audio_ended(&self) -> Result<bool> {
        let (Some(video), Some(audio)) = (&self.video, &self.audio) else { return Ok(true) };
        let max_lag = self.segment_seconds.saturating_add(MAX_AUDIO_LAG).saturating_mul(SECOND);
        Ok(self.is_over || video.end_ns()?.saturating_sub(audio.end_ns()?) > max_lag)
    }

    /// How many fragments of the video make a segment, 0 if there are not enough.
    fn select_video(&self) -> Result<usize> {
        let Some((track, first)) = self.video.as_ref().and_then(|track| Some((track, track.queue.first()?))) else {
            return Ok(0);
        };
        let timescale = u64::from(track.info.timescale);
        if !first.starts_with_sync() {
            return Err(Mp4Error::Undecodable(first.start as f64 / timescale as f64));
        }
        // a segment ends where the next can start
        let ends = (1..track.queue.len()).filter(|index| track.queue[*index].starts_with_sync());
        if self.by_cues {
            return self.select_by_cue(track, first, ends);
        }
        let target = self.segment_seconds.saturating_mul(timescale);
        let duration = |count: usize| track.queue[..count].iter().map(|fragment| fragment.duration).sum::<u64>();
        // the last one has to end with the film if that is very soon after it
        let rest = |count: usize| to_ns(track.end.saturating_sub(track.queue[count - 1].end()), track.info.timescale);
        if self.is_last {
            let count = ends.into_iter().find(|count| duration(*count) >= target).unwrap_or(0);
            return Ok(if count > 0 && rest(count)? > 2 * SHORT_END { count } else { 0 });
        }
        let (last_end, count) = self.done;
        let lead = last_end.saturating_sub(count.saturating_mul(target));
        let is_ahead = self.max_lead > 0 && lead > 0 && lead >= (self.segment_seconds + self.max_lead).saturating_mul(timescale);
        if count == 0 || !is_ahead {
            return Ok(ends.into_iter().find(|count| duration(*count) >= target).unwrap_or(0));
        }
        // too long segments have to be made up for: the longest that is not longer than it should
        // be, or else the shortest
        let mut selected = 0;
        for count in ends {
            match duration(count).cmp(&target) {
                std::cmp::Ordering::Less => selected = count,
                std::cmp::Ordering::Equal => return Ok(count),
                std::cmp::Ordering::Greater => return Ok(if selected > 0 { selected } else { count }),
            }
        }
        // what comes next may still fit
        let is_enough = selected > 0 && duration(track.queue.len() - 1) > target;
        Ok(if is_enough { selected } else { 0 })
    }

    fn select_by_cue(&self, track: &Track, first: &Fragment, ends: impl Iterator<Item = usize>) -> Result<usize> {
        let Some((target, tolerance)) = self.target else { return Ok(0) };
        let start = first.shown_at()?;
        for count in ends {
            let duration = u64::try_from(track.queue[count].shown_at()?.saturating_sub(start)).ok().filter(|duration| *duration > 0);
            let duration = duration.ok_or_else(|| Mp4Error::invalid("cue presentation timeline is not increasing"))?;
            let duration = to_ns(duration, track.info.timescale)?;
            if duration.abs_diff(target) <= tolerance {
                return Ok(count);
            }
            if duration > target {
                return Err(Mp4Error::invalid(format!("cue sync boundary duration is {duration}, expected {target}")));
            }
        }
        Ok(0)
    }

    fn select_audio(&mut self) -> Result<usize> {
        let end = self.video.as_ref().map_or(0, |video| video.end);
        self.select_audio_until(end)
    }

    /// The same for a part of the film without a picture
    fn select_only_audio(&mut self) -> Result<usize> {
        let (Some(video), Some(audio)) = (&self.video, &self.audio) else { return Ok(0) };
        let (Some(first), false) = (audio.queue.first(), self.is_last || self.by_cues) else { return Ok(0) };
        let end = to_ns(first.start, first.timescale)?.saturating_add(self.segment_seconds.saturating_mul(SECOND));
        let end = to_units(end, Some(video));
        self.select_audio_until(end)
    }

    /// How many fragments of the audio last until the video ends, 0 if there are not enough. The
    /// last one is split so that it does not last longer.
    fn select_audio_until(&mut self, video_end: u64) -> Result<usize> {
        let (Some(video), Some(audio)) = (&self.video, &mut self.audio) else { return Ok(0) };
        let video_end = u128::from(video_end) * u128::from(audio.info.timescale);
        let is_reached = |time: u64| u128::from(time) * u128::from(video.info.timescale) >= video_end;
        for index in 0..audio.queue.len() {
            let fragment = &mut audio.queue[index];
            let mut end = fragment.start;
            let last = fragment.samples().position(|sample| {
                end = end.saturating_add(sample.duration.into());
                is_reached(end)
            });
            let Some(last) = last else { continue };
            if last + 1 < fragment.samples().count() {
                let rest = fragment.split_off(last + 1);
                audio.queue.insert(index + 1, rest);
            }
            return Ok(index + 1);
        }
        Ok(0)
    }

    /// Makes a segment of the first fragments.
    fn build(&mut self, video_count: usize, audio_count: usize) -> Result<Segment> {
        let first = |track: &'_ Option<Track>, count: usize| track.as_ref().map_or(0..0, |track| 0..count.min(track.queue.len()));
        let (video_range, audio_range) = (first(&self.video, video_count), first(&self.audio, audio_count));
        let video = self.video.as_ref().map_or(&[][..], |track| &track.queue[video_range.clone()]);
        let audio = self.audio.as_ref().map_or(&[][..], |track| &track.queue[audio_range.clone()]);
        let main = if video.is_empty() { audio } else { video };
        let (Some(first), Some(last)) = (main.first(), main.last()) else {
            return Err(Mp4Error::invalid("segment contains no fragments"));
        };
        let (start_ns, end_ns, last_end) = (to_ns(first.start, first.timescale)?, to_ns(last.end(), last.timescale)?, last.end());

        let (merged_video, merged_audio) = (Merged::new(video)?, Merged::new(audio)?);
        let moof_size = 8 + 16 + merged_video.size() + merged_audio.size();
        let data_size = merged_video.data_size() + merged_audio.data_size();
        let mut header = BytesMut::with_capacity(self.styp.len() + self.prefix.len() + moof_size as usize + 8);
        header.extend_from_slice(&self.styp);
        header.extend_from_slice(&self.prefix);
        write_header(&mut header, moof_size, b"moof")?;
        write_header(&mut header, 16, b"mfhd")?;
        header.put_u32(0);
        header.put_u32(self.sequence);
        merged_video.write(&mut header, moof_size + 8, to_units(self.offset_ns, self.video.as_ref()))?;
        merged_audio.write(&mut header, moof_size + 8 + merged_video.data_size(), to_units(self.offset_ns, self.audio.as_ref()))?;
        write_header(&mut header, data_size + 8, b"mdat")?;

        let data = video.iter().chain(audio).map(|fragment| fragment.data.clone()).filter(|data| !data.is_empty());
        let segment = Segment {
            parts: std::iter::once(header.freeze()).chain(data).collect(),
            start_ns: start_ns.saturating_add(self.offset_ns),
            end_ns: end_ns.saturating_add(self.offset_ns),
        };
        if !video.is_empty() {
            self.done = (last_end, self.done.1 + 1);
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.target = None;
        self.prefix.clear();
        for (track, range) in [(&mut self.video, video_range), (&mut self.audio, audio_range)] {
            if let Some(track) = track {
                track.remove(range);
            }
        }
        Ok(segment)
    }
}

fn queued(track: &Option<Track>) -> usize {
    track.as_ref().map_or(0, |track| track.queue.len())
}

fn to_ns(time: u64, timescale: u32) -> Result<u64> {
    let ns = u128::from(time) * u128::from(SECOND) / u128::from(timescale.max(1));
    u64::try_from(ns).map_err(|_| Mp4Error::invalid("timeline nanoseconds overflow"))
}

/// Nanoseconds in the units of a track, rounded
fn to_units(ns: u64, track: Option<&Track>) -> u64 {
    let units = u128::from(ns) * u128::from(track.map_or(0, |track| track.info.timescale));
    u64::try_from((units + u128::from(SECOND / 2)) / u128::from(SECOND)).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::super::boxes::tests::{atom, full};
    use super::super::boxes::{atoms, be32, be64, find};
    use super::super::init::tests::init;
    use super::*;

    const SYNC: u32 = 0;
    const NON_SYNC: u32 = 0x1_0000;

    /// A fragment as the muxer writes it, with one sample per duration.
    fn muxed(track: u32, start: u32, durations: &[u32], size: u32, flags: u32) -> Vec<u8> {
        let count = durations.len() as u32;
        let run = |offset: u32| {
            let samples = durations.iter().enumerate().flat_map(|(index, duration)| [*duration, size, if index == 0 { flags } else { NON_SYNC }]);
            let head = [full(b"tfhd", 0x2_0000, &[track]), full(b"tfdt", 0, &[start])].concat();
            let run = full(b"trun", 0x701, &[count, offset].into_iter().chain(samples).collect::<Vec<_>>());
            atom(b"moof", &[&full(b"mfhd", 0, &[1]), &atom(b"traf", &[&head, &run])])
        };
        let offset = run(0).len() as u32 + 8;
        [run(offset), atom(b"mdat", &[&vec![track as u8; (count * size) as usize]])].concat()
    }

    fn reader(with_audio: bool, seconds: u64, max_lead: u64) -> Reader {
        let mut reader = Reader::new(seconds, max_lead, false);
        reader.push(&init(with_audio));
        reader.push(&atom(b"styp", &[b"msdh"]));
        reader
    }

    fn times(segment: &Segment) -> (f64, f64) {
        (segment.start_ns as f64 / 1e9, segment.end_ns as f64 / 1e9)
    }

    /// The starts and data offsets of the tracks in a segment, after checking its structure.
    fn tracks_of(segment: &Segment) -> Vec<(u32, u64, u32)> {
        let data = segment.parts.concat();
        let kinds: Vec<_> = atoms(&data).map(|atom| name(atom.kind)).collect();
        assert_eq!(kinds, ["styp", "moof", "mdat"]);
        let trafs = atoms(find(&data, b"moof").unwrap()).filter(|atom| atom.kind == *b"traf");
        let track = |body: &[u8]| {
            let (head, time, run) = (find(body, b"tfhd").unwrap(), find(body, b"tfdt").unwrap(), find(body, b"trun").unwrap());
            (be32(head, 4).unwrap(), be64(time, 4).unwrap(), be32(run, 8).unwrap())
        };
        trafs.map(|traf| track(traf.body)).collect()
    }

    #[test]
    fn a_segment_starts_with_a_key_frame() {
        let mut reader = reader(false, 2, 0);
        for (start, flags) in [(0, SYNC), (1000, NON_SYNC), (2000, NON_SYNC)] {
            reader.push(&muxed(1, start, &[500, 500], 4, flags));
            assert_eq!(reader.next().unwrap(), None);
        }
        assert!(reader.take_init().is_some_and(|data| *data == *init(false)));
        assert!(reader.take_init().is_none());
        // it does not matter how the data is cut
        let next = muxed(1, 3000, &[1000], 4, SYNC);
        reader.push(&next[..next.len() - 1]);
        assert_eq!(reader.next().unwrap(), None);
        reader.push(&next[next.len() - 1..]);
        let segment = reader.next().unwrap().unwrap();
        assert_eq!((times(&segment), segment.parts.len()), ((0.0, 3.0), 4));
        let moof = segment.parts[0].len() as u32 - 12 - 8;
        assert_eq!(tracks_of(&segment), [(1, 0, moof + 8)]);
        assert_eq!(segment.len(), segment.parts.concat().len());

        assert_eq!(times(&reader.finish().unwrap().unwrap()), (3.0, 4.0));
        assert_eq!(reader.finish().unwrap(), None);
    }

    /// It would be the whole film.
    #[test]
    fn a_film_without_key_frames_is_not_kept() {
        let mut reader = reader(true, 2, 0);
        reader.max_waiting = 1000;
        // with key frames and audio nothing piles up
        for second in 0..50 {
            reader.push(&muxed(1, second * 1000, &[1000], 100, SYNC));
            reader.push(&muxed(2, second * 48_000, &[1000; 48], 1, SYNC));
            while reader.next().unwrap().is_some() {}
            let size = |track: &Option<Track>| track.as_ref().map_or(0, |track| track.queue.iter().map(|fragment| fragment.data.len()).sum());
            assert_eq!([&reader.video, &reader.audio].map(size), [&reader.video, &reader.audio].map(|track| track.as_ref().unwrap().size));
        }
        let end = (50..80).find(|second| {
            reader.push(&muxed(1, second * 1000, &[1000], 100, NON_SYNC));
            reader.next().is_err()
        });
        assert!(end.is_some_and(|end| (57..61).contains(&end)), "{end:?}");
    }

    #[test]
    fn audio_is_as_long_as_the_video() {
        let mut reader = reader(true, 1, 0);
        reader.set_offset(1_500_000_000);
        reader.push(&muxed(1, 0, &[1000], 100, SYNC));
        reader.push(&muxed(1, 1000, &[1000], 100, SYNC));
        assert_eq!(reader.next().unwrap(), None, "there is no audio yet");
        reader.push(&muxed(2, 0, &[1024; 60], 10, SYNC));
        let segment = reader.next().unwrap().unwrap();
        // 47 samples of 1024 are the first that last at least a second
        assert_eq!(segment.parts[1..].iter().map(Bytes::len).collect::<Vec<_>>(), [100, 470]);
        assert_eq!(times(&segment), (1.5, 2.5));
        let tracks = tracks_of(&segment);
        assert_eq!((tracks[0].0, tracks[0].1), (1, 1500));
        assert_eq!((tracks[1].0, tracks[1].1, tracks[1].2), (2, 72_000, tracks[0].2 + 100));
        // the rest goes with the next, and what is after the end of the video is dropped
        reader.push(&muxed(2, 60 * 1024, &[1024; 60], 10, SYNC));
        reader.set_last(true);
        let segment = reader.finish().unwrap().unwrap();
        assert_eq!(tracks_of(&segment)[1].1, 72_000 + 47 * 1024);
        assert_eq!(segment.parts[1..].iter().map(Bytes::len).collect::<Vec<_>>(), [100, 130, 340]);
        assert_eq!(reader.finish().unwrap(), None);
    }

    #[test]
    fn audio_may_end_before_the_video() {
        let mut reader = reader(true, 2, 0);
        reader.push(&muxed(2, 0, &[1024; 141], 10, SYNC));
        // 3 seconds of audio and 20 of video
        let mut segments = Vec::new();
        for second in 0..20 {
            reader.push(&muxed(1, second * 1000, &[1000], 100, SYNC));
            segments.extend(reader.next().unwrap());
            let queued = reader.video.as_ref().unwrap().queue.len();
            assert!(queued <= 11, "{queued} s of video wait");
        }
        while let Some(segment) = reader.finish().unwrap() {
            segments.push(segment);
        }
        assert_eq!(segments.iter().map(times).collect::<Vec<_>>(), (0..10).map(|i| (f64::from(i * 2), f64::from(i * 2 + 2))).collect::<Vec<_>>());
        let audio: usize = segments.iter().map(|segment| segment.len()).sum::<usize>() - segments.iter().map(|segment| segment.parts[0].len()).sum::<usize>() - 2000;
        assert_eq!(audio, 1410, "all of the audio is there");
        assert_eq!(segments.iter().map(|segment| tracks_of(segment).len()).collect::<Vec<_>>(), [2, 2, 1, 1, 1, 1, 1, 1, 1, 1]);
    }

    #[test]
    fn audio_that_comes_too_late_is_left_out() {
        let mut reader = reader(true, 2, 0);
        (0..7).for_each(|second| reader.push(&muxed(1, second * 1000, &[1000], 100, SYNC)));
        let first = [(); 3].map(|()| times(&reader.next().unwrap().unwrap()));
        assert_eq!(first, [(0.0, 2.0), (2.0, 4.0), (4.0, 6.0)], "nobody waits for it");
        reader.push(&muxed(2, 0, &[1024; 47], 10, SYNC));
        // the audio goes on after a gap, from 3.5 seconds
        reader.push(&muxed(2, 168_000, &[1024; 188], 10, SYNC));
        (7..9).for_each(|second| reader.push(&muxed(1, second * 1000, &[1000], 100, SYNC)));
        reader.push(&muxed(2, 360_512, &[1024; 47], 10, SYNC));
        let segment = reader.next().unwrap().unwrap();
        // the first piece that is still heard after 6 seconds, and the last before 8
        assert_eq!((times(&segment), tracks_of(&segment)[1].1), ((6.0, 8.0), 287_808));
    }

    #[test]
    fn segments_by_the_index_go_on_without_audio() {
        let mut reader = Reader::new(2, 0, true);
        reader.push(&init(true));
        reader.push(&atom(b"styp", &[b"msdh"]));
        reader.push(&muxed(2, 0, &[1024; 47], 10, SYNC));
        (0..6).for_each(|second| reader.push(&muxed(1, second * 1000, &[1000], 100, SYNC)));
        let mut segments = Vec::new();
        for part in 0..3 {
            reader.set_target(&(part * 2 * SECOND..(part + 1) * 2 * SECOND), 1000);
            segments.push(times(&reader.finish().unwrap().unwrap()));
        }
        assert_eq!(segments, [(0.0, 2.0), (2.0, 4.0), (4.0, 6.0)]);
        assert_eq!(reader.finish().unwrap(), None);
    }

    #[test]
    fn the_last_segment_ends_with_the_film() {
        let film = |is_last: bool, rest: u32| {
            let mut reader = reader(false, 2, 0);
            reader.set_last(is_last);
            for start in [0, 1000, 2000] {
                reader.push(&muxed(1, start, &[if start == 2000 { rest } else { 1000 }], 100, SYNC));
            }
            let mut segments: Vec<_> = reader.next().unwrap().iter().map(times).collect();
            while let Some(segment) = reader.finish().unwrap() {
                segments.push(times(&segment));
            }
            segments
        };
        assert_eq!(film(false, 100), [(0.0, 2.0), (2.0, 2.1)]);
        assert_eq!(film(true, 100), [(0.0, 2.1)]);
        assert_eq!(film(true, 5000), [(0.0, 2.0), (2.0, 7.0)], "it does not wait for what is not expected");
    }

    #[test]
    fn audio_may_go_on_after_the_video() {
        let film = |samples: usize| {
            let mut reader = reader(true, 2, 0);
            reader.push(&muxed(1, 0, &[1000], 100, SYNC));
            reader.push(&muxed(2, 0, &vec![1024; samples], 10, SYNC));
            let mut count = 0;
            while reader.finish().unwrap().is_some() {
                count += 1;
            }
            count
        };
        // 1.2 seconds, and 6
        assert_eq!((film(56), film(281)), (1, 4));
    }

    #[test]
    fn long_segments_are_made_up_for() {
        let mut reader = reader(false, 2, 1);
        // one of 9 seconds: it runs ahead by 7, which is more than 2 + 1
        reader.push(&muxed(1, 0, &[9000], 1, SYNC));
        for start in [9000, 9500, 10_000, 10_500, 12_500] {
            let end = if start == 10_500 { 2000 } else { 500 };
            reader.push(&muxed(1, start, &[end], 1, SYNC));
        }
        assert_eq!(times(&reader.next().unwrap().unwrap()), (0.0, 9.0));
        // otherwise it would take the next as well, for at least 2 seconds
        assert_eq!(times(&reader.next().unwrap().unwrap()), (9.0, 10.5));
    }

    #[test]
    fn segments_by_the_index_of_the_film() {
        let mut reader = Reader::new(6, 20, true);
        reader.push(&init(false));
        for start in [0, 1000, 2000, 3000] {
            reader.push(&muxed(1, start, &[1000], 1, SYNC));
        }
        assert_eq!(reader.next().unwrap(), None, "it is not known what is wanted");
        reader.set_target(&(5_000_000_000..7_000_999_999), 1_000_000);
        reader.set_offset(5_000_000_000);
        assert_eq!(times(&reader.next().unwrap().unwrap()), (5.0, 7.0));
        reader.set_target(&(7_000_000_000..7_500_000_000), 1_000_000);
        assert_eq!(reader.next().unwrap_err().to_string(), "cue sync boundary duration is 1000000000, expected 500000000");
        reader.set_target(&(7_000_000_000..9_000_000_000), 1);
        assert_eq!(times(&reader.finish().unwrap().unwrap()), (7.0, 9.0), "the last goes on to the end");
    }

    #[test]
    fn the_end_of_the_film() {
        let mut only_audio = reader(true, 6, 0);
        only_audio.push(&muxed(2, 144_000, &[48_000], 32, SYNC));
        assert_eq!(times(&only_audio.finish().unwrap().unwrap()), (3.0, 4.0));

        let mut no_key_frame = reader(false, 6, 0);
        no_key_frame.push(&muxed(1, 1000, &[1000], 16, NON_SYNC));
        assert!(matches!(no_key_frame.finish(), Err(Mp4Error::Undecodable(start)) if start == 1.0));

        let mut cut_off = reader(false, 6, 0);
        let fragment = muxed(1, 0, &[1000], 16, SYNC);
        cut_off.push(&fragment[..fragment.len() - 1]);
        assert!(matches!(cut_off.finish(), Err(Mp4Error::Truncated(_))));

        // the muxer repeats the start when it is ready
        let mut complete = reader(false, 6, 0);
        complete.push(&[atom(b"mfra", &[]), atom(b"moov", &[])].concat());
        assert_eq!(complete.finish().unwrap(), None);
        complete.push(&fragment);
        assert!(complete.finish().is_err());
    }

    #[test]
    fn boxes_in_a_wrong_order() {
        let failure = |data: &[u8]| {
            let mut reader = Reader::new(6, 0, false);
            reader.push(data);
            reader.next().unwrap_err().to_string()
        };
        let (init, fragment) = (init(false), muxed(1, 0, &[1000], 1, SYNC));
        assert_eq!(failure(&atom(b"mdat", &[])), "unexpected top-level mp4 box mdat");
        assert_eq!(failure(&atom(b"moof", &[])), "incomplete mp4 initialization");
        assert_eq!(failure(&[&init[..], &fragment[..], &init[..]].concat()), "unexpected top-level mp4 box ftyp");
        assert_eq!(failure(&[&init[..], &fragment[..fragment.len() - 9], &fragment[..]].concat()), "unexpected top-level mp4 box moof");
        assert_eq!(failure(b"\0\0\0\0mdat"), "mp4 box mdat has a wrong size: 0");
        assert_eq!(failure(b"\0\0\0\x01mdat\x7f\0\0\0\0\0\0\0"), "mp4 box mdat has a wrong size: 9151314442816847872");
    }

    #[test]
    fn starts_again_after_a_seek() {
        let mut reader = reader(false, 1, 0);
        reader.push(&muxed(1, 0, &[1000], 1, SYNC));
        reader.next().unwrap();
        reader.push(b"part of a box");
        reader.reset(60_000_000_000);
        reader.push(&init(false));
        reader.push(&muxed(1, 0, &[1000], 1, SYNC));
        let segment = reader.finish().unwrap().unwrap();
        assert!(reader.take_init().is_some());
        assert_eq!(times(&segment), (60.0, 61.0));
    }
}
