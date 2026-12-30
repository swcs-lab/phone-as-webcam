//! Pluggable media decoder traits, factories, and the native decoder
//! implementations (`OpenH264` + Media Foundation hardware/software H.264/HEVC,
//! plus libopus audio).

use std::{
    collections::{
        BTreeMap,
        VecDeque,
    },
    sync::Arc,
    time::Instant,
};

#[cfg(target_os = "macos")]
use phone_as_webcam_macmedia::{
    probe as probe_macmedia,
    DecodedFrame as MacDecodedFrame,
    MacVideoDecoder,
    VideoCodec as MacVideoCodec,
};
use phone_as_webcam_proto::Codec;
#[allow(unused_imports)]
use phone_as_webcam_winmedia::probe as probe_winmedia;
use phone_as_webcam_winmedia::{
    DecodePreference,
    MfVideoDecoder,
    VideoCodec as WinVideoCodec,
};

use crate::latency::FrameTrace;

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
    /// Per-frame latency trace (`None` unless `--profile-latency` is enabled).
    pub trace: Option<FrameTrace>,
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
    /// Per-frame latency trace carried from the originating input unit.
    pub trace: Option<FrameTrace>,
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

    /// Optional diagnostics: active Media Foundation backend (hardware or
    /// software MFT, decoder name, GPU, fallback reason). Returns `None` for
    /// decoders that do not use Media Foundation (`OpenH264` or null).
    fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        None
    }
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
            trace: unit.trace,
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
    trace: Option<FrameTrace>,
}

fn untraced_meta(received_at: Instant) -> FrameMeta {
    FrameMeta {
        pts_seconds: 0.0,
        received_at,
        trace: None,
    }
}

fn decoded_frame_from_meta(
    meta: FrameMeta,
    width: u32,
    height: u32,
    data: Vec<u8>,
) -> DecodedVideoFrame {
    DecodedVideoFrame {
        pts_seconds: meta.pts_seconds,
        received_at: meta.received_at,
        width,
        height,
        format: PixelFormat::Nv12,
        data,
        trace: meta.trace,
    }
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

/// Adapter from `phone_as_webcam_media::H264Decoder` to the host decoder trait.
///
/// `OpenH264` may delay output by a few frames (reordering/buffering), so a
/// FIFO of VCL-input metadata is kept and matched to decoded frames in output
/// order (including frames returned by `flush()`). Non-VCL units do not enter
/// the FIFO, so a config/SEI unit that yields `Ok(None)` cannot shift later
/// frame timestamps.
pub struct MediaH264Adapter {
    inner: phone_as_webcam_media::H264Decoder,
    meta: MetaFifo,
}

impl MediaH264Adapter {
    /// Create an `OpenH264`-backed H.264 decoder.
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            inner: phone_as_webcam_media::H264Decoder::new().map_err(|e| e.to_string())?,
            meta: MetaFifo::default(),
        })
    }

    fn frame_from_meta(
        meta: FrameMeta,
        frame: phone_as_webcam_media::DecodedFrame,
    ) -> DecodedVideoFrame {
        decoded_frame_from_meta(meta, frame.width, frame.height, frame.data)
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
            trace: unit.trace,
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
        let fallback = self.meta.last.unwrap_or_else(|| untraced_meta(now));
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

/// Flags describing the NAL units in one Annex B access unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct NalFlags {
    has_vcl: bool,
    has_idr: bool,
    has_sps: bool,
    has_pps: bool,
}

/// Scan Annex B NAL units and return their NAL types. Empty NAL units and
/// truncated HEVC NAL headers (fewer than 2 payload bytes before the next
/// start code or end of data) are skipped.
fn scan_annexb_nal_types(codec: Codec, data: &[u8]) -> Vec<u8> {
    let n = data.len();
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i + 3 <= n {
        if data[i] == 0 && data[i + 1] == 0 {
            if i + 4 <= n && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, i + 4));
                i += 4;
                continue;
            }
            if data[i + 2] == 1 {
                starts.push((i, i + 3));
                i += 3;
                continue;
            }
        }
        i += 1;
    }
    let mut nal_types = Vec::with_capacity(starts.len());
    for (index, &(_start, header)) in starts.iter().enumerate() {
        let raw_end = starts.get(index + 1).map_or(n, |&(next, _)| next);
        if header >= raw_end {
            continue;
        }
        // Ignore trailing_zero_8bits so a truncated NAL whose only remaining
        // byte is zero padding is treated exactly like the winmedia scanner.
        let mut end = raw_end;
        while end > header && data[end - 1] == 0 {
            end -= 1;
        }
        if end <= header {
            continue;
        }
        match codec {
            Codec::H264 => nal_types.push(data[header] & 0x1f),
            Codec::Hevc => {
                if header + 2 > end {
                    continue;
                }
                nal_types.push((data[header] >> 1) & 0x3f);
            }
        }
    }
    nal_types
}

fn scan_annexb_flags(codec: Codec, data: &[u8]) -> NalFlags {
    let mut flags = NalFlags::default();
    for nal_type in scan_annexb_nal_types(codec, data) {
        match (codec, nal_type) {
            (Codec::H264, 5) => {
                flags.has_vcl = true;
                flags.has_idr = true;
            }
            (Codec::H264, 1..=4) => flags.has_vcl = true,
            (Codec::H264, 7) | (Codec::Hevc, 33) => flags.has_sps = true,
            (Codec::H264, 8) | (Codec::Hevc, 34) => flags.has_pps = true,
            (Codec::Hevc, 0..=31) => {
                flags.has_vcl = true;
                if (16..=21).contains(&nal_type) {
                    flags.has_idr = true;
                }
            }
            _ => {}
        }
    }
    flags
}

/// True when an Annex B unit contains a VCL NAL for `codec` (H.264 slice NAL
/// types 1-5; HEVC VCL NAL types 0-31), i.e. a slice that can produce a
/// decoded frame.
fn has_vcl_nal_for(codec: Codec, data: &[u8]) -> bool {
    scan_annexb_flags(codec, data).has_vcl
}

/// True when an Annex B H.264 unit contains a VCL NAL (types 1-5).
fn has_vcl_nal(data: &[u8]) -> bool {
    has_vcl_nal_for(Codec::H264, data)
}

/// Bounded map from Media Foundation sample time to input frame metadata.
///
/// The Media Foundation decoder MFTs echo the input sample timestamp on each
/// output frame, so delayed or reordered output maps back to the exact access
/// unit that produced it instead of relying on FIFO order.
#[derive(Default)]
struct MetaMap {
    entries: BTreeMap<i64, FrameMeta>,
    last: Option<FrameMeta>,
}

impl MetaMap {
    fn insert(&mut self, key: i64, meta: FrameMeta) {
        while self.entries.len() >= MAX_PENDING_META {
            let _ = self.entries.pop_first();
        }
        self.entries.insert(key, meta);
    }

    fn take(&mut self, key: i64) -> Option<FrameMeta> {
        if let Some(meta) = self.entries.remove(&key) {
            self.last = Some(meta);
            return Some(meta);
        }
        // Unknown timestamp (for example a decoder that rewrote timestamps):
        // prefer the most recent frame metadata so timestamps never jump
        // backwards, otherwise fall back to the oldest pending entry. Strip
        // the latency trace so an untraced output cannot alias the input frame
        // whose metadata was reused for timestamps.
        if let Some(meta) = self.last {
            return Some(FrameMeta {
                trace: None,
                ..meta
            });
        }
        if let Some((_, meta)) = self.entries.pop_first() {
            self.last = Some(meta);
            return Some(FrameMeta {
                trace: None,
                ..meta
            });
        }
        None
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.last = None;
    }
}

/// Adapter from `phone_as_webcam_winmedia::MfVideoDecoder` to [`VideoDecoder`].
///
/// Used for HEVC (hardware, software MFT, or auto with fallback) and for
/// hardware H.264. Every VCL access unit receives a strictly increasing sample
/// time; decoded frames are matched back to input `pts_seconds`/`received_at`
/// through [`MetaMap`].
pub struct MfVideoAdapter {
    inner: MfVideoDecoder,
    codec: Codec,
    meta: MetaMap,
    next_sample_time: i64,
}

impl MfVideoAdapter {
    /// Create a Media Foundation-backed decoder for `codec`.
    pub fn new(
        codec: Codec,
        width: u32,
        height: u32,
        preference: DecodePreference,
    ) -> Result<Self, String> {
        let win_codec = match codec {
            Codec::H264 => WinVideoCodec::H264,
            Codec::Hevc => WinVideoCodec::Hevc,
        };
        Ok(Self {
            inner: MfVideoDecoder::new(win_codec, width, height, preference),
            codec,
            meta: MetaMap::default(),
            next_sample_time: 0,
        })
    }

    /// Backend selected by the last successful decode, once initialized.
    #[must_use]
    pub fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        self.inner.backend_info().cloned()
    }

    fn map_frames(
        &mut self,
        frames: Vec<phone_as_webcam_winmedia::DecodedFrame>,
    ) -> Vec<DecodedVideoFrame> {
        let mut out = Vec::with_capacity(frames.len());
        for frame in frames {
            let meta = self
                .meta
                .take(frame.timestamp)
                .unwrap_or_else(|| untraced_meta(Instant::now()));
            out.push(decoded_frame_from_meta(
                meta,
                frame.width,
                frame.height,
                frame.data,
            ));
        }
        out
    }
}

impl VideoDecoder for MfVideoAdapter {
    fn decode(
        &mut self,
        codec: Codec,
        unit: &EncodedVideoUnit,
    ) -> Result<Vec<DecodedVideoFrame>, String> {
        if codec != self.codec {
            return Err(format!(
                "native Media Foundation decoder for {:?} received a {codec:?} unit",
                self.codec
            ));
        }
        if !has_vcl_nal_for(codec, &unit.data) {
            // Parameter-set / non-VCL unit: forward so the backend caches the
            // parameter sets, but never attach frame metadata to it.
            return match self.inner.decode(&unit.data, self.next_sample_time) {
                Ok(frames) => Ok(self.map_frames(frames)),
                Err(e) => {
                    self.meta.clear();
                    Err(e.to_string())
                }
            };
        }
        let sample_time = self.next_sample_time;
        self.next_sample_time = self.next_sample_time.saturating_add(1);
        self.meta.insert(
            sample_time,
            FrameMeta {
                pts_seconds: unit.pts_seconds,
                received_at: unit.received_at,
                trace: unit.trace,
            },
        );
        match self.inner.decode(&unit.data, sample_time) {
            Ok(frames) => Ok(self.map_frames(frames)),
            Err(e) => {
                self.meta.clear();
                Err(e.to_string())
            }
        }
    }

    fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, String> {
        let result = self.inner.flush();
        let mapped = match result {
            Ok(frames) => Ok(self.map_frames(frames)),
            Err(e) => Err(e.to_string()),
        };
        // Flushing drains the decoder; any unmatched metadata is stale.
        self.meta.clear();
        mapped
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.meta.clear();
    }

    fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        self.inner.backend_info().cloned()
    }
}

#[cfg(target_os = "macos")]
fn mac_to_win_decoder_info(
    info: &phone_as_webcam_macmedia::DecoderInfo,
) -> phone_as_webcam_winmedia::DecoderInfo {
    phone_as_webcam_winmedia::DecoderInfo {
        backend: match info.backend {
            phone_as_webcam_macmedia::DecoderBackend::Hardware => {
                phone_as_webcam_winmedia::DecoderBackend::Hardware
            }
            phone_as_webcam_macmedia::DecoderBackend::Software => {
                phone_as_webcam_winmedia::DecoderBackend::Software
            }
        },
        decoder_name: info.decoder_name.clone(),
        gpu_name: info.gpu_name.clone(),
        fallback_reason: info.fallback_reason.clone(),
    }
}

/// Adapter from `phone_as_webcam_macmedia::MacVideoDecoder` (VideoToolbox) to
/// [`VideoDecoder`]. Mirrors [`MfVideoAdapter`]: strictly increasing sample
/// times map output frames back to wire timestamps through [`MetaMap`].
#[cfg(target_os = "macos")]
pub struct VtVideoAdapter {
    inner: MacVideoDecoder,
    codec: Codec,
    meta: MetaMap,
    next_sample_time: i64,
}

#[cfg(target_os = "macos")]
impl VtVideoAdapter {
    /// Create a VideoToolbox-backed decoder for `codec`.
    pub fn new(codec: Codec, width: u32, height: u32) -> Result<Self, String> {
        let mac_codec = match codec {
            Codec::H264 => MacVideoCodec::H264,
            Codec::Hevc => MacVideoCodec::Hevc,
        };
        let report = probe_macmedia(mac_codec).map_err(|e| e.to_string())?;
        if !report.hardware_available {
            return Err(format!(
                "VideoToolbox hardware decoding is unavailable for {:?} ({})",
                codec, report.decoder_name
            ));
        }
        Ok(Self {
            inner: MacVideoDecoder::new(mac_codec, width, height),
            codec,
            meta: MetaMap::default(),
            next_sample_time: 0,
        })
    }

    /// Backend selected by the decoder, if it uses VideoToolbox.
    #[must_use]
    pub fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        self.inner.backend_info().map(mac_to_win_decoder_info)
    }

    fn map_frames(&mut self, frames: Vec<MacDecodedFrame>) -> Vec<DecodedVideoFrame> {
        let mut out = Vec::with_capacity(frames.len());
        for frame in frames {
            let meta = self
                .meta
                .take(frame.timestamp)
                .unwrap_or_else(|| untraced_meta(Instant::now()));
            out.push(decoded_frame_from_meta(
                meta,
                frame.width,
                frame.height,
                frame.data,
            ));
        }
        out
    }
}

#[cfg(target_os = "macos")]
impl VideoDecoder for VtVideoAdapter {
    fn decode(
        &mut self,
        codec: Codec,
        unit: &EncodedVideoUnit,
    ) -> Result<Vec<DecodedVideoFrame>, String> {
        if codec != self.codec {
            return Err(format!(
                "VideoToolbox decoder for {:?} received a {codec:?} unit",
                self.codec
            ));
        }
        if !has_vcl_nal_for(codec, &unit.data) {
            return match self.inner.decode(&unit.data, self.next_sample_time) {
                Ok(frames) => Ok(self.map_frames(frames)),
                Err(e) => {
                    self.meta.clear();
                    Err(e.to_string())
                }
            };
        }
        let sample_time = self.next_sample_time;
        self.next_sample_time = self.next_sample_time.saturating_add(1);
        self.meta.insert(
            sample_time,
            FrameMeta {
                pts_seconds: unit.pts_seconds,
                received_at: unit.received_at,
                trace: unit.trace,
            },
        );
        match self.inner.decode(&unit.data, sample_time) {
            Ok(frames) => Ok(self.map_frames(frames)),
            Err(e) => {
                self.meta.clear();
                Err(e.to_string())
            }
        }
    }

    fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, String> {
        let result = self.inner.flush();
        let mapped = match result {
            Ok(frames) => Ok(self.map_frames(frames)),
            Err(e) => Err(e.to_string()),
        };
        self.meta.clear();
        mapped
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.meta.clear();
    }

    fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        self.inner.backend_info().map(mac_to_win_decoder_info)
    }
}

/// H.264 hardware decoder (Media Foundation decoder MFT + Direct3D 11) that
/// keeps the existing `OpenH264` adapter as automatic software fallback.
///
/// When `allow_software_fallback` is set and the hardware path fails before it
/// has produced any frame, a self-contained failing IDR unit (keyframe slice
/// plus SPS/PPS) is replayed through a freshly created [`MediaH264Adapter`].
/// Once hardware has produced a frame, later errors are surfaced to the caller
/// (the host resets and resynchronizes at the next IDR).
pub struct HybridH264Decoder {
    width: u32,
    height: u32,
    allow_software_fallback: bool,
    mf: Option<MfVideoAdapter>,
    software: Option<MediaH264Adapter>,
    hardware_proven: bool,
}

impl HybridH264Decoder {
    /// Create a hardware H.264 decoder with optional `OpenH264` fallback.
    #[must_use]
    pub const fn new(width: u32, height: u32, allow_software_fallback: bool) -> Self {
        Self {
            width,
            height,
            allow_software_fallback,
            mf: None,
            software: None,
            hardware_proven: false,
        }
    }

    /// Backend selected by the hardware path, if it is active.
    #[must_use]
    pub fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        self.mf.as_ref().and_then(MfVideoAdapter::backend_info)
    }

    fn mf_adapter(&mut self) -> Result<&mut MfVideoAdapter, String> {
        if self.mf.is_none() {
            self.mf = Some(MfVideoAdapter::new(
                Codec::H264,
                self.width,
                self.height,
                DecodePreference::Hardware,
            )?);
        }
        self.mf
            .as_mut()
            .ok_or_else(|| "hardware H.264 decoder missing".to_owned())
    }
}

impl VideoDecoder for HybridH264Decoder {
    fn decode(
        &mut self,
        codec: Codec,
        unit: &EncodedVideoUnit,
    ) -> Result<Vec<DecodedVideoFrame>, String> {
        if codec != Codec::H264 {
            return Err("native H.264 decoder received a non-H.264 codec".to_owned());
        }
        if let Some(soft) = self.software.as_mut() {
            return soft.decode(codec, unit);
        }
        let flags = scan_annexb_flags(Codec::H264, &unit.data);
        let result = self.mf_adapter()?.decode(codec, unit);
        match result {
            Ok(frames) => {
                if !frames.is_empty() {
                    self.hardware_proven = true;
                }
                Ok(frames)
            }
            Err(err) => {
                // Replay only a self-contained IDR (keyframe plus SPS/PPS)
                // through OpenH264; replaying a bare P frame onto a fresh
                // software decoder could never succeed and would permanently
                // disable the hardware path.
                if self.allow_software_fallback
                    && !self.hardware_proven
                    && flags.has_idr
                    && flags.has_sps
                    && flags.has_pps
                {
                    self.mf = None;
                    self.software = Some(MediaH264Adapter::new()?);
                    return self
                        .software
                        .as_mut()
                        .ok_or_else(|| "OpenH264 fallback decoder missing".to_owned())?
                        .decode(codec, unit);
                }
                Err(err)
            }
        }
    }

    fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, String> {
        if let Some(soft) = self.software.as_mut() {
            return soft.flush();
        }
        if let Some(mf) = self.mf.as_mut() {
            return mf.flush();
        }
        Ok(Vec::new())
    }

    fn reset(&mut self) {
        if let Some(soft) = self.software.as_mut() {
            soft.reset();
        }
        if let Some(mf) = self.mf.as_mut() {
            mf.reset();
        }
        // `hardware_proven` intentionally survives reset: a transient bad
        // unit after a queue overflow or epoch change must not permanently
        // downgrade an otherwise healthy hardware session to software.
    }

    fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        self.mf.as_ref().and_then(MfVideoAdapter::backend_info)
    }
}

/// Adapter from `phone_as_webcam_media::OpusDecoder` to the host decoder trait.
pub struct MediaOpusAdapter {
    inner: phone_as_webcam_media::OpusDecoder,
}

impl MediaOpusAdapter {
    /// Create a 48 kHz mono libopus decoder.
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            inner: phone_as_webcam_media::OpusDecoder::new().map_err(|e| e.to_string())?,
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

/// Preferred native video decoding path.
///
/// [`VideoDecodeMode::Auto`] is the default: hardware-accelerated decoding via
/// Media Foundation/Direct3D 11 when available, with automatic fallback to
/// software (`OpenH264` for H.264; the Media Foundation software MFT path for
/// HEVC). `Hardware` requires the hardware path and fails at decoder creation
/// if it is unavailable; `Software` never touches Direct3D (`OpenH264` for
/// H.264, software MFT for HEVC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoDecodeMode {
    #[default]
    Auto,
    Hardware,
    Software,
}

impl VideoDecodeMode {
    /// CLI/display spelling: `auto`, `hardware`, or `software`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Hardware => "hardware",
            Self::Software => "software",
        }
    }
}

impl std::fmt::Display for VideoDecodeMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for VideoDecodeMode {
    type Err = String;

    /// Parse `auto`, `hardware` (or `hw`), or `software` (or `sw`).
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "hardware" | "hw" => Ok(Self::Hardware),
            "software" | "sw" => Ok(Self::Software),
            other => Err(format!(
                "expected video decoder mode auto, hardware, or software, got {other:?}"
            )),
        }
    }
}

/// Native video decoder chosen for a codec and [`VideoDecodeMode`].
///
/// - H.264 `Software`: `OpenH264` ([`MediaH264Adapter`]).
/// - H.264 `Hardware`: Media Foundation hardware MFT ([`HybridH264Decoder`]
///   without fallback).
/// - H.264 `Auto`: Media Foundation hardware MFT with `OpenH264` fallback, or
///   `OpenH264` directly when hardware probing fails.
/// - HEVC: Media Foundation decoder MFT ([`MfVideoAdapter`]); `Auto` tries
///   Direct3D 11 hardware first and falls back to the software MFT path.
pub struct NativeVideoDecoder {
    inner: NativeVideoInner,
}

enum NativeVideoInner {
    OpenH264(Box<MediaH264Adapter>),
    HybridH264(Box<HybridH264Decoder>),
    Mf(Box<MfVideoAdapter>),
    #[cfg(target_os = "macos")]
    Vt(Box<VtVideoAdapter>),
}

impl NativeVideoDecoder {
    /// Create a native decoder for `codec`, `width`, and `height`.
    pub fn new(
        codec: Codec,
        width: u32,
        height: u32,
        mode: VideoDecodeMode,
    ) -> Result<Self, String> {
        let inner = match codec {
            Codec::H264 => Self::create_h264(width, height, mode)?,
            Codec::Hevc => Self::create_hevc(width, height, mode)?,
        };
        Ok(Self { inner })
    }

    #[cfg(not(target_os = "macos"))]
    fn create_h264(
        width: u32,
        height: u32,
        mode: VideoDecodeMode,
    ) -> Result<NativeVideoInner, String> {
        match mode {
            VideoDecodeMode::Software => Ok(NativeVideoInner::OpenH264(Box::new(
                MediaH264Adapter::new()?,
            ))),
            VideoDecodeMode::Hardware => {
                let report = probe_winmedia(WinVideoCodec::H264).map_err(|e| e.to_string())?;
                if !report.hardware_available {
                    return Err(format!(
                        "H.264 hardware decoding is unavailable: {} has no usable Direct3D 11 path",
                        report.decoder_name
                    ));
                }
                Ok(NativeVideoInner::HybridH264(Box::new(
                    HybridH264Decoder::new(width, height, false),
                )))
            }
            VideoDecodeMode::Auto => match probe_winmedia(WinVideoCodec::H264) {
                Ok(report) if report.hardware_available => Ok(NativeVideoInner::HybridH264(
                    Box::new(HybridH264Decoder::new(width, height, true)),
                )),
                _ => Ok(NativeVideoInner::OpenH264(Box::new(
                    MediaH264Adapter::new()?
                ))),
            },
        }
    }

    #[cfg(target_os = "macos")]
    fn create_h264(
        width: u32,
        height: u32,
        mode: VideoDecodeMode,
    ) -> Result<NativeVideoInner, String> {
        match mode {
            VideoDecodeMode::Software => Ok(NativeVideoInner::OpenH264(Box::new(
                MediaH264Adapter::new()?,
            ))),
            VideoDecodeMode::Hardware => Ok(NativeVideoInner::Vt(Box::new(VtVideoAdapter::new(
                Codec::H264,
                width,
                height,
            )?))),
            VideoDecodeMode::Auto => match VtVideoAdapter::new(Codec::H264, width, height) {
                Ok(adapter) => Ok(NativeVideoInner::Vt(Box::new(adapter))),
                Err(reason) => {
                    eprintln!("[decode] VideoToolbox H.264 unavailable ({reason}); using OpenH264");
                    Ok(NativeVideoInner::OpenH264(Box::new(
                        MediaH264Adapter::new()?
                    )))
                }
            },
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn create_hevc(
        width: u32,
        height: u32,
        mode: VideoDecodeMode,
    ) -> Result<NativeVideoInner, String> {
        let report = probe_winmedia(WinVideoCodec::Hevc)
            .map_err(|e| format!("HEVC decoding unavailable: {e}"))?;
        let preference = match mode {
            VideoDecodeMode::Auto => {
                if report.hardware_available {
                    DecodePreference::Auto
                } else {
                    DecodePreference::Software
                }
            }
            VideoDecodeMode::Software => DecodePreference::Software,
            VideoDecodeMode::Hardware => {
                if !report.hardware_available {
                    return Err(format!(
                        "HEVC hardware decoding is unavailable: {} has no usable Direct3D 11 path",
                        report.decoder_name
                    ));
                }
                DecodePreference::Hardware
            }
        };
        Ok(NativeVideoInner::Mf(Box::new(MfVideoAdapter::new(
            Codec::Hevc,
            width,
            height,
            preference,
        )?)))
    }

    #[cfg(target_os = "macos")]
    fn create_hevc(
        width: u32,
        height: u32,
        mode: VideoDecodeMode,
    ) -> Result<NativeVideoInner, String> {
        if mode == VideoDecodeMode::Software {
            return Err(
                "HEVC software decoding is unavailable on macOS; use H.264 or VideoToolbox hardware decode"
                    .to_owned(),
            );
        }
        let adapter = VtVideoAdapter::new(Codec::Hevc, width, height)
            .map_err(|e| format!("HEVC decoding unavailable: {e}"))?;
        Ok(NativeVideoInner::Vt(Box::new(adapter)))
    }

    /// Backend information for the last successful decode, when the decoder
    /// uses Media Foundation (hardware or software MFT). `OpenH264` software
    /// decoding returns `None`.
    #[must_use]
    pub fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        match &self.inner {
            NativeVideoInner::Mf(adapter) => adapter.backend_info(),
            NativeVideoInner::HybridH264(hybrid) => hybrid.backend_info(),
            NativeVideoInner::OpenH264(_) => None,
            #[cfg(target_os = "macos")]
            NativeVideoInner::Vt(adapter) => adapter.backend_info(),
        }
    }
}

impl VideoDecoder for NativeVideoDecoder {
    fn decode(
        &mut self,
        codec: Codec,
        unit: &EncodedVideoUnit,
    ) -> Result<Vec<DecodedVideoFrame>, String> {
        match &mut self.inner {
            NativeVideoInner::OpenH264(decoder) => decoder.decode(codec, unit),
            NativeVideoInner::HybridH264(decoder) => decoder.decode(codec, unit),
            NativeVideoInner::Mf(decoder) => decoder.decode(codec, unit),
            #[cfg(target_os = "macos")]
            NativeVideoInner::Vt(decoder) => decoder.decode(codec, unit),
        }
    }

    fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, String> {
        match &mut self.inner {
            NativeVideoInner::OpenH264(decoder) => decoder.flush(),
            NativeVideoInner::HybridH264(decoder) => decoder.flush(),
            NativeVideoInner::Mf(decoder) => decoder.flush(),
            #[cfg(target_os = "macos")]
            NativeVideoInner::Vt(decoder) => decoder.flush(),
        }
    }

    fn reset(&mut self) {
        match &mut self.inner {
            NativeVideoInner::OpenH264(decoder) => decoder.reset(),
            NativeVideoInner::HybridH264(decoder) => decoder.reset(),
            NativeVideoInner::Mf(decoder) => decoder.reset(),
            #[cfg(target_os = "macos")]
            NativeVideoInner::Vt(decoder) => decoder.reset(),
        }
    }

    fn backend_info(&self) -> Option<phone_as_webcam_winmedia::DecoderInfo> {
        match &self.inner {
            NativeVideoInner::Mf(adapter) => adapter.backend_info(),
            NativeVideoInner::HybridH264(hybrid) => hybrid.backend_info(),
            NativeVideoInner::OpenH264(_) => None,
            #[cfg(target_os = "macos")]
            NativeVideoInner::Vt(adapter) => adapter.backend_info(),
        }
    }
}

/// Native decoder factory: Media Foundation hardware/software H.264+HEVC
/// video (`OpenH264` fallback) and `libopus` audio.
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaDecoderFactory {
    video_mode: VideoDecodeMode,
}

impl MediaDecoderFactory {
    /// Create a factory with an explicit video decoding preference.
    #[must_use]
    pub const fn new(video_mode: VideoDecodeMode) -> Self {
        Self { video_mode }
    }

    /// Video decoding preference used for decoders created by this factory.
    #[must_use]
    pub const fn video_mode(&self) -> VideoDecodeMode {
        self.video_mode
    }
}

impl DecoderFactory for MediaDecoderFactory {
    fn create_video(
        &self,
        codec: Codec,
        width: u32,
        height: u32,
    ) -> Result<Box<dyn VideoDecoder>, String> {
        Ok(Box::new(NativeVideoDecoder::new(
            codec,
            width,
            height,
            self.video_mode,
        )?))
    }

    fn create_audio(&self) -> Result<Box<dyn AudioDecoder>, String> {
        Ok(Box::new(MediaOpusAdapter::new()?))
    }
}

/// Convenience constructor for the default native decoder factory
/// ([`VideoDecodeMode::Auto`]).
#[must_use]
pub fn native_factory() -> Arc<dyn DecoderFactory> {
    Arc::new(MediaDecoderFactory::default())
}

/// Convenience constructor for a native decoder factory with an explicit
/// video decoding preference (for a future `--video-decoder auto|hardware|software`
/// flag).
#[must_use]
pub fn native_factory_with_mode(mode: VideoDecodeMode) -> Arc<dyn DecoderFactory> {
    Arc::new(MediaDecoderFactory::new(mode))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe_h264_hardware() -> bool {
        #[cfg(target_os = "macos")]
        {
            probe_macmedia(MacVideoCodec::H264).is_ok_and(|report| report.hardware_available)
        }
        #[cfg(not(target_os = "macos"))]
        {
            probe_winmedia(WinVideoCodec::H264).is_ok_and(|report| report.hardware_available)
        }
    }

    fn probe_hevc_available() -> bool {
        #[cfg(target_os = "macos")]
        {
            probe_macmedia(MacVideoCodec::Hevc).is_ok_and(|report| report.hardware_available)
        }
        #[cfg(not(target_os = "macos"))]
        {
            probe_winmedia(WinVideoCodec::Hevc).is_ok()
        }
    }

    fn probe_hevc_hardware() -> bool {
        #[cfg(target_os = "macos")]
        {
            probe_macmedia(MacVideoCodec::Hevc).is_ok_and(|report| report.hardware_available)
        }
        #[cfg(not(target_os = "macos"))]
        {
            probe_winmedia(WinVideoCodec::Hevc).is_ok_and(|report| report.hardware_available)
        }
    }

    #[test]
    fn null_decoders_basic() {
        let mut v = NullVideoDecoder::new(1280, 720);
        let received_at = Instant::now();
        let mut trace = FrameTrace::new(7, received_at, received_at);
        trace.epoch = 3;
        let unit = EncodedVideoUnit {
            pts_seconds: 1.0,
            data: vec![1, 2, 3],
            received_at,
            trace: Some(trace),
        };
        let frames = v.decode(Codec::H264, &unit).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].width, 1280);
        assert_eq!(frames[0].height, 720);
        assert_eq!(frames[0].format, PixelFormat::Nv12);
        assert_eq!(frames[0].data, [] as [u8; 0]);
        assert_eq!(frames[0].received_at, unit.received_at);
        assert_eq!(frames[0].trace, Some(trace));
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

        let h264_hardware = probe_h264_hardware();
        let hevc_available = probe_hevc_available();
        let hevc_hardware = probe_hevc_hardware();

        let n = native_factory();
        assert!(n.create_video(Codec::H264, 1280, 720).is_ok());
        assert!(n.create_audio().is_ok());
        if hevc_available {
            assert!(
                n.create_video(Codec::Hevc, 1280, 720).is_ok(),
                "native factory must create a working HEVC decoder when one is available"
            );
        } else {
            let err = n
                .create_video(Codec::Hevc, 1280, 720)
                .err()
                .unwrap_or_default();
            assert!(err.contains("HEVC"), "unexpected HEVC error: {err}");
        }

        for mode in [VideoDecodeMode::Auto, VideoDecodeMode::Software] {
            let factory = native_factory_with_mode(mode);
            assert!(factory.create_video(Codec::H264, 640, 480).is_ok());
            if hevc_available && !(cfg!(target_os = "macos") && mode == VideoDecodeMode::Software) {
                assert!(factory.create_video(Codec::Hevc, 640, 480).is_ok());
            }
            assert!(factory.create_audio().is_ok());
        }
        // Hardware-only creation succeeds exactly when the probe reports a
        // usable hardware decoder path (and an HEVC decoder where applicable).
        let hardware = native_factory_with_mode(VideoDecodeMode::Hardware);
        assert_eq!(
            hardware.create_video(Codec::H264, 640, 480).is_ok(),
            h264_hardware
        );
        assert_eq!(
            hardware.create_video(Codec::Hevc, 640, 480).is_ok(),
            hevc_hardware
        );
        assert!(hardware.create_audio().is_ok());

        let configured = MediaDecoderFactory::new(VideoDecodeMode::Software);
        assert_eq!(configured.video_mode(), VideoDecodeMode::Software);
        assert_eq!(
            MediaDecoderFactory::default().video_mode(),
            VideoDecodeMode::Auto
        );
        // CLI-friendly parsing/display for a future --video-decoder flag.
        for (text, mode) in [
            ("auto", VideoDecodeMode::Auto),
            ("hardware", VideoDecodeMode::Hardware),
            ("hw", VideoDecodeMode::Hardware),
            ("software", VideoDecodeMode::Software),
            (" SW ", VideoDecodeMode::Software),
        ] {
            assert_eq!(text.parse::<VideoDecodeMode>().unwrap(), mode);
        }
        assert!("bogus".parse::<VideoDecodeMode>().is_err());
        assert_eq!(VideoDecodeMode::Hardware.to_string(), "hardware");
        assert_eq!(VideoDecodeMode::Auto.as_str(), "auto");
    }

    #[test]
    fn h264_adapter_preserves_input_metadata_on_decoded_frame() {
        use openh264::{
            encoder::Encoder,
            formats::YUVBuffer,
        };

        let mut encoder = Encoder::new().unwrap();
        let mut bytes = Vec::new();
        encoder
            .encode(&YUVBuffer::new(64, 64))
            .unwrap()
            .write_vec(&mut bytes);
        let mut adapter = MediaH264Adapter::new().unwrap();
        let received_at = Instant::now();
        let mut trace = FrameTrace::new(42, received_at, received_at);
        trace.epoch = 2;
        let frames = adapter
            .decode(
                Codec::H264,
                &EncodedVideoUnit {
                    pts_seconds: 2.5,
                    data: bytes,
                    received_at,
                    trace: Some(trace),
                },
            )
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].pts_seconds, 2.5);
        assert_eq!(frames[0].received_at, received_at);
        assert_eq!((frames[0].width, frames[0].height), (64, 64));
        assert_eq!(frames[0].format, PixelFormat::Nv12);
        assert_eq!(frames[0].data.len(), 64 * 64 * 3 / 2);
        assert_eq!(frames[0].trace, Some(trace));
        adapter.reset();
        assert!(adapter
            .decode(
                Codec::Hevc,
                &EncodedVideoUnit {
                    pts_seconds: 0.0,
                    data: Vec::new(),
                    received_at,
                    trace: None,
                },
            )
            .is_err());
    }

    #[test]
    fn h264_adapter_ignores_non_vcl_units_for_metadata() {
        use openh264::{
            encoder::Encoder,
            formats::YUVBuffer,
        };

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
                    trace: None,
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
                    trace: None,
                },
            )
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].pts_seconds, 1.0);
        assert_eq!(frames[0].received_at, t1);
    }

    #[test]
    fn vcl_nal_detection_covers_h264_hevc_and_truncated_headers() {
        // H.264: SPS/PPS only, IDR, 3-byte start code P slice.
        assert!(!has_vcl_nal_for(Codec::H264, &[]));
        assert!(!has_vcl_nal_for(
            Codec::H264,
            &[0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68, 0xee]
        ));
        assert!(has_vcl_nal_for(Codec::H264, &[0, 0, 0, 1, 0x65, 0xb8]));
        assert!(has_vcl_nal_for(Codec::H264, &[0, 0, 1, 0x41, 0x9a]));
        // HEVC: VPS/SPS/PPS/AUD only, IDR (type 19/20), trail (type 1).
        assert!(!has_vcl_nal_for(
            Codec::Hevc,
            &[0, 0, 0, 1, 0x40, 0x01, 0, 0, 0, 1, 0x42, 0x01, 0, 0, 0, 1, 0x44, 0x01]
        ));
        assert!(!has_vcl_nal_for(
            Codec::Hevc,
            &[0, 0, 0, 1, 0x46, 0x01, 0x10]
        ));
        assert!(has_vcl_nal_for(
            Codec::Hevc,
            &[0, 0, 0, 1, 0x28, 0x01, 0xaf]
        ));
        assert!(has_vcl_nal_for(Codec::Hevc, &[0, 0, 1, 0x02, 0x01, 0xd0]));
        // A truncated HEVC NAL header (single byte) is not a VCL unit, even
        // when another start code follows immediately.
        assert!(!has_vcl_nal_for(Codec::Hevc, &[0, 0, 0, 1, 0x02]));
        assert!(!has_vcl_nal_for(
            Codec::Hevc,
            &[0, 0, 0, 1, 0x02, 0, 0, 1, 0x40, 0x01]
        ));
        // Single header byte followed only by zero padding is also truncated.
        assert!(!has_vcl_nal_for(Codec::Hevc, &[0, 0, 0, 1, 0x02, 0]));
        assert!(!has_vcl_nal_for(Codec::Hevc, &[0, 0, 0, 1, 0x02, 0, 0]));
        // Non-Annex-B bytes are ignored.
        assert!(!has_vcl_nal_for(Codec::Hevc, &[1, 2, 3, 4]));

        // Self-contained IDR classification used by the H.264 fallback rule.
        let sps = [0, 0, 0, 1, 0x67, 0x64];
        let pps = [0, 0, 0, 1, 0x68, 0xee];
        let idr = [0, 0, 0, 1, 0x65, 0xb8];
        let trail = [0, 0, 0, 1, 0x41, 0x9a];
        let full = [sps.as_slice(), pps.as_slice(), idr.as_slice()].concat();
        let flags = scan_annexb_flags(Codec::H264, &full);
        assert!(flags.has_vcl && flags.has_idr && flags.has_sps && flags.has_pps);
        let flags = scan_annexb_flags(Codec::H264, &trail);
        assert!(flags.has_vcl && !flags.has_idr && !flags.has_sps && !flags.has_pps);
        let idr_only = scan_annexb_flags(Codec::H264, &idr);
        assert!(idr_only.has_idr && !idr_only.has_sps && !idr_only.has_pps);
        let sps_only = scan_annexb_flags(Codec::H264, &sps);
        assert!(!sps_only.has_vcl && sps_only.has_sps);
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
            let trace = Some(FrameTrace::new(
                u64::try_from(i).unwrap_or(u64::MAX),
                base,
                base,
            ));
            fifo.push(FrameMeta {
                pts_seconds: f32::from(u16::try_from(i).unwrap()),
                received_at: base,
                trace,
            });
        }
        assert_eq!(fifo.entries.len(), MAX_PENDING_META);
        let popped = fifo.pop_front().unwrap();
        assert_eq!(popped.pts_seconds, 5.0);
        assert_eq!(popped.trace.expect("trace").id, 5);
        assert_eq!(
            fifo.last.expect("last").trace.expect("trace").id,
            u64::try_from(total - 1).unwrap()
        );
        assert_eq!(fifo.entries.len(), MAX_PENDING_META - 1);
        fifo.clear();
        assert_eq!(fifo.entries.len(), 0);
        assert!(fifo.last.is_none());

        // MetaMap: exact timestamp lookup, FIFO fallback for unknown keys, and
        // bounded retention.
        let mut map = MetaMap::default();
        assert!(map.take(7).is_none());
        for i in 0..=MAX_PENDING_META {
            let key = i64::try_from(i).unwrap();
            let trace = Some(FrameTrace::new(
                u64::try_from(i).unwrap_or(u64::MAX),
                base,
                base,
            ));
            map.insert(
                key,
                FrameMeta {
                    pts_seconds: f32::from(u16::try_from(i).unwrap()),
                    received_at: base,
                    trace,
                },
            );
        }
        assert_eq!(map.entries.len(), MAX_PENDING_META);
        let oldest = map.take(0).unwrap();
        assert_eq!(oldest.pts_seconds, 1.0, "oldest rolled off");
        assert!(oldest.trace.is_none(), "unknown key falls back untraced");
        let matched = map.take(250).unwrap();
        assert_eq!(matched.pts_seconds, 250.0);
        assert_eq!(matched.trace.expect("trace").id, 250);
        // Unknown key after a matched frame repeats the most recent metadata
        // (keeping timestamps monotonic instead of jumping back to key 2) but
        // carries no trace, so the output is counted as untraced.
        let repeated = map.take(-1).unwrap();
        assert_eq!(repeated.pts_seconds, 250.0);
        assert!(repeated.trace.is_none());
        map.clear();
        assert!(map.take(260).is_none());
        // With no previous frame, an unknown key falls back to the oldest
        // pending entry, again without a trace.
        map.insert(
            7,
            FrameMeta {
                pts_seconds: 7.0,
                received_at: base,
                trace: Some(FrameTrace::new(70, base, base)),
            },
        );
        map.insert(
            8,
            FrameMeta {
                pts_seconds: 8.0,
                received_at: base,
                trace: Some(FrameTrace::new(80, base, base)),
            },
        );
        let fallback = map.take(99).unwrap();
        assert_eq!(fallback.pts_seconds, 7.0);
        assert!(fallback.trace.is_none());
        let matched = map.take(8).unwrap();
        assert_eq!(matched.pts_seconds, 8.0);
        assert_eq!(matched.trace.expect("trace").id, 80);
    }

    #[test]
    fn frame_meta_mapping_preserves_trace_and_fallback_is_untraced() {
        let received_at = Instant::now();
        let mut trace = FrameTrace::new(77, received_at, received_at);
        trace.epoch = 4;
        let meta = FrameMeta {
            pts_seconds: 1.5,
            received_at,
            trace: Some(trace),
        };
        let frame = decoded_frame_from_meta(meta, 640, 360, vec![1, 2, 3]);
        assert_eq!(frame.pts_seconds, 1.5);
        assert_eq!(frame.received_at, received_at);
        assert_eq!((frame.width, frame.height), (640, 360));
        assert_eq!(frame.format, PixelFormat::Nv12);
        assert_eq!(frame.data, vec![1, 2, 3]);
        assert_eq!(frame.trace, Some(trace));

        let fallback = untraced_meta(received_at);
        assert_eq!(fallback.pts_seconds, 0.0);
        assert_eq!(fallback.received_at, received_at);
        assert!(fallback.trace.is_none());
        let fallback_frame = decoded_frame_from_meta(fallback, 2, 2, Vec::new());
        assert!(fallback_frame.trace.is_none());
    }

    const SYNTHETIC_HEVC: &[u8] =
        include_bytes!("../../winmedia/tests/fixtures/synthetic_hevc_128x128.hevc");

    fn test_nal_type(codec: Codec, bytes: &[u8]) -> u8 {
        match codec {
            Codec::H264 => bytes[0] & 0x1f,
            Codec::Hevc => (bytes[0] >> 1) & 0x3f,
        }
    }

    fn test_is_param_set(codec: Codec, nal_type: u8) -> bool {
        match codec {
            Codec::H264 => matches!(nal_type, 7 | 8),
            Codec::Hevc => matches!(nal_type, 32..=34),
        }
    }

    fn test_is_aud(codec: Codec, nal_type: u8) -> bool {
        match codec {
            Codec::H264 => nal_type == 9,
            Codec::Hevc => nal_type == 35,
        }
    }

    /// Scan NALs as `(start_of_start_code, header_start, end, nal_type)`.
    fn test_scan_nals(codec: Codec, data: &[u8]) -> Vec<(usize, usize, usize, u8)> {
        let n = data.len();
        let mut starts: Vec<(usize, usize)> = Vec::new();
        let mut i = 0usize;
        while i + 3 <= n {
            if data[i] == 0 && data[i + 1] == 0 {
                if i + 4 <= n && data[i + 2] == 0 && data[i + 3] == 1 {
                    starts.push((i, i + 4));
                    i += 4;
                    continue;
                }
                if data[i + 2] == 1 {
                    starts.push((i, i + 3));
                    i += 3;
                    continue;
                }
            }
            i += 1;
        }
        let mut out = Vec::new();
        for (idx, &(start, header)) in starts.iter().enumerate() {
            let end = starts.get(idx + 1).map_or(n, |&(next, _)| next);
            if header >= end {
                continue;
            }
            if codec == Codec::Hevc && header + 2 > end {
                continue;
            }
            out.push((start, header, end, test_nal_type(codec, &data[header..end])));
        }
        out
    }

    fn test_split_aud_aus(codec: Codec, data: &[u8]) -> Vec<Vec<u8>> {
        let nals = test_scan_nals(codec, data);
        let mut boundaries: Vec<usize> = nals
            .iter()
            .filter(|(_, _, _, nal_type)| test_is_aud(codec, *nal_type))
            .map(|(start, _, _, _)| *start)
            .collect();
        assert!(!boundaries.is_empty(), "fixture carries one AUD per frame");
        boundaries.push(data.len());
        boundaries
            .windows(2)
            .map(|pair| data[pair[0]..pair[1]].to_vec())
            .collect()
    }

    fn test_filter_nals(codec: Codec, data: &[u8], keep: impl Fn(u8) -> bool) -> Vec<u8> {
        let mut out = Vec::new();
        for (start, _, end, nal_type) in test_scan_nals(codec, data) {
            if keep(nal_type) {
                out.extend_from_slice(&data[start..end]);
            }
        }
        out
    }

    fn assert_native_nv12(frame: &DecodedVideoFrame, width: u32, height: u32) {
        assert_eq!((frame.width, frame.height), (width, height));
        assert_eq!(frame.format, PixelFormat::Nv12);
        assert_eq!(
            frame.data.len(),
            (width * height * 3 / 2) as usize,
            "tightly packed NV12 size"
        );
        let y_len = (width * height) as usize;
        let y = &frame.data[..y_len];
        let nonzero = y.iter().filter(|&&b| b != 0).count();
        assert!(
            nonzero > y_len / 2,
            "Y plane looks blank: {nonzero}/{y_len}"
        );
    }

    fn assert_rich_nv12(frame: &DecodedVideoFrame) {
        let y_len = (frame.width * frame.height) as usize;
        let y = &frame.data[..y_len];
        let min = *y.iter().min().unwrap();
        let max = *y.iter().max().unwrap();
        assert!(max - min > 32, "Y plane has no contrast: {min}..{max}");
        let uv = &frame.data[y_len..];
        let uv_min = *uv.iter().min().unwrap();
        let uv_max = *uv.iter().max().unwrap();
        assert!(uv_max - uv_min > 8, "UV plane looks constant");
    }

    /// Build host-style synthetic HEVC units: config-only VPS/SPS/PPS, IDR
    /// prefixed with cached parameter sets, and bare P access units.
    fn synthetic_hevc_units() -> (Vec<u8>, Vec<(f32, Vec<u8>)>) {
        let mut aus = test_split_aud_aus(Codec::Hevc, SYNTHETIC_HEVC);
        assert_eq!(aus.len(), 8);
        let first = aus.remove(0);
        let config = test_filter_nals(Codec::Hevc, &first, |t| test_is_param_set(Codec::Hevc, t));
        let idr_bare =
            test_filter_nals(Codec::Hevc, &first, |t| !test_is_param_set(Codec::Hevc, t));
        let mut idr = config.clone();
        idr.extend_from_slice(&idr_bare);
        let mut units = vec![(1.9f32, idr)];
        for (index, au) in aus.into_iter().enumerate() {
            let pts = 2.0 + f32::from(u16::try_from(index).unwrap());
            units.push((pts, au));
        }
        (config, units)
    }

    #[test]
    fn hevc_adapter_decodes_synthetic_fixture_on_worker_thread_across_modes() {
        let Ok(report) = probe_winmedia(WinVideoCodec::Hevc) else {
            eprintln!("skipping synthetic HEVC adapter test: no HEVC decoder MFT");
            return;
        };
        let (config, units) = synthetic_hevc_units();
        let mut modes = vec![VideoDecodeMode::Auto, VideoDecodeMode::Software];
        if report.hardware_available {
            modes.push(VideoDecodeMode::Hardware);
        }
        for mode in modes {
            let mut decoder = MediaDecoderFactory::new(mode)
                .create_video(Codec::Hevc, 128, 128)
                .expect("create HEVC decoder");
            let expected_frames = units.len();
            let config = config.clone();
            let units = units.clone();
            let base = Instant::now();
            let join = std::thread::spawn(move || {
                let frames = decoder
                    .decode(
                        Codec::Hevc,
                        &EncodedVideoUnit {
                            pts_seconds: 0.5,
                            data: config,
                            received_at: base,
                            trace: None,
                        },
                    )
                    .expect("config-only unit accepted");
                assert!(frames.is_empty(), "config-only unit yields no frame");
                let mut out = Vec::new();
                for (index, (pts, data)) in units.iter().enumerate() {
                    let received_at = base
                        + std::time::Duration::from_millis(u64::try_from(index + 1).unwrap() * 7);
                    let mut trace = FrameTrace::new(
                        u64::try_from(index + 1).unwrap_or(u64::MAX),
                        received_at,
                        received_at,
                    );
                    trace.epoch = 1;
                    let produced = decoder
                        .decode(
                            Codec::Hevc,
                            &EncodedVideoUnit {
                                pts_seconds: *pts,
                                data: data.clone(),
                                received_at,
                                trace: Some(trace),
                            },
                        )
                        .unwrap_or_else(|e| panic!("mode {mode:?} AU {index} failed: {e}"));
                    out.extend(produced);
                }
                out.extend(decoder.flush().expect("flush"));
                out
            });
            let frames = join.join().expect("worker must not panic");
            assert_eq!(frames.len(), expected_frames, "mode {mode:?}");
            let base_pts = [1.9f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
            for (index, frame) in frames.iter().enumerate() {
                assert_native_nv12(frame, 128, 128);
                assert_rich_nv12(frame);
                assert_eq!(
                    frame.pts_seconds, base_pts[index],
                    "mode {mode:?} frame {index} metadata"
                );
                assert_eq!(
                    frame.received_at,
                    base + std::time::Duration::from_millis(u64::try_from(index + 1).unwrap() * 7),
                    "mode {mode:?} frame {index} received_at"
                );
                let trace = frame
                    .trace
                    .unwrap_or_else(|| panic!("mode {mode:?} frame {index} missing trace"));
                assert_eq!(
                    trace.id,
                    u64::try_from(index + 1).unwrap(),
                    "mode {mode:?} frame {index} trace id"
                );
                assert_eq!(trace.epoch, 1, "mode {mode:?} frame {index} trace epoch");
            }
            assert_ne!(frames[0].data, frames[frames.len() - 1].data);
        }
    }

    #[test]
    fn h264_native_decoders_decode_multi_frame_synthetic_stream() {
        use openh264::{
            encoder::Encoder,
            formats::YUVBuffer,
        };

        let hardware_available = probe_h264_hardware();
        let mut modes = vec![VideoDecodeMode::Auto, VideoDecodeMode::Software];
        if hardware_available {
            modes.push(VideoDecodeMode::Hardware);
        }
        for mode in modes {
            let mut encoder = Encoder::new().unwrap();
            let mut units = Vec::new();
            for _ in 0..5 {
                let mut bytes = Vec::new();
                encoder
                    .encode(&YUVBuffer::new(64, 64))
                    .unwrap()
                    .write_vec(&mut bytes);
                assert_ne!(bytes, [] as [u8; 0]);
                units.push(bytes);
            }
            let mut decoder = MediaDecoderFactory::new(mode)
                .create_video(Codec::H264, 64, 64)
                .expect("create H.264 decoder");
            let base = Instant::now();
            let mut frames = Vec::new();
            for (index, data) in units.into_iter().enumerate() {
                let index16 = u16::try_from(index).unwrap();
                let received_at =
                    base + std::time::Duration::from_millis(u64::from(index16 + 1) * 5);
                let mut trace = FrameTrace::new(u64::from(index16) + 1, received_at, received_at);
                trace.epoch = 4;
                let produced = decoder
                    .decode(
                        Codec::H264,
                        &EncodedVideoUnit {
                            pts_seconds: 10.0 + f32::from(index16),
                            data,
                            received_at,
                            trace: Some(trace),
                        },
                    )
                    .unwrap_or_else(|e| panic!("mode {mode:?} frame {index} failed: {e}"));
                frames.extend(produced);
            }
            frames.extend(decoder.flush().expect("flush"));
            assert_eq!(frames.len(), 5, "mode {mode:?} decoded frame count");
            for (index, frame) in frames.iter().enumerate() {
                let index16 = u16::try_from(index).unwrap();
                assert_eq!((frame.width, frame.height), (64, 64));
                assert_eq!(frame.format, PixelFormat::Nv12);
                assert_eq!(frame.data.len(), 64 * 64 * 3 / 2);
                assert_eq!(frame.pts_seconds, 10.0 + f32::from(index16));
                assert_eq!(
                    frame.received_at,
                    base + std::time::Duration::from_millis(u64::from(index16 + 1) * 5)
                );
                let trace = frame
                    .trace
                    .unwrap_or_else(|| panic!("mode {mode:?} frame {index} missing trace"));
                assert_eq!(trace.id, u64::from(index16) + 1);
                assert_eq!(trace.epoch, 4);
            }
        }
    }

    #[derive(Default, Clone)]
    struct HevcScan {
        has_vcl: bool,
        has_idr: bool,
        has_vps: bool,
        has_sps: bool,
        has_pps: bool,
        vps: Option<Vec<u8>>,
        sps: Option<Vec<u8>>,
        pps: Option<Vec<u8>>,
    }

    impl HevcScan {
        fn merge(&mut self, other: &Self) {
            if other.vps.is_some() {
                self.vps.clone_from(&other.vps);
            }
            if other.sps.is_some() {
                self.sps.clone_from(&other.sps);
            }
            if other.pps.is_some() {
                self.pps.clone_from(&other.pps);
            }
        }

        fn has_param_sets(&self) -> bool {
            self.has_vps || self.has_sps || self.has_pps
        }
    }

    fn scan_hevc_unit(data: &[u8]) -> HevcScan {
        let mut scan = HevcScan::default();
        for (_start, header, end, nal_type) in test_scan_nals(Codec::Hevc, data) {
            let normalized = || {
                let mut nal = vec![0, 0, 0, 1];
                nal.extend_from_slice(&data[header..end]);
                nal
            };
            match nal_type {
                32 => {
                    scan.has_vps = true;
                    scan.vps = Some(normalized());
                }
                33 => {
                    scan.has_sps = true;
                    scan.sps = Some(normalized());
                }
                34 => {
                    scan.has_pps = true;
                    scan.pps = Some(normalized());
                }
                0..=31 => {
                    scan.has_vcl = true;
                    if (16..=21).contains(&nal_type) {
                        scan.has_idr = true;
                    }
                }
                _ => {}
            }
        }
        scan
    }

    fn raw_session_hevc_units() -> Option<Vec<Vec<u8>>> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/fixtures/raw/session_hevc");
        let entries = std::fs::read_dir(&dir).ok()?;
        let mut files: Vec<std::path::PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains("type=0x08"))
            })
            .collect();
        files.sort();
        if files.is_empty() {
            return None;
        }
        Some(
            files
                .into_iter()
                .map(|path| std::fs::read(&path).expect("read raw HEVC frame"))
                .collect(),
        )
    }

    struct RawHevcRun {
        frames: Vec<DecodedVideoFrame>,
        info: Option<phone_as_webcam_winmedia::DecoderInfo>,
        config_only_units: usize,
        vcl_units: usize,
        elapsed: std::time::Duration,
    }

    fn decode_raw_session_hevc(mode: VideoDecodeMode) -> Option<RawHevcRun> {
        let units = raw_session_hevc_units()?;
        let mut decoder = NativeVideoDecoder::new(Codec::Hevc, 1280, 720, mode)
            .expect("create raw-fixture HEVC decoder");
        let mut cached = HevcScan::default();
        let mut frames = Vec::new();
        let mut config_only_units = 0usize;
        let mut vcl_units = 0usize;
        let start = Instant::now();
        for data in &units {
            let scan = scan_hevc_unit(data);
            if !scan.has_vcl {
                if scan.has_param_sets() {
                    cached.merge(&scan);
                    config_only_units += 1;
                }
                continue;
            }
            // Mirror the host worker: merge in-band parameter sets, then prefix
            // cached missing ones on IDR units only.
            if scan.has_param_sets() {
                cached.merge(&scan);
            }
            let mut unit_data = Vec::new();
            if scan.has_idr {
                if !scan.has_vps {
                    if let Some(vps) = &cached.vps {
                        unit_data.extend_from_slice(vps);
                    }
                }
                if !scan.has_sps {
                    if let Some(sps) = &cached.sps {
                        unit_data.extend_from_slice(sps);
                    }
                }
                if !scan.has_pps {
                    if let Some(pps) = &cached.pps {
                        unit_data.extend_from_slice(pps);
                    }
                }
            }
            unit_data.extend_from_slice(data);
            let pts_seconds = 1.0 + f32::from(u16::try_from(vcl_units).unwrap());
            let produced = decoder
                .decode(
                    Codec::Hevc,
                    &EncodedVideoUnit {
                        pts_seconds,
                        data: unit_data,
                        received_at: Instant::now(),
                        trace: None,
                    },
                )
                .unwrap_or_else(|e| panic!("raw HEVC unit {vcl_units} failed: {e}"));
            frames.extend(produced);
            vcl_units += 1;
        }
        frames.extend(decoder.flush().expect("raw HEVC flush"));
        let elapsed = start.elapsed();
        let info = decoder.backend_info();
        Some(RawHevcRun {
            frames,
            info,
            config_only_units,
            vcl_units,
            elapsed,
        })
    }

    #[test]
    fn raw_session_hevc_fixture_decodes_if_present() {
        if probe_winmedia(WinVideoCodec::Hevc).is_err() {
            eprintln!("skipping raw HEVC fixture test: no HEVC decoder MFT installed");
            return;
        }
        let Some(auto) = decode_raw_session_hevc(VideoDecodeMode::Auto) else {
            eprintln!(
                "skipping raw HEVC fixture test: tools/fixtures/raw/session_hevc not present"
            );
            return;
        };
        assert!(auto.vcl_units >= 100, "fixture carries a full session");
        assert_eq!(
            auto.frames.len(),
            auto.vcl_units,
            "every VCL access unit decodes to one frame"
        );
        assert_eq!(auto.config_only_units, 1, "initial VPS/SPS/PPS config unit");
        for frame in &auto.frames {
            assert_native_nv12(frame, 1280, 720);
        }
        assert_ne!(
            auto.frames[0].data,
            auto.frames[auto.frames.len() - 1].data,
            "session frames change over time"
        );
        for pair in auto.frames.windows(2) {
            assert!(
                pair[0].pts_seconds < pair[1].pts_seconds,
                "pts must stay monotonic: {} -> {}",
                pair[0].pts_seconds,
                pair[1].pts_seconds
            );
        }
        let info = auto.info.expect("HEVC backend info");
        eprintln!(
            "raw HEVC Auto: {} config + {} VCL units -> {} frames in {:?} ({:.2} ms/frame), backend={info:?}",
            auto.config_only_units,
            auto.vcl_units,
            auto.frames.len(),
            auto.elapsed,
            auto.elapsed.as_secs_f64() * 1000.0
                / f64::from(u32::try_from(auto.frames.len()).unwrap())
        );
        let report = probe_winmedia(WinVideoCodec::Hevc).expect("HEVC probe");
        let sw = decode_raw_session_hevc(VideoDecodeMode::Software).expect("software HEVC decode");
        assert_eq!(sw.frames.len(), auto.frames.len());
        let sw_info = sw.info.expect("software HEVC backend info");
        assert_eq!(
            sw_info.backend,
            phone_as_webcam_winmedia::DecoderBackend::Software
        );
        let y_len = (1280 * 720) as usize;
        let mut abs_diff = 0u64;
        for (auto_frame, sw_frame) in auto.frames.iter().zip(&sw.frames) {
            assert_eq!(auto_frame.pts_seconds, sw_frame.pts_seconds);
            for (&a, &b) in auto_frame.data[..y_len].iter().zip(&sw_frame.data[..y_len]) {
                abs_diff += u64::from(a.abs_diff(b));
            }
        }
        let samples = u64::try_from(y_len).unwrap() * u64::try_from(auto.frames.len()).unwrap();
        let mean_milli = abs_diff.saturating_mul(1000) / samples;
        eprintln!(
            "raw HEVC Software: {} frames in {:?} ({:.2} ms/frame), backend={sw_info:?}; Auto-vs-SW Y mean abs diff={}.{:03}",
            sw.frames.len(),
            sw.elapsed,
            sw.elapsed.as_secs_f64() * 1000.0
                / f64::from(u32::try_from(sw.frames.len()).unwrap()),
            mean_milli / 1000,
            mean_milli % 1000
        );
        match info.backend {
            phone_as_webcam_winmedia::DecoderBackend::Hardware => {
                assert!(report.hardware_available);
                assert!(
                    abs_diff < samples,
                    "hardware and software HEVC output disagree (total abs diff {abs_diff} over {samples} samples)"
                );
            }
            phone_as_webcam_winmedia::DecoderBackend::Software => {
                if report.hardware_available {
                    assert!(
                        info.fallback_reason
                            .as_deref()
                            .is_some_and(|reason| reason.contains("mostly zero")),
                        "auto fallback must retain the rejected hardware-output reason: {info:?}"
                    );
                }
                assert_eq!(
                    abs_diff, 0,
                    "auto software fallback must match explicit software decode"
                );
            }
        }
    }
}
