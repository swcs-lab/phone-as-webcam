//! Safe wrapper around the Media Foundation decoder pipeline.

mod com;
mod d3d;
mod mft;
mod probe;

pub use probe::probe;

use self::{
    com::ComGuard,
    mft::MftInstance,
};
use crate::{
    annexb::{
        scan_unit,
        ParamSets,
    },
    DecodePreference,
    DecodedFrame,
    DecoderBackend,
    DecoderInfo,
    ErrorKind,
    VideoCodec,
    WinMediaError,
};

/// Maximum number of initial access units buffered from an unconfirmed
/// hardware decoder in `Auto` mode before switching to the software MFT path.
const MAX_REPLAY_UNITS: usize = 16;
/// Maximum total bytes buffered for the same replay window.
const MAX_REPLAY_BYTES: usize = 8 * 1024 * 1024;

/// One access unit retained for replaying on the software MFT when hardware
/// decoding fails (or stays silent) before producing its first frame.
struct PendingAu {
    data: Vec<u8>,
    sample_time: i64,
    clean_point: bool,
}

/// Media Foundation H.264/HEVC Annex B decoder with a Direct3D 11 hardware
/// path and automatic software fallback.
///
/// Construction is cheap and does not touch COM: the transform, Direct3D
/// device, and Media Foundation runtime are created lazily on the first
/// decode call that carries VCL data (so the decoder can be created on one
/// thread and moved to the video worker thread). Every public method enters
/// the multithreaded COM apartment on its calling thread and balances it
/// before returning.
///
/// Parameter sets (H.264 SPS/PPS, HEVC VPS/SPS/PPS) are cached from incoming
/// access units. Config-only units are accepted and produce no frames. The
/// first VCL access unit builds the `MF_MT_MPEG_SEQUENCE_HEADER` blob from the
/// cache; a later change of the cached parameter sets tears the MFT down and
/// reconfigures it on the next VCL unit.
pub struct MfVideoDecoder {
    codec: VideoCodec,
    width: u32,
    height: u32,
    preference: DecodePreference,
    params: ParamSets,
    active: Option<MftInstance>,
    info: Option<DecoderInfo>,
    decoded_frames: u64,
    /// Constructor dimensions used to crop alignment padding of the initial
    /// stream. Cleared after the first initialized stream, on reset, and on
    /// parameter-set changes so later streams report their own visible size.
    expected_visible: Option<(u32, u32)>,
    active_hardware: bool,
    hardware_confirmed: bool,
    pending_replay: Vec<PendingAu>,
    pending_bytes: usize,
}

// SAFETY: `&mut self` on every method serializes access; no call is made
// concurrently. COM objects are created lazily on the decoding thread inside a
// COM MTA guard plus a process-wide MTA usage cookie; the decoder MFTs, DXGI
// device manager, and D3D11 device are free-threaded MTA objects, and the
// decoder waits for no caller callbacks. Releasing them on another thread (the
// host moves the boxed decoder to its worker and drops it there) is valid.
#[allow(unsafe_code)]
unsafe impl Send for MfVideoDecoder {}

impl MfVideoDecoder {
    /// Create a decoder for `codec` with the negotiated visible dimensions.
    /// No COM, Media Foundation, or Direct3D work happens until the first
    /// decode call with VCL data.
    #[must_use]
    pub fn new(codec: VideoCodec, width: u32, height: u32, preference: DecodePreference) -> Self {
        Self {
            codec,
            width,
            height,
            preference,
            params: ParamSets::default(),
            active: None,
            info: None,
            decoded_frames: 0,
            expected_visible: Some((width, height)),
            active_hardware: false,
            hardware_confirmed: false,
            pending_replay: Vec::new(),
            pending_bytes: 0,
        }
    }

    #[must_use]
    pub const fn codec(&self) -> VideoCodec {
        self.codec
    }

    /// Backend actually selected by the last successful initialization, or
    /// `None` before the first VCL frame (or after a failure/reset).
    #[must_use]
    pub fn backend_info(&self) -> Option<&DecoderInfo> {
        self.info.as_ref()
    }

    /// Cumulative number of frames returned since construction.
    #[must_use]
    pub const fn decoded_frames(&self) -> u64 {
        self.decoded_frames
    }

    /// Decode one Annex B access unit.
    ///
    /// `sample_time` is a caller-chosen timestamp (100 ns units) attached to
    /// the Media Foundation input sample; decoded frames echo it in
    /// [`DecodedFrame::timestamp`], which lets callers map delayed or
    /// reordered output back to their own metadata. Output frames are in
    /// canonical tightly packed NV12 at the visible dimensions reported by the
    /// decoder output type (display aperture, or the coded dimensions / initial
    /// configured dimensions when the stream matches them). A resolution
    /// change reported through a stream change updates the frame dimensions
    /// returned from that point on.
    pub fn decode(
        &mut self,
        annex_b: &[u8],
        sample_time: i64,
    ) -> Result<Vec<DecodedFrame>, WinMediaError> {
        if annex_b.is_empty() {
            return Ok(Vec::new());
        }
        let unit = scan_unit(self.codec, annex_b);
        self.params.merge(&unit.param_sets);
        if !unit.has_vcl {
            // Config-only (or non-VCL) unit: parameter sets are cached, and the
            // transform will be configured when the first VCL unit arrives.
            // No COM or Media Foundation work is performed for such units.
            return Ok(Vec::new());
        }
        let _com = ComGuard::enter()?;
        let Some(seq_header) = self.params.sequence_header(self.codec) else {
            self.teardown();
            self.clear_replay();
            return Err(WinMediaError::init(format!(
                "missing {} parameter sets before VCL data",
                codec_name(self.codec)
            )));
        };

        if self
            .active
            .as_ref()
            .is_some_and(|active| active.seq_header() != seq_header.as_slice())
        {
            // New parameter sets (for example a resolution change at an IDR):
            // rebuild the transform with the new sequence header and let the
            // new output type define the visible dimensions.
            self.teardown();
            self.clear_replay();
            self.active_hardware = false;
            self.hardware_confirmed = false;
            self.expected_visible = None;
        }

        if self.active.is_some() {
            let result = self
                .active
                .as_mut()
                .map(|active| active.decode(annex_b, sample_time, unit.has_idr));
            let result = result.unwrap_or_else(|| Ok(Vec::new()));
            return match result {
                Ok(frames) => self.handle_active_output(
                    frames,
                    annex_b,
                    sample_time,
                    unit.has_idr,
                    &seq_header,
                ),
                Err(err) => {
                    self.handle_active_error(err, annex_b, sample_time, unit.has_idr, &seq_header)
                }
            };
        }

        // The Microsoft decoder MFTs expect in-band parameter sets when they
        // start a stream. The host normally prefixes cached parameter sets to
        // every IDR unit, but callers may also feed a config-only unit
        // followed by a bare IDR; in that case prepend whichever cached sets
        // are missing from this first VCL unit.
        let missing = missing_param_set_prefix(self.codec, &self.params, &unit.param_sets);
        let owned;
        let feed_bytes = if missing.is_empty() {
            annex_b
        } else {
            owned = [missing.as_slice(), annex_b].concat();
            owned.as_slice()
        };
        self.start_and_decode(&seq_header, feed_bytes, sample_time, unit.has_idr)
    }

    /// Handle frames returned by an active transform; in `Auto` mode an
    /// unconfirmed hardware path buffers initial AUs for a possible replay.
    fn handle_active_output(
        &mut self,
        frames: Vec<DecodedFrame>,
        annex_b: &[u8],
        sample_time: i64,
        clean_point: bool,
        seq_header: &[u8],
    ) -> Result<Vec<DecodedFrame>, WinMediaError> {
        if self.active_hardware
            && !self.hardware_confirmed
            && matches!(self.preference, DecodePreference::Auto)
        {
            if frames.is_empty() {
                let would_exceed = self.pending_replay.len() >= MAX_REPLAY_UNITS
                    || self.pending_bytes.saturating_add(annex_b.len()) > MAX_REPLAY_BYTES;
                let pending = PendingAu {
                    data: annex_b.to_vec(),
                    sample_time,
                    clean_point,
                };
                if would_exceed {
                    self.teardown();
                    return match self.replay_on_software(
                        seq_header,
                        Some(pending),
                        "hardware decoder produced no output within the replay window".to_owned(),
                    ) {
                        Ok(out) => Ok(out),
                        Err(err) => {
                            self.clear_replay();
                            Err(err)
                        }
                    };
                }
                self.pending_bytes = self.pending_bytes.saturating_add(annex_b.len());
                self.pending_replay.push(pending);
            } else {
                self.hardware_confirmed = true;
                self.clear_replay();
            }
        }
        self.decoded_frames = self.decoded_frames.saturating_add(frames.len() as u64);
        Ok(frames)
    }

    /// Handle a decode error from an active transform. In `Auto` mode an
    /// unconfirmed hardware path is replaced by the software MFT path and the
    /// buffered access units are replayed; otherwise the transform is torn down
    /// and the error returned (the host resets before the next IDR).
    fn handle_active_error(
        &mut self,
        err: WinMediaError,
        annex_b: &[u8],
        sample_time: i64,
        clean_point: bool,
        seq_header: &[u8],
    ) -> Result<Vec<DecodedFrame>, WinMediaError> {
        if self.active_hardware
            && !self.hardware_confirmed
            && matches!(self.preference, DecodePreference::Auto)
        {
            let pending = PendingAu {
                data: annex_b.to_vec(),
                sample_time,
                clean_point,
            };
            self.teardown();
            return match self.replay_on_software(seq_header, Some(pending), err.to_string()) {
                Ok(out) => Ok(out),
                Err(replay_err) => {
                    self.clear_replay();
                    Err(replay_err)
                }
            };
        }
        self.teardown();
        self.clear_replay();
        Err(err)
    }

    /// Drain buffered frames at end of stream (no-op before initialization).
    ///
    /// This sends `MFT_MESSAGE_COMMAND_DRAIN` and leaves the transform in its
    /// drained end-of-stream state. Call [`reset`](Self::reset) before decoding
    /// another stream with the same decoder instance.
    pub fn flush(&mut self) -> Result<Vec<DecodedFrame>, WinMediaError> {
        let _com = ComGuard::enter()?;
        let result = self.active.as_mut().map(MftInstance::flush);
        match result {
            None => Ok(Vec::new()),
            Some(Ok(frames)) => {
                if self.active_hardware && !self.hardware_confirmed && !frames.is_empty() {
                    self.hardware_confirmed = true;
                    self.clear_replay();
                }
                self.decoded_frames = self.decoded_frames.saturating_add(frames.len() as u64);
                Ok(frames)
            }
            Some(Err(err)) => {
                self.teardown();
                self.clear_replay();
                Err(err)
            }
        }
    }

    /// Drop the transform and Direct3D state; cached parameter sets are kept
    /// so an IDR without a repeated parameter-set prefix can still initialize
    /// the fresh transform. Parameter sets are replaced field by field as new
    /// units arrive, so a new stream that changes codec configuration should
    /// carry a complete set (VPS+SPS+PPS for HEVC) to avoid combining a cached
    /// VPS with newer SPS/PPS.
    pub fn reset(&mut self) {
        let _com = ComGuard::enter();
        self.teardown();
        self.clear_replay();
        self.active_hardware = false;
        self.hardware_confirmed = false;
        // A new stream epoch may negotiate a different resolution; do not
        // crop later output to the original constructor dimensions.
        self.expected_visible = None;
    }

    fn teardown(&mut self) {
        self.active = None;
        self.info = None;
    }

    fn clear_replay(&mut self) {
        self.pending_replay.clear();
        self.pending_bytes = 0;
    }

    /// Try the preferred backend(s) for the first VCL frame.
    fn start_and_decode(
        &mut self,
        seq_header: &[u8],
        annex_b: &[u8],
        sample_time: i64,
        clean_point: bool,
    ) -> Result<Vec<DecodedFrame>, WinMediaError> {
        if matches!(self.preference, DecodePreference::Software) {
            return self.try_start(false, seq_header, annex_b, sample_time, clean_point);
        }
        match self.try_start(true, seq_header, annex_b, sample_time, clean_point) {
            Ok(frames) => Ok(frames),
            Err(hardware_err) => {
                if matches!(self.preference, DecodePreference::Hardware) {
                    return Err(hardware_err);
                }
                let frames = self
                    .try_start(false, seq_header, annex_b, sample_time, clean_point)
                    .map_err(|software_err| {
                        combine_errors(&hardware_err.to_string(), &software_err)
                    })?;
                if let Some(info) = self.info.as_mut() {
                    info.fallback_reason = Some(hardware_err.to_string());
                }
                Ok(frames)
            }
        }
    }

    /// Create one MFT instance for `hardware` and feed it the first VCL unit.
    fn try_start(
        &mut self,
        hardware: bool,
        seq_header: &[u8],
        annex_b: &[u8],
        sample_time: i64,
        clean_point: bool,
    ) -> Result<Vec<DecodedFrame>, WinMediaError> {
        let mut instance = MftInstance::create(
            self.codec,
            hardware,
            self.width,
            self.height,
            self.expected_visible,
            seq_header.to_vec(),
        )?;
        let frames = instance.decode(annex_b, sample_time, clean_point)?;
        self.expected_visible = None;
        self.decoded_frames = self.decoded_frames.saturating_add(frames.len() as u64);
        self.info = Some(DecoderInfo {
            backend: if hardware {
                DecoderBackend::Hardware
            } else {
                DecoderBackend::Software
            },
            decoder_name: instance.decoder_name().to_owned(),
            gpu_name: instance.gpu_name().map(str::to_owned),
            fallback_reason: None,
        });
        self.active = Some(instance);
        self.active_hardware = hardware;
        self.clear_replay();
        if hardware && matches!(self.preference, DecodePreference::Auto) {
            if frames.is_empty() {
                // The hardware MFT accepted input without producing a frame
                // yet (pipeline delay). Remember the unit so an error or a
                // silent window before the first frame can be replayed on the
                // software MFT path.
                self.hardware_confirmed = false;
                self.pending_bytes = annex_b.len();
                self.pending_replay.push(PendingAu {
                    data: annex_b.to_vec(),
                    sample_time,
                    clean_point,
                });
            } else {
                self.hardware_confirmed = true;
            }
        } else {
            self.hardware_confirmed = true;
        }
        Ok(frames)
    }

    /// Replace an unconfirmed hardware transform with the software MFT path
    /// and replay every buffered access unit plus `extra`.
    fn replay_on_software(
        &mut self,
        seq_header: &[u8],
        extra: Option<PendingAu>,
        reason: String,
    ) -> Result<Vec<DecodedFrame>, WinMediaError> {
        let mut queue = std::mem::take(&mut self.pending_replay);
        self.pending_bytes = 0;
        if let Some(pending) = extra {
            queue.push(pending);
        }
        let mut instance = MftInstance::create(
            self.codec,
            false,
            self.width,
            self.height,
            None,
            seq_header.to_vec(),
        )
        .map_err(|software_err| combine_errors(&reason, &software_err))?;
        let mut frames = Vec::new();
        for pending in queue {
            let produced = instance
                .decode(&pending.data, pending.sample_time, pending.clean_point)
                .map_err(|software_err| combine_errors(&reason, &software_err))?;
            frames.extend(produced);
        }
        self.info = Some(DecoderInfo {
            backend: DecoderBackend::Software,
            decoder_name: instance.decoder_name().to_owned(),
            gpu_name: None,
            fallback_reason: Some(reason),
        });
        self.active = Some(instance);
        self.active_hardware = false;
        self.hardware_confirmed = true;
        self.expected_visible = None;
        self.clear_replay();
        self.decoded_frames = self.decoded_frames.saturating_add(frames.len() as u64);
        Ok(frames)
    }
}

impl Drop for MfVideoDecoder {
    fn drop(&mut self) {
        let _com = ComGuard::enter();
        self.teardown();
        self.clear_replay();
    }
}

/// Combine a hardware-path failure reason with the software fallback error,
/// preserving the software error category.
fn combine_errors(hardware: &str, software: &WinMediaError) -> WinMediaError {
    let message =
        format!("hardware path failed ({hardware}); software fallback failed ({software})");
    match software.kind() {
        ErrorKind::Unsupported => WinMediaError::unsupported(message),
        ErrorKind::Init => WinMediaError::init(message),
        ErrorKind::Decode => WinMediaError::decode(message),
    }
}

/// Build an Annex B prefix with cached parameter sets that are absent from
/// the unit about to be fed to a fresh decoder MFT.
fn missing_param_set_prefix(codec: VideoCodec, cached: &ParamSets, present: &ParamSets) -> Vec<u8> {
    let mut out = Vec::new();
    let push_missing =
        |cached_set: &Option<Vec<u8>>, present_set: &Option<Vec<u8>>, out: &mut Vec<u8>| {
            if present_set.is_none() {
                if let Some(nal) = cached_set {
                    out.extend_from_slice(nal);
                }
            }
        };
    if matches!(codec, VideoCodec::Hevc) {
        push_missing(&cached.vps, &present.vps, &mut out);
    }
    push_missing(&cached.sps, &present.sps, &mut out);
    push_missing(&cached.pps, &present.pps, &mut out);
    out
}

const fn codec_name(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "H.264 SPS/PPS",
        VideoCodec::Hevc => "HEVC VPS/SPS/PPS",
    }
}
