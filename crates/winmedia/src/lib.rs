//! Windows Media Foundation video decoding backend for phone-as-webcam.
//!
//! This crate is the only place that talks to Media Foundation, COM, and
//! Direct3D 11. It is deliberately OS-facing and separate from
//! `phone-as-webcam-media` (which stays pure safe Rust for H.264/Opus) and from
//! the host session logic.
//!
//! - H.264 and HEVC Annex B access units are decoded by Media Foundation
//!   decoder MFTs (inbox Microsoft H.264 decoder; the registered HEVC decoder
//!   MFT, normally provided by the *HEVC Video Extensions* package or a
//!   third-party codec).
//! - In hardware mode the MFT receives an `IMFDXGIDeviceManager` backed by a
//!   hardware Direct3D 11 device (video support + multithread protection), so
//!   the MFT decodes through DXVA/D3D11 video acceleration and emits NV12
//!   textures that are copied to a staging texture and read back on the CPU.
//! - In software mode the same MFT runs without a Direct3D device manager and
//!   writes NV12 into system-memory samples.
//! - `DecodePreference::Auto` tries hardware first and falls back to the
//!   software MFT path. The host additionally keeps OpenH264 as the software
//!   fallback for H.264.
//!
//! All COM, Media Foundation, and Direct3D calls are wrapped behind the safe
//! [`MfVideoDecoder`] API. Unsafe code is confined to the `mf` backend module
//! and every block is documented with its safety contract.

#![deny(unsafe_code)]
#![allow(
    clippy::doc_markdown,
    clippy::missing_errors_doc,
    clippy::wildcard_imports
)]

#[cfg(any(windows, test))]
mod annexb;
mod error;
#[cfg(windows)]
mod mf;
#[cfg(not(windows))]
mod stub;

pub use error::{
    ErrorKind,
    WinMediaError,
};
#[cfg(windows)]
pub use mf::{
    probe,
    MfVideoDecoder,
};
#[cfg(not(windows))]
pub use stub::{
    probe,
    MfVideoDecoder,
};

/// Video codec supported by the Media Foundation backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
}

/// Preferred decoding path for [`MfVideoDecoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DecodePreference {
    /// Try the Direct3D 11 hardware path and fall back to the software MFT
    /// path if hardware decoding cannot be initialized.
    #[default]
    Auto,
    /// Require the Direct3D 11 hardware path; fail if it is unavailable.
    Hardware,
    /// Use the decoder MFT without Direct3D acceleration (system memory).
    Software,
}

/// Which path an initialized decoder actually selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderBackend {
    Hardware,
    Software,
}

/// Runtime description of the active decoder backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecoderInfo {
    pub backend: DecoderBackend,
    /// Friendly name of the Media Foundation transform in use.
    pub decoder_name: String,
    /// Direct3D 11 adapter used for hardware readback, when applicable.
    pub gpu_name: Option<String>,
    /// Why the software path was selected instead of hardware (`Auto` mode
    /// only; `None` when no fallback occurred).
    pub fallback_reason: Option<String>,
}

/// Result of probing decoder availability without creating a live decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeReport {
    /// Friendly name of the decoder MFT that would be used.
    pub decoder_name: String,
    /// True when a hardware D3D11 path could be initialized for this codec.
    pub hardware_available: bool,
    /// Direct3D 11 adapter name when hardware decoding is available.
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
