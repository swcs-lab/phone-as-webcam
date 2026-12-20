//! Direct3D 11 device, DXGI device manager, and NV12 GPU readback.
//!
//! The decoder MFT receives our `IMFDXGIDeviceManager` and decodes into NV12
//! textures bound as decoder output views. To hand canonical NV12 to the host
//! we copy the decoded slice into a staging texture on the same device,
//! `Map` it for reading, and pack the visible rows tightly. Direct device and
//! context operations are bracketed with `IMFDXGIDeviceManager::LockDevice` /
//! `UnlockDevice` so they never interleave with the MFT's own device use.

use std::{
    ffi::c_void,
    ptr,
};

use windows::{
    core::Interface,
    Win32::{
        Foundation::{
            HANDLE,
            HMODULE,
        },
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_HARDWARE,
                D3D_FEATURE_LEVEL,
            },
            Direct3D10::ID3D10Multithread,
            Direct3D11::*,
            Dxgi::{
                Common::{
                    DXGI_FORMAT,
                    DXGI_FORMAT_NV12,
                },
                IDXGIDevice,
            },
        },
        Media::MediaFoundation::{
            IMFDXGIDeviceManager,
            MFCreateDXGIDeviceManager,
        },
    },
};

use crate::WinMediaError;

/// Live Direct3D 11 device and device manager shared with the decoder MFT.
///
/// Field order makes teardown explicit: the staging texture and context are
/// released before the device manager and device; the device handle is closed
/// in `Drop` before any field is released.
pub(crate) struct D3dState {
    staging: Option<StagingTexture>,
    pub(crate) context: ID3D11DeviceContext,
    pub(crate) manager: IMFDXGIDeviceManager,
    _device: ID3D11Device,
    device_handle: HANDLE,
    pub(crate) adapter_name: String,
}

impl Drop for D3dState {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: balances OpenDeviceHandle from D3dState::create while the
        // manager is still alive (Drop::drop runs before field drops).
        let _ = unsafe { self.manager.CloseDeviceHandle(self.device_handle) };
    }
}

struct StagingTexture {
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    sample_count: u32,
    texture: ID3D11Texture2D,
}

/// Exclusive access to the Direct3D device obtained through the DXGI device
/// manager. `Drop` releases the device reference and then unlocks, so every
/// return or unwind path releases the lock.
struct DeviceLock {
    manager: IMFDXGIDeviceManager,
    handle: HANDLE,
    device: Option<ID3D11Device>,
}

impl DeviceLock {
    #[allow(unsafe_code)]
    fn acquire(state: &D3dState) -> Result<Self, WinMediaError> {
        let mut raw: *mut c_void = ptr::null_mut();
        // SAFETY: `device_handle` is a live handle from OpenDeviceHandle;
        // LockDevice blocks until exclusive access is granted and returns a
        // referenced ID3D11Device in `raw`.
        unsafe {
            state
                .manager
                .LockDevice(state.device_handle, &ID3D11Device::IID, &raw mut raw, true)
        }
        .map_err(|e| {
            WinMediaError::decode(format!("IMFDXGIDeviceManager::LockDevice failed: {e}"))
        })?;
        if raw.is_null() {
            // SAFETY: balance the successful LockDevice before returning error.
            let _ = unsafe { state.manager.UnlockDevice(state.device_handle, false) };
            return Err(WinMediaError::decode(
                "IMFDXGIDeviceManager::LockDevice returned no device",
            ));
        }
        // SAFETY: `raw` is a referenced ID3D11Device returned by LockDevice.
        let device = match unsafe { windows::core::Type::<ID3D11Device>::from_abi(raw) } {
            Ok(device) => device,
            Err(e) => {
                // SAFETY: balance the successful LockDevice on error.
                let _ = unsafe { state.manager.UnlockDevice(state.device_handle, false) };
                return Err(WinMediaError::decode(format!(
                    "LockDevice returned an invalid device interface: {e}"
                )));
            }
        };
        Ok(Self {
            manager: state.manager.clone(),
            handle: state.device_handle,
            device: Some(device),
        })
    }

    fn device(&self) -> Option<&ID3D11Device> {
        self.device.as_ref()
    }
}

impl Drop for DeviceLock {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // Release our device reference before unlocking the device manager.
        self.device = None;
        // SAFETY: balances the successful LockDevice in `acquire`; the
        // fSaveState parameter is reserved and must be FALSE.
        let _ = unsafe { self.manager.UnlockDevice(self.handle, false) };
    }
}

impl D3dState {
    /// Create a hardware D3D11 device with video support and multithread
    /// protection, wrap it in an `IMFDXGIDeviceManager`, open a device handle
    /// for `LockDevice`, and query the adapter name for diagnostics.
    #[allow(unsafe_code)]
    pub(crate) fn create() -> Result<Self, WinMediaError> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let mut feature_level = D3D_FEATURE_LEVEL(0);
        // SAFETY: standard D3D11 device creation with null adapter (default
        // hardware adapter) and output pointers to stack locals.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE(ptr::null_mut()),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                Some(&raw mut feature_level),
                Some(&raw mut context),
            )
        }
        .map_err(|e| WinMediaError::init(format!("D3D11CreateDevice(hardware) failed: {e}")))?;
        let device =
            device.ok_or_else(|| WinMediaError::init("D3D11CreateDevice returned no device"))?;
        let context =
            context.ok_or_else(|| WinMediaError::init("D3D11CreateDevice returned no context"))?;

        // Media Foundation uses the device from its own worker threads while
        // we use it for staging readback; without multithread protection the
        // immediate context races and can corrupt the heap.
        // SAFETY: ID3D11Device implements ID3D10Multithread for QI.
        let multithread: ID3D10Multithread = device
            .cast()
            .map_err(|e| WinMediaError::init(format!("ID3D10Multithread unavailable: {e}")))?;
        // SAFETY: enables D3D11 internal synchronization as documented for
        // Direct3D-aware MFTs.
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
        // SAFETY: reads back the protected flag set above.
        if !unsafe { multithread.GetMultithreadProtected() }.as_bool() {
            return Err(WinMediaError::init(
                "failed to enable Direct3D multithread protection",
            ));
        }

        let mut token = 0u32;
        let mut manager: Option<IMFDXGIDeviceManager> = None;
        // SAFETY: creates an empty DXGI device manager; ResetDevice below binds
        // it to the live hardware device.
        unsafe { MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager) }
            .map_err(|e| WinMediaError::init(format!("MFCreateDXGIDeviceManager failed: {e}")))?;
        let manager = manager
            .ok_or_else(|| WinMediaError::init("MFCreateDXGIDeviceManager returned no manager"))?;
        // SAFETY: `device` is a live ID3D11Device with video support and
        // `token` comes from MFCreateDXGIDeviceManager.
        unsafe { manager.ResetDevice(&device, token) }.map_err(|e| {
            WinMediaError::init(format!("IMFDXGIDeviceManager::ResetDevice failed: {e}"))
        })?;
        // SAFETY: opens a handle for LockDevice/UnlockDevice on the live
        // device manager; closed in Drop.
        let device_handle = unsafe { manager.OpenDeviceHandle() }.map_err(|e| {
            WinMediaError::init(format!(
                "IMFDXGIDeviceManager::OpenDeviceHandle failed: {e}"
            ))
        })?;
        if device_handle.is_invalid() {
            return Err(WinMediaError::init(
                "IMFDXGIDeviceManager::OpenDeviceHandle returned an invalid handle",
            ));
        }

        let adapter_name = adapter_name(&device).unwrap_or_default();
        Ok(Self {
            staging: None,
            context,
            manager,
            _device: device,
            device_handle,
            adapter_name,
        })
    }

    /// Copy a decoded DXGI NV12 slice into a staging texture and return the
    /// visible region (`visible_width x visible_height` at `crop_x, crop_y`)
    /// tightly packed as NV12.
    #[allow(unsafe_code)]
    pub(crate) fn read_dxgi_nv12(
        &mut self,
        texture: &ID3D11Texture2D,
        subresource: u32,
        crop_x: u32,
        crop_y: u32,
        visible_width: u32,
        visible_height: u32,
    ) -> Result<Vec<u8>, WinMediaError> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes the descriptor of a live texture into a stack local.
        unsafe { texture.GetDesc(&raw mut desc) };
        if desc.Format != DXGI_FORMAT_NV12 {
            return Err(WinMediaError::decode(format!(
                "decoder output texture has format {:?}, expected NV12",
                desc.Format
            )));
        }
        if desc.MipLevels != 1 || desc.SampleDesc.Count != 1 {
            return Err(WinMediaError::decode(format!(
                "unsupported decoder output texture layout (mips={}, samples={})",
                desc.MipLevels, desc.SampleDesc.Count
            )));
        }
        if subresource >= desc.ArraySize.max(1) {
            return Err(WinMediaError::decode(format!(
                "decoder output subresource {subresource} out of range for array size {}",
                desc.ArraySize
            )));
        }
        validate_region(
            desc.Width,
            desc.Height,
            crop_x,
            crop_y,
            visible_width,
            visible_height,
        )?;

        let lock = DeviceLock::acquire(self)?;
        let result = match lock.device() {
            Some(device) => self.read_dxgi_nv12_locked(
                device,
                texture,
                subresource,
                &desc,
                crop_x,
                crop_y,
                visible_width,
                visible_height,
            ),
            None => Err(WinMediaError::decode("DXGI device lock has no device")),
        };
        // Release the device reference and unlock on every path, including
        // unwind (DeviceLock::drop).
        drop(lock);
        result
    }

    /// Body of [`Self::read_dxgi_nv12`] executed while holding the device lock.
    #[allow(unsafe_code, clippy::too_many_arguments)]
    fn read_dxgi_nv12_locked(
        &mut self,
        locked_device: &ID3D11Device,
        texture: &ID3D11Texture2D,
        subresource: u32,
        desc: &D3D11_TEXTURE2D_DESC,
        crop_x: u32,
        crop_y: u32,
        visible_width: u32,
        visible_height: u32,
    ) -> Result<Vec<u8>, WinMediaError> {
        let needs_staging = self.staging.as_ref().is_none_or(|staging| {
            staging.width != desc.Width
                || staging.height != desc.Height
                || staging.format != desc.Format
                || staging.sample_count != desc.SampleDesc.Count
        });
        if needs_staging {
            // A single-slice staging texture is used even when the decoder
            // texture is a slice array (H.264 MFT outputs an 8-slice array;
            // NV12 staging arrays are rejected on some drivers). Copying one
            // source slice into destination subresource 0 is supported.
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: desc.SampleDesc,
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0.unsigned_abs(),
                MiscFlags: 0,
            };
            let mut staging_texture: Option<ID3D11Texture2D> = None;
            // SAFETY: creates a CPU-readable staging texture on the same device
            // as the decoder texture.
            unsafe {
                locked_device.CreateTexture2D(
                    &raw const staging_desc,
                    None,
                    Some(&raw mut staging_texture),
                )
            }
            .map_err(|e| WinMediaError::decode(format!("CreateTexture2D(staging) failed: {e}")))?;
            let staging_texture = staging_texture.ok_or_else(|| {
                WinMediaError::decode("CreateTexture2D(staging) returned no texture")
            })?;
            self.staging = Some(StagingTexture {
                width: desc.Width,
                height: desc.Height,
                format: desc.Format,
                sample_count: desc.SampleDesc.Count,
                texture: staging_texture,
            });
        }
        let Some(staging) = self.staging.as_ref() else {
            return Err(WinMediaError::decode("staging texture missing"));
        };

        // SAFETY: copies the full source slice `subresource` into slice 0 of an
        // identically sized staging texture on the same device. D3D11 waits
        // for the decoder's GPU work on the shared immediate context.
        unsafe {
            self.context.CopySubresourceRegion(
                &staging.texture,
                0,
                0,
                0,
                0,
                texture,
                subresource,
                None,
            );
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: maps staging slice 0 for CPU read.
        unsafe {
            self.context.Map(
                &staging.texture,
                0,
                D3D11_MAP_READ,
                0,
                Some(&raw mut mapped),
            )
        }
        .map_err(|e| WinMediaError::decode(format!("Map(staging NV12) failed: {e}")))?;
        // SAFETY: the staging resource stays mapped until Unmap; pitch and
        // geometry were validated against the texture descriptor above.
        let result = unsafe {
            copy_nv12_region(
                mapped.pData.cast::<u8>(),
                mapped.RowPitch as usize,
                desc.Height as usize,
                crop_x as usize,
                crop_y as usize,
                visible_width as usize,
                visible_height as usize,
                None,
            )
        };
        // SAFETY: balances the successful Map above.
        unsafe { self.context.Unmap(&staging.texture, 0) };
        result
    }
}

/// Validate an NV12 region against surface geometry. Visible dimensions must
/// be non-zero and even; crop offsets must be non-negative (they are unsigned)
/// and even so chroma siting stays aligned.
pub(crate) fn validate_region(
    surface_width: u32,
    surface_height: u32,
    crop_x: u32,
    crop_y: u32,
    visible_width: u32,
    visible_height: u32,
) -> Result<(), WinMediaError> {
    if visible_width == 0
        || visible_height == 0
        || !visible_width.is_multiple_of(2)
        || !visible_height.is_multiple_of(2)
    {
        return Err(WinMediaError::decode(format!(
            "visible NV12 dimensions {visible_width}x{visible_height} must be non-zero and even"
        )));
    }
    if !crop_x.is_multiple_of(2) || !crop_y.is_multiple_of(2) {
        return Err(WinMediaError::decode(format!(
            "NV12 crop origin {crop_x},{crop_y} must be even for 4:2:0 chroma"
        )));
    }
    let needed_width = crop_x.checked_add(visible_width);
    let needed_height = crop_y.checked_add(visible_height);
    if needed_width.is_none_or(|w| w > surface_width)
        || needed_height.is_none_or(|h| h > surface_height)
    {
        return Err(WinMediaError::decode(format!(
            "NV12 region {visible_width}x{visible_height} at {crop_x},{crop_y} exceeds surface {surface_width}x{surface_height}"
        )));
    }
    Ok(())
}

/// Pack the visible NV12 region out of a mapped/locked surface.
///
/// The surface holds `surface_rows` luma rows of `pitch` bytes followed by
/// `surface_rows / 2` interleaved UV rows of `pitch` bytes. The region starts
/// at pixel offset `(crop_x, crop_y)` for luma; chroma starts at
/// `(crop_x, crop_y / 2)` inside the UV plane. Output is tightly packed NV12.
///
/// # Safety
/// `base` must be non-null and valid for reads of at least
/// `(surface_rows + crop_y / 2 + visible_height / 2) * pitch` bytes (and at
/// least `required_len` bytes when supplied) for the duration of the call.
#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) unsafe fn copy_nv12_region(
    base: *const u8,
    pitch: usize,
    surface_rows: usize,
    crop_x: usize,
    crop_y: usize,
    visible_width: usize,
    visible_height: usize,
    required_len: Option<usize>,
) -> Result<Vec<u8>, WinMediaError> {
    if base.is_null() {
        return Err(WinMediaError::decode("mapped NV12 surface is null"));
    }
    if visible_width == 0
        || visible_height == 0
        || !visible_width.is_multiple_of(2)
        || !visible_height.is_multiple_of(2)
    {
        return Err(WinMediaError::decode(format!(
            "visible NV12 dimensions {visible_width}x{visible_height} must be non-zero and even"
        )));
    }
    if !crop_x.is_multiple_of(2) || !crop_y.is_multiple_of(2) {
        return Err(WinMediaError::decode(format!(
            "NV12 crop origin {crop_x},{crop_y} must be even for 4:2:0 chroma"
        )));
    }
    let row_end = crop_x
        .checked_add(visible_width)
        .ok_or_else(|| WinMediaError::decode("NV12 region width overflow"))?;
    let luma_rows_end = crop_y
        .checked_add(visible_height)
        .ok_or_else(|| WinMediaError::decode("NV12 region height overflow"))?;
    if pitch < row_end {
        return Err(WinMediaError::decode(format!(
            "NV12 pitch {pitch} is smaller than cropped row end {row_end}"
        )));
    }
    if surface_rows < luma_rows_end {
        return Err(WinMediaError::decode(format!(
            "NV12 surface rows {surface_rows} smaller than cropped height {luma_rows_end}"
        )));
    }
    let chroma_rows = visible_height / 2;
    let chroma_y = crop_y / 2;

    // Furthest byte read: last visible UV row.
    let last_uv_row = surface_rows
        .checked_add(chroma_y)
        .and_then(|row| row.checked_add(chroma_rows - 1))
        .ok_or_else(|| WinMediaError::decode("NV12 chroma row overflow"))?;
    let last_byte = last_uv_row
        .checked_mul(pitch)
        .and_then(|offset| offset.checked_add(row_end))
        .ok_or_else(|| WinMediaError::decode("NV12 byte offset overflow"))?;
    if let Some(len) = required_len {
        if last_byte > len {
            return Err(WinMediaError::decode(format!(
                "decoded NV12 buffer of {len} bytes is too small (need at least {last_byte})"
            )));
        }
    }

    let y_len = visible_width
        .checked_mul(visible_height)
        .ok_or_else(|| WinMediaError::decode("NV12 Y plane size overflow"))?;
    let total = y_len
        .checked_add(y_len / 2)
        .ok_or_else(|| WinMediaError::decode("NV12 frame size overflow"))?;
    let mut out = vec![0u8; total];

    for row in 0..visible_height {
        let offset = (crop_y + row) * pitch + crop_x;
        // SAFETY: caller guarantees `base` covers the surface rows; offsets
        // were bounds-checked against pitch, surface_rows, and required_len.
        let src = std::slice::from_raw_parts(base.add(offset), visible_width);
        out[row * visible_width..(row + 1) * visible_width].copy_from_slice(src);
    }
    for row in 0..chroma_rows {
        let offset = (surface_rows + chroma_y + row) * pitch + crop_x;
        // SAFETY: same contract as above; row < chroma_rows and offsets fit.
        let src = std::slice::from_raw_parts(base.add(offset), visible_width);
        let dst = y_len + row * visible_width;
        out[dst..dst + visible_width].copy_from_slice(src);
    }
    Ok(out)
}

/// Query the DXGI adapter description backing `device`.
#[allow(unsafe_code)]
fn adapter_name(device: &ID3D11Device) -> Option<String> {
    // SAFETY: QI for IDXGIDevice on a live D3D11 device; all calls return
    // COM-managed values.
    let dxgi: IDXGIDevice = device.cast().ok()?;
    let adapter = unsafe { dxgi.GetAdapter() }.ok()?;
    let desc = unsafe { adapter.GetDesc() }.ok()?;
    let end = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    Some(String::from_utf16_lossy(&desc.Description[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a surface with a recognizable byte at every (row, column) for a
    /// luma plane and `0x80 + seed` values for the UV plane.
    fn synthetic_surface(pitch: usize, surface_rows: usize) -> Vec<u8> {
        let total_rows = surface_rows + surface_rows / 2;
        let mut data = vec![0u8; pitch * total_rows];
        for row in 0..surface_rows {
            for col in 0..pitch {
                data[row * pitch + col] = u8::try_from((row * 16 + col) % 251).unwrap();
            }
        }
        for row in 0..surface_rows / 2 {
            for col in 0..pitch {
                data[(surface_rows + row) * pitch + col] =
                    u8::try_from(100 + (row * 8 + col) % 100).unwrap();
            }
        }
        data
    }

    #[test]
    #[allow(unsafe_code)]
    fn copy_nv12_region_crops_padding_and_planes() {
        // 10-wide pitch for an 8-wide surface, 6 surface rows; visible 4x2 at
        // (2,2) so the UV region starts at chroma row 1 of the plane.
        let pitch = 10usize;
        let surface_rows = 6usize;
        let data = synthetic_surface(pitch, surface_rows);
        // SAFETY: `data` is a valid allocation covering the whole surface.
        let frame = unsafe {
            copy_nv12_region(
                data.as_ptr(),
                pitch,
                surface_rows,
                2,
                2,
                4,
                2,
                Some(data.len()),
            )
        }
        .unwrap();
        assert_eq!(frame.len(), 4 * 2 * 3 / 2);
        // Y rows 2 and 3, columns 2..6.
        for (r, src_row) in [2usize, 3].into_iter().enumerate() {
            for c in 0..4 {
                assert_eq!(
                    frame[r * 4 + c],
                    data[src_row * pitch + 2 + c],
                    "Y at {r},{c}"
                );
            }
        }
        // UV row 1 (crop_y / 2 = 1) of the chroma plane, columns 2..6.
        for c in 0..4 {
            assert_eq!(
                frame[8 + c],
                data[(surface_rows + 1) * pitch + 2 + c],
                "UV at {c}"
            );
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn copy_nv12_region_rejects_short_buffers_and_bad_geometry() {
        let pitch = 8usize;
        let surface_rows = 4usize;
        let data = synthetic_surface(pitch, surface_rows);
        // required_len one byte short of the last UV byte.
        let needed = (surface_rows + 1) * pitch;
        // SAFETY: the pointer is valid; the helper validates length itself.
        let short = unsafe {
            copy_nv12_region(
                data.as_ptr(),
                pitch,
                surface_rows,
                0,
                0,
                8,
                4,
                Some(needed - 1),
            )
        };
        assert!(short.unwrap_err().message().contains("too small"));
        // Full buffer succeeds.
        // SAFETY: valid allocation of exactly `data.len()` bytes.
        let ok = unsafe {
            copy_nv12_region(
                data.as_ptr(),
                pitch,
                surface_rows,
                0,
                0,
                8,
                4,
                Some(data.len()),
            )
        };
        assert_eq!(ok.unwrap().len(), 8 * 4 * 3 / 2);
        // Odd visible dimensions, odd crop origin, region exceeding surface.
        // SAFETY: pointer valid; geometry checks happen before any reads.
        unsafe {
            assert!(
                copy_nv12_region(data.as_ptr(), pitch, surface_rows, 0, 0, 7, 4, None).is_err()
            );
            assert!(
                copy_nv12_region(data.as_ptr(), pitch, surface_rows, 1, 0, 4, 4, None).is_err()
            );
            assert!(
                copy_nv12_region(data.as_ptr(), pitch, surface_rows, 4, 0, 6, 4, None).is_err()
            );
            assert!(
                copy_nv12_region(data.as_ptr(), pitch, surface_rows, 0, 2, 8, 4, None).is_err()
            );
            assert!(
                copy_nv12_region(std::ptr::null(), pitch, surface_rows, 0, 0, 8, 4, None).is_err()
            );
        }
        assert!(validate_region(8, 4, 0, 0, 8, 4).is_ok());
        assert!(validate_region(8, 4, 2, 2, 6, 2).is_ok());
        assert!(validate_region(8, 4, 3, 0, 4, 4).is_err());
        assert!(validate_region(8, 4, 0, 0, 10, 4).is_err());
        assert!(validate_region(8, 4, 0, 0, 0, 4).is_err());
    }
}
