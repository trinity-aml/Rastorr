//! Fragments of one track: a `moof` with the description of the samples, and their data.

use super::boxes::{atoms, be32, be64, name};
use super::init::TrackInfo;
use super::{Mp4Error, Result};
use bytes::{BufMut, Bytes, BytesMut};

const MAX_SAMPLES: u32 = 1_000_000;

// flags of the box `tfhd`
const DESCRIPTION: u32 = 0x2;
const DEFAULT_DURATION: u32 = 0x8;
const DEFAULT_SIZE: u32 = 0x10;
const DEFAULT_FLAGS: u32 = 0x20;
const BASE_IS_MOOF: u32 = 0x2_0000;

// flags of the box `trun`
const DATA_OFFSET: u32 = 0x1;
const FIRST_FLAGS: u32 = 0x4;
const DURATION: u32 = 0x100;
const SIZE: u32 = 0x200;
const FLAGS: u32 = 0x400;
const COMPOSITION: u32 = 0x800;

/// The size of the boxes `tfhd` and `tfdt` as they are written here
const TFHD_SIZE: u32 = 20;
const TFDT_SIZE: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub duration: u32,
    pub size: u32,
    pub flags: u32,
    /// How much later than decoded it is shown. Signed in runs of version 1
    pub composition: u32,
}

impl Sample {
    /// Whether decoding can start here.
    fn is_sync(self) -> bool {
        const NON_SYNC: u32 = 0x1_0000;
        self.flags & NON_SYNC == 0 && self.flags >> 24 & 3 != 1
    }
}

/// Samples that follow each other
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub version: u8,
    pub has_composition: bool,
    pub samples: Vec<Sample>,
    /// Where the data is, counted from the start of the `moof`
    data_offset: Option<i32>,
    /// Whether the duration of the last sample is only a guess
    is_guessed: bool,
}

impl Run {
    fn duration(&self) -> u64 {
        self.samples.iter().map(|sample| u64::from(sample.duration)).sum()
    }

    fn data_size(&self) -> u64 {
        self.samples.iter().map(|sample| u64::from(sample.size)).sum()
    }

    fn part(&self, samples: &[Sample]) -> Self {
        Self { samples: samples.to_vec(), data_offset: None, is_guessed: false, ..*self }
    }

    fn written_size(&self) -> u64 {
        20 + self.samples.len() as u64 * if self.has_composition { 16 } else { 12 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub track: u32,
    pub timescale: u32,
    description: u32,
    /// When the first sample is decoded
    pub start: u64,
    pub duration: u64,
    pub runs: Vec<Run>,
    pub data: Bytes,
}

impl Fragment {
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.duration)
    }

    pub fn starts_with_sync(&self) -> bool {
        self.samples().next().is_some_and(Sample::is_sync)
    }

    pub fn samples(&self) -> impl Iterator<Item = Sample> {
        self.runs.iter().flat_map(|run| run.samples.iter().copied())
    }

    /// When the first sample is shown
    pub fn shown_at(&self) -> Result<i64> {
        let first = self.runs.first().and_then(|run| Some((run, run.samples.first()?)));
        let (run, sample) = first.ok_or_else(|| Mp4Error::invalid("video fragment has no first sample"))?;
        let composition = if run.version == 1 { i64::from(sample.composition.cast_signed()) } else { sample.composition.into() };
        let start = i64::try_from(self.start).ok().and_then(|start| start.checked_add(composition));
        start.ok_or_else(|| Mp4Error::invalid("presentation time overflow"))
    }

    pub fn is_guessed(&self) -> bool {
        self.runs.iter().any(|run| run.is_guessed)
    }

    /// Corrects the duration of the last sample now that the start of the next fragment is known,
    /// and returns it.
    pub fn end_at(&mut self, next_start: u64) -> Result<u32> {
        let end = self.end();
        let run = self.runs.iter_mut().rev().find(|run| run.is_guessed);
        let sample = run.and_then(|run| run.samples.last_mut());
        let sample = sample.ok_or_else(|| Mp4Error::invalid("inferred sample duration marker is missing"))?;
        let sample_start = end.saturating_sub(sample.duration.into());
        let Some(exact) = next_start.checked_sub(sample_start) else {
            let track = self.track;
            return Err(Mp4Error::invalid(format!(
                "inferred sample moves decode time backwards: track={track} previous_tfdt={} next_tfdt={next_start}",
                self.start
            )));
        };
        let exact = u32::try_from(exact).map_err(|_| Mp4Error::invalid("inferred sample duration exceeds uint32"))?;
        self.duration = self.duration - u64::from(sample.duration) + u64::from(exact);
        sample.duration = exact;
        self.runs.iter_mut().for_each(|run| run.is_guessed = false);
        Ok(exact)
    }

    /// Takes over the data. `offset` is its distance from the start of the `moof`.
    pub fn attach(&mut self, data: Bytes, offset: u64) -> Result<()> {
        let mut expected = 0;
        for run in &self.runs {
            let start = run.data_offset.map(|start| i128::from(start) - i128::from(offset));
            if let Some(start) = start.filter(|start| *start != i128::from(expected)) {
                return Err(Mp4Error::invalid(format!("non-contiguous source mdat: expected={expected}, actual={start}")));
            }
            expected += run.data_size();
        }
        if expected != data.len() as u64 {
            return Err(Mp4Error::invalid(format!("source mdat size mismatch: trun={expected}, mdat={}", data.len())));
        }
        self.data = data;
        Ok(())
    }

    /// Keeps the first samples and returns the rest.
    pub fn split_off(&mut self, count: usize) -> Self {
        let mut rest = Self { runs: Vec::new(), data: Bytes::new(), ..*self };
        let mut left = count;
        for run in std::mem::take(&mut self.runs) {
            let (first, second) = run.samples.split_at(left.min(run.samples.len()));
            left -= first.len();
            if !first.is_empty() {
                self.runs.push(run.part(first));
            }
            if !second.is_empty() {
                rest.runs.push(run.part(second));
            }
        }
        let duration = self.runs.iter().map(Run::duration).sum();
        let size: u64 = self.runs.iter().map(Run::data_size).sum();
        rest.start = self.start.saturating_add(duration);
        rest.duration = self.duration.saturating_sub(duration);
        rest.data = self.data.split_off(usize::try_from(size).map_or(self.data.len(), |size| size.min(self.data.len())));
        self.duration = duration;
        rest
    }
}

// ----- reading

/// Reads the content of a `moof`. `tracks` are the known ones, each with a duration to use for
/// samples that do not tell theirs.
pub fn read(moof: &[u8], tracks: &[(TrackInfo, u32)]) -> Result<Fragment> {
    let mut fragments = atoms(moof).filter(|atom| atom.kind == *b"traf");
    let traf = fragments.next().ok_or_else(|| Mp4Error::invalid("traf was not found"))?.body;
    if fragments.next().is_some() {
        return Err(Mp4Error::invalid("source moof must contain one traf"));
    }

    let (mut head, mut start) = (None, None);
    for atom in atoms(traf) {
        match &atom.kind {
            b"tfhd" if head.is_none() => head = Some(Head::read(atom.body)?),
            b"tfdt" if start.is_none() => {
                start = match atom.body.first() {
                    Some(0) => be32(atom.body, 4).map(u64::from),
                    Some(1) => be64(atom.body, 4),
                    _ => None,
                };
                if start.is_none() {
                    return Err(Mp4Error::invalid("invalid tfdt"));
                }
            }
            b"trun" => {}
            _ => return Err(Mp4Error::invalid(format!("unexpected box {} inside traf", name(atom.kind)))),
        }
    }
    let (Some(head), Some(start)) = (head, start) else {
        return Err(Mp4Error::invalid("tfhd/tfdt was not found"));
    };
    let track = tracks.iter().find(|(track, _)| track.id == head.track);
    let (track, hint) = track.ok_or_else(|| Mp4Error::invalid(format!("unsupported track_ID={}", head.track)))?;
    let description = head.description.unwrap_or(track.defaults.description);
    if description == 0 {
        return Err(Mp4Error::invalid(format!("sample description index is absent for track_ID={}", head.track)));
    }
    let known = [head.duration, track.defaults.duration].into_iter().find(|duration| *duration != 0);
    let defaults = Sample {
        duration: known.unwrap_or(*hint),
        size: if head.size == 0 { track.defaults.size } else { head.size },
        flags: head.flags.unwrap_or(track.defaults.flags),
        composition: 0,
    };

    let runs = atoms(traf).filter(|atom| atom.kind == *b"trun").map(|atom| read_run(atom.body, defaults, known.is_none()));
    let runs = runs.collect::<Result<Vec<_>>>()?;
    let duration = runs.iter().map(Run::duration).sum();
    if duration == 0 {
        return Err(Mp4Error::invalid("trun/duration was not found"));
    }
    Ok(Fragment { track: track.id, timescale: track.timescale, description, start, duration, runs, data: Bytes::new() })
}

/// The content of `tfhd`, where 0 stands for no default
struct Head {
    track: u32,
    description: Option<u32>,
    duration: u32,
    size: u32,
    flags: Option<u32>,
}

/// Reads numbers one after another.
struct Numbers<'a> {
    data: &'a [u8],
    at: usize,
    name: &'static str,
}

impl Numbers<'_> {
    fn next(&mut self) -> Result<u32> {
        let value = be32(self.data, self.at).ok_or_else(|| Mp4Error::invalid(format!("{} is too small", self.name)))?;
        self.at += 4;
        Ok(value)
    }

    fn next_if(&mut self, is_there: bool) -> Result<Option<u32>> {
        if is_there { self.next().map(Some) } else { Ok(None) }
    }

    /// The version and the flags. Flags that are not known would shift what follows.
    fn start(&mut self, max_version: u8, known: u32) -> Result<(u8, u32)> {
        let value = self.next()?;
        let (version, flags) = (value.to_be_bytes()[0], value & 0xff_ffff);
        if version > max_version {
            return Err(Mp4Error::invalid(format!("unsupported {} version={version}", self.name)));
        }
        if flags & !known != 0 {
            return Err(Mp4Error::invalid(format!("unsupported {} flags=0x{:06x}", self.name, flags & !known)));
        }
        Ok((version, flags))
    }

    fn finish(&self) -> Result<()> {
        if self.at == self.data.len() { Ok(()) } else { Err(Mp4Error::invalid(format!("invalid {} body", self.name))) }
    }
}

impl Head {
    fn read(data: &[u8]) -> Result<Self> {
        let mut numbers = Numbers { data, at: 0, name: "tfhd" };
        let known = DESCRIPTION | DEFAULT_DURATION | DEFAULT_SIZE | DEFAULT_FLAGS | BASE_IS_MOOF;
        let (_, flags) = numbers.start(0, known)?;
        let head = Self {
            track: numbers.next()?,
            description: numbers.next_if(flags & DESCRIPTION != 0)?,
            duration: numbers.next_if(flags & DEFAULT_DURATION != 0)?.unwrap_or(0),
            size: numbers.next_if(flags & DEFAULT_SIZE != 0)?.unwrap_or(0),
            flags: numbers.next_if(flags & DEFAULT_FLAGS != 0)?,
        };
        numbers.finish()?;
        Ok(head)
    }
}

fn read_run(data: &[u8], defaults: Sample, is_hint: bool) -> Result<Run> {
    let mut numbers = Numbers { data, at: 0, name: "trun" };
    let known = DATA_OFFSET | FIRST_FLAGS | DURATION | SIZE | FLAGS | COMPOSITION;
    let (version, flags) = numbers.start(1, known)?;
    let has = |flag: u32| flags & flag != 0;
    let count = numbers.next()?;
    let data_offset = numbers.next_if(has(DATA_OFFSET))?.map(u32::cast_signed);
    if has(FIRST_FLAGS) && has(FLAGS) {
        return Err(Mp4Error::invalid("trun first_sample_flags and sample_flags are both present"));
    }
    let first_flags = numbers.next_if(has(FIRST_FLAGS))?.unwrap_or(defaults.flags);
    if !has(DURATION) && defaults.duration == 0 {
        return Err(Mp4Error::invalid("sample duration is absent"));
    }
    if !has(SIZE) && defaults.size == 0 {
        return Err(Mp4Error::invalid("sample size is absent"));
    }
    // samples need not have any data here, so their number is no proof that they are there
    if count > MAX_SAMPLES {
        return Err(Mp4Error::invalid(format!("trun sample_count exceeds safety limit: {count}")));
    }
    let samples = (0..count).map(|index| {
        let default_flags = if index == 0 { first_flags } else { defaults.flags };
        Ok(Sample {
            duration: numbers.next_if(has(DURATION))?.unwrap_or(defaults.duration),
            size: numbers.next_if(has(SIZE))?.unwrap_or(defaults.size),
            flags: numbers.next_if(has(FLAGS))?.unwrap_or(default_flags),
            composition: numbers.next_if(has(COMPOSITION))?.unwrap_or(0),
        })
    });
    let samples = samples.collect::<Result<Vec<_>>>()?;
    numbers.finish()?;
    let run = Run { version, has_composition: has(COMPOSITION), samples, data_offset, is_guessed: !has(DURATION) && is_hint };
    if run.duration() == 0 || run.data_size() == 0 {
        return Err(Mp4Error::invalid("trun has no duration or no data"));
    }
    Ok(run)
}

// ----- writing

/// Fragments of one track that are written as one
pub struct Merged<'a>(&'a [Fragment]);

impl<'a> Merged<'a> {
    pub fn new(fragments: &'a [Fragment]) -> Result<Self> {
        for pair in fragments.windows(2) {
            let (this, next) = (&pair[0], &pair[1]);
            if (this.track, this.timescale, this.description, this.end()) != (next.track, next.timescale, next.description, next.start) {
                return Err(Mp4Error::invalid(format!("track {} fragments cannot be merged into one traf", this.track)));
            }
        }
        Ok(Self(fragments))
    }

    /// The size of the box `traf`
    pub fn size(&self) -> u64 {
        let Self(fragments) = self;
        if fragments.is_empty() {
            return 0;
        }
        let runs: u64 = fragments.iter().flat_map(|fragment| &fragment.runs).map(Run::written_size).sum();
        u64::from(8 + TFHD_SIZE + TFDT_SIZE) + runs
    }

    pub fn data_size(&self) -> u64 {
        self.0.iter().map(|fragment| fragment.data.len() as u64).sum()
    }

    /// Writes the box `traf`. `data_offset` is where the data is, counted from the start of the
    /// `moof`, and `shift` is added to the time.
    pub fn write(&self, output: &mut BytesMut, mut data_offset: u64, shift: u64) -> Result<()> {
        let Some(first) = self.0.first() else { return Ok(()) };
        let start = first.start.checked_add(shift).ok_or_else(|| Mp4Error::invalid("tfdt offset overflow"))?;
        write_header(output, self.size(), b"traf")?;
        write_header(output, TFHD_SIZE.into(), b"tfhd")?;
        output.put_u32(DESCRIPTION | BASE_IS_MOOF);
        output.put_u32(first.track);
        output.put_u32(first.description);
        write_header(output, TFDT_SIZE.into(), b"tfdt")?;
        output.put_u32(1 << 24);
        output.put_u64(start);
        for run in self.0.iter().flat_map(|fragment| &fragment.runs) {
            write_run(output, run, data_offset)?;
            data_offset += run.data_size();
        }
        Ok(())
    }
}

pub fn write_header(output: &mut BytesMut, size: u64, kind: &[u8; 4]) -> Result<()> {
    let size = u32::try_from(size).map_err(|_| Mp4Error::invalid(format!("{} is too large", name(*kind))))?;
    output.put_u32(size);
    output.put_slice(kind);
    Ok(())
}

fn write_run(output: &mut BytesMut, run: &Run, data_offset: u64) -> Result<()> {
    let data_offset = i32::try_from(data_offset).map_err(|_| Mp4Error::invalid("trun.data_offset exceeds int32"))?;
    write_header(output, run.written_size(), b"trun")?;
    let composition = if run.has_composition { COMPOSITION } else { 0 };
    output.put_u32(u32::from(run.version) << 24 | DATA_OFFSET | DURATION | SIZE | FLAGS | composition);
    // there are at most `MAX_SAMPLES`
    output.put_u32(run.samples.len() as u32);
    output.put_i32(data_offset);
    for sample in &run.samples {
        output.put_u32(sample.duration);
        output.put_u32(sample.size);
        output.put_u32(sample.flags);
        if run.has_composition {
            output.put_u32(sample.composition);
        }
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::super::boxes::tests::{atom, full};
    use super::super::init::Defaults;
    use super::*;

    const VIDEO: TrackInfo = TrackInfo { id: 1, timescale: 1000, defaults: Defaults { description: 1, duration: 0, size: 0, flags: 0 } };

    /// A fragment with one run. Its data is a count of bytes.
    pub fn fragment(track: u32, timescale: u32, start: u64, samples: &[Sample]) -> Fragment {
        let run = Run { version: 0, has_composition: false, samples: samples.to_vec(), data_offset: None, is_guessed: false };
        let data = (0..run.data_size()).map(|byte| byte as u8).collect();
        Fragment { track, timescale, description: 1, start, duration: run.duration(), runs: vec![run], data }
    }

    pub fn sample(duration: u32, size: u32) -> Sample {
        Sample { duration, size, flags: 0, composition: 0 }
    }

    fn read_traf(parts: &[&[u8]], hint: u32) -> Result<Fragment> {
        read(&[full(b"mfhd", 0, &[1]), atom(b"traf", parts)].concat(), &[(VIDEO, hint)])
    }

    #[test]
    fn different_ways_to_say_the_same() {
        let with_defaults = read_traf(
            &[
                &full(b"tfhd", DEFAULT_DURATION | DEFAULT_SIZE | DEFAULT_FLAGS, &[1, 40, 100, 0]),
                &full(b"tfdt", 0, &[0]),
                &full(b"trun", DATA_OFFSET, &[2, 0]),
            ],
            0,
        );
        let with_values = read_traf(
            &[
                &full(b"tfhd", DESCRIPTION, &[1, 1]),
                &full(b"tfdt", 1 << 24, &[0, 80]),
                &full(b"trun", DATA_OFFSET | DURATION | SIZE | FLAGS, &[2, 0, 40, 100, 0, 40, 100, 0]),
            ],
            0,
        );
        let (first, second) = (with_defaults.unwrap(), with_values.unwrap());
        assert_eq!(first.runs, second.runs);
        assert_eq!((first.start, first.end(), second.start, second.end()), (0, 80, 80, 160));
        assert!(first.starts_with_sync());
        assert!(Merged::new(&[first.clone(), second.clone()]).is_ok());
        assert!(Merged::new(&[second, first]).is_err(), "in the wrong order");
    }

    #[test]
    fn what_cannot_be_read() {
        let head = full(b"tfhd", 0, &[1]);
        let time = full(b"tfdt", 0, &[0]);
        let failure = |parts: &[&[u8]]| read_traf(parts, 0).unwrap_err().to_string();
        assert_eq!(failure(&[&head, &full(b"trun", 0, &[1])]), "tfhd/tfdt was not found");
        assert_eq!(failure(&[&head, &time]), "trun/duration was not found");
        assert_eq!(failure(&[&head, &time, &full(b"trun", 0, &[1])]), "sample duration is absent");
        assert_eq!(failure(&[&head, &time, &full(b"trun", DURATION | SIZE, &[2, 1, 1])]), "trun is too small");
        assert_eq!(failure(&[&head, &time, &full(b"trun", DURATION | SIZE, &[1, 1, 1, 1])]), "invalid trun body");
        assert_eq!(failure(&[&head, &time, &full(b"trun", 0x10, &[1])]), "unsupported trun flags=0x000010");
        assert_eq!(failure(&[&head, &head]), "unexpected box tfhd inside traf");
        assert_eq!(failure(&[&full(b"tfhd", 1, &[1, 0, 0])]), "unsupported tfhd flags=0x000001", "an offset in the file");
        assert_eq!(failure(&[&full(b"tfhd", 0, &[9]), &time]), "unsupported track_ID=9");
        // no data is needed for them, so memory for them must not be taken before the check
        let defaults = full(b"tfhd", DEFAULT_DURATION | DEFAULT_SIZE, &[1, 1, 1]);
        let many = full(b"trun", 0, &[u32::MAX]);
        assert_eq!(failure(&[&defaults, &time, &many]), "trun sample_count exceeds safety limit: 4294967295");
    }

    #[test]
    fn a_guessed_duration_is_corrected() {
        let parts = [full(b"tfhd", 0, &[1]), full(b"tfdt", 0, &[100]), full(b"trun", SIZE, &[2, 5, 5])];
        let mut fragment = read_traf(&[&parts[0], &parts[1], &parts[2]], 40).unwrap();
        assert!(fragment.is_guessed());
        assert!(fragment.clone().end_at(139).is_err(), "the last sample starts at 140");
        assert_eq!(fragment.end_at(182).unwrap(), 42);
        assert_eq!((fragment.duration, fragment.end(), fragment.is_guessed()), (82, 182, false));
        assert_eq!(fragment.runs[0].samples[1].duration, 42);
    }

    #[test]
    fn data_has_to_be_where_it_is_said_to_be() {
        let parts = [full(b"tfhd", 0, &[1]), full(b"tfdt", 0, &[0]), full(b"trun", DATA_OFFSET | DURATION | SIZE, &[1, 108, 1, 3])];
        let mut fragment = read_traf(&[&parts[0], &parts[1], &parts[2]], 0).unwrap();
        assert!(fragment.attach(Bytes::from_static(b"abc"), 100).is_err());
        assert!(fragment.attach(Bytes::from_static(b"ab"), 108).is_err());
        assert!(fragment.attach(Bytes::from_static(b"abc"), 108).is_ok());
    }

    #[test]
    fn splits_between_samples() {
        let mut first = fragment(2, 48000, 10_000, &[sample(1024, 10); 4]);
        let second = fragment(2, 48000, 0, &[sample(1024, 20); 3]);
        first.runs.extend(second.runs);
        first.duration += second.duration;
        first.data = (0..100).collect();
        let whole = first.clone();

        let rest = first.split_off(5);
        assert_eq!((first.duration, rest.duration), (5 * 1024, 2 * 1024));
        assert_eq!((first.end(), rest.start, rest.end()), (15_120, 15_120, whole.end()));
        assert_eq!((first.samples().count(), rest.samples().count()), (5, 2));
        assert_eq!((first.data.len(), rest.data.len()), (60, 40));
        assert_eq!([first.data, rest.data].concat(), whole.data);
    }

    #[test]
    fn shown_later_than_decoded() {
        let mut fragment = fragment(1, 1000, 50, &[Sample { composition: 80, ..sample(40, 1) }]);
        assert_eq!(fragment.shown_at().unwrap(), 130);
        fragment.runs[0].samples[0].composition = (-10_i32).cast_unsigned();
        fragment.runs[0].version = 1;
        assert_eq!(fragment.shown_at().unwrap(), 40);
    }
}
