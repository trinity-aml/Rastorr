//! External subtitles: finds the files that belong to a video and converts them.

mod convert;
mod encoding;
mod tracks;

pub use convert::{ConvertError, to_vtt};
pub use encoding::{Encoding, decode};
pub use tracks::{Track, is_video, tracks};

/// Subtitle files are small; anything larger is ignored.
pub const MAX_SIZE: u64 = 2 << 20;
