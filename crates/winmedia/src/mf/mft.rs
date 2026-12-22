//! One configured Media Foundation decoder MFT plus its Direct3D state.
//!
//! [`MftInstance`] is created for a specific codec, negotiated frame size, and
//! parameter-set sequence header. It owns the transform, input/output media
//! types, optional D3D11 device manager, and staging texture, and tears them
//! down in a deterministic order.

use std::{
    mem::ManuallyDrop,
    ptr,
};

use windows::{
    core::Interface,
    Win32::{
        Graphics::Direct3D11::ID3D11Texture2D,
        Media::MediaFoundation::*,
    },
};

use super::{
    com::{
        activate_decoder,
        is_d3d11_aware,
        raw_iunknown,
        ActivateGuard,
        ActivatedDecoder,
        MfRuntime,
    },
    d3d::{
        copy_nv12_region,
        validate_region,
        D3dState,
    },
};
use crate::{
    DecodedFrame,
    VideoCodec,
    WinMediaError,
};

/// Default 30 fps sample duration in 100 ns units (decoder MFTs pass sample
/// timestamps through unchanged; duration only needs to be plausible).
const DEFAULT_SAMPLE_DURATION_100NS: i64 = 333_333;
/// `MFT_OUTPUT_STREAM_PROVIDES_SAMPLES` flag value.
const OUTPUT_STREAM_PROVIDES_SAMPLES: u32 = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0.unsigned_abs();
/// `MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE` (0x300: no sample produced). The
/// `MFT_OUTPUT_DATA_BUFFER_*` constants are discrete enumeration values rather
/// than bit flags, except `MFT_OUTPUT_DATA_BUFFER_INCOMPLETE` (0x0100_0000).
const OUTPUT_DATA_BUFFER_NO_SAMPLE: u32 = MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0.unsigned_abs();
/// `MFT_OUTPUT_DATA_BUFFER_STREAM_END` (0x200: end of stream reached).
const OUTPUT_DATA_BUFFER_STREAM_END: u32 = MFT_OUTPUT_DATA_BUFFER_STREAM_END.0.unsigned_abs();
/// `MFT_OUTPUT_DATA_BUFFER_INCOMPLETE` bit flag (output not fully filled).
const OUTPUT_DATA_BUFFER_INCOMPLETE: u32 = MFT_OUTPUT_DATA_BUFFER_INCOMPLETE.0.unsigned_abs();
/// Largest coded-vs-visible difference treated as codec alignment padding when
/// the output type carries no display aperture.
const MAX_ALIGNMENT_PADDING: u32 = 64;
/// Upper bound on frames produced by one drain/conversion call, guarding
/// against a misbehaving MFT that never returns `MF_E_TRANSFORM_NEED_MORE_INPUT`.
const MAX_FRAMES_PER_DRAIN: u32 = 2048;
/// Upper bound on retries when the MFT rejects input with `MF_E_NOTACCEPTING`
/// while buffered output is drained.
const MAX_INPUT_RETRIES: u32 = 16;

/// Visible picture rectangle inside the coded surface, derived from the output
/// media type's display aperture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Aperture {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// A configured decoder transform. Not `Send` on its own; [`super::MfVideoDecoder`]
/// owns it and upholds the threading contract.
pub(crate) struct MftInstance {
    // Field order matters: transform is released before the activation guard,
    // which is released before the D3D device and the MF runtime reference.
    tf: IMFTransform,
    _activate: ActivateGuard,
    d3d: Option<D3dState>,
    codec: VideoCodec,
    provides_samples: bool,
    output_buffer_size: usize,
    configured_width: u32,
    configured_height: u32,
    expected_visible: Option<(u32, u32)>,
    crop_x: u32,
    crop_y: u32,
    visible_width: u32,
    visible_height: u32,
    out_width: u32,
    out_height: u32,
    out_stride: u32,
    seq_header: Vec<u8>,
    decoder_name: String,
    last_input_time: i64,
    _runtime: MfRuntime,
}

impl Drop for MftInstance {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: best-effort streaming teardown on the live transform before
        // fields are released in declaration order.
        unsafe {
            let _ = self.tf.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if self.d3d.is_some() {
                let _ = self.tf.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            }
        }
    }
}

impl MftInstance {
    /// Activate and configure a decoder MFT. Caller must have COM initialized
    /// on the current thread (via `ComGuard`).
    #[allow(unsafe_code)]
    pub(crate) fn create(
        codec: VideoCodec,
        hardware: bool,
        visible_width: u32,
        visible_height: u32,
        expected_visible: Option<(u32, u32)>,
        seq_header: Vec<u8>,
    ) -> Result<Self, WinMediaError> {
        if visible_width == 0
            || visible_height == 0
            || !visible_width.is_multiple_of(2)
            || !visible_height.is_multiple_of(2)
        {
            return Err(WinMediaError::init(format!(
                "NV12 decoder dimensions {visible_width}x{visible_height} must be non-zero and even"
            )));
        }
        let runtime = MfRuntime::acquire()?;
        let d3d = if hardware {
            Some(D3dState::create()?)
        } else {
            None
        };
        // Keep the ActivatedDecoder struct intact until the instance is built:
        // its field order releases the transform before the activation guard on
        // every early-error path.
        let activated = activate_decoder(codec, hardware)?;

        // Low-latency mode makes the H.264 decoder MFT emit each frame on the
        // next ProcessOutput instead of buffering up to 16 frames, and trims
        // the hardware HEVC path to zero frame delay. The software HEVC MFT
        // stops producing frames when this attribute is set without a
        // Direct3D manager, so leave it unset for that path and rely on
        // flush/drain for teardown. Best effort: a decoder that does not
        // implement the attribute is still usable.
        if codec == VideoCodec::H264 || d3d.is_some() {
            // SAFETY: attribute store access on a live transform.
            if let Ok(attrs) = unsafe { activated.transform.GetAttributes() } {
                // SAFETY: SetUINT32 on a live attribute store.
                let _ = unsafe { attrs.SetUINT32(&MF_LOW_LATENCY, 1) };
            }
        }

        if let Some(d3d) = &d3d {
            if !is_d3d11_aware(&activated.transform) {
                return Err(WinMediaError::init(
                    "decoder MFT is not Direct3D 11 aware (hardware decoding unavailable)",
                ));
            }
            // SAFETY: passes the live IMFDXGIDeviceManager as the IUnknown*
            // message parameter documented for MFT_MESSAGE_SET_D3D_MANAGER;
            // this must happen before the media types are set.
            unsafe {
                activated
                    .transform
                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, raw_iunknown(&d3d.manager))
            }
            .map_err(|e| WinMediaError::init(format!("MFT_MESSAGE_SET_D3D_MANAGER failed: {e}")))?;
        }

        let output_type = match configure_media_types(
            &activated.transform,
            codec,
            visible_width,
            visible_height,
            &seq_header,
        ) {
            Ok(output_type) => output_type,
            Err(err) => {
                if d3d.is_some() {
                    // SAFETY: clears the device manager before the transform
                    // is released on the error path.
                    let _ = unsafe {
                        activated
                            .transform
                            .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0)
                    };
                }
                return Err(err);
            }
        };

        let ActivatedDecoder {
            transform: tf,
            activate,
            name: decoder_name,
        } = activated;
        let mut instance = Self {
            tf,
            _activate: activate,
            d3d,
            codec,
            provides_samples: false,
            output_buffer_size: 0,
            configured_width: visible_width,
            configured_height: visible_height,
            expected_visible,
            crop_x: 0,
            crop_y: 0,
            visible_width,
            visible_height,
            out_width: visible_width,
            out_height: visible_height,
            out_stride: visible_width,
            seq_header,
            decoder_name,
            last_input_time: 0,
            _runtime: runtime,
        };
        instance.apply_output_type(&output_type)?;

        // SAFETY: streaming notifications on a live, fully configured MFT.
        unsafe {
            instance
                .tf
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
        }
        .map_err(|e| WinMediaError::init(format!("NOTIFY_BEGIN_STREAMING failed: {e}")))?;
        // SAFETY: same as above.
        unsafe {
            instance
                .tf
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
        }
        .map_err(|e| WinMediaError::init(format!("NOTIFY_START_OF_STREAM failed: {e}")))?;
        Ok(instance)
    }

    pub(crate) fn decoder_name(&self) -> &str {
        &self.decoder_name
    }

    pub(crate) fn gpu_name(&self) -> Option<&str> {
        self.d3d
            .as_ref()
            .map(|d3d| d3d.adapter_name.as_str())
            .filter(|name| !name.is_empty())
    }

    pub(crate) fn seq_header(&self) -> &[u8] {
        &self.seq_header
    }

    /// Feed one Annex B access unit and drain every frame the MFT produces in
    /// response.
    #[allow(unsafe_code)]
    pub(crate) fn decode(
        &mut self,
        annex_b: &[u8],
        sample_time: i64,
        clean_point: bool,
    ) -> Result<Vec<DecodedFrame>, WinMediaError> {
        self.last_input_time = sample_time;
        let sample = make_input_sample(annex_b, sample_time, clean_point)?;
        let mut frames = Vec::new();
        let mut retries = 0u32;
        loop {
            // SAFETY: passes a live input sample to the configured MFT.
            match unsafe { self.tf.ProcessInput(0, &sample, 0) } {
                Ok(()) => break,
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    retries += 1;
                    if retries > MAX_INPUT_RETRIES {
                        return Err(WinMediaError::decode(
                            "decoder MFT kept rejecting input (MF_E_NOTACCEPTING)",
                        ));
                    }
                    self.drain(&mut frames)?;
                }
                Err(e) => {
                    return Err(WinMediaError::decode(format!("ProcessInput failed: {e}")));
                }
            }
        }
        self.drain(&mut frames)?;
        Ok(frames)
    }

    /// Drain buffered frames at end of stream.
    #[allow(unsafe_code)]
    pub(crate) fn flush(&mut self) -> Result<Vec<DecodedFrame>, WinMediaError> {
        // SAFETY: requests the configured MFT to emit all buffered frames.
        unsafe { self.tf.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }
            .map_err(|e| WinMediaError::decode(format!("MFT_MESSAGE_COMMAND_DRAIN failed: {e}")))?;
        let mut frames = Vec::new();
        self.drain(&mut frames)?;
        Ok(frames)
    }

    /// Pull all currently available output frames.
    #[allow(unsafe_code)]
    fn drain(&mut self, frames: &mut Vec<DecodedFrame>) -> Result<(), WinMediaError> {
        let mut produced = 0u32;
        loop {
            produced += 1;
            if produced > MAX_FRAMES_PER_DRAIN {
                return Err(WinMediaError::decode(
                    "decoder MFT produced too many frames in one drain",
                ));
            }
            let mut output = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(None),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            };
            if !self.provides_samples {
                let sample = self.allocate_output_sample()?;
                output.pSample = ManuallyDrop::new(Some(sample));
            }
            let mut process_status = 0u32;
            // SAFETY: ProcessOutput writes into the single output buffer slot;
            // any sample/event interfaces it returns are owned by us and taken
            // below. When the MFT provides samples, pSample starts as null.
            let result = unsafe {
                self.tf.ProcessOutput(
                    0,
                    std::slice::from_mut(&mut output),
                    &raw mut process_status,
                )
            };
            let data_status = output.dwStatus & !OUTPUT_DATA_BUFFER_INCOMPLETE;
            // SAFETY: take ownership of interface pointers written by the MFT
            // so they are released exactly once.
            let sample = unsafe { ManuallyDrop::take(&mut output.pSample) };
            let events = unsafe { ManuallyDrop::take(&mut output.pEvents) };
            drop(events);
            match result {
                Ok(()) => {
                    // `MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE` (0x300) overlaps
                    // the stream-end value numerically but is checked first:
                    // it means no sample was written even when the client
                    // supplied an output buffer.
                    if data_status == OUTPUT_DATA_BUFFER_NO_SAMPLE {
                        break;
                    }
                    let Some(sample) = sample else {
                        // An MFT reporting success without a sample has
                        // nothing more to give for now.
                        break;
                    };
                    let frame = self.read_output_sample(&sample)?;
                    if self.codec == VideoCodec::Hevc
                        && self.d3d.is_some()
                        && hardware_nv12_is_blank(&frame.data, frame.width, frame.height)
                    {
                        return Err(WinMediaError::decode(format!(
                            "hardware-decoded NV12 frame {}x{} is mostly zero (corrupt decoder output)",
                            frame.width, frame.height
                        )));
                    }
                    frames.push(frame);
                    if data_status == OUTPUT_DATA_BUFFER_STREAM_END {
                        break;
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.renegotiate_output_type()?;
                }
                Err(e) => {
                    return Err(WinMediaError::decode(format!("ProcessOutput failed: {e}")));
                }
            }
        }
        Ok(())
    }

    /// Allocate a system-memory output sample for non-D3D / software MFTs.
    #[allow(unsafe_code)]
    fn allocate_output_sample(&self) -> Result<IMFSample, WinMediaError> {
        let len = u32::try_from(self.output_buffer_size)
            .map_err(|_| WinMediaError::decode("output buffer size exceeds u32::MAX"))?;
        // SAFETY: creates a plain sample and a system-memory buffer.
        let sample = unsafe { MFCreateSample() }
            .map_err(|e| WinMediaError::decode(format!("MFCreateSample failed: {e}")))?;
        // SAFETY: same as above.
        let buffer = unsafe { MFCreateMemoryBuffer(len) }
            .map_err(|e| WinMediaError::decode(format!("MFCreateMemoryBuffer failed: {e}")))?;
        // SAFETY: attaches the buffer to the sample.
        unsafe { sample.AddBuffer(&buffer) }
            .map_err(|e| WinMediaError::decode(format!("IMFSample::AddBuffer failed: {e}")))?;
        Ok(sample)
    }

    /// Re-select the NV12 output type after `MF_E_TRANSFORM_STREAM_CHANGE`.
    #[allow(unsafe_code)]
    fn renegotiate_output_type(&mut self) -> Result<(), WinMediaError> {
        let output_type = select_nv12_output_type(&self.tf).ok_or_else(|| {
            WinMediaError::decode("decoder MFT offered no NV12 output type after stream change")
        })?;
        // SAFETY: renegotiates the output type on a live MFT as required by
        // the stream-change protocol.
        unsafe { self.tf.SetOutputType(0, &output_type, 0) }.map_err(|e| {
            WinMediaError::decode(format!("SetOutputType after stream change failed: {e}"))
        })?;
        self.apply_output_type(&output_type)?;
        // The negotiated dimensions only describe the initial stream; later
        // stream changes must rely on their own aperture or coded size.
        self.expected_visible = None;
        Ok(())
    }

    /// Read actual coded dimensions, visible aperture, stride, and buffer
    /// requirements from the selected output media type.
    #[allow(unsafe_code)]
    fn apply_output_type(&mut self, output_type: &IMFMediaType) -> Result<(), WinMediaError> {
        // SAFETY: attribute reads on a live media type.
        let frame_size = unsafe { output_type.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
        let coded_w = u32::try_from(frame_size >> 32).unwrap_or(0);
        let coded_h = u32::try_from(frame_size & 0xffff_ffff).unwrap_or(0);
        let (coded_w, coded_h) = if coded_w > 0 && coded_h > 0 {
            (coded_w, coded_h)
        } else {
            (self.configured_width, self.configured_height)
        };
        let aperture = read_aperture(output_type, &MF_MT_MINIMUM_DISPLAY_APERTURE)
            .or_else(|| read_aperture(output_type, &MF_MT_GEOMETRIC_APERTURE));
        let (expected_w, expected_h) = self.expected_visible.unwrap_or((0, 0));
        let region = choose_visible_region(coded_w, coded_h, expected_w, expected_h, aperture)?;
        self.crop_x = region.x;
        self.crop_y = region.y;
        self.visible_width = region.width;
        self.visible_height = region.height;
        self.out_width = coded_w;
        self.out_height = coded_h;

        // SAFETY: attribute read on a live media type.
        let stride_value = unsafe { output_type.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.ok();
        self.out_stride = parse_stride(stride_value, coded_w)?;
        if !coded_h.is_multiple_of(2) {
            return Err(WinMediaError::decode(format!(
                "decoded NV12 surface height {coded_h} must be even"
            )));
        }

        // SAFETY: queries output stream requirements on the live MFT.
        let stream_info = unsafe { self.tf.GetOutputStreamInfo(0) }
            .map_err(|e| WinMediaError::decode(format!("GetOutputStreamInfo failed: {e}")))?;
        self.provides_samples = stream_info.dwFlags & OUTPUT_STREAM_PROVIDES_SAMPLES != 0;
        let aligned_size = (self.out_stride as usize)
            .checked_mul(coded_h as usize)
            .and_then(|luma| luma.checked_mul(3).map(|total| total / 2))
            .ok_or_else(|| WinMediaError::decode("output frame size overflow"))?;
        self.output_buffer_size = (stream_info.cbSize as usize).max(aligned_size);
        Ok(())
    }

    /// Convert an `IMFSample` produced by ProcessOutput into canonical NV12.
    #[allow(unsafe_code)]
    fn read_output_sample(&mut self, sample: &IMFSample) -> Result<DecodedFrame, WinMediaError> {
        // SAFETY: sample is a live IMFSample returned by ProcessOutput. If the
        // MFT failed to set a timestamp, fall back to the latest input time so
        // metadata mapping stays monotonic.
        let timestamp = unsafe { sample.GetSampleTime() }.unwrap_or(self.last_input_time);
        let buffer_count = unsafe { sample.GetBufferCount() }.unwrap_or(1);
        // SAFETY: obtains one contiguous media buffer for the sample. Samples
        // with split buffers are merged through ConvertToContiguousBuffer.
        let buffer = if buffer_count == 1 {
            match unsafe { sample.GetBufferByIndex(0) } {
                Ok(buffer) => buffer,
                Err(_) => unsafe { sample.ConvertToContiguousBuffer() }.map_err(|e| {
                    WinMediaError::decode(format!("IMFSample buffer unavailable: {e}"))
                })?,
            }
        } else {
            // SAFETY: merges multiple buffers into one contiguous buffer.
            unsafe { sample.ConvertToContiguousBuffer() }
                .map_err(|e| WinMediaError::decode(format!("IMFSample buffer unavailable: {e}")))?
        };

        let (crop_x, crop_y) = (self.crop_x, self.crop_y);
        let (visible_width, visible_height) = (self.visible_width, self.visible_height);
        if let Some(d3d) = self.d3d.as_mut() {
            if let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() {
                let mut raw: *mut std::ffi::c_void = ptr::null_mut();
                // SAFETY: asks the DXGI buffer for its underlying resource with
                // the IID of ID3D11Texture2D; the returned pointer is owned.
                unsafe { dxgi.GetResource(&ID3D11Texture2D::IID, &raw mut raw) }.map_err(|e| {
                    WinMediaError::decode(format!("IMFDXGIBuffer::GetResource failed: {e}"))
                })?;
                // SAFETY: `raw` is a valid ID3D11Texture2D pointer returned by
                // GetResource (ownership transferred).
                let texture: ID3D11Texture2D = unsafe { windows::core::Type::from_abi(raw) }
                    .map_err(|e| {
                        WinMediaError::decode(format!("invalid DXGI texture interface: {e}"))
                    })?;
                // SAFETY: reads the subresource index of the DXGI buffer.
                let subresource = unsafe { dxgi.GetSubresourceIndex() }.map_err(|e| {
                    WinMediaError::decode(format!("IMFDXGIBuffer::GetSubresourceIndex failed: {e}"))
                })?;
                let data = d3d.read_dxgi_nv12(
                    &texture,
                    subresource,
                    crop_x,
                    crop_y,
                    visible_width,
                    visible_height,
                )?;
                return Ok(DecodedFrame {
                    timestamp,
                    width: visible_width,
                    height: visible_height,
                    data,
                });
            }
        }

        let data = self.read_sysmem_buffer(&buffer)?;
        Ok(DecodedFrame {
            timestamp,
            width: visible_width,
            height: visible_height,
            data,
        })
    }

    /// Read tightly packed NV12 out of a system-memory `IMFMediaBuffer`,
    /// preferring the true 2D-buffer pitch (`IMF2DBuffer2`/`IMF2DBuffer`) and
    /// falling back to `IMFMediaBuffer::Lock` with the output type's stride.
    #[allow(unsafe_code)]
    fn read_sysmem_buffer(&self, buffer: &IMFMediaBuffer) -> Result<Vec<u8>, WinMediaError> {
        let params = CopyParams {
            surface_rows: self.out_height as usize,
            crop_x: self.crop_x as usize,
            crop_y: self.crop_y as usize,
            visible_width: self.visible_width as usize,
            visible_height: self.visible_height as usize,
        };
        if let Some(result) = read_via_buffer2d2(buffer, &params) {
            return result;
        }
        if let Some(result) = read_via_buffer2d(buffer, &params) {
            return result;
        }
        // Generic fallback: contiguous memory with the output type's stride.
        let mut ptr: *mut u8 = ptr::null_mut();
        let mut current_len = 0u32;
        // SAFETY: Lock returns a pointer valid until the matching Unlock.
        unsafe { buffer.Lock(&raw mut ptr, None, Some(&raw mut current_len)) }
            .map_err(|e| WinMediaError::decode(format!("IMFMediaBuffer::Lock failed: {e}")))?;
        // SAFETY: `ptr`/`current_len` describe the locked contiguous NV12
        // buffer; stride, surface rows, and region are validated inside.
        let result = unsafe {
            copy_nv12_region(
                ptr.cast_const(),
                self.out_stride as usize,
                params.surface_rows,
                params.crop_x,
                params.crop_y,
                params.visible_width,
                params.visible_height,
                Some(current_len as usize),
            )
        };
        // SAFETY: balances the successful Lock above.
        let _ = unsafe { buffer.Unlock() };
        result
    }
}

/// Try `IMF2DBuffer2::Lock2DSize`; returns `None` when the buffer does not
/// implement the interface or locking fails.
#[allow(unsafe_code)]
fn read_via_buffer2d2(
    buffer: &IMFMediaBuffer,
    params: &CopyParams,
) -> Option<Result<Vec<u8>, WinMediaError>> {
    let buffer2d2 = buffer.cast::<IMF2DBuffer2>().ok()?;
    let base2d = buffer2d2.cast::<IMF2DBuffer>().ok()?;
    let mut scanline0: *mut u8 = ptr::null_mut();
    let mut pitch = 0i32;
    let mut buffer_start: *mut u8 = ptr::null_mut();
    let mut buffer_len = 0u32;
    // SAFETY: Lock2DSize returns pointers/length valid until the matching
    // Unlock2D on the same buffer.
    let locked = unsafe {
        buffer2d2.Lock2DSize(
            MF2DBuffer_LockFlags_Read,
            &raw mut scanline0,
            &raw mut pitch,
            &raw mut buffer_start,
            &raw mut buffer_len,
        )
    }
    .is_ok();
    if !locked {
        return None;
    }
    let result = (|| {
        if scanline0.is_null() || buffer_start.is_null() || pitch <= 0 {
            return Err(WinMediaError::decode(
                "IMF2DBuffer2::Lock2DSize returned an invalid layout",
            ));
        }
        let pitch =
            u32::try_from(pitch).map_err(|_| WinMediaError::decode("invalid 2D buffer pitch"))?;
        let start = buffer_start as usize;
        let scan = scanline0 as usize;
        let offset = scan
            .checked_sub(start)
            .ok_or_else(|| WinMediaError::decode("invalid 2D buffer scanline"))?;
        let len = (buffer_len as usize)
            .checked_sub(offset)
            .ok_or_else(|| WinMediaError::decode("invalid 2D buffer length"))?;
        // SAFETY: base pointer `scanline0` is valid for `len` bytes while
        // locked for reading; pitch/region are validated inside the helper.
        unsafe {
            copy_nv12_region(
                scanline0.cast_const(),
                pitch as usize,
                params.surface_rows,
                params.crop_x,
                params.crop_y,
                params.visible_width,
                params.visible_height,
                Some(len),
            )
        }
    })();
    // SAFETY: balances the successful Lock2DSize above.
    let _ = unsafe { base2d.Unlock2D() };
    Some(result)
}

/// Try `IMF2DBuffer::Lock2D` (no buffer length exposed); returns `None` when
/// the buffer does not implement the interface or locking fails.
#[allow(unsafe_code)]
fn read_via_buffer2d(
    buffer: &IMFMediaBuffer,
    params: &CopyParams,
) -> Option<Result<Vec<u8>, WinMediaError>> {
    let buffer2d = buffer.cast::<IMF2DBuffer>().ok()?;
    let mut scanline0: *mut u8 = ptr::null_mut();
    let mut pitch = 0i32;
    // SAFETY: Lock2D returns a pointer/pitch valid until Unlock2D.
    let locked = unsafe { buffer2d.Lock2D(&raw mut scanline0, &raw mut pitch) }.is_ok();
    if !locked {
        return None;
    }
    let result = (|| {
        if scanline0.is_null() || pitch <= 0 {
            return Err(WinMediaError::decode(
                "IMF2DBuffer::Lock2D returned an invalid layout",
            ));
        }
        let pitch =
            u32::try_from(pitch).map_err(|_| WinMediaError::decode("invalid 2D buffer pitch"))?;
        // SAFETY: `scanline0` is valid for the buffer's surface while locked;
        // geometry is validated inside the helper.
        unsafe {
            copy_nv12_region(
                scanline0.cast_const(),
                pitch as usize,
                params.surface_rows,
                params.crop_x,
                params.crop_y,
                params.visible_width,
                params.visible_height,
                None,
            )
        }
    })();
    // SAFETY: balances the successful Lock2D above.
    let _ = unsafe { buffer2d.Unlock2D() };
    Some(result)
}

/// Destination region parameters shared by all system-memory read paths.
struct CopyParams {
    surface_rows: usize,
    crop_x: usize,
    crop_y: usize,
    visible_width: usize,
    visible_height: usize,
}

/// Build and apply the compressed input type and NV12 output type for a fresh
/// transform. Returns the selected output media type.
#[allow(unsafe_code)]
fn configure_media_types(
    tf: &IMFTransform,
    codec: VideoCodec,
    width: u32,
    height: u32,
    seq_header: &[u8],
) -> Result<IMFMediaType, WinMediaError> {
    let input_type = build_input_type(codec, width, height, seq_header)?;
    // SAFETY: sets the input type on a live transform from a valid media type.
    unsafe { tf.SetInputType(0, &input_type, 0) }
        .map_err(|e| WinMediaError::init(format!("SetInputType failed: {e}")))?;
    let output_type = select_nv12_output_type(tf)
        .ok_or_else(|| WinMediaError::init("decoder MFT offered no NV12 output type"))?;
    // SAFETY: sets the chosen output type on a live transform.
    unsafe { tf.SetOutputType(0, &output_type, 0) }
        .map_err(|e| WinMediaError::init(format!("SetOutputType failed: {e}")))?;
    Ok(output_type)
}

/// Build the compressed input media type for H.264/HEVC with the sequence
/// header attached.
#[allow(unsafe_code)]
fn build_input_type(
    codec: VideoCodec,
    width: u32,
    height: u32,
    seq_header: &[u8],
) -> Result<IMFMediaType, WinMediaError> {
    // SAFETY: creates an empty media type.
    let media_type = unsafe { MFCreateMediaType() }
        .map_err(|e| WinMediaError::init(format!("MFCreateMediaType failed: {e}")))?;
    let subtype = match codec {
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::Hevc => MFVideoFormat_HEVC,
    };
    let interlace = MFVideoInterlace_Progressive.0.unsigned_abs();
    // SAFETY: all calls set attributes on a live media type we own.
    unsafe {
        media_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .and_then(|()| media_type.SetGUID(&MF_MT_SUBTYPE, &raw const subtype))
            .and_then(|()| {
                media_type.SetUINT64(
                    &MF_MT_FRAME_SIZE,
                    (u64::from(width) << 32) | u64::from(height),
                )
            })
            .and_then(|()| media_type.SetUINT64(&MF_MT_FRAME_RATE, (30u64 << 32) | 1))
            .and_then(|()| media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1))
            .and_then(|()| media_type.SetUINT32(&MF_MT_INTERLACE_MODE, interlace))
            .and_then(|()| media_type.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, seq_header))
    }
    .map_err(|e| WinMediaError::init(format!("building input media type failed: {e}")))?;
    Ok(media_type)
}

/// Enumerate the MFT's output types and return the first NV12 media type.
#[allow(unsafe_code)]
fn select_nv12_output_type(tf: &IMFTransform) -> Option<IMFMediaType> {
    for index in 0..32u32 {
        // SAFETY: enumerating available output types on a live transform.
        let Ok(media_type) = (unsafe { tf.GetOutputAvailableType(0, index) }) else {
            break;
        };
        // SAFETY: attribute read on a live media type.
        if let Ok(subtype) = unsafe { media_type.GetGUID(&MF_MT_SUBTYPE) } {
            if subtype == MFVideoFormat_NV12 {
                return Some(media_type);
            }
        }
    }
    None
}

/// Parse an `MFVideoArea` blob (`MF_MT_MINIMUM_DISPLAY_APERTURE` /
/// `MF_MT_GEOMETRIC_APERTURE`): two `MFOffset` values (2-byte fraction +
/// 2-byte signed integer) followed by `SIZE` (`cx: i32`, `cy: i32`).
fn parse_aperture(blob: &[u8]) -> Option<Aperture> {
    if blob.len() != 16 {
        return None;
    }
    let read_unsigned = |offset: usize| u16::from_le_bytes([blob[offset], blob[offset + 1]]);
    let read_signed = |offset: usize| i16::from_le_bytes([blob[offset], blob[offset + 1]]);
    let round_offset = |fract: u16, value: i16| -> Option<i32> {
        let rounded = i32::from(fract >= 0x8000);
        i32::from(value).checked_add(rounded)
    };
    let x = round_offset(read_unsigned(0), read_signed(2))?;
    let y = round_offset(read_unsigned(4), read_signed(6))?;
    let width = i32::from_le_bytes([blob[8], blob[9], blob[10], blob[11]]);
    let height = i32::from_le_bytes([blob[12], blob[13], blob[14], blob[15]]);
    if x < 0 || y < 0 || width <= 0 || height <= 0 {
        return None;
    }
    Some(Aperture {
        x: u32::try_from(x).ok()?,
        y: u32::try_from(y).ok()?,
        width: u32::try_from(width).ok()?,
        height: u32::try_from(height).ok()?,
    })
}

/// Read and parse an aperture attribute from the output media type.
#[allow(unsafe_code)]
fn read_aperture(output_type: &IMFMediaType, key: &windows::core::GUID) -> Option<Aperture> {
    let mut blob = [0u8; 16];
    let mut len = 0u32;
    // SAFETY: GetBlob writes at most blob.len() bytes into a stack buffer.
    let ok = unsafe { output_type.GetBlob(key, &mut blob, Some(&raw mut len)) }.is_ok();
    if !ok || len as usize != blob.len() {
        return None;
    }
    parse_aperture(&blob)
}

/// Pick the visible picture rectangle inside a coded surface.
///
/// Preference order:
/// 1. a valid display aperture (true visible region and crop origin),
/// 2. the negotiated/configured dimensions when the coded surface is at least
///    that large (crops alignment padding such as 1280x736 -> 1280x720),
/// 3. the coded surface dimensions (for a resolution change to a smaller
///    stream when the MFT does not publish an aperture).
fn choose_visible_region(
    coded_w: u32,
    coded_h: u32,
    configured_w: u32,
    configured_h: u32,
    aperture: Option<Aperture>,
) -> Result<Aperture, WinMediaError> {
    let coded = Aperture {
        x: 0,
        y: 0,
        width: coded_w,
        height: coded_h,
    };
    if let Some(ap) = aperture {
        if validate_region(coded_w, coded_h, ap.x, ap.y, ap.width, ap.height).is_ok() {
            return Ok(ap);
        }
    }
    if configured_w > 0
        && configured_h > 0
        && coded_w >= configured_w
        && coded_h >= configured_h
        && coded_w - configured_w < MAX_ALIGNMENT_PADDING
        && coded_h - configured_h < MAX_ALIGNMENT_PADDING
        && validate_region(coded_w, coded_h, 0, 0, configured_w, configured_h).is_ok()
    {
        return Ok(Aperture {
            x: 0,
            y: 0,
            width: configured_w,
            height: configured_h,
        });
    }
    if validate_region(coded_w, coded_h, 0, 0, coded_w, coded_h).is_ok() {
        return Ok(coded);
    }
    Err(WinMediaError::decode(format!(
        "decoder output {coded_w}x{coded_h} is not a valid even NV12 frame"
    )))
}

/// True when a hardware-decoded NV12 picture has more than half of both its
/// luma and chroma planes filled with zero bytes.
///
/// Hardware HEVC decoders can return success while producing a mostly blank
/// or zeroed NV12 surface when the GPU driver rejects or partially decodes a
/// valid stream (for example non-uniform HEVC tile layouts). Valid limited-
/// range output has nonzero luma/chroma offsets, and a valid full-range black
/// frame still has neutral nonzero chroma, so requiring both planes to be
/// mostly zero avoids rejecting legitimate dark frames while letting `Auto`
/// mode replay the buffered access units on the software decoder instead of
/// publishing corrupt video.
fn hardware_nv12_is_blank(data: &[u8], width: u32, height: u32) -> bool {
    let Some(y_len) = (width as usize).checked_mul(height as usize) else {
        return false;
    };
    let Some(total) = y_len.checked_add(y_len / 2) else {
        return false;
    };
    if y_len == 0 || data.len() < total {
        return false;
    }
    let mostly_zero = |plane: &[u8]| {
        let threshold = plane.len() / 2;
        let mut zeros = 0usize;
        for &byte in plane {
            if byte == 0 {
                zeros += 1;
                if zeros > threshold {
                    return true;
                }
            }
        }
        false
    };
    mostly_zero(&data[..y_len]) && mostly_zero(&data[y_len..total])
}

/// Interpret `MF_MT_DEFAULT_STRIDE` as the signed `INT32` it really is.
/// Positive strides must be at least the coded width; a missing attribute
/// falls back to the coded width.
fn parse_stride(value: Option<u32>, coded_width: u32) -> Result<u32, WinMediaError> {
    let Some(raw) = value else {
        return Ok(coded_width);
    };
    let signed = i32::from_ne_bytes(raw.to_ne_bytes());
    if signed <= 0 {
        return Err(WinMediaError::decode(format!(
            "unsupported NV12 default stride {signed} (bottom-up or empty stride)"
        )));
    }
    let stride =
        u32::try_from(signed).map_err(|_| WinMediaError::decode("invalid NV12 default stride"))?;
    if stride < coded_width {
        return Err(WinMediaError::decode(format!(
            "NV12 default stride {stride} is smaller than coded width {coded_width}"
        )));
    }
    Ok(stride)
}

/// Wrap an Annex B access unit in a timestamped input sample.
#[allow(unsafe_code)]
fn make_input_sample(
    annex_b: &[u8],
    sample_time: i64,
    clean_point: bool,
) -> Result<IMFSample, WinMediaError> {
    let len = u32::try_from(annex_b.len())
        .map_err(|_| WinMediaError::decode("access unit exceeds u32::MAX bytes"))?;
    // SAFETY: creates a plain sample and a system-memory buffer of `len` bytes.
    let sample = unsafe { MFCreateSample() }
        .map_err(|e| WinMediaError::decode(format!("MFCreateSample failed: {e}")))?;
    // SAFETY: same as above.
    let buffer = unsafe { MFCreateMemoryBuffer(len) }
        .map_err(|e| WinMediaError::decode(format!("MFCreateMemoryBuffer failed: {e}")))?;
    let mut dst: *mut u8 = ptr::null_mut();
    // SAFETY: Lock returns a writable pointer for the buffer capacity; the data
    // is copied and the buffer is immediately unlocked.
    unsafe { buffer.Lock(&raw mut dst, None, None) }
        .map_err(|e| WinMediaError::decode(format!("input Lock failed: {e}")))?;
    if len > 0 && dst.is_null() {
        // SAFETY: balances Lock before returning the error.
        let _ = unsafe { buffer.Unlock() };
        return Err(WinMediaError::decode("input buffer mapped to null"));
    }
    // SAFETY: `dst` is valid for `len` writable bytes until Unlock; source and
    // destination do not overlap.
    unsafe {
        ptr::copy_nonoverlapping(annex_b.as_ptr(), dst, annex_b.len());
    }
    // SAFETY: balances Lock above.
    unsafe { buffer.Unlock() }
        .map_err(|e| WinMediaError::decode(format!("input Unlock failed: {e}")))?;
    // SAFETY: all calls configure the live sample/buffer we own.
    unsafe {
        buffer
            .SetCurrentLength(len)
            .and_then(|()| sample.AddBuffer(&buffer))
            .and_then(|()| sample.SetSampleTime(sample_time))
            .and_then(|()| sample.SetSampleDuration(DEFAULT_SAMPLE_DURATION_100NS))
            .and_then(|()| {
                if clean_point {
                    sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)
                } else {
                    Ok(())
                }
            })
    }
    .map_err(|e| WinMediaError::decode(format!("configuring input sample failed: {e}")))?;
    Ok(sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area_blob(x: i16, y: i16, width: i32, height: i32) -> [u8; 16] {
        let mut blob = [0u8; 16];
        blob[2..4].copy_from_slice(&x.to_le_bytes());
        blob[6..8].copy_from_slice(&y.to_le_bytes());
        blob[8..12].copy_from_slice(&width.to_le_bytes());
        blob[12..16].copy_from_slice(&height.to_le_bytes());
        blob
    }

    #[test]
    fn hardware_nv12_blank_detection_accepts_dark_frames_and_rejects_corrupt_output() {
        // Corrupt output: both planes overwhelmingly zero.
        let mut frame = vec![0u8; 8 * 4 * 3 / 2];
        assert!(hardware_nv12_is_blank(&frame, 8, 4));

        // A tiny decoded patch still leaves both planes mostly zero.
        frame[0] = 200;
        frame[8 * 4] = 100;
        assert!(hardware_nv12_is_blank(&frame, 8, 4));

        // Limited-range black: Y=16, neutral chroma=128.
        frame[..8 * 4].fill(16);
        frame[8 * 4..].fill(128);
        assert!(!hardware_nv12_is_blank(&frame, 8, 4));

        // Full-range black: zero luma but neutral nonzero chroma.
        frame[..8 * 4].fill(0);
        frame[8 * 4..].fill(128);
        assert!(!hardware_nv12_is_blank(&frame, 8, 4));

        // Malformed short buffers are never classified as corrupt output.
        assert!(!hardware_nv12_is_blank(&[0; 3], 8, 4));
        assert!(!hardware_nv12_is_blank(&[], 0, 0));
    }

    #[test]
    fn parse_aperture_reads_offsets_and_area() {
        // 1280x720 display area at origin (matches real 1280x736 aligned surface).
        let blob = area_blob(0, 0, 1280, 720);
        assert_eq!(
            parse_aperture(&blob),
            Some(Aperture {
                x: 0,
                y: 0,
                width: 1280,
                height: 720
            })
        );
        // Non-zero integer offsets.
        let blob = area_blob(4, 2, 160, 90);
        assert_eq!(
            parse_aperture(&blob),
            Some(Aperture {
                x: 4,
                y: 2,
                width: 160,
                height: 90
            })
        );
        // Fractional half-pixel offset rounds up; tiny fraction rounds down.
        let mut half = area_blob(0, 0, 64, 64);
        half[0..2].copy_from_slice(&0x8000u16.to_le_bytes());
        assert_eq!(parse_aperture(&half).unwrap().x, 1);
        let mut third = area_blob(0, 0, 64, 64);
        third[0..2].copy_from_slice(&0x5555u16.to_le_bytes());
        assert_eq!(parse_aperture(&third).unwrap().x, 0);
        // Invalid blobs are ignored.
        assert!(parse_aperture(&blob[..12]).is_none());
        assert!(parse_aperture(&area_blob(0, 0, 0, 64)).is_none());
        assert!(parse_aperture(&area_blob(-2, 0, 64, 64)).is_none());
    }

    #[test]
    fn choose_visible_region_prefers_aperture_then_crops_padding_then_coded() {
        // Aperture wins even when the coded surface is larger (1280x736 -> 1280x720).
        let region = choose_visible_region(
            1280,
            736,
            1280,
            720,
            Some(Aperture {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            }),
        )
        .unwrap();
        assert_eq!((region.width, region.height), (1280, 720));

        // Without an aperture, alignment padding is cropped to configured dims.
        let region = choose_visible_region(1280, 736, 1280, 720, None).unwrap();
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (0, 0, 1280, 720)
        );

        // Resolution drop without an aperture: fall back to coded dimensions.
        let region = choose_visible_region(640, 480, 1280, 720, None).unwrap();
        assert_eq!((region.width, region.height), (640, 480));

        // Upward resolution change without an aperture must not be cropped to
        // the stale configured dimensions.
        let region = choose_visible_region(1920, 1088, 1280, 720, None).unwrap();
        assert_eq!((region.width, region.height), (1920, 1088));
        let region = choose_visible_region(1920, 800, 1280, 720, None).unwrap();
        assert_eq!((region.width, region.height), (1920, 800));

        // A smaller stream with an aperture reports the aperture (160x90 inside
        // a 16-aligned 160x96 coded surface).
        let region = choose_visible_region(
            160,
            96,
            1280,
            720,
            Some(Aperture {
                x: 0,
                y: 0,
                width: 160,
                height: 90,
            }),
        )
        .unwrap();
        assert_eq!((region.width, region.height), (160, 90));
        // An invalid aperture (odd width) is ignored and falls back to coded.
        let region = choose_visible_region(
            160,
            96,
            1280,
            720,
            Some(Aperture {
                x: 0,
                y: 0,
                width: 161,
                height: 90,
            }),
        )
        .unwrap();
        assert_eq!((region.width, region.height), (160, 96));
        // Odd coded dimensions are rejected.
        assert!(choose_visible_region(161, 96, 1280, 720, None).is_err());
    }

    #[test]
    fn parse_stride_handles_signed_values() {
        assert_eq!(parse_stride(None, 1280).unwrap(), 1280);
        assert_eq!(parse_stride(Some(1280), 1280).unwrap(), 1280);
        assert_eq!(parse_stride(Some(1344), 1280).unwrap(), 1344);
        // Negative INT32 (bottom-up) stored in UINT32 is rejected.
        let negative = u32::from_ne_bytes((-1280i32).to_ne_bytes());
        assert!(parse_stride(Some(negative), 1280).is_err());
        // Zero or too-small stride is rejected.
        assert!(parse_stride(Some(0), 1280).is_err());
        assert!(parse_stride(Some(1024), 1280).is_err());
    }
}
