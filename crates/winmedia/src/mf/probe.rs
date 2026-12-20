//! Cached decoder capability probe.
//!
//! Probing runs on a short-lived worker thread with its own COM apartment so
//! the calling thread's COM state is never touched. The actual decoder
//! transform is still created lazily on the first decoding thread.

use std::sync::{
    Mutex,
    PoisonError,
};

use windows::Win32::Media::MediaFoundation::MFT_MESSAGE_SET_D3D_MANAGER;

use super::{
    com::{
        activate_decoder,
        is_d3d11_aware,
        raw_iunknown,
        ComGuard,
        MfRuntime,
    },
    d3d::D3dState,
};
use crate::{
    ProbeReport,
    VideoCodec,
    WinMediaError,
};

static H264_PROBE: Mutex<Option<ProbeReport>> = Mutex::new(None);
static HEVC_PROBE: Mutex<Option<ProbeReport>> = Mutex::new(None);

/// Probe whether a decoder MFT for `codec` is installed and whether the
/// Direct3D 11 hardware path can be initialized for it.
///
/// Successful probe results are cached for the lifetime of the process; failed
/// probes are not cached so a transient failure (for example a driver restart)
/// can be retried by the next caller. The first call may take a few
/// milliseconds because a temporary worker thread initializes COM, Media
/// Foundation, Direct3D 11, and the decoder MFT.
pub fn probe(codec: VideoCodec) -> Result<ProbeReport, WinMediaError> {
    let cell = match codec {
        VideoCodec::H264 => &H264_PROBE,
        VideoCodec::Hevc => &HEVC_PROBE,
    };
    if let Some(report) = cell.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        return Ok(report.clone());
    }
    let report = probe_on_worker_thread(codec)?;
    *cell.lock().unwrap_or_else(PoisonError::into_inner) = Some(report.clone());
    Ok(report)
}

fn probe_on_worker_thread(codec: VideoCodec) -> Result<ProbeReport, WinMediaError> {
    let join = std::thread::Builder::new()
        .name("winmedia-probe".to_owned())
        .spawn(move || probe_inner(codec))
        .map_err(|e| WinMediaError::init(format!("failed to spawn decoder probe thread: {e}")))?;
    join.join()
        .map_err(|_| WinMediaError::init("decoder probe thread panicked"))?
}

#[allow(unsafe_code)]
fn probe_inner(codec: VideoCodec) -> Result<ProbeReport, WinMediaError> {
    let _com = ComGuard::enter()?;
    let runtime = MfRuntime::acquire()?;
    let activated = activate_decoder(codec, true)?;
    let decoder_name = activated.name.clone();
    let d3d_aware = is_d3d11_aware(&activated.transform);

    let mut hardware_available = false;
    let mut gpu_name = None;
    if d3d_aware {
        if let Ok(d3d) = D3dState::create() {
            // SAFETY: hands a live IMFDXGIDeviceManager to the transform as the
            // documented message parameter, then clears it again.
            let set = unsafe {
                activated
                    .transform
                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, raw_iunknown(&d3d.manager))
            };
            if set.is_ok() {
                hardware_available = true;
                gpu_name = Some(d3d.adapter_name.clone()).filter(|name| !name.is_empty());
                // SAFETY: clears the device manager before releasing it.
                let _ = unsafe {
                    activated
                        .transform
                        .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0)
                };
            }
            drop(d3d);
        }
    }

    // Drop order: transform, activation, MF runtime (runtime declared first,
    // dropped last).
    drop(activated);
    drop(runtime);
    Ok(ProbeReport {
        decoder_name,
        hardware_available,
        gpu_name,
    })
}
