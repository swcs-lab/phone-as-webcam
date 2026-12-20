//! Error type for `phone-as-webcam-media`.

use std::fmt;

/// Media decode/configuration error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    VideoInit(String),
    VideoDecode(String),
    AudioInit(String),
    AudioDecode(String),
    Format(String),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VideoInit(e) => write!(f, "video decoder init failed: {e}"),
            Self::VideoDecode(e) => write!(f, "video decode failed: {e}"),
            Self::AudioInit(e) => write!(f, "audio decoder init failed: {e}"),
            Self::AudioDecode(e) => write!(f, "audio decode failed: {e}"),
            Self::Format(e) => write!(f, "format error: {e}"),
        }
    }
}

impl std::error::Error for MediaError {}
