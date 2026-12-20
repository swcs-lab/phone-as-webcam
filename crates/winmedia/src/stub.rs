//! Non-Windows stub: keeps the workspace compiling on other platforms while
//! reporting that the Media Foundation backend is unavailable.

use crate::{
    DecodePreference,
    DecodedFrame,
    DecoderInfo,
    ProbeReport,
    VideoCodec,
    WinMediaError,
};

/// Non-Windows placeholder decoder that always fails initialization.
pub struct MfVideoDecoder {
    codec: VideoCodec,
}

impl MfVideoDecoder {
    #[must_use]
    pub fn new(
        codec: VideoCodec,
        _width: u32,
        _height: u32,
        _preference: DecodePreference,
    ) -> Self {
        Self { codec }
    }

    #[must_use]
    pub const fn codec(&self) -> VideoCodec {
        self.codec
    }

    pub fn decode(
        &mut self,
        _annex_b: &[u8],
        _sample_time: i64,
    ) -> Result<Vec<DecodedFrame>, WinMediaError> {
        Err(WinMediaError::unsupported(UNAVAILABLE))
    }

    pub fn flush(&mut self) -> Result<Vec<DecodedFrame>, WinMediaError> {
        Err(WinMediaError::unsupported(UNAVAILABLE))
    }

    pub fn reset(&mut self) {}

    #[must_use]
    pub const fn backend_info(&self) -> Option<&DecoderInfo> {
        None
    }

    #[must_use]
    pub const fn decoded_frames(&self) -> u64 {
        0
    }
}

const UNAVAILABLE: &str = "Media Foundation decoding is only available on Windows";

/// Probe stub: the Media Foundation backend is never available off Windows.
pub fn probe(_codec: VideoCodec) -> Result<ProbeReport, WinMediaError> {
    Err(WinMediaError::unsupported(UNAVAILABLE))
}
