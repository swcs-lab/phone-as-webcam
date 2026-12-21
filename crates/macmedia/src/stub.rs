//! Non-macOS stub: keeps the workspace compiling on other platforms while
//! reporting that the VideoToolbox backend is unavailable.

use crate::{
    DecodedFrame,
    DecoderInfo,
    MacMediaError,
    ProbeReport,
    VideoCodec,
};

/// Non-macOS placeholder decoder that always fails initialization.
pub struct MacVideoDecoder {
    codec: VideoCodec,
}

impl MacVideoDecoder {
    #[must_use]
    pub fn new(codec: VideoCodec, _width: u32, _height: u32) -> Self {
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
    ) -> Result<Vec<DecodedFrame>, MacMediaError> {
        Err(MacMediaError::unsupported(UNAVAILABLE))
    }

    pub fn flush(&mut self) -> Result<Vec<DecodedFrame>, MacMediaError> {
        Err(MacMediaError::unsupported(UNAVAILABLE))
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

const UNAVAILABLE: &str = "VideoToolbox decoding is only available on macOS";

/// Probe stub: the VideoToolbox backend is never available off macOS.
pub fn probe(_codec: VideoCodec) -> Result<ProbeReport, MacMediaError> {
    Err(MacMediaError::unsupported(UNAVAILABLE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    #[test]
    fn stub_reports_unsupported_everywhere() {
        let mut decoder = MacVideoDecoder::new(VideoCodec::H264, 1280, 720);
        assert_eq!(decoder.codec(), VideoCodec::H264);
        assert!(decoder.backend_info().is_none());
        assert_eq!(decoder.decoded_frames(), 0);

        let err = decoder.decode(&[0, 0, 0, 1, 0x65], 10).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);
        assert!(err.is_unsupported());
        assert!(!err.is_init());
        assert_ne!(err.message(), "");

        let err = decoder.flush().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);

        decoder.reset();
        assert_eq!(decoder.decoded_frames(), 0);

        let err = probe(VideoCodec::Hevc).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);
    }
}
