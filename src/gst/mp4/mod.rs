//! Fragmented MP4 as `mp4mux` writes it: turned into HLS segments, and what players have to know
//! about it.

mod boxes;
mod fragment;
mod init;
mod reader;

pub use init::Variant;
pub use reader::{Reader, SHORT_END, Segment};

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Mp4Error {
    #[error("{0}")]
    Invalid(String),
    #[error("mp4 fragment is truncated: {0}")]
    Truncated(String),
    /// The rest of a film that cannot be a segment of its own
    #[error("end of stream remainder is not decodable: it starts with a non-sync sample at {0:.6}s")]
    Undecodable(f64),
}

impl Mp4Error {
    fn invalid(text: impl Into<String>) -> Self {
        Self::Invalid(text.into())
    }
}

type Result<T> = std::result::Result<T, Mp4Error>;
