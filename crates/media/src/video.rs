//! H.264 Annex B decoding via OpenH264 with conversion to tightly packed NV12.

use openh264::{
    decoder::{
        Decoder,
        DecoderConfig,
        Flush,
    },
    formats::YUVSource,
    OpenH264API,
};

use crate::error::MediaError;

fn new_inner() -> Result<Decoder, MediaError> {
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    Decoder::with_api_config(OpenH264API::from_source(), config)
        .map_err(|e| MediaError::VideoInit(e.to_string()))
}

/// Canonical decoded pixel format: tightly packed NV12 (Y plane `w*h`, then
/// interleaved UV plane `w*h/2`; width and height are even).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Nv12,
}

/// Decoded video frame in canonical NV12 layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub pixel_format: PixelFormat,
    /// Tightly packed NV12: `width * height` Y bytes followed by
    /// `width * height / 2` interleaved UV bytes.
    pub data: Vec<u8>,
}

/// H.264 Annex B decoder supporting High profile streams (OpenH264 decoder).
///
/// Feed complete access units (Annex B, SPS/PPS prepended when not present in
/// the stream). The first call(s) may return `Ok(None)` while the decoder
/// consumes SPS/PPS or buffers frames. On decode error the internal OpenH264
/// instance is dropped and the next non-empty decode lazily creates a fresh
/// one (the host still resets and resumes at the next IDR).
pub struct H264Decoder {
    inner: Option<Decoder>,
    frames_decoded: u64,
}

impl H264Decoder {
    /// Create a decoder with automatic per-call flushing disabled; call
    /// [`flush_remaining`](Self::flush_remaining) explicitly when needed.
    pub fn new() -> Result<Self, MediaError> {
        Ok(Self {
            inner: Some(new_inner()?),
            frames_decoded: 0,
        })
    }

    /// Decode one Annex B access unit.
    pub fn decode(&mut self, annex_b: &[u8]) -> Result<Option<DecodedFrame>, MediaError> {
        if annex_b.is_empty() {
            return Ok(None);
        }
        if i32::try_from(annex_b.len()).is_err() {
            return Err(MediaError::Format(
                "access unit exceeds i32::MAX bytes".to_owned(),
            ));
        }
        if self.inner.is_none() {
            self.inner = Some(new_inner()?);
        }
        let Some(decoder) = self.inner.as_mut() else {
            return Err(MediaError::VideoInit("decoder missing".to_owned()));
        };
        let outcome = decoder.decode(annex_b);
        match outcome {
            Ok(Some(yuv)) => match convert_yuv_to_nv12(&yuv) {
                Ok(frame) => {
                    self.frames_decoded = self.frames_decoded.saturating_add(1);
                    Ok(Some(frame))
                }
                Err(e) => {
                    self.inner = None;
                    Err(e)
                }
            },
            Ok(None) => Ok(None),
            Err(e) => {
                // Drop the errored OpenH264 instance so a later decode (after
                // the host resyncs on the next IDR) starts from a fresh decoder.
                self.inner = None;
                Err(MediaError::VideoDecode(e.to_string()))
            }
        }
    }

    /// Drop decoder state (discarding any buffered frames); the next non-empty
    /// decode lazily recreates OpenH264 so the host's cached SPS/PPS prefix is
    /// consumed by a fresh decoder. `frames_decoded` is cumulative across resets.
    pub fn reset(&mut self) {
        self.inner = None;
    }

    /// Flush buffered frames (may return multiple frames at stream end).
    /// On error the internal OpenH264 instance is dropped as well.
    pub fn flush_remaining(&mut self) -> Result<Vec<DecodedFrame>, MediaError> {
        let Some(decoder) = self.inner.as_mut() else {
            return Ok(Vec::new());
        };
        let frames = match decoder.flush_remaining() {
            Ok(frames) => frames,
            Err(e) => {
                self.inner = None;
                return Err(MediaError::VideoDecode(e.to_string()));
            }
        };
        let mut out = Vec::with_capacity(frames.len());
        let mut converted = 0u64;
        for yuv in &frames {
            match convert_yuv_to_nv12(yuv) {
                Ok(frame) => {
                    converted = converted.saturating_add(1);
                    out.push(frame);
                }
                Err(e) => {
                    self.inner = None;
                    return Err(e);
                }
            }
        }
        self.frames_decoded = self.frames_decoded.saturating_add(converted);
        Ok(out)
    }

    #[must_use]
    pub const fn frames_decoded(&self) -> u64 {
        self.frames_decoded
    }
}

/// Convert any planar I420-ish [`YUVSource`] to tightly packed NV12, cropping
/// any row padding implied by the source strides.
#[allow(clippy::similar_names)]
pub fn convert_yuv_to_nv12<S: YUVSource + ?Sized>(yuv: &S) -> Result<DecodedFrame, MediaError> {
    let (width, height) = yuv.dimensions();
    if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 {
        return Err(MediaError::Format(format!(
            "invalid/odd YUV dimensions {width}x{height}"
        )));
    }
    let (y_stride, u_stride, v_stride) = yuv.strides();
    let cw = width / 2;
    let ch = height / 2;
    if y_stride < width || u_stride < cw || v_stride < cw {
        return Err(MediaError::Format(format!(
            "invalid YUV strides y={y_stride} u={u_stride} v={v_stride} for {width}x{height}"
        )));
    }
    let width_u32 =
        u32::try_from(width).map_err(|_| MediaError::Format("width overflow".to_owned()))?;
    let height_u32 =
        u32::try_from(height).map_err(|_| MediaError::Format("height overflow".to_owned()))?;
    let y_len = width
        .checked_mul(height)
        .ok_or_else(|| MediaError::Format("Y plane size overflow".to_owned()))?;
    let uv_len = y_len / 2;
    let total_len = y_len
        .checked_add(uv_len)
        .ok_or_else(|| MediaError::Format("frame size overflow".to_owned()))?;
    let y_plane = yuv.y();
    let u_plane = yuv.u();
    let v_plane = yuv.v();
    let y_need = height
        .checked_mul(y_stride)
        .ok_or_else(|| MediaError::Format("Y stride size overflow".to_owned()))?;
    let u_need = ch
        .checked_mul(u_stride)
        .ok_or_else(|| MediaError::Format("U stride size overflow".to_owned()))?;
    let v_need = ch
        .checked_mul(v_stride)
        .ok_or_else(|| MediaError::Format("V stride size overflow".to_owned()))?;
    if y_plane.len() < y_need || u_plane.len() < u_need || v_plane.len() < v_need {
        return Err(MediaError::Format(
            "YUV plane shorter than dimensions".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity(total_len);
    for row in 0..height {
        let src = row * y_stride;
        out.extend_from_slice(&y_plane[src..src + width]);
    }
    for row in 0..ch {
        let urow = &u_plane[row * u_stride..row * u_stride + cw];
        let vrow = &v_plane[row * v_stride..row * v_stride + cw];
        for col in 0..cw {
            out.push(urow[col]);
            out.push(vrow[col]);
        }
    }
    debug_assert_eq!(out.len(), total_len);
    Ok(DecodedFrame {
        width: width_u32,
        height: height_u32,
        pixel_format: PixelFormat::Nv12,
        data: out,
    })
}

#[cfg(test)]
mod tests {
    use openh264::{
        encoder::Encoder,
        formats::YUVBuffer,
    };

    use super::*;

    struct TestYuv {
        y: Vec<u8>,
        u: Vec<u8>,
        v: Vec<u8>,
    }

    impl YUVSource for TestYuv {
        fn dimensions(&self) -> (usize, usize) {
            (4, 4)
        }
        fn strides(&self) -> (usize, usize, usize) {
            (6, 3, 3)
        }
        fn y(&self) -> &[u8] {
            &self.y
        }
        fn u(&self) -> &[u8] {
            &self.u
        }
        fn v(&self) -> &[u8] {
            &self.v
        }
    }

    #[test]
    fn nv12_conversion_crops_strides_and_interleaves_uv() {
        // 4x4 image; Y stride 6 (2 pad bytes per row), UV stride 3 (1 pad).
        let y = vec![
            1, 2, 3, 4, 99, 99, // row 0
            5, 6, 7, 8, 99, 99, // row 1
            9, 10, 11, 12, 99, 99, // row 2
            13, 14, 15, 16, 99, 99, // row 3
        ];
        let u = vec![10, 11, 99, 12, 13, 99];
        let v = vec![20, 21, 99, 22, 23, 99];
        let yuv = TestYuv { y, u, v };
        let frame = convert_yuv_to_nv12(&yuv).unwrap();
        assert_eq!(frame.width, 4);
        assert_eq!(frame.height, 4);
        assert_eq!(frame.pixel_format, PixelFormat::Nv12);
        assert_eq!(
            frame.data,
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, // Y
                10, 20, 11, 21, // chroma row 0 interleaved U/V
                12, 22, 13, 23, // chroma row 1
            ]
        );
    }

    #[test]
    #[allow(clippy::items_after_statements)]
    fn rejects_bad_dimensions_and_short_planes() {
        struct Bad;
        impl YUVSource for Bad {
            fn dimensions(&self) -> (usize, usize) {
                (3, 2)
            }
            fn strides(&self) -> (usize, usize, usize) {
                (3, 2, 2)
            }
            fn y(&self) -> &[u8] {
                &[]
            }
            fn u(&self) -> &[u8] {
                &[]
            }
            fn v(&self) -> &[u8] {
                &[]
            }
        }
        assert!(convert_yuv_to_nv12(&Bad).is_err());

        struct Short;
        impl YUVSource for Short {
            fn dimensions(&self) -> (usize, usize) {
                (2, 2)
            }
            fn strides(&self) -> (usize, usize, usize) {
                (2, 1, 1)
            }
            fn y(&self) -> &[u8] {
                &[0; 2]
            }
            fn u(&self) -> &[u8] {
                &[0]
            }
            fn v(&self) -> &[u8] {
                &[0]
            }
        }
        assert!(convert_yuv_to_nv12(&Short).is_err());
    }

    #[test]
    fn encodes_and_decodes_synthetic_h264_frame() {
        let mut encoder = Encoder::new().expect("openh264 encoder init");
        let yuv = YUVBuffer::new(64, 64);
        let stream = encoder.encode(&yuv).expect("encode");
        let mut bytes = Vec::new();
        stream.write_vec(&mut bytes);
        assert!(!bytes.is_empty(), "encoder produced empty bitstream");

        let mut decoder = H264Decoder::new().expect("openh264 decoder init");
        let frame = decoder
            .decode(&bytes)
            .expect("decode")
            .expect("decoded frame");
        assert_eq!((frame.width, frame.height), (64, 64));
        assert_eq!(frame.pixel_format, PixelFormat::Nv12);
        assert_eq!(frame.data.len(), 64 * 64 * 3 / 2);
        assert_eq!(decoder.frames_decoded(), 1);

        // Reset drops the decoder; same Annex B bytes carry SPS/PPS + IDR so a
        // fresh decoder succeeds again.
        decoder.reset();
        let again = decoder
            .decode(&bytes)
            .expect("decode after reset")
            .expect("decoded frame after reset");
        assert_eq!((again.width, again.height), (64, 64));
        assert_eq!(decoder.frames_decoded(), 2);

        // Empty slice returns Ok(None) and does not produce a frame.
        assert!(decoder.decode(&[]).unwrap().is_none());
    }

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
        for (idx, &s) in starts.iter().enumerate() {
            let e = starts.get(idx + 1).copied().unwrap_or(data.len());
            out.push(&data[s..e]);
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

    struct DimsYuv {
        dims: (usize, usize),
        strides: (usize, usize, usize),
        y: Vec<u8>,
        u: Vec<u8>,
        v: Vec<u8>,
    }

    impl YUVSource for DimsYuv {
        fn dimensions(&self) -> (usize, usize) {
            self.dims
        }
        fn strides(&self) -> (usize, usize, usize) {
            self.strides
        }
        fn y(&self) -> &[u8] {
            &self.y
        }
        fn u(&self) -> &[u8] {
            &self.u
        }
        fn v(&self) -> &[u8] {
            &self.v
        }
    }

    #[test]
    fn rejects_zero_odd_and_bad_stride_planes() {
        for dims in [(0usize, 4usize), (4, 0), (4, 3), (3, 4)] {
            let yuv = DimsYuv {
                dims,
                strides: (8, 4, 4),
                y: vec![0; 64],
                u: vec![0; 32],
                v: vec![0; 32],
            };
            assert!(convert_yuv_to_nv12(&yuv).is_err(), "dims {dims:?}");
        }
        // Y stride smaller than width.
        let yuv = DimsYuv {
            dims: (4, 4),
            strides: (3, 2, 2),
            y: vec![0; 64],
            u: vec![0; 32],
            v: vec![0; 32],
        };
        assert!(convert_yuv_to_nv12(&yuv).is_err());
        // U/V strides smaller than chroma width are rejected.
        let yuv = DimsYuv {
            dims: (4, 4),
            strides: (4, 1, 2),
            y: vec![0; 16],
            u: vec![0; 8],
            v: vec![0; 8],
        };
        assert!(convert_yuv_to_nv12(&yuv).is_err());
        let yuv = DimsYuv {
            dims: (4, 4),
            strides: (4, 2, 1),
            y: vec![0; 16],
            u: vec![0; 8],
            v: vec![0; 8],
        };
        assert!(convert_yuv_to_nv12(&yuv).is_err());
        // Distinct u_stride/v_stride with sentinel padding must be cropped
        // independently and interleaved U,V exactly.
        let yuv = DimsYuv {
            dims: (4, 4),
            strides: (4, 3, 4),
            y: (1..=16).collect(),
            // 2 chroma rows x u_stride 3: pixels 10,11 / 12,13 + pad 99.
            u: vec![10, 11, 99, 12, 13, 99],
            // 2 chroma rows x v_stride 4: pixels 20,21 / 22,23 + 2 pads.
            v: vec![20, 21, 88, 88, 22, 23, 88, 88],
        };
        let frame = convert_yuv_to_nv12(&yuv).unwrap();
        assert_eq!(
            frame.data,
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 10, 20, 11, 21, 12, 22, 13,
                23,
            ]
        );
    }

    #[test]
    #[allow(clippy::assert_is_empty)]
    fn split_config_idr_and_p_frame_decode() {
        let mut encoder = Encoder::new().expect("openh264 encoder init");
        let yuv1 = YUVBuffer::new(64, 64);
        let mut bytes1 = Vec::new();
        encoder.encode(&yuv1).unwrap().write_vec(&mut bytes1);
        let nals1 = split_annexb(&bytes1);
        let mut config = Vec::new();
        let mut idr = Vec::new();
        for nal in nals1 {
            match nal_type(nal) {
                7 | 8 => config.extend_from_slice(nal),
                5 => idr.extend_from_slice(nal),
                _ => {}
            }
        }
        assert!(!config.is_empty() && !idr.is_empty(), "SPS/PPS/IDR split");
        let mut decoder = H264Decoder::new().unwrap();
        // Standalone SPS/PPS produces no frame.
        assert!(decoder.decode(&config).unwrap().is_none());
        // IDR without repeated SPS/PPS decodes using cached parameter sets.
        let frame1 = decoder
            .decode(&idr)
            .expect("idr decode")
            .expect("idr frame");
        assert_eq!((frame1.width, frame1.height), (64, 64));
        assert_eq!(frame1.data.len(), 64 * 64 * 3 / 2);

        // Second synthetic frame produces a P-frame (or another VCL NAL).
        let yuv2 = YUVBuffer::new(64, 64);
        let mut bytes2 = Vec::new();
        encoder.encode(&yuv2).unwrap().write_vec(&mut bytes2);
        let frame2 = decoder
            .decode(&bytes2)
            .expect("p-frame decode")
            .expect("p-frame output");
        assert_eq!((frame2.width, frame2.height), (64, 64));
        assert_eq!(decoder.frames_decoded(), 2);
        let flushed = decoder.flush_remaining().expect("flush");
        assert!(flushed.len() <= 1);
        assert_eq!(decoder.frames_decoded(), 2 + flushed.len() as u64);

        // After reset, a P-frame alone cannot produce a frame without SPS/PPS.
        decoder.reset();
        let p_nals: Vec<&[u8]> = split_annexb(&bytes2);
        let mut p_only = Vec::new();
        for nal in p_nals {
            if (1..=4).contains(&nal_type(nal)) {
                p_only.extend_from_slice(nal);
            }
        }
        assert!(!p_only.is_empty());
        assert!(!matches!(decoder.decode(&p_only), Ok(Some(_))));
    }
}
