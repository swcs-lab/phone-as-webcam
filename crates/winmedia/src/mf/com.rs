//! COM apartment, Media Foundation runtime lifetime, and decoder MFT
//! activation helpers.

use std::sync::{
    Mutex,
    PoisonError,
};

use windows::{
    core::{
        Interface,
        GUID,
        PWSTR,
    },
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Media::MediaFoundation::*,
        System::Com::{
            CoCreateInstance,
            CoDecrementMTAUsage,
            CoIncrementMTAUsage,
            CoInitializeEx,
            CoTaskMemFree,
            CoUninitialize,
            CLSCTX_INPROC_SERVER,
            COINIT_MULTITHREADED,
            CO_MTA_USAGE_COOKIE,
        },
    },
};

use crate::{
    VideoCodec,
    WinMediaError,
};

/// `CLSID_CMSH264DecoderMFT` (inbox Microsoft H.264 Video Decoder MFT).
const CLSID_MS_H264_DECODER_MFT: GUID = GUID::from_u128(0x62ce_7e72_4c71_4d20_b15d_4528_31a8_7d9d);

/// RAII COM apartment guard for one public decoder call.
///
/// Every entry point that touches COM enters the multithreaded apartment on
/// the calling thread. `RPC_E_CHANGED_MODE` means the thread already belongs
/// to another apartment (for example an STA UI thread); that is not treated as
/// a failure: decoders are created lazily on the decoding thread, and calling
/// an in-process free-threaded MFT or a COM proxy from another apartment is
/// valid. The process-wide MTA usage cookie held by [`MfRuntime`] keeps the MTA
/// alive for objects created on MTA threads even when a call's
/// `CoInitializeEx`/`CoUninitialize` pair returns to zero. No `CoUninitialize`
/// is paired when COM was already initialized by the caller.
pub(crate) struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    #[allow(unsafe_code)]
    pub(crate) fn enter() -> Result<Self, WinMediaError> {
        // SAFETY: a null reserved pointer with COINIT_MULTITHREADED is the
        // documented way to initialize COM for a worker thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { uninit: false })
        } else {
            Err(WinMediaError::init(format!(
                "CoInitializeEx(MTA) failed: {hr:?}"
            )))
        }
    }
}

impl Drop for ComGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: balances a successful CoInitializeEx on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Opaque process-wide MTA usage cookie that may be released from any thread.
struct SendCookie(CO_MTA_USAGE_COOKIE);

// SAFETY: CO_MTA_USAGE_COOKIE is an opaque process-wide handle returned by
// CoIncrementMTAUsage; CoDecrementMTAUsage is documented to be callable from
// any thread and does not touch thread-local state.
#[allow(unsafe_code)]
unsafe impl Send for SendCookie {}

struct RuntimeState {
    refs: usize,
    mta_cookie: Option<SendCookie>,
}

/// Process-wide Media Foundation reference count and MTA usage cookie.
static MF_RUNTIME: Mutex<RuntimeState> = Mutex::new(RuntimeState {
    refs: 0,
    mta_cookie: None,
});

/// RAII handle holding one reference on the process-wide Media Foundation
/// runtime and on a process-wide multithreaded COM apartment.
///
/// `CoIncrementMTAUsage` keeps the MTA alive even when the per-call
/// `CoInitializeEx`/`CoUninitialize` pair on a worker thread balances back to
/// zero, so COM objects owned by a live decoder (MFT, DXGI device manager,
/// D3D11 device) are never orphaned between calls. The last handle calls
/// `MFShutdown` and releases the MTA cookie on whichever thread drops it,
/// with COM available there first.
pub(crate) struct MfRuntime {
    _private: (),
}

impl MfRuntime {
    #[allow(unsafe_code)]
    pub(crate) fn acquire() -> Result<Self, WinMediaError> {
        let mut state = MF_RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
        if state.refs == 0 {
            // SAFETY: CoIncrementMTAUsage creates/retains the process MTA and
            // returns an owning cookie released in `Drop`.
            let cookie = unsafe { CoIncrementMTAUsage() }
                .map_err(|e| WinMediaError::init(format!("CoIncrementMTAUsage failed: {e}")))?;
            // SAFETY: balanced by the last MfRuntime drop; COM is available on
            // this thread via the caller's ComGuard (and the MTA cookie above).
            if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
                // SAFETY: release the cookie acquired above on failure.
                let _ = unsafe { CoDecrementMTAUsage(cookie) };
                return Err(WinMediaError::init(format!("MFStartup failed: {e}")));
            }
            state.mta_cookie = Some(SendCookie(cookie));
        }
        state.refs = state.refs.saturating_add(1);
        Ok(Self { _private: () })
    }
}

impl Drop for MfRuntime {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // Make sure COM is available on whichever thread drops the last
        // decoder before shutting the runtime down.
        let _com = ComGuard::enter();
        let mut state = MF_RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
        state.refs = state.refs.saturating_sub(1);
        if state.refs == 0 {
            // SAFETY: balances the single MFStartup call when the count was 0.
            unsafe {
                let _ = MFShutdown();
            }
            if let Some(cookie) = state.mta_cookie.take() {
                // SAFETY: balances the CoIncrementMTAUsage cookie acquired
                // when this runtime reference was created.
                let _ = unsafe { CoDecrementMTAUsage(cookie.0) };
            }
        }
    }
}

/// Keeps an `IMFActivate` alive for as long as the transform it created, and
/// shuts the activation down when dropped. Declare the transform field before
/// this guard so the transform is released first.
pub(crate) struct ActivateGuard(pub(crate) Option<IMFActivate>);

impl Drop for ActivateGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if let Some(activate) = self.0.take() {
            // SAFETY: best-effort shutdown of the activation object; the
            // transform that used it has already been released by drop order.
            let _ = unsafe { activate.ShutdownObject() };
        }
    }
}

/// A live decoder transform plus the activation object that produced it.
/// Field order guarantees the transform is released before the activation.
pub(crate) struct ActivatedDecoder {
    pub(crate) transform: IMFTransform,
    pub(crate) activate: ActivateGuard,
    pub(crate) name: String,
}

/// Instantiate the decoder MFT for `codec`. When `prefer_hardware` is set,
/// HEVC candidates that report Direct3D 11 awareness are preferred over
/// software-only candidates.
pub(crate) fn activate_decoder(
    codec: VideoCodec,
    prefer_hardware: bool,
) -> Result<ActivatedDecoder, WinMediaError> {
    match codec {
        VideoCodec::H264 => activate_h264(),
        VideoCodec::Hevc => activate_hevc(prefer_hardware),
    }
}

#[allow(unsafe_code)]
fn activate_h264() -> Result<ActivatedDecoder, WinMediaError> {
    // SAFETY: CoCreateInstance with a documented CLSID and a null outer
    // unknown returns a referenced IMFTransform or an error.
    let transform: IMFTransform =
        unsafe { CoCreateInstance(&CLSID_MS_H264_DECODER_MFT, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| {
                WinMediaError::unsupported(format!("Microsoft H.264 decoder MFT unavailable: {e}"))
            })?;
    Ok(ActivatedDecoder {
        transform,
        activate: ActivateGuard(None),
        name: "Microsoft H264 Video Decoder MFT".to_owned(),
    })
}

/// Enumerate synchronous local/registered video decoder MFTs and activate the
/// first suitable HEVC one. Asynchronous, field-of-use and transcode-only MFTs
/// are excluded because this pipeline calls `ProcessInput`/`ProcessOutput`
/// synchronously.
#[allow(unsafe_code)]
fn activate_hevc(prefer_hardware: bool) -> Result<ActivatedDecoder, WinMediaError> {
    let mut raw: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: MFTEnumEx allocates `raw` with `count` owned interface slots
    // that must be released individually and freed with CoTaskMemFree.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            None,
            &raw mut raw,
            &raw mut count,
        )
    }
    .map_err(|e| WinMediaError::unsupported(format!("MFTEnumEx(video decoder) failed: {e}")))?;

    let mut activates: Vec<IMFActivate> = Vec::new();
    if !raw.is_null() {
        for index in 0..count as usize {
            // SAFETY: `raw` points to `count` initialized Option<IMFActivate>
            // slots; `take` moves ownership out without changing refcounts.
            if let Some(activate) = unsafe { (*raw.add(index)).take() } {
                activates.push(activate);
            }
        }
        // SAFETY: frees the array allocated by MFTEnumEx after moving out the
        // interface references.
        unsafe { CoTaskMemFree(Some(raw.cast())) };
    }

    let mut candidates: Vec<(String, IMFActivate)> = Vec::new();
    for activate in activates {
        let name = friendly_name(&activate);
        let lower = name.to_ascii_lowercase();
        if lower.contains("hevc") || lower.contains("h265") || lower.contains("h.265") {
            candidates.push((name, activate));
        }
    }

    let mut software_fallback: Option<ActivatedDecoder> = None;
    for (name, activate) in candidates {
        // SAFETY: ActivateObject returns a referenced interface for the MFT.
        let Ok(transform) = (unsafe { activate.ActivateObject::<IMFTransform>() }) else {
            // Activation failed, so there is no created object to shut down.
            drop(activate);
            continue;
        };
        if is_async_transform(&transform)
            || !supports_input_subtype(&transform, &MFVideoFormat_HEVC)
        {
            drop(transform);
            // SAFETY: shuts down the object created by ActivateObject above.
            let _ = unsafe { activate.ShutdownObject() };
            continue;
        }
        let decoder = ActivatedDecoder {
            transform,
            activate: ActivateGuard(Some(activate)),
            name,
        };
        if !prefer_hardware || is_d3d11_aware(&decoder.transform) {
            return Ok(decoder);
        }
        // Keep the first synchronous software-only candidate in case no
        // D3D11-aware candidate is registered.
        if software_fallback.is_none() {
            software_fallback = Some(decoder);
        }
    }
    if let Some(decoder) = software_fallback {
        return Ok(decoder);
    }

    Err(WinMediaError::unsupported(
        "no synchronous HEVC decoder MFT is registered; install the Microsoft HEVC Video Extensions or another HEVC decoder",
    ))
}

/// Read the friendly name attribute of an activation object, if present.
#[allow(unsafe_code)]
fn friendly_name(activate: &IMFActivate) -> String {
    let mut value = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: GetAllocatedString allocates a CoTaskMem string when it succeeds.
    if unsafe {
        activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &raw mut value, &raw mut len)
    }
    .is_err()
        || value.is_null()
    {
        return String::new();
    }
    // SAFETY: `value` is a valid NUL-terminated string owned by us.
    let name = unsafe { value.to_string() }.unwrap_or_default();
    // SAFETY: frees the string allocated by GetAllocatedString.
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    name
}

/// True when the transform advertises asynchronous processing
/// (`MF_TRANSFORM_ASYNC != 0`), which this synchronous pipeline cannot drive.
#[allow(unsafe_code)]
fn is_async_transform(transform: &IMFTransform) -> bool {
    // SAFETY: attribute reads on a live transform.
    unsafe { transform.GetAttributes() }
        .ok()
        // SAFETY: attribute read on a live attribute store.
        .and_then(|attrs| unsafe { attrs.GetUINT32(&MF_TRANSFORM_ASYNC) }.ok())
        .is_some_and(|value| value != 0)
}

/// True when the transform reports `MF_SA_D3D11_AWARE != 0`.
#[allow(unsafe_code)]
pub(crate) fn is_d3d11_aware(transform: &IMFTransform) -> bool {
    // SAFETY: attribute reads on a live transform.
    unsafe { transform.GetAttributes() }
        .ok()
        // SAFETY: attribute read on a live attribute store.
        .and_then(|attrs| unsafe { attrs.GetUINT32(&MF_SA_D3D11_AWARE) }.ok())
        .is_some_and(|value| value != 0)
}

/// Check whether a transform offers an input type with the given subtype.
#[allow(unsafe_code)]
fn supports_input_subtype(transform: &IMFTransform, subtype: &GUID) -> bool {
    for index in 0..32u32 {
        // SAFETY: enumerating available input types on a live transform.
        let Ok(media_type) = (unsafe { transform.GetInputAvailableType(0, index) }) else {
            break;
        };
        // SAFETY: GetGUID reads an attribute from a live media type.
        if let Ok(value) = unsafe { media_type.GetGUID(&MF_MT_SUBTYPE) } {
            if value == *subtype {
                return true;
            }
        }
    }
    false
}

/// Raw interface pointer helper used for message parameters that expect an
/// `IUnknown*` (such as the DXGI device manager).
pub(crate) fn raw_iunknown<T: Interface>(interface: &T) -> usize {
    Interface::as_raw(interface) as usize
}
