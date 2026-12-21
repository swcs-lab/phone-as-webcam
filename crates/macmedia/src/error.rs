use std::fmt;

/// Broad failure category for [`MacMediaError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The codec or OS decoder component is not available on this platform.
    Unsupported,
    /// Decoder, VideoToolbox, or format-description initialization failed.
    Init,
    /// The decoder rejected input, produced an output error, or the output
    /// could not be converted to canonical NV12.
    Decode,
}

/// Error returned by the macOS VideoToolbox decoding backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacMediaError {
    kind: ErrorKind,
    message: String,
}

impl MacMediaError {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn unsupported(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Unsupported,
            message: message.into(),
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn init(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Init,
            message: message.into(),
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn decode(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Decode,
            message: message.into(),
        }
    }

    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    #[must_use]
    pub const fn is_unsupported(&self) -> bool {
        matches!(self.kind, ErrorKind::Unsupported)
    }

    #[must_use]
    pub const fn is_init(&self) -> bool {
        matches!(self.kind, ErrorKind::Init)
    }
}

impl fmt::Display for MacMediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for MacMediaError {}
