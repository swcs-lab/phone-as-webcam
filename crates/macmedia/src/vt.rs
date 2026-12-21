//! Safe wrapper around Apple's VideoToolbox H.264/HEVC decompression pipeline.

use std::{
    cell::UnsafeCell,
    ffi::c_void,
    panic::{
        catch_unwind,
        AssertUnwindSafe,
    },
    ptr,
};

use objc2_core_foundation::{
    CFBoolean,
    CFDictionary,
    CFNumber,
    CFRetained,
    CFString,
    CFType,
};
use objc2_core_media::{
    kCMBlockBufferAssureMemoryNowFlag,
    kCMBlockBufferNoErr,
    kCMTimeInvalid,
    kCMVideoCodecType_H264,
    kCMVideoCodecType_HEVC,
    CMBlockBuffer,
    CMFormatDescription,
    CMSampleBuffer,
    CMSampleTimingInfo,
    CMTime,
    CMTimeFlags,
};
use objc2_core_video::{
    kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_32BGRA,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
    kCVReturnSuccess,
    CVPixelBuffer,
    CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight,
    CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetPlaneCount,
    CVPixelBufferGetWidth,
    CVPixelBufferGetWidthOfPlane,
    CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress,
};
use objc2_video_toolbox::{
    kVTDecompressionPropertyKey_RealTime,
    VTDecodeFrameFlags,
    VTDecodeInfoFlags,
    VTDecompressionOutputCallbackRecord,
    VTDecompressionSession,
    VTIsHardwareDecodeSupported,
    VTSessionSetProperty,
};

use crate::{
    annexb::{
        scan_unit,
        to_length_prefixed,
        ParamSets,
    },
    pixel::{
        bgra_to_nv12,
        nv12_len,
        MAX_FRAME_BYTES,
    },
    DecodedFrame,
    DecoderBackend,
    DecoderInfo,
    MacMediaError,
    ProbeReport,
    VideoCodec,
};

/// Largest accepted row stride from a decoder pixel buffer.
const MAX_ROW_BYTES: usize = 1024 * 1024;

fn codec_name(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "VideoToolbox H.264",
        VideoCodec::Hevc => "VideoToolbox HEVC",
    }
}

/// Output frames and errors collected from VideoToolbox's output callback.
#[derive(Default)]
struct Sink {
    frames: Vec<DecodedFrame>,
    error: Option<String>,
    fallback_ts: i64,
}

/// A live VideoToolbox decompression session plus its callback sink.
struct Session {
    session: CFRetained<VTDecompressionSession>,
    sink: Box<UnsafeCell<Sink>>,
}

impl Session {
    #[allow(unsafe_code)]
    fn sink_mut(&mut self) -> &mut Sink {
        // SAFETY: callbacks are synchronous (no asynchronous/temporal flags)
        // and the session is only used through `&mut self`, so no other Rust
        // reference to the sink is live while we access it.
        unsafe { &mut *self.sink.get() }
    }

    fn decode_sample(
        &mut self,
        format: &CMFormatDescription,
        payload: &[u8],
        sample_time: i64,
    ) -> Result<Vec<DecodedFrame>, MacMediaError> {
        {
            let sink = self.sink_mut();
            sink.frames.clear();
            sink.error = None;
            sink.fallback_ts = sample_time;
        }
        let block = make_block_buffer(payload)?;
        let timing = make_timing(sample_time);
        let sample = make_sample_buffer(&block, format, timing, payload.len())?;
        let mut info_flags = VTDecodeInfoFlags::empty();
        // SAFETY: `self.session` is a live VTDecompressionSession created by
        // `create_session`; `sample` is a fully formed CMSampleBuffer whose
        // block buffer and format description outlive this call. No async or
        // temporal-processing flags are set, so the output callback (if any)
        // runs synchronously before `decode_frame` returns.
        #[allow(unsafe_code)]
        let status = unsafe {
            self.session.decode_frame(
                &sample,
                VTDecodeFrameFlags::empty(),
                ptr::null_mut(),
                ptr::from_mut(&mut info_flags),
            )
        };
        if status != 0 {
            return Err(MacMediaError::decode(format!(
                "VideoToolbox decode failed (status {status})"
            )));
        }
        let sink = self.sink_mut();
        if let Some(error) = sink.error.take() {
            return Err(MacMediaError::decode(error));
        }
        Ok(std::mem::take(&mut sink.frames))
    }

    fn flush_delayed(&mut self) -> Result<Vec<DecodedFrame>, MacMediaError> {
        {
            let sink = self.sink_mut();
            sink.frames.clear();
            sink.error = None;
        }
        // VideoToolbox's decompression session emits delayed frames through
        // `VTDecompressionSessionFinishDelayedFrames` followed by
        // `VTDecompressionSessionWaitForAsynchronousFrames`.
        // SAFETY: `self.session` is a live VTDecompressionSession and both
        // calls are valid regardless of whether any frames are pending. Any
        // callbacks they trigger use the still-live sink pointer.
        #[allow(unsafe_code)]
        let finish_status = unsafe { self.session.finish_delayed_frames() };
        if finish_status != 0 {
            return Err(MacMediaError::decode(format!(
                "VideoToolbox FinishDelayedFrames failed (status {finish_status})"
            )));
        }
        #[allow(unsafe_code)]
        let wait_status = unsafe { self.session.wait_for_asynchronous_frames() };
        if wait_status != 0 {
            return Err(MacMediaError::decode(format!(
                "VideoToolbox WaitForAsynchronousFrames failed (status {wait_status})"
            )));
        }
        let sink = self.sink_mut();
        if let Some(error) = sink.error.take() {
            return Err(MacMediaError::decode(error));
        }
        Ok(std::mem::take(&mut sink.frames))
    }
}

impl Drop for Session {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: `self.session` is live; invalidating it is the documented
        // teardown step. The callback sink field is declared after the
        // session and is still alive while `drop` runs, so any callback that
        // fires during invalidation has a valid refcon.
        unsafe { self.session.invalidate() };
    }
}

/// VideoToolbox H.264/HEVC Annex B decoder.
///
/// Construction is cheap and lazy: the format description and
/// `VTDecompressionSession` are created on the first decode call that carries
/// VCL data and valid parameter sets. Parameter sets are cached across calls;
/// config-only access units update the cache and return no frames. Changing
/// parameter sets tears down the active session and format description so the
/// next VCL access unit rebuilds them.
pub struct MacVideoDecoder {
    codec: VideoCodec,
    params: ParamSets,
    format: Option<CFRetained<CMFormatDescription>>,
    session: Option<Session>,
    info: Option<DecoderInfo>,
    decoded_frames: u64,
    last_sample_time: i64,
}

// SAFETY: Every method takes `&mut self`, serializing access. The decoder is
// created and used on the host's video worker thread; VideoToolbox objects are
// only touched through `&mut self`, and the output callback is synchronous
// (decode flags never enable asynchronous decompression or temporal
// processing), so no callback can race with another thread.
#[allow(unsafe_code)]
unsafe impl Send for MacVideoDecoder {}

impl MacVideoDecoder {
    /// Create a decoder for `codec` with the negotiated visible dimensions.
    /// No VideoToolbox work happens until the first VCL decode call.
    #[must_use]
    pub fn new(codec: VideoCodec, _width: u32, _height: u32) -> Self {
        Self {
            codec,
            params: ParamSets::default(),
            format: None,
            session: None,
            info: None,
            decoded_frames: 0,
            last_sample_time: 0,
        }
    }

    #[must_use]
    pub const fn codec(&self) -> VideoCodec {
        self.codec
    }

    /// Backend selected by the last successful initialization, or `None`
    /// before the first VCL frame or after a failure/reset.
    #[must_use]
    pub fn backend_info(&self) -> Option<&DecoderInfo> {
        self.info.as_ref()
    }

    /// Cumulative number of frames returned since construction.
    #[must_use]
    pub const fn decoded_frames(&self) -> u64 {
        self.decoded_frames
    }

    fn teardown_session(&mut self) {
        self.session = None;
        self.info = None;
    }

    fn invalidate_stream(&mut self) {
        self.session = None;
        self.format = None;
        self.info = None;
    }

    /// Decode one Annex B access unit.
    ///
    /// `sample_time` is attached as the sample buffer PTS (timescale 1) and
    /// echoed in [`DecodedFrame::timestamp`]. Parameter-set-only access units
    /// update the cache and return `Ok(vec![])`.
    pub fn decode(
        &mut self,
        annex_b: &[u8],
        sample_time: i64,
    ) -> Result<Vec<DecodedFrame>, MacMediaError> {
        if annex_b.is_empty() {
            return Err(MacMediaError::decode("empty Annex B access unit"));
        }
        let unit = scan_unit(self.codec, annex_b);
        if unit.nal_count == 0 {
            return Err(MacMediaError::decode(
                "access unit contains no Annex B NAL units",
            ));
        }
        let params_changed = self.params.merge(&unit.param_sets);
        if params_changed {
            self.invalidate_stream();
        }
        if !unit.has_vcl {
            // Config-only (or non-VCL) access unit: parameter sets are cached
            // and the session will be configured on the next VCL access unit.
            return Ok(Vec::new());
        }
        let payload = to_length_prefixed(self.codec, annex_b).map_err(MacMediaError::decode)?;
        if payload.is_empty() {
            return Err(MacMediaError::decode(
                "access unit has no decodable NAL units",
            ));
        }

        if self.format.is_none() {
            let format = create_format(self.codec, &self.params)?;
            self.format = Some(format);
        }
        if self.session.is_none() {
            let Some(format) = self.format.as_ref() else {
                return Err(MacMediaError::init("missing format description"));
            };
            let sink = Box::new(UnsafeCell::new(Sink::default()));
            let sink_ptr: *mut Sink = sink.get();
            let session = create_session(format, sink_ptr)?;
            self.session = Some(Session { session, sink });
            self.info = Some(decoder_info(self.codec));
        }

        let Some(format) = self.format.as_ref() else {
            return Err(MacMediaError::init("missing format description"));
        };
        let Some(session) = self.session.as_mut() else {
            return Err(MacMediaError::init("missing decompression session"));
        };
        match session.decode_sample(format, &payload, sample_time) {
            Ok(frames) => {
                self.last_sample_time = sample_time;
                self.decoded_frames = self
                    .decoded_frames
                    .saturating_add(u64::try_from(frames.len()).unwrap_or(u64::MAX));
                Ok(frames)
            }
            Err(err) => {
                self.teardown_session();
                Err(err)
            }
        }
    }

    /// Emit any delayed frames from the active session.
    pub fn flush(&mut self) -> Result<Vec<DecodedFrame>, MacMediaError> {
        let fallback_ts = self.last_sample_time;
        let Some(session) = self.session.as_mut() else {
            return Ok(Vec::new());
        };
        session.sink_mut().fallback_ts = fallback_ts;
        match session.flush_delayed() {
            Ok(frames) => {
                self.decoded_frames = self
                    .decoded_frames
                    .saturating_add(u64::try_from(frames.len()).unwrap_or(u64::MAX));
                Ok(frames)
            }
            Err(err) => {
                self.teardown_session();
                Err(err)
            }
        }
    }

    /// Tear down the session and format description while keeping cached
    /// parameter sets for a fresh stream epoch.
    pub fn reset(&mut self) {
        self.invalidate_stream();
        self.last_sample_time = 0;
    }
}

/// Build the `kCVPixelBufferPixelFormatTypeKey`/IOSurface attributes dictionary
/// requesting bi-planar NV12 output.
#[allow(unsafe_code)]
fn nv12_attributes() -> CFRetained<CFDictionary> {
    // SAFETY: These are immutable framework string constants; reading the
    // extern static references is valid for the process lifetime.
    let pixel_format_key: &CFString = unsafe { kCVPixelBufferPixelFormatTypeKey };
    let io_surface_key: &CFString = unsafe { kCVPixelBufferIOSurfacePropertiesKey };
    let pixel_format_value =
        CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange.cast_signed());
    let io_surface_value = CFDictionary::<CFString, CFType>::empty();
    let pixel_value: &CFType = pixel_format_value.as_ref();
    let io_value: &CFType = io_surface_value.as_ref();
    let dict = CFDictionary::<CFString, CFType>::from_slices(
        &[pixel_format_key, io_surface_key],
        &[pixel_value, io_value],
    );
    // SAFETY: The generic parameters only encode the static key/value types;
    // `CFDictionary`'s runtime layout and CFType callbacks are identical, and
    // the dictionary retains its CFString keys and CFType values.
    unsafe { CFRetained::cast_unchecked::<CFDictionary>(dict) }
}

#[allow(unsafe_code)]
fn make_block_buffer(data: &[u8]) -> Result<CFRetained<CMBlockBuffer>, MacMediaError> {
    if data.is_empty() {
        return Err(MacMediaError::decode("empty sample payload"));
    }
    // SAFETY: `kCFAllocatorDefault` is an immutable framework constant.
    let allocator = unsafe { objc2_core_foundation::kCFAllocatorDefault };
    let mut out: *mut CMBlockBuffer = ptr::null_mut();
    // SAFETY: Passing a null memory block with `AssureMemoryNow` asks
    // CoreMedia to allocate `data.len()` bytes with the default allocator.
    // `block_length` and `data_length` are the validated non-zero slice length.
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            data.len(),
            allocator,
            ptr::null(),
            0,
            data.len(),
            kCMBlockBufferAssureMemoryNowFlag,
            ptr::NonNull::from(&mut out),
        )
    };
    if status != kCMBlockBufferNoErr {
        return Err(MacMediaError::decode(format!(
            "CMBlockBufferCreateWithMemoryBlock failed (status {status})"
        )));
    }
    let Some(ptr) = ptr::NonNull::new(out) else {
        return Err(MacMediaError::decode(
            "CMBlockBufferCreateWithMemoryBlock returned null",
        ));
    };
    // SAFETY: On success CoreMedia returns a +1 retained block buffer; `data`
    // is non-empty so its pointer is valid for `data.len()` bytes.
    let block = unsafe { CFRetained::from_raw(ptr) };
    let Some(source) = ptr::NonNull::new(data.as_ptr().cast_mut().cast::<c_void>()) else {
        return Err(MacMediaError::decode("null sample payload pointer"));
    };
    // SAFETY: `block` was created with at least `data.len()` bytes and is
    // empty; `source` points to `data.len()` initialized bytes.
    let copy_status = unsafe { CMBlockBuffer::replace_data_bytes(source, &block, 0, data.len()) };
    if copy_status != kCMBlockBufferNoErr {
        return Err(MacMediaError::decode(format!(
            "CMBlockBufferReplaceDataBytes failed (status {copy_status})"
        )));
    }
    Ok(block)
}

#[allow(unsafe_code)]
fn make_timing(sample_time: i64) -> CMSampleTimingInfo {
    // SAFETY: `kCMTimeInvalid` is an immutable framework constant and
    // `CMTimeMake` has no preconditions for a positive timescale.
    let invalid = unsafe { kCMTimeInvalid };
    let pts = unsafe { CMTime::new(sample_time, 1) };
    CMSampleTimingInfo {
        duration: invalid,
        presentationTimeStamp: pts,
        decodeTimeStamp: invalid,
    }
}

#[allow(unsafe_code)]
fn make_sample_buffer(
    block: &CMBlockBuffer,
    format: &CMFormatDescription,
    timing: CMSampleTimingInfo,
    sample_size: usize,
) -> Result<CFRetained<CMSampleBuffer>, MacMediaError> {
    let mut out: *mut CMSampleBuffer = ptr::null_mut();
    // SAFETY: `block` and `format` are live for the call; `timing` and
    // `sample_size` each have one valid entry, matching the counts.
    let status = unsafe {
        CMSampleBuffer::create_ready(
            None,
            Some(block),
            Some(format),
            1,
            1,
            ptr::from_ref(&timing),
            1,
            ptr::from_ref(&sample_size),
            ptr::NonNull::from(&mut out),
        )
    };
    if status != 0 {
        return Err(MacMediaError::decode(format!(
            "CMSampleBufferCreateReady failed (status {status})"
        )));
    }
    // SAFETY: On success CoreMedia returns a +1 retained sample buffer.
    let Some(ptr) = ptr::NonNull::new(out) else {
        return Err(MacMediaError::decode(
            "CMSampleBufferCreateReady returned null",
        ));
    };
    Ok(unsafe { CFRetained::from_raw(ptr) })
}

#[allow(unsafe_code)]
fn create_format(
    codec: VideoCodec,
    params: &ParamSets,
) -> Result<CFRetained<CMFormatDescription>, MacMediaError> {
    let mut nals: Vec<&[u8]> = Vec::with_capacity(3);
    match codec {
        VideoCodec::H264 => {
            let sps = params
                .sps
                .as_deref()
                .ok_or_else(|| MacMediaError::init("missing H.264 SPS before VCL data"))?;
            let pps = params
                .pps
                .as_deref()
                .ok_or_else(|| MacMediaError::init("missing H.264 PPS before VCL data"))?;
            if sps.is_empty() || pps.is_empty() {
                return Err(MacMediaError::init("empty H.264 parameter set"));
            }
            nals.push(sps);
            nals.push(pps);
        }
        VideoCodec::Hevc => {
            let vps = params
                .vps
                .as_deref()
                .ok_or_else(|| MacMediaError::init("missing HEVC VPS before VCL data"))?;
            let sps = params
                .sps
                .as_deref()
                .ok_or_else(|| MacMediaError::init("missing HEVC SPS before VCL data"))?;
            let pps = params
                .pps
                .as_deref()
                .ok_or_else(|| MacMediaError::init("missing HEVC PPS before VCL data"))?;
            if vps.is_empty() || sps.is_empty() || pps.is_empty() {
                return Err(MacMediaError::init("empty HEVC parameter set"));
            }
            nals.push(vps);
            nals.push(sps);
            nals.push(pps);
        }
    }

    let mut owned: Vec<Vec<u8>> = nals.iter().map(|nal| nal.to_vec()).collect();
    let mut pointers: Vec<ptr::NonNull<u8>> = Vec::with_capacity(owned.len());
    for nal in &mut owned {
        let Some(pointer) = ptr::NonNull::new(nal.as_mut_ptr()) else {
            return Err(MacMediaError::init("null parameter-set pointer"));
        };
        pointers.push(pointer);
    }
    let mut sizes: Vec<usize> = owned.iter().map(Vec::len).collect();
    let Some(pointer_array) = ptr::NonNull::new(pointers.as_mut_ptr()) else {
        return Err(MacMediaError::init("null parameter-set pointer array"));
    };
    let Some(size_array) = ptr::NonNull::new(sizes.as_mut_ptr()) else {
        return Err(MacMediaError::init("null parameter-set size array"));
    };
    let mut out: *const CMFormatDescription = ptr::null();
    // SAFETY: The parameter-set arrays contain `owned.len()` valid pointers
    // and lengths pointing to live NAL payloads without start codes, and
    // `out` is a valid output slot. CoreMedia reads the parameter sets
    // synchronously to build the format description.
    let status = match codec {
        VideoCodec::H264 => unsafe {
            objc2_core_media::CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                owned.len(),
                pointer_array,
                size_array,
                4,
                ptr::NonNull::from(&mut out),
            )
        },
        VideoCodec::Hevc => unsafe {
            objc2_core_media::CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                None,
                owned.len(),
                pointer_array,
                size_array,
                4,
                None,
                ptr::NonNull::from(&mut out),
            )
        },
    };
    if status != 0 {
        return Err(MacMediaError::init(format!(
            "{} parameter-set format description failed (status {status})",
            codec_name(codec)
        )));
    }
    // SAFETY: On success CoreMedia returns a +1 retained format description.
    let Some(description) = ptr::NonNull::new(out.cast_mut()) else {
        return Err(MacMediaError::init(
            "CoreMedia returned a null format description",
        ));
    };
    Ok(unsafe { CFRetained::from_raw(description) })
}

#[allow(unsafe_code)]
fn hardware_decode_supported(codec: VideoCodec) -> bool {
    let codec_type = match codec {
        VideoCodec::H264 => kCMVideoCodecType_H264,
        VideoCodec::Hevc => kCMVideoCodecType_HEVC,
    };
    // SAFETY: Pure query with a valid CoreMedia codec type constant.
    unsafe { VTIsHardwareDecodeSupported(codec_type) }
}

fn decoder_info(codec: VideoCodec) -> DecoderInfo {
    let hardware = hardware_decode_supported(codec);
    DecoderInfo {
        backend: if hardware {
            DecoderBackend::Hardware
        } else {
            DecoderBackend::Software
        },
        decoder_name: codec_name(codec).to_owned(),
        gpu_name: None,
        fallback_reason: if hardware {
            None
        } else {
            Some("hardware decode is not supported for this codec on this Mac".to_owned())
        },
    }
}

#[allow(unsafe_code)]
fn create_session(
    format: &CMFormatDescription,
    sink_ptr: *mut Sink,
) -> Result<CFRetained<VTDecompressionSession>, MacMediaError> {
    let record = VTDecompressionOutputCallbackRecord {
        decompressionOutputCallback: Some(output_callback),
        decompressionOutputRefCon: sink_ptr.cast::<c_void>(),
    };
    let attributes = nv12_attributes();
    let mut out: *mut VTDecompressionSession = ptr::null_mut();
    // SAFETY: `format` is a live format description, `attributes` is a live
    // CFDictionary, `record` points to a callback/refcon that stays valid
    // because the sink is heap-allocated inside the `Session` that owns the
    // created session, and `out` is a valid output slot.
    let status = unsafe {
        VTDecompressionSession::create(
            None,
            format,
            None,
            Some(&attributes),
            ptr::from_ref(&record),
            ptr::NonNull::from(&mut out),
        )
    };
    if status != 0 {
        return Err(MacMediaError::init(format!(
            "VTDecompressionSessionCreate failed (status {status})"
        )));
    }
    let Some(ptr) = ptr::NonNull::new(out) else {
        return Err(MacMediaError::init(
            "VTDecompressionSessionCreate returned null session",
        ));
    };
    // SAFETY: On success VideoToolbox returns a +1 retained session object.
    let session = unsafe { CFRetained::from_raw(ptr) };

    // Best-effort real-time hint; failure to set the optional property is
    // harmless and does not fail decoder creation.
    // SAFETY: `session` is live, the key is an immutable constant and
    // `kCFBooleanTrue` is a valid CFType value.
    let key: &CFString = unsafe { kVTDecompressionPropertyKey_RealTime };
    let true_value: Option<&CFBoolean> = unsafe { objc2_core_foundation::kCFBooleanTrue };
    if let Some(boolean) = true_value {
        let value: &CFType = boolean;
        let _ = unsafe { VTSessionSetProperty(&session, key, Some(value)) };
    }
    Ok(session)
}

/// Map an output CMTime back to the integer sample time passed to `decode`.
fn pts_to_sample_time(pts: CMTime, fallback: i64) -> i64 {
    let value = pts.value;
    let timescale = pts.timescale;
    let flags = pts.flags;
    if flags.contains(CMTimeFlags::Valid)
        && !flags.intersects(CMTimeFlags::ImpliedValueFlagsMask)
        && timescale > 0
    {
        if timescale == 1 {
            return value;
        }
        let denominator = i128::from(timescale);
        let numerator = i128::from(value);
        let rounded = if numerator >= 0 {
            (numerator + denominator / 2) / denominator
        } else {
            (numerator - denominator / 2) / denominator
        };
        if let Ok(converted) = i64::try_from(rounded) {
            return converted;
        }
    }
    fallback
}

#[allow(unsafe_code)]
fn extract_nv12(pixel_buffer: &CVPixelBuffer) -> Option<(u32, u32, Vec<u8>)> {
    let format = CVPixelBufferGetPixelFormatType(pixel_buffer);
    let width_usize = CVPixelBufferGetWidth(pixel_buffer);
    let height_usize = CVPixelBufferGetHeight(pixel_buffer);
    let width = u32::try_from(width_usize).ok()?;
    let height = u32::try_from(height_usize).ok()?;
    let out_len = nv12_len(width, height)?;
    // SAFETY: `pixel_buffer` is a valid CVImageBuffer delivered by
    // VideoToolbox; locking read-only ensures its base addresses remain valid
    // until the matching unlock below.
    let lock =
        unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly) };
    if lock != kCVReturnSuccess {
        return None;
    }
    let result = extract_locked(pixel_buffer, format, width, height, out_len);
    // SAFETY: Matches the successful read-only lock above.
    let _ =
        unsafe { CVPixelBufferUnlockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly) };
    result
}

fn is_biplanar_nv12(format: u32) -> bool {
    format == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        || format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
}

/// Copy a locked pixel buffer into canonical NV12. Returns `None` for
/// unsupported formats or malformed plane layouts.
#[allow(unsafe_code)]
fn extract_locked(
    pixel_buffer: &CVPixelBuffer,
    format: u32,
    width: u32,
    height: u32,
    out_len: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    let width_usize = usize::try_from(width).ok()?;
    let height_usize = usize::try_from(height).ok()?;
    if is_biplanar_nv12(format) {
        if CVPixelBufferGetPlaneCount(pixel_buffer) < 2 {
            return None;
        }
        let plane0_w = CVPixelBufferGetWidthOfPlane(pixel_buffer, 0);
        let plane0_h = CVPixelBufferGetHeightOfPlane(pixel_buffer, 0);
        let plane1_w = CVPixelBufferGetWidthOfPlane(pixel_buffer, 1);
        let plane1_h = CVPixelBufferGetHeightOfPlane(pixel_buffer, 1);
        let chroma_w = width_usize / 2;
        let chroma_h = height_usize / 2;
        if plane0_w < width_usize
            || plane0_h < height_usize
            || plane1_w < chroma_w
            || plane1_h < chroma_h
        {
            return None;
        }
        let y_stride = CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 0);
        let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 1);
        let uv_row_bytes = width_usize; // chroma_w pairs of U/V bytes
        if y_stride < width_usize
            || uv_stride < uv_row_bytes
            || y_stride > MAX_ROW_BYTES
            || uv_stride > MAX_ROW_BYTES
        {
            return None;
        }
        y_stride.checked_mul(height_usize)?;
        uv_stride.checked_mul(chroma_h)?;
        let y_base = CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 0).cast::<u8>();
        let uv_base = CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 1).cast::<u8>();
        if y_base.is_null() || uv_base.is_null() {
            return None;
        }
        let mut out = vec![0u8; out_len];
        let y_len = width_usize.checked_mul(height_usize)?;
        let (y_out, uv_out) = out.split_at_mut(y_len);
        for row in 0..height_usize {
            let src_offset = row.checked_mul(y_stride)?;
            let dst_offset = row.checked_mul(width_usize)?;
            let dst = y_out.get_mut(dst_offset..dst_offset.checked_add(width_usize)?)?;
            // SAFETY: `y_base` points to a locked plane with at least
            // `y_stride * plane0_h` bytes, and `plane0_h >= height_usize`.
            // The source range lies within the row and destination is checked.
            unsafe {
                ptr::copy_nonoverlapping(y_base.add(src_offset), dst.as_mut_ptr(), width_usize);
            }
        }
        for row in 0..chroma_h {
            let src_offset = row.checked_mul(uv_stride)?;
            let dst_offset = row.checked_mul(uv_row_bytes)?;
            let dst = uv_out.get_mut(dst_offset..dst_offset.checked_add(uv_row_bytes)?)?;
            // SAFETY: `uv_base` points to a locked plane with at least
            // `uv_stride * plane1_h` bytes and `plane1_h >= chroma_h`; the
            // destination range is checked against the UV output slice.
            unsafe {
                ptr::copy_nonoverlapping(uv_base.add(src_offset), dst.as_mut_ptr(), uv_row_bytes);
            }
        }
        return Some((width, height, out));
    }
    if format == kCVPixelFormatType_32BGRA {
        let base = CVPixelBufferGetBaseAddress(pixel_buffer).cast::<u8>();
        if base.is_null() {
            return None;
        }
        let stride = CVPixelBufferGetBytesPerRow(pixel_buffer);
        let row_bytes = width_usize.checked_mul(4)?;
        if stride < row_bytes || stride > MAX_ROW_BYTES || height_usize == 0 {
            return None;
        }
        let last_row = height_usize.checked_sub(1)?;
        let required = stride.checked_mul(last_row)?.checked_add(row_bytes)?;
        if required > MAX_FRAME_BYTES.saturating_mul(2) {
            return None;
        }
        // SAFETY: The locked BGRA pixel buffer guarantees at least
        // `stride * height` readable bytes; `required` covers the last row's
        // visible pixels within that allocation.
        let source = unsafe { std::slice::from_raw_parts(base, required) };
        let nv12 = bgra_to_nv12(source, width, height, stride)?;
        return Some((width, height, nv12));
    }
    None
}

#[allow(unsafe_code)]
fn output_callback_inner(
    refcon: *mut c_void,
    status: i32,
    info_flags: VTDecodeInfoFlags,
    image_buffer: *mut CVPixelBuffer,
    pts: CMTime,
) {
    if refcon.is_null() {
        return;
    }
    // SAFETY: `refcon` is the `*mut Sink` installed when the session was
    // created; the sink lives in the owning `Session` for the session's
    // lifetime. Callbacks are synchronous with respect to decode/flush calls.
    let sink = unsafe { &mut *refcon.cast::<Sink>() };
    if status != 0 {
        sink.error = Some(format!(
            "VideoToolbox output callback error (status {status})"
        ));
        return;
    }
    if image_buffer.is_null() || info_flags.contains(VTDecodeInfoFlags::FrameDropped) {
        return;
    }
    let timestamp = pts_to_sample_time(pts, sink.fallback_ts);
    // SAFETY: `image_buffer` is a non-null CVImageBuffer pointer delivered by
    // VideoToolbox for the duration of the callback. The pixel buffer is only
    // read (locked read-only) while it remains valid.
    let Some((width, height, data)) = extract_nv12(unsafe { &*image_buffer }) else {
        // Malformed or unsupported output pixel buffer: skip it rather than
        // panicking or returning a bogus frame.
        return;
    };
    sink.frames.push(DecodedFrame {
        timestamp,
        width,
        height,
        data,
    });
}

#[allow(unsafe_code)]
unsafe extern "C-unwind" fn output_callback(
    refcon: *mut c_void,
    _source_frame_refcon: *mut c_void,
    status: i32,
    info_flags: VTDecodeInfoFlags,
    image_buffer: *mut CVPixelBuffer,
    pts: CMTime,
    _duration: CMTime,
) {
    // Never allow a panic to unwind across the C callback boundary.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        output_callback_inner(refcon, status, info_flags, image_buffer, pts);
    }));
}

/// Probe VideoToolbox decoder availability for `codec`.
pub fn probe(codec: VideoCodec) -> Result<ProbeReport, MacMediaError> {
    Ok(ProbeReport {
        decoder_name: codec_name(codec).to_owned(),
        hardware_available: hardware_decode_supported(codec),
        gpu_name: None,
    })
}
