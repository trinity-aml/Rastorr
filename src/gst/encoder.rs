//! Encoders of graphics cards.

use super::ffi::{Change, State};
use super::pipeline::Encoding;
use super::runtime::Runtime;
use std::sync::OnceLock;
use std::time::Duration;

const TEST_LIMIT: Duration = Duration::from_secs(5);
const UPLOAD: &str = "videoconvert ! video/x-raw,format=NV12";

/// The name of the maker, and elements with places for the bitrate and the distance of key frames
const ENCODERS: [(&str, &str); 7] = [
    (
        "Direct3D11 + Media Foundation",
        "d3d11upload ! d3d11convert ! video/x-raw(memory:D3D11Memory),format=NV12 ! \
         mfh264enc name=video_encoder bitrate={bitrate} gop-size={distance} low-latency=true rc-mode=cbr",
    ),
    ("NVIDIA NVENC", "{upload} ! nvh264enc name=video_encoder bitrate={bitrate} gop-size={distance} bframes=0 zerolatency=true rc-mode=cbr"),
    ("Intel Quick Sync", "{upload} ! qsvh264enc name=video_encoder bitrate={bitrate} gop-size={distance} b-frames=0 low-latency=true rate-control=cbr"),
    (
        "AMD AMF",
        "{upload} ! amfh264enc name=video_encoder bitrate={bitrate} gop-size={distance} b-frames=0 usage=low-latency preset=speed rate-control=cbr",
    ),
    ("VAAPI", "{upload} ! vah264enc name=video_encoder bitrate={bitrate} key-int-max={distance} b-frames=0 rate-control=cbr"),
    // Intel has nothing else since Tiger Lake
    ("VAAPI low power", "{upload} ! vah264lpenc name=video_encoder bitrate={bitrate} key-int-max={distance} b-frames=0 rate-control=cbr"),
    ("Direct3D12", "{upload} ! d3d12h264enc name=video_encoder bitrate={bitrate} gop-size={distance} rate-control=cbr"),
];

/// Elements that encode with the graphics card, if it can. The first call may take a while.
pub fn find(runtime: &'static Runtime, encoding: Encoding) -> Option<String> {
    static FOUND: OnceLock<Option<(&str, i64, i64)>> = OnceLock::new();
    let found = FOUND.get_or_init(|| {
        let sizes = [(3840, 2160), (1920, 1080)];
        let mut candidates = ENCODERS.iter().flat_map(|encoder| sizes.map(|size| (encoder, size)));
        let found = candidates.find(|((_, elements), size)| works(runtime, elements, *size));
        match &found {
            Some(((name, _), (width, height))) => tracing::info!("[GStreamer] {name} encodes video up to {width}x{height}"),
            None => tracing::info!("[GStreamer] no graphics card can encode video"),
        }
        found.map(|((_, elements), (width, height))| (*elements, width, height))
    });
    let (elements, max_width, max_height) = (*found)?;
    let fits = |value: i64, max: i64| (128..=max).contains(&value) && value % 2 == 0;
    (fits(encoding.width, max_width) && fits(encoding.height, max_height)).then(|| fill(elements, encoding))
}

fn fill(elements: &str, encoding: Encoding) -> String {
    let elements = elements.replace("{upload}", UPLOAD).replace("{bitrate}", &encoding.bitrate.to_string());
    elements.replace("{distance}", &encoding.key_distance.to_string())
}

/// Encodes two pictures.
fn works(runtime: &'static Runtime, elements: &str, (width, height): (i64, i64)) -> bool {
    let elements = fill(elements, Encoding { width, height, bitrate: 14_000, key_distance: 270 });
    let description = format!(
        "fakesrc num-buffers=2 sizetype=fixed sizemax={} do-timestamp=true format=time ! \
         video/x-raw,format=NV12,width={width},height={height},framerate=30/1 ! {elements} ! h264parse ! \
         video/x-h264,profile=main,stream-format=avc,alignment=au ! \
         appsink name=probe_out emit-signals=false sync=false max-buffers=1 drop=false wait-on-eos=false",
        width * height * 3 / 2
    );
    let Ok(pipeline) = runtime.api.parse(&description) else { return false };
    let Some(sink) = pipeline.child("probe_out") else { return false };
    let works = pipeline.set_state(State::Playing) != Change::Failed && sink.pull(TEST_LIMIT).is_some();
    pipeline.set_state(State::Null);
    works
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_filled() {
        for (name, elements) in ENCODERS {
            let text = fill(elements, Encoding { width: 1, height: 1, bitrate: 14_000, key_distance: 270 });
            assert!(text.contains("name=video_encoder bitrate=14000 ") && text.contains("=270 "), "{name}: {text}");
            assert!(!text.contains(['{', '}']), "{name}: {text}");
        }
    }
}
