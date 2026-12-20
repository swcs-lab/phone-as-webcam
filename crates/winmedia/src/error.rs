use std::fmt;

/// Broad failure category for [`WinMediaError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The codec or OS decoder component is not installed/available.
    Unsupported,
    /// Decoder, Direct3D, or media type initialization failed.
    Init,
    /// The decoder rejected input, produced an output error, or the output
    /// could not be converted to canonical NV12.
    Decode,
}

/// Error returned by the Windows Media Foundation decoding backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinMediaError {
    kind: ErrorKind,
    message: String,
}

impl WinMediaError {
    pub(crate) fn unsupported(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Unsupported,
            message: message.into(),
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn init(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Init,
            message: message.into(),
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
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

impl fmt::Display for WinMediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WinMediaError {}
