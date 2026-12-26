//! The description of the pipeline that turns a film into fragmented MP4.

use super::config::Config;
use super::discover::{Track, VideoCodec};
use super::film::Film;
use super::runtime::Version;
use std::fmt::Write;

const AAC_RATES: [i64; 13] = [7350, 8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000];
const TIMESTAMPER: &str = "timestamper name=video_timestamper";
/// What differs from the Go server keeps `mp4mux` alive: it cannot take the parts of a frame one by
/// one, and in GStreamer 1.24 it crashes if it is not told where the colour samples are. A site
/// that the film names is one of these; if there is none, the first is taken.
const VP9_FORMAT: &str =
    "alignment=super-frame,chroma-site=(string){mpeg2,mpeg1,jpeg,dv,cosited,h-cosited,v-cosited,alt-line,none}";
const H264_FORMAT: &str = "stream-format=avc,alignment=au";

/// What an encoder has to do
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encoding {
    pub width: i64,
    pub height: i64,
    /// Kilobits per second
    pub bitrate: i64,
    /// The largest number of frames between two key frames
    pub key_distance: i64,
}

/// Describes the pipeline. `find_encoder` returns the elements for an encoder of the graphics
/// card, if there is one that can do it.
pub fn describe(film: &Film, audio: i64, version: Version, find_encoder: impl FnOnce(Encoding) -> Option<String>) -> String {
    let config = &film.config;
    let mut text = format!("souphttpsrc location=\"{}\" is-live=false keep-alive=true timeout=60 retries=5 ", film.url);
    if version.at_least(1, 26) {
        text += "retry-backoff-factor=0.5 retry-backoff-max=10 ";
    }
    text += if film.probe.is_avi() { "! avidemux name=d " } else { "! matroskademux name=d " };
    text += "multiqueue name=mq use-buffering=false max-size-buffers=5 max-size-bytes=0 max-size-time=0 d.video_0 ! mq.sink_0 mq.src_0 ! ";
    if film.is_transcoded() {
        text += &transcoded_video(film, find_encoder);
    } else {
        text += &match film.probe.video_codec() {
            Some(VideoCodec::H264) => format!("h264parse config-interval=0 ! h264{TIMESTAMPER} ! video/x-h264,{H264_FORMAT}"),
            Some(VideoCodec::H265) => {
                format!("h265parse config-interval=0 ! h265{TIMESTAMPER} ! video/x-h265,stream-format=hvc1,alignment=au")
            }
            Some(VideoCodec::Av1) => "av1parse ! video/x-av1,stream-format=obu-stream,alignment=tu".to_owned(),
            Some(VideoCodec::Vp9) => format!("vp9parse ! video/x-vp9,{VP9_FORMAT}"),
            // it can only be encoded again, which has been checked
            Some(VideoCodec::Vp8) | None => "identity".to_owned(),
        };
    }
    text += " ! mux.video_0 ";
    if let Some(track) = film.probe.audio(audio) {
        let _ = write!(text, "d.audio_{} ! mq.sink_1 mq.src_1 ! {} ! mux.audio_0 ", track.index, audio_elements(config, track));
    }
    // more than one version calls it differently
    let block_when_full = if version.at_least(1, 28) { "leaky-type=none" } else { "drop=false" };
    for track in film.subtitles() {
        let parser = if matches!(track.codec.as_str(), "ass" | "ssa") { "ssaparse ! " } else { "" };
        let _ = write!(
            text,
            "d.{} ! queue max-size-buffers=16 max-size-bytes=0 max-size-time=0 ! {parser}webvttenc ! appsink name={} \
             emit-signals=false sync=false async=false max-buffers=16 {block_when_full} wait-on-eos=false ",
            track.pad_name,
            subtitle_sink(track.index)
        );
    }
    // with an index of the film the segments are cut here, else by the muxer
    let fragment = if film.cues.is_some() { 1 } else { config.segment_seconds.saturating_mul(1000) };
    let _ = write!(
        text,
        "mp4mux name=mux fragment-mode=dash-or-mss fragment-duration={fragment} streamable=true ! appsink name=out \
         emit-signals=false sync=false max-buffers=1 {block_when_full} wait-on-eos=false"
    );
    text
}

pub fn subtitle_sink(index: usize) -> String {
    format!("subs_{index}")
}

fn transcoded_video(film: &Film, find_encoder: impl FnOnce(Encoding) -> Option<String>) -> String {
    let config = &film.config;
    let video = film.probe.video();
    let mut text = "decodebin ! ".to_owned();
    if film.is_tone_mapped() {
        let transfer = if video.is_some_and(|video| video.video_transfer == "hlg") { "hlg" } else { "pq" };
        let _ = write!(text, "hdrtonemap transfer={transfer} use-opencl={} ! ", config.use_gpu);
    }
    let frames = video.filter(|video| video.frame_rate_num > 0 && video.frame_rate_den > 0).map_or(25.0, |video| {
        video.frame_rate_num as f64 / video.frame_rate_den as f64
    });
    let key_distance = ((frames * config.segment_seconds as f64).round() as i64).max(1);
    let hardware = video.filter(|_| config.use_gpu && config.hardware_acceleration).and_then(|video| {
        find_encoder(Encoding { width: video.width, height: video.height, bitrate: config.video_bitrate, key_distance })
    });
    text += &hardware.unwrap_or_else(|| {
        let convert = if film.is_tone_mapped() { "" } else { "videoconvert ! " };
        let preset = if config.x264_ultrafast { "ultrafast" } else { "veryfast" };
        format!(
            "{convert}video/x-raw,format=I420 ! x264enc name=video_encoder tune=zerolatency speed-preset={preset} bitrate={} \
             key-int-max={key_distance} bframes=0 byte-stream=false ! video/x-h264,profile=main,{H264_FORMAT}",
            config.video_bitrate
        )
    });
    let _ = write!(text, " ! h264parse config-interval=0 ! h264{TIMESTAMPER} ! video/x-h264,profile=main,{H264_FORMAT}");
    text
}

fn audio_elements(config: &Config, track: &Track) -> String {
    if track.is_browser_aac() {
        return "aacparse ! audio/mpeg,mpegversion=4,stream-format=raw".to_owned();
    }
    let (channels, rate) = (audio_channels(config, Some(track)), audio_rate(config, track));
    let bitrate = config.aac_bitrate_kbps.saturating_mul(if channels > 2 { 2000 } else { 1000 });
    // some decoders call the channels of 5.1 differently, and browsers know only one way
    let mask = if channels == 6 { ",channel-mask=(bitmask)0x000000000000003f" } else { "" };
    format!(
        "decodebin ! audioconvert dithering=none noise-shaping=none ! audioresample quality=2 sinc-filter-mode=full ! \
         audio/x-raw,format=F32LE,layout=interleaved,rate={rate},channels={channels}{mask} ! avenc_aac bitrate={bitrate} ! \
         aacparse ! audio/mpeg,mpegversion=4,stream-format=raw,rate={rate},channels={channels}"
    )
}

fn first_positive(values: [i64; 3]) -> i64 {
    values.into_iter().find(|value| *value > 0).unwrap_or(1)
}

/// How many channels the audio has if it is encoded again
pub fn audio_channels(config: &Config, track: Option<&Track>) -> i64 {
    first_positive([config.aac_channels, track.map_or(0, |track| track.channels), 2]).min(8)
}

/// The nearest rate the encoder knows
fn audio_rate(config: &Config, track: &Track) -> i64 {
    let rate = first_positive([config.aac_samplerate, track.rate, 48000]);
    AAC_RATES.into_iter().min_by_key(|known| known.abs_diff(rate)).unwrap_or(rate)
}

#[cfg(test)]
mod tests {
    use super::super::film::tests::{film, with_cues};
    use super::*;

    const OLD: Version = Version { major: 1, minor: 24, micro: 2, nano: 0 };

    fn describe(film: &Film, audio: i64) -> String {
        super::describe(film, audio, OLD, |_| None)
    }

    #[test]
    fn a_film_that_is_only_repacked() {
        let mut film = film("H.264");
        let want = "souphttpsrc location=\"http://host/film\" is-live=false keep-alive=true timeout=60 retries=5 ! matroskademux name=d \
            multiqueue name=mq use-buffering=false max-size-buffers=5 max-size-bytes=0 max-size-time=0 d.video_0 ! mq.sink_0 mq.src_0 ! \
            h264parse config-interval=0 ! h264timestamper name=video_timestamper ! video/x-h264,stream-format=avc,alignment=au ! mux.video_0 \
            d.audio_1 ! mq.sink_1 mq.src_1 ! aacparse ! audio/mpeg,mpegversion=4,stream-format=raw ! mux.audio_0 \
            d.subtitle_0 ! queue max-size-buffers=16 max-size-bytes=0 max-size-time=0 ! webvttenc ! appsink name=subs_0 \
            emit-signals=false sync=false async=false max-buffers=16 drop=false wait-on-eos=false \
            d.subtitle_2 ! queue max-size-buffers=16 max-size-bytes=0 max-size-time=0 ! ssaparse ! webvttenc ! appsink name=subs_2 \
            emit-signals=false sync=false async=false max-buffers=16 drop=false wait-on-eos=false \
            mp4mux name=mux fragment-mode=dash-or-mss fragment-duration=6000 streamable=true ! appsink name=out \
            emit-signals=false sync=false max-buffers=1 drop=false wait-on-eos=false";
        assert_eq!(describe(&film, 1), want);

        film.config.subtitles = false;
        let film = with_cues(film, &[0, 4, 8]);
        let new = super::describe(&film, 1, Version { minor: 28, ..OLD }, |_| None);
        assert!(new.contains("retry-backoff-factor=0.5 retry-backoff-max=10 !") && new.contains("max-buffers=1 leaky-type=none "));
        assert!(new.contains(" fragment-duration=1 ") && !new.contains("subs_"));
    }

    #[test]
    fn other_formats() {
        for (codec, elements) in [
            ("HEVC", "h265parse config-interval=0 ! h265timestamper name=video_timestamper ! video/x-h265,stream-format=hvc1,alignment=au"),
            ("AV1", "av1parse ! video/x-av1,stream-format=obu-stream,alignment=tu"),
            ("VP9", &format!("vp9parse ! video/x-vp9,{VP9_FORMAT}")),
        ] {
            assert!(describe(&film(codec), 0).contains(&format!("mq.src_0 ! {elements} ! mux.video_0 ")), "{codec}");
        }
        let mut film = film("H.264");
        film.probe.container = "AVI".to_owned();
        film.probe.tracks.retain(|track| track.index == 0 && track.pad_name == "video_0");
        let text = describe(&film, 0);
        assert!(text.contains("! avidemux name=d ") && !text.contains("mux.audio_0"));
    }

    #[test]
    fn audio_is_encoded_as_aac() {
        let mut film = film("H.264");
        let text = describe(&film, 0);
        assert!(text.contains(
            "d.audio_0 ! mq.sink_1 mq.src_1 ! decodebin ! audioconvert dithering=none noise-shaping=none ! audioresample quality=2 \
             sinc-filter-mode=full ! audio/x-raw,format=F32LE,layout=interleaved,rate=48000,channels=6,channel-mask=(bitmask)0x000000000000003f ! \
             avenc_aac bitrate=512000 ! aacparse ! audio/mpeg,mpegversion=4,stream-format=raw,rate=48000,channels=6 ! mux.audio_0 "
        ));
        film.config = Config { aac_channels: 2, aac_samplerate: 47_000, aac_bitrate_kbps: 128, ..Config::default() };
        let text = describe(&film, 0);
        assert!(text.contains("rate=48000,channels=2 ! avenc_aac bitrate=128000 !") && !text.contains("mask"));

        let rate = |rate: i64| audio_rate(&Config::default(), &Track { rate, ..Track::default() });
        assert_eq!([0, 1, 22_000, 192_000].map(rate), [48000, 7350, 22050, 96000]);
        let channels = |channels: i64| audio_channels(&Config::default(), Some(&Track { channels, ..Track::default() }));
        assert_eq!([0, 1, 6, 24].map(channels), [2, 1, 6, 8]);
    }

    #[test]
    fn video_is_encoded_as_h264() {
        let mut film = film("HEVC\n colorimetry=bt2100-pq");
        film.config = Config { transcode_h265: true, ..Config::default() };
        let end = " ! h264parse config-interval=0 ! h264timestamper name=video_timestamper ! video/x-h264,profile=main,stream-format=avc,alignment=au ! mux.video_0 ";
        let text = describe(&film, 0);
        assert!(text.contains(&format!(
            "mq.src_0 ! decodebin ! videoconvert ! video/x-raw,format=I420 ! x264enc name=video_encoder tune=zerolatency speed-preset=veryfast \
             bitrate=10000 key-int-max=144 bframes=0 byte-stream=false ! video/x-h264,profile=main,stream-format=avc,alignment=au{end}"
        )));

        let mut wanted = None;
        let text = super::describe(&film, 0, OLD, |encoding| {
            wanted = Some(encoding);
            Some("encoder".to_owned())
        });
        assert_eq!(wanted, Some(Encoding { width: 1920, height: 800, bitrate: 10_000, key_distance: 144 }));
        assert!(text.contains(&format!("mq.src_0 ! decodebin ! encoder{end}")));

        film.config = Config { hdr_to_sdr: true, use_gpu: false, x264_ultrafast: true, ..Config::default() };
        let text = super::describe(&film, 0, OLD, |_| panic!("it must not be used"));
        assert!(text.contains("mq.src_0 ! decodebin ! hdrtonemap transfer=pq use-opencl=false ! video/x-raw,format=I420 ! x264enc "));
        assert!(text.contains("speed-preset=ultrafast"));
    }
}
