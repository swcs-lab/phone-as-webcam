//! macOS VideoToolbox video decoding backend for phone-as-webcam.
//!
//! This crate is the macOS counterpart of `phone-as-webcam-winmedia`: it
//! decodes H.264 and HEVC Annex B access units through Apple's VideoToolbox
//! framework (with hardware acceleration when the Mac supports it) and returns
//! canonical tightly packed NV12 frames.
//!
//! On non-macOS hosts the crate compiles to a stub that reports the backend as
//! unavailable, matching `winmedia`'s cross-platform behavior. Unsafe code is
//! confined to the `vt` backend module and every block is documented with its
//! safety contract.

#![deny(unsafe_code)]
#![allow(
    clippy::doc_markdown,
    clippy::missing_errors_doc,
    clippy::wildcard_imports
)]

#[cfg(any(target_os = "macos", test))]
mod annexb;
mod error;
#[cfg(any(target_os = "macos", test))]
mod pixel;
#[cfg(not(target_os = "macos"))]
mod stub;
#[cfg(target_os = "macos")]
mod vt;

pub use error::{
    ErrorKind,
    MacMediaError,
};
#[cfg(not(target_os = "macos"))]
pub use stub::{
    probe,
    MacVideoDecoder,
};
#[cfg(target_os = "macos")]
pub use vt::{
    probe,
    MacVideoDecoder,
};

/// Video codec supported by the VideoToolbox backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
}

/// Which decoding path an initialized decoder selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderBackend {
    Hardware,
    Software,
}

/// Runtime description of the active decoder backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecoderInfo {
    pub backend: DecoderBackend,
    /// Friendly name of the decoder in use.
    pub decoder_name: String,
    /// GPU used for hardware decoding, when known.
    pub gpu_name: Option<String>,
    /// Why the software path was selected instead of hardware (`None` when no
    /// fallback occurred).
    pub fallback_reason: Option<String>,
}

/// Result of probing decoder availability without creating a live decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeReport {
    /// Friendly name of the decoder that would be used.
    pub decoder_name: String,
    /// True when VideoToolbox reports hardware decode support for the codec.
    pub hardware_available: bool,
    /// GPU adapter name when hardware decoding is available, if known.
    pub gpu_name: Option<String>,
}

/// A decoded frame in canonical tightly packed NV12.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    /// Caller-supplied sample timestamp echoed from the input access unit.
    pub timestamp: i64,
    pub width: u32,
    pub height: u32,
    /// Tightly packed NV12: `width * height` Y bytes followed by
    /// `width * height / 2` interleaved UV bytes.
    pub data: Vec<u8>,
}
