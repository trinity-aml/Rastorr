//! What is played and how it is divided into segments.

use super::Error;
use super::config::Config;
use super::cues::Timeline;
use super::discover::{Probe, Track, VideoCodec};
use super::mp4::SHORT_END;
use std::ops::Range;

const SECOND: u64 = 1_000_000_000;
/// Until where a playlist goes if the film does not say how long it is
const UNKNOWN_DURATION: u64 = 200 * 60 * SECOND;

/// A file of a torrent for one viewer, with the settings of the time it was opened
#[derive(Clone, Debug, Default)]
pub struct Film {
    /// The hash of the torrent, or that with a dot and the name of the viewer
    pub id: String,
    /// The number of the file as the client wrote it
    pub file: String,
    pub audio: i64,
    /// Where GStreamer reads it from
    pub url: String,
    pub probe: Probe,
    pub cues: Option<Timeline>,
    pub config: Config,
}

impl Film {
    pub fn hash(&self) -> &str {
        super::service::hash_of(&self.id)
    }

    fn duration(&self) -> u64 {
        u64::try_from(self.probe.duration_ns).unwrap_or(0)
    }

    /// How many segments there are, if that is known.
    fn known_count(&self) -> Option<usize> {
        match (&self.cues, self.duration()) {
            (Some(cues), _) => Some(cues.segments.len()),
            (None, 0) => None,
            // audio is often a little longer than the video, but nothing comes for a segment of that
            (None, duration) => usize::try_from(duration.saturating_sub(SHORT_END).div_ceil(self.config.segment_ns()).max(1)).ok(),
        }
    }

    /// The segments that a playlist lists
    pub fn count(&self) -> usize {
        let of_unknown = UNKNOWN_DURATION.div_ceil(self.config.segment_ns());
        self.known_count().unwrap_or_else(|| usize::try_from(of_unknown).unwrap_or(usize::MAX))
    }

    /// Whether this is the last segment of a film that is cut into equal parts. It goes on to the end.
    pub fn is_last(&self, index: usize) -> bool {
        self.cues.is_none() && self.known_count() == index.checked_add(1)
    }

    /// Checks the number of a segment.
    pub fn check(&self, index: usize) -> Result<(), Error> {
        if self.known_count().is_some_and(|count| index >= count) {
            return Err(Error::Exhausted);
        }
        let start = u64::try_from(index).ok().and_then(|index| index.checked_mul(self.config.segment_ns()));
        if self.cues.is_none() && start.is_none_or(|start| i64::try_from(start).is_err()) {
            return Err(Error::InvalidId);
        }
        Ok(())
    }

    /// When a segment starts, by the playlist
    pub fn start_of(&self, index: usize) -> u64 {
        match self.cues.as_ref().and_then(|cues| cues.segments.get(index)) {
            Some(segment) => segment.start,
            None => (index as u64).saturating_mul(self.config.segment_ns()),
        }
    }

    /// The part of the film that a segment is. It does not go beyond the end.
    pub fn range_of(&self, index: usize) -> Range<u64> {
        if let Some(segment) = self.cues.as_ref().and_then(|cues| cues.segments.get(index)) {
            return segment.clone();
        }
        let start = self.start_of(index);
        let end = start.saturating_add(self.config.segment_ns());
        match self.duration() {
            0 => start..end,
            duration if self.is_last(index) => start..duration.max(start),
            duration => start..end.min(duration).max(start),
        }
    }

    /// The segment that is played at a time, or the number of segments if that is after the end.
    pub fn index_at(&self, seconds: i64) -> usize {
        let Some(seconds) = u64::try_from(seconds).ok().filter(|seconds| *seconds > 0) else { return 0 };
        let time = seconds.saturating_mul(SECOND);
        if let Some(cues) = &self.cues {
            return cues.segments.iter().position(|segment| time < segment.end).unwrap_or(cues.segments.len());
        }
        let index = usize::try_from(time / self.config.segment_ns()).unwrap_or(usize::MAX);
        if let Some(count) = self.known_count().filter(|_| time < self.duration()) {
            return index.min(count - 1);
        }
        // the end of the film is counted in whole seconds here
        let whole = usize::try_from(self.probe.seconds().unsigned_abs().div_ceil(self.config.segment_ns() / SECOND)).unwrap_or(usize::MAX);
        if whole > 0 { index.min(whole) } else { index }
    }

    pub fn longest_segment(&self) -> u64 {
        self.cues.as_ref().map(|cues| cues.longest).filter(|longest| *longest > 0).unwrap_or_else(|| self.config.segment_ns())
    }

    /// How far a key frame may be from the time the index gives: that is written in units of the
    /// film, and the muxer moves the first picture by up to a frame.
    pub fn cue_tolerance(&self, scale: u64) -> u64 {
        let video = self.probe.video().filter(|video| video.frame_rate_num > 0 && video.frame_rate_den > 0);
        let frame = video.map_or(0, |video| video.frame_rate_den.unsigned_abs() * SECOND / video.frame_rate_num.unsigned_abs());
        scale.max(1) + frame
    }

    /// Whether playback can start at any time: an encoder begins with a key frame wherever it
    /// is. A copied video has to start with one of its own, and the segments of a film with an
    /// index start there anyway.
    pub fn has_exact_starts(&self) -> bool {
        self.cues.is_none() && self.is_transcoded()
    }

    /// Whether the video is encoded again.
    pub fn is_transcoded(&self) -> bool {
        is_transcoded(&self.config, &self.probe)
    }

    /// Whether the video is converted from HDR.
    pub fn is_tone_mapped(&self) -> bool {
        self.config.hdr_to_sdr && self.probe.video().is_some_and(Track::is_hdr)
    }

    /// The embedded subtitles that can be shown
    pub fn subtitles(&self) -> impl Iterator<Item = &Track> {
        let is_text = |track: &&Track| matches!(track.codec.as_str(), "text" | "subrip" | "utf8" | "ass" | "ssa");
        self.probe.subtitles().filter(is_text).filter(|_| self.config.subtitles)
    }
}

pub fn is_transcoded(config: &Config, probe: &Probe) -> bool {
    let is_codec_unwanted = match probe.video_codec() {
        Some(VideoCodec::H264) => config.transcode_h264,
        Some(VideoCodec::H265) => config.transcode_h265,
        Some(VideoCodec::Av1) => config.transcode_av1,
        Some(VideoCodec::Vp9) => config.transcode_vp9,
        Some(VideoCodec::Vp8) => config.transcode_vp8,
        None => false,
    };
    is_codec_unwanted
        || (config.hdr_to_sdr && probe.video().is_some_and(Track::is_hdr))
        || (config.transcode_avi && probe.is_avi())
}

/// Whether the index of the film is of use: segments can only be cut there if the video is
/// copied.
pub fn uses_cues(config: &Config, probe: &Probe) -> bool {
    let is_copied = match probe.video_codec() {
        Some(VideoCodec::H264) => !config.transcode_h264,
        Some(VideoCodec::H265) => !config.transcode_h265,
        Some(VideoCodec::Av1) => !config.transcode_av1,
        Some(VideoCodec::Vp9) => !config.transcode_vp9,
        Some(VideoCodec::Vp8) | None => false,
    };
    is_copied && probe.is_matroska()
}

/// Checks that a film can be played with these settings.
pub fn check(config: &Config, probe: &Probe) -> Result<(), Error> {
    let video = probe.video().ok_or(Error::NoStreams)?;
    if config.hdr_to_sdr && video.is_hdr() && video.video_transfer.is_empty() {
        return Err(Error::Transfer);
    }
    let is_converted_avi = probe.is_avi() && config.transcode_avi;
    if !probe.is_matroska() && !is_converted_avi {
        let name = probe.container.trim();
        return Err(Error::Container(if name.is_empty() { "<unknown>" } else { name }.to_owned()));
    }
    match probe.video_codec() {
        _ if is_converted_avi => Ok(()),
        None => Err(Error::Video),
        Some(VideoCodec::Vp8) if !config.transcode_vp8 => Err(Error::Video),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::discover::tests::film as probe;
    use super::*;

    /// A film of 100.5 seconds with a video track of the given codec, two audio tracks and three
    /// with subtitles, of which one consists of pictures.
    pub fn film(codec: &str) -> Film {
        let probe = probe(&format!(
            "Duration: 0:01:40.500000000\ncontainer: Matroska\n\
             video #1: {codec}\n Width: 1920\n Height: 800\n Frame rate: 24000/1001\n\
             audio #2: AC-3\n Channels: 6\n Sample rate: 48000\n language code: ru\n\
             audio #3: MPEG-4 AAC\n Channels: 2\n Sample rate: 44100\n\
             subtitles #4: SubRip\n language code: en\n title: Full \"text\"\n\
             subtitles #5: PGS\n\
             subtitles #6: ASS"
        ));
        Film { id: "abc.viewer".to_owned(), file: "2".to_owned(), url: "http://host/film".to_owned(), probe, ..Film::default() }
    }

    pub fn with_cues(mut film: Film, times: &[u64]) -> Film {
        let segments: Vec<_> = times.windows(2).map(|pair| pair[0] * SECOND..pair[1] * SECOND).collect();
        let longest = segments.iter().map(|segment| segment.end - segment.start).max().unwrap();
        film.cues = Some(Timeline { segments, longest, scale: 1_000_000 });
        film
    }

    #[test]
    fn segments_of_equal_length() {
        let mut film = film("H.264");
        assert_eq!((film.count(), film.start_of(3), film.longest_segment()), (17, 18 * SECOND, 6 * SECOND));
        assert_eq!((film.range_of(1), film.range_of(16)), (6 * SECOND..12 * SECOND, 96 * SECOND..100_500_000_000));
        assert_eq!(film.range_of(20), 120 * SECOND..120 * SECOND);
        assert!(film.check(16).is_ok());
        assert_eq!(film.check(17), Err(Error::Exhausted));
        assert_eq!([-1, 0, 5, 6, 99, 100, 5000].map(|seconds| film.index_at(seconds)), [0, 0, 0, 1, 16, 16, 17]);
        // a little sound after the picture is no segment
        film.probe.duration_ns = 96_300_000_000;
        assert_eq!((film.count(), film.range_of(15), film.index_at(96)), (16, 90 * SECOND..96_300_000_000, 15));
        assert!(film.is_last(15) && !film.is_last(14) && film.check(16).is_err());
        film.probe.duration_ns = 0;
        assert_eq!((film.count(), film.index_at(5000), film.range_of(20)), (2000, 833, 120 * SECOND..126 * SECOND));
        assert!(film.check(1_000_000).is_ok());
        assert_eq!(film.check(usize::MAX), Err(Error::InvalidId));
    }

    #[test]
    fn segments_by_the_index() {
        let film = with_cues(film("H.264"), &[0, 4, 13, 20]);
        assert_eq!((film.count(), film.start_of(2), film.range_of(1), film.longest_segment()), (3, 13 * SECOND, 4 * SECOND..13 * SECOND, 9 * SECOND));
        assert_eq!([0, 3, 4, 12, 13, 19, 20].map(|seconds| film.index_at(seconds)), [0, 0, 1, 1, 2, 2, 3]);
        assert_eq!(film.check(3), Err(Error::Exhausted));
    }

    #[test]
    fn which_films_can_be_played() {
        let config = Config::default();
        let verdict = |config: &Config, text: &str| check(config, &probe(text)).err();
        for codec in ["H.264", "HEVC", "AV1", "VP9"] {
            assert_eq!(verdict(&config, &format!("container: WebM\nvideo #1: {codec}")), None);
        }
        assert_eq!(verdict(&config, "container: Matroska\naudio #1: AAC"), Some(Error::NoStreams));
        assert_eq!(verdict(&config, "container: Matroska\nvideo #1: MPEG-2"), Some(Error::Video));
        assert_eq!(verdict(&config, "container: Quicktime\nvideo #1: H.264"), Some(Error::Container("Quicktime".to_owned())));
        assert_eq!(verdict(&config, "video #1: H.264"), Some(Error::Container("<unknown>".to_owned())));

        let vp8 = "container: WebM\nvideo #1: VP8";
        assert_eq!(verdict(&config, vp8), Some(Error::Video));
        assert_eq!(verdict(&Config { transcode_vp8: true, ..config.clone() }, vp8), None);
        let avi = "container: AVI\nvideo #1: MPEG-4 part 2";
        assert_eq!(verdict(&config, avi), Some(Error::Container("AVI".to_owned())));
        assert_eq!(verdict(&Config { transcode_avi: true, ..config.clone() }, avi), None);

        let to_sdr = Config { hdr_to_sdr: true, ..config };
        assert_eq!(verdict(&to_sdr, "container: WebM\nvideo #1: HEVC\nDolby Vision"), Some(Error::Transfer));
        assert_eq!(verdict(&to_sdr, "container: WebM\nvideo #1: HEVC\ncolorimetry=bt2100-pq"), None);
    }

    #[test]
    fn what_is_encoded_again() {
        let film = film("H.264");
        assert!(!film.is_transcoded() && uses_cues(&film.config, &film.probe));
        let config = Config { transcode_h264: true, ..Config::default() };
        assert!(is_transcoded(&config, &film.probe) && !uses_cues(&config, &film.probe));
        let hdr = probe("container: Matroska\nvideo #1: HEVC\ncolorimetry=bt2100-hlg");
        assert!(!is_transcoded(&config, &hdr) && is_transcoded(&Config { hdr_to_sdr: true, ..config }, &hdr));
        assert_eq!(film.subtitles().map(|track| track.index).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(Film { config: Config { subtitles: false, ..Config::default() }, ..film }.subtitles().count(), 0);
    }
}
