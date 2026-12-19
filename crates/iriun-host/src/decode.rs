//! Pluggable media decoder traits, factories, and the native OpenH264/Opus
//! decoder implementations.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use iriun_proto::Codec;

/// Canonical decoded pixel layout: tightly packed NV12: `width * height` Y
/// bytes followed by `width * height / 2` interleaved UV bytes (`width` must
/// be even). Null decoders leave `data` empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Nv12,
}

/// An encoded video access unit passed to a [`VideoDecoder`].
#[derive(Debug, Clone, PartialEq)]
pub struct EncodedVideoUnit {
    /// Wire timestamp echoed in `0x09` (not used as decoder PTS).
    pub pts_seconds: f32,
    /// Annex B access unit bytes (possibly coalesced with cached parameter sets).
    pub data: Vec<u8>,
    /// Host receive-side monotonic time for long-session A/V sync.
    pub received_at: Instant,
}

/// A decoded video frame.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedVideoFrame {
    pub pts_seconds: f32,
    pub received_at: Instant,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub data: Vec<u8>,
}

/// Video decoder abstraction. Errors are recoverable strings surfaced in stats.
pub trait VideoDecoder: Send {
    fn decode(
        &mut self,
        codec: Codec,
        unit: &EncodedVideoUnit,
    ) -> Result<Vec<DecodedVideoFrame>, String>;

    /// Flush buffered frames at stream teardown/epoch changes.
    fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, String> {
        Ok(Vec::new())
    }

    /// Flush/reset decoder state (called before decoding the first IDR after a
    /// queue drop/overflow or stream epoch change).
    fn reset(&mut self);
}

/// Audio decoder abstraction (Opus packet -> PCM samples; empty when null).
pub trait AudioDecoder: Send {
    fn decode(&mut self, opus: &[u8]) -> Result<Vec<i16>, String>;
    fn reset(&mut self);
}

/// Factory used by the session runner to create decoders after format selection.
pub trait DecoderFactory: Send + Sync {
    fn create_video(
        &self,
        codec: Codec,
        width: u32,
        height: u32,
    ) -> Result<Box<dyn VideoDecoder>, String>;
    fn create_audio(&self) -> Result<Box<dyn AudioDecoder>, String>;
}

/// Phase 2A null decoder factory.
#[derive(Debug, Default)]
pub struct NullDecoderFactory;

impl DecoderFactory for NullDecoderFactory {
    fn create_video(
        &self,
        _codec: Codec,
        width: u32,
        height: u32,
    ) -> Result<Box<dyn VideoDecoder>, String> {
        Ok(Box::new(NullVideoDecoder::new(width, height)))
    }

    fn create_audio(&self) -> Result<Box<dyn AudioDecoder>, String> {
        Ok(Box::new(NullAudioDecoder))
    }
}

/// Convenience constructor for a shared null factory.
#[must_use]
pub fn null_factory() -> Arc<dyn DecoderFactory> {
    Arc::new(NullDecoderFactory)
}

/// Phase 2A decoder: returns one empty NV12 frame slot per access unit so
/// timing/queue behavior can be exercised without a real decoder.
pub struct NullVideoDecoder {
    width: u32,
    height: u32,
}

impl NullVideoDecoder {
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

impl VideoDecoder for NullVideoDecoder {
    fn decode(
        &mut self,
        _codec: Codec,
        unit: &EncodedVideoUnit,
    ) -> Result<Vec<DecodedVideoFrame>, String> {
        Ok(vec![DecodedVideoFrame {
            pts_seconds: unit.pts_seconds,
            received_at: unit.received_at,
            width: self.width,
            height: self.height,
            format: PixelFormat::Nv12,
            data: Vec::new(),
        }])
    }

    fn reset(&mut self) {}
}

/// Phase 2A audio decoder: accepts non-empty packets and returns no PCM.
#[derive(Debug, Default)]
pub struct NullAudioDecoder;

impl AudioDecoder for NullAudioDecoder {
    fn decode(&mut self, opus: &[u8]) -> Result<Vec<i16>, String> {
        if opus.is_empty() {
            return Err("empty Opus packet".to_owned());
        }
        Ok(Vec::new())
    }

    fn reset(&mut self) {}
}

/// Maximum buffered input metadata entries kept while waiting for `OpenH264`
/// to output the corresponding decoded frames (covers reorder delay with slack).
const MAX_PENDING_META: usize = 256;

#[derive(Debug, Clone, Copy)]
struct FrameMeta {
    pts_seconds: f32,
    received_at: Instant,
}

/// Bounded FIFO of input metadata matched to decoded frames in output order.
#[derive(Default)]
struct MetaFifo {
    entries: VecDeque<FrameMeta>,
    last: Option<FrameMeta>,
}

impl MetaFifo {
    fn push(&mut self, meta: FrameMeta) {
        if self.entries.len() >= MAX_PENDING_META {
            let _ = self.entries.pop_front();
        }
        self.entries.push_back(meta);
        self.last = Some(meta);
    }

    fn pop_front(&mut self) -> Option<FrameMeta> {
        self.entries.pop_front()
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.last = None;
    }
}

/// True when an Annex B unit contains an H.264 VCL NAL (types 1-5), i.e. a
/// slice that can produce a decoded frame. Config-only (SPS/PPS) and SEI
/// units are still fed to the decoder but carry no frame metadata.
fn has_vcl_nal(data: &[u8]) -> bool {
    let mut i = 0usize;
    while i + 3 <= data.len() {
        let header = if data[i] == 0 && data[i + 1] == 0 {
            if i + 4 <= data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                Some(i + 4)
            } else if data[i + 2] == 1 {
                Some(i + 3)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(header) = header {
            if let Some(&byte) = data.get(header) {
                if (1..=5).contains(&(byte & 0x1f)) {
                    return true;
                }
            }
            i = header;
        } else {
            i += 1;
        }
    }
    false
}

/// Adapter from `iriun_media::H264Decoder` to the host decoder trait.
///
/// `OpenH264` may delay output by a few frames (reordering/buffering), so a
/// FIFO of VCL-input metadata is kept and matched to decoded frames in output
/// order (including frames returned by `flush()`). Non-VCL units do not enter
/// the FIFO, so a config/SEI unit that yields `Ok(None)` cannot shift later
/// frame timestamps.
pub struct MediaH264Adapter {
    inner: iriun_media::H264Decoder,
    meta: MetaFifo,
}

impl MediaH264Adapter {
    /// Create an OpenH264-backed H.264 decoder.
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            inner: iriun_media::H264Decoder::new().map_err(|e| e.to_string())?,
            meta: MetaFifo::default(),
        })
    }

    fn frame_from_meta(meta: FrameMeta, frame: iriun_media::DecodedFrame) -> DecodedVideoFrame {
        DecodedVideoFrame {
            pts_seconds: meta.pts_seconds,
            received_at: meta.received_at,
            width: frame.width,
            height: frame.height,
            format: PixelFormat::Nv12,
            data: frame.data,
        }
    }
}

impl VideoDecoder for MediaH264Adapter {
    fn decode(
        &mut self,
        codec: Codec,
        unit: &EncodedVideoUnit,
    ) -> Result<Vec<DecodedVideoFrame>, String> {
        if codec != Codec::H264 {
            return Err("native H.264 decoder received a non-H.264 codec".to_owned());
        }
        let meta = FrameMeta {
            pts_seconds: unit.pts_seconds,
            received_at: unit.received_at,
        };
        if has_vcl_nal(&unit.data) {
            self.meta.push(meta);
        }
        match self.inner.decode(&unit.data) {
            Ok(Some(frame)) => {
                let matched = self.meta.pop_front().unwrap_or(meta);
                Ok(vec![Self::frame_from_meta(matched, frame)])
            }
            Ok(None) => Ok(Vec::new()),
            Err(e) => {
                self.meta.clear();
                Err(e.to_string())
            }
        }
    }

    fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, String> {
        let now = Instant::now();
        let frames = match self.inner.flush_remaining() {
            Ok(frames) => frames,
            Err(e) => {
                self.meta.clear();
                return Err(e.to_string());
            }
        };
        let fallback = self.meta.last.unwrap_or(FrameMeta {
            pts_seconds: 0.0,
            received_at: now,
        });
        let mut out = Vec::with_capacity(frames.len());
        for frame in frames {
            let meta = self.meta.pop_front().unwrap_or(fallback);
            out.push(Self::frame_from_meta(meta, frame));
        }
        // Flushing drains OpenH264; any unmatched entries are stale.
        self.meta.clear();
        Ok(out)
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.meta.clear();
    }
}

/// Adapter from `iriun_media::OpusDecoder` to the host decoder trait.
pub struct MediaOpusAdapter {
    inner: iriun_media::OpusDecoder,
}

impl MediaOpusAdapter {
    /// Create a 48 kHz mono libopus decoder.
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            inner: iriun_media::OpusDecoder::new().map_err(|e| e.to_string())?,
        })
    }
}

impl AudioDecoder for MediaOpusAdapter {
    fn decode(&mut self, opus: &[u8]) -> Result<Vec<i16>, String> {
        self.inner.decode(opus).map_err(|e| e.to_string())
    }

    fn reset(&mut self) {
        self.inner.reset();
    }
}

/// Native decoder factory: `OpenH264` for H.264 video and `libopus` for audio.
/// HEVC is intentionally rejected until a HEVC decoder backend is added.
#[derive(Debug, Default)]
pub struct MediaDecoderFactory;

impl DecoderFactory for MediaDecoderFactory {
    fn create_video(
        &self,
        codec: Codec,
        _width: u32,
        _height: u32,
    ) -> Result<Box<dyn VideoDecoder>, String> {
        match codec {
            Codec::H264 => Ok(Box::new(MediaH264Adapter::new()?)),
            Codec::Hevc => Err(
                "HEVC decoding is not supported by the native decoder; use --codec 1 or --decoder null"
                    .to_owned(),
            ),
        }
    }

    fn create_audio(&self) -> Result<Box<dyn AudioDecoder>, String> {
        Ok(Box::new(MediaOpusAdapter::new()?))
    }
}

/// Convenience constructor for the native OpenH264+Opus decoder factory.
#[must_use]
pub fn native_factory() -> Arc<dyn DecoderFactory> {
    Arc::new(MediaDecoderFactory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::assert_is_empty)]
    fn null_decoders_basic() {
        let mut v = NullVideoDecoder::new(1280, 720);
        let unit = EncodedVideoUnit {
            pts_seconds: 1.0,
            data: vec![1, 2, 3],
            received_at: Instant::now(),
        };
        let frames = v.decode(Codec::H264, &unit).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].width, 1280);
        assert_eq!(frames[0].height, 720);
        assert_eq!(frames[0].format, PixelFormat::Nv12);
        assert!(frames[0].data.is_empty());
        assert_eq!(frames[0].received_at, unit.received_at);
        v.reset();
        assert_eq!(v.flush().unwrap().len(), 0);

        let mut a = NullAudioDecoder;
        assert!(a.decode(&[]).is_err());
        assert_eq!(a.decode(&[0xf8, 0x00]).unwrap(), Vec::<i16>::new());
        a.reset();
    }

    #[test]
    fn factories_create_expected_decoders() {
        let f = null_factory();
        assert!(f.create_video(Codec::Hevc, 640, 480).is_ok());
        assert!(f.create_audio().is_ok());

        let n = native_factory();
        assert!(n.create_video(Codec::H264, 1280, 720).is_ok());
        assert!(n.create_video(Codec::Hevc, 1280, 720).is_err());
        assert!(n.create_audio().is_ok());
    }

    #[test]
    fn h264_adapter_preserves_input_metadata_on_decoded_frame() {
        use openh264::encoder::Encoder;
        use openh264::formats::YUVBuffer;

        let mut encoder = Encoder::new().unwrap();
        let mut bytes = Vec::new();
        encoder
            .encode(&YUVBuffer::new(64, 64))
            .unwrap()
            .write_vec(&mut bytes);
        let mut adapter = MediaH264Adapter::new().unwrap();
        let received_at = Instant::now();
        let frames = adapter
            .decode(
                Codec::H264,
                &EncodedVideoUnit {
                    pts_seconds: 2.5,
                    data: bytes,
                    received_at,
                },
            )
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].pts_seconds, 2.5);
        assert_eq!(frames[0].received_at, received_at);
        assert_eq!((frames[0].width, frames[0].height), (64, 64));
        assert_eq!(frames[0].format, PixelFormat::Nv12);
        assert_eq!(frames[0].data.len(), 64 * 64 * 3 / 2);
        adapter.reset();
        assert!(adapter
            .decode(
                Codec::Hevc,
                &EncodedVideoUnit {
                    pts_seconds: 0.0,
                    data: Vec::new(),
                    received_at,
                },
            )
            .is_err());
    }

    #[test]
    fn h264_adapter_ignores_non_vcl_units_for_metadata() {
        use openh264::encoder::Encoder;
        use openh264::formats::YUVBuffer;

        fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
            let mut starts = Vec::new();
            let mut i = 0usize;
            while i + 3 <= data.len() {
                if data[i] == 0 && data[i + 1] == 0 {
                    if i + 4 <= data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                        starts.push(i);
                        i += 4;
                        continue;
                    }
                    if data[i + 2] == 1 {
                        starts.push(i);
                        i += 3;
                        continue;
                    }
                }
                i += 1;
            }
            let mut out = Vec::new();
            for (idx, &start) in starts.iter().enumerate() {
                let end = starts.get(idx + 1).copied().unwrap_or(data.len());
                out.push(&data[start..end]);
            }
            out
        }

        fn nal_type(nal: &[u8]) -> u8 {
            let off = if nal.starts_with(&[0, 0, 0, 1]) {
                4
            } else if nal.starts_with(&[0, 0, 1]) {
                3
            } else {
                0
            };
            nal.get(off).copied().unwrap_or(0) & 0x1f
        }

        let mut encoder = Encoder::new().unwrap();
        let mut bytes = Vec::new();
        encoder
            .encode(&YUVBuffer::new(64, 64))
            .unwrap()
            .write_vec(&mut bytes);
        let mut config = Vec::new();
        let mut idr = Vec::new();
        for nal in split_annexb(&bytes) {
            match nal_type(nal) {
                7 | 8 => config.extend_from_slice(nal),
                5 => idr.extend_from_slice(nal),
                _ => {}
            }
        }
        assert!(!config.is_empty() && !idr.is_empty());

        let mut adapter = MediaH264Adapter::new().unwrap();
        let t0 = Instant::now();
        let frames = adapter
            .decode(
                Codec::H264,
                &EncodedVideoUnit {
                    pts_seconds: 0.25,
                    data: config,
                    received_at: t0,
                },
            )
            .unwrap();
        assert_eq!(frames.len(), 0);
        let t1 = t0 + std::time::Duration::from_millis(10);
        let frames = adapter
            .decode(
                Codec::H264,
                &EncodedVideoUnit {
                    pts_seconds: 1.0,
                    data: idr,
                    received_at: t1,
                },
            )
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].pts_seconds, 1.0);
        assert_eq!(frames[0].received_at, t1);
    }

    #[test]
    fn meta_fifo_rolls_over_and_clears() {
        assert!(!has_vcl_nal(&[]));
        assert!(!has_vcl_nal(&[0, 0, 0, 1, 0x67, 0x64]));
        assert!(has_vcl_nal(&[0, 0, 0, 1, 0x65, 0xb8]));
        assert!(has_vcl_nal(&[0, 0, 1, 0x41, 0x9a]));

        let base = Instant::now();
        let mut fifo = MetaFifo::default();
        let total = MAX_PENDING_META + 5;
        for i in 0..total {
            fifo.push(FrameMeta {
                pts_seconds: f32::from(u16::try_from(i).unwrap()),
                received_at: base,
            });
        }
        assert_eq!(fifo.entries.len(), MAX_PENDING_META);
        assert_eq!(fifo.pop_front().unwrap().pts_seconds, 5.0);
        assert_eq!(fifo.entries.len(), MAX_PENDING_META - 1);
        fifo.clear();
        assert_eq!(fifo.entries.len(), 0);
        assert!(fifo.last.is_none());
    }
}
