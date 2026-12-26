//! Clean-room Synchronous Audio Router (SAR) host client for Windows virtual
//! microphones (FR-005A).
//!
//! The wire contract is the MIT-licensed `driver/docs/behavior.md` from
//! SAR `v0.14.0`: each [`SarEndpoint`] owns one control handle, one shared
//! section and one recording endpoint, feeds 48 kHz mono PCM from a bounded
//! [`PcmQueue`] on the host clock, and removes only its own endpoint when the
//! handle closes. No GPLv3 SAR user-space code is linked or copied.
//!
//! Pure helpers (naming, register parsing/bounds plans, event generation
//! matching, PCM period popping) live in this module and are unit-tested on
//! every platform. The Win32 FFI is confined to the scoped `win` submodule;
//! non-Windows targets build a stub whose [`SarEndpoint::start`] returns
//! [`SinkError::Sar`].

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        Mutex,
        MutexGuard,
    },
};

use phone_as_webcam_media::PcmQueue;

use crate::error::SinkError;

/// SAR layout sample rate (Hz).
pub const SAR_SAMPLE_RATE: u32 = 48_000;
/// SAR layout sample size in bytes (PCM16).
pub const SAR_SAMPLE_SIZE: u32 = 2;
/// SAR maximum channels per endpoint.
pub const SAR_MAX_CHANNELS: u32 = 32;
/// Endpoint channel count created by P.A.W. (mono).
pub const SAR_ENDPOINT_CHANNELS: u32 = 1;
/// Frames in one 10 ms host period at 48 kHz.
pub const SAR_PERIOD_FRAMES: u32 = 480;
/// Bytes of one channel's audio in one 10 ms period (PCM16).
pub const SAR_PERIOD_SIZE_BYTES: u32 = SAR_PERIOD_FRAMES * SAR_SAMPLE_SIZE;
/// Fewest periods a client buffer may hold (layout minimum frame count).
pub const SAR_MINIMUM_FRAME_COUNT: u32 = 4;
/// Audio area reserved per control handle (one 65,536-byte cell).
pub const SAR_AUDIO_AREA_BYTES: u32 = 65_536;
/// Register table size appended to the audio area (one cell).
pub const SAR_REGISTER_TABLE_BYTES: u32 = 65_536;
/// Size of one register record in bytes.
pub const SAR_REGISTER_RECORD_SIZE: usize = 28;
/// Number of register records in the register table.
pub const SAR_REGISTER_RECORD_COUNT: usize = 2_340;
/// Maximum UTF-16 code units in an SAR endpoint name (63 + NUL).
pub const SAR_MAX_NAME_UTF16_UNITS: usize = 63;
/// Maximum UTF-16 code units in an SAR endpoint id (63 + NUL).
pub const SAR_ENDPOINT_ID_MAX_UTF16_UNITS: usize = 63;
/// Prefix required on P.A.W. endpoint display names.
pub const SAR_NAME_PREFIX: &str = "P.A.W: ";
/// Fallback device name when the phone name is empty.
pub const SAR_DEFAULT_DEVICE_NAME: &str = "Android device";

/// SAR control request: set buffer layout (`METHOD_NEITHER`).
pub const SAR_IOCTL_SET_BUFFER_LAYOUT: u32 = 0x0022_C007;
/// SAR control request: create endpoint (`METHOD_NEITHER`, asynchronous).
pub const SAR_IOCTL_CREATE_ENDPOINT: u32 = 0x0022_C00B;
/// SAR control request: wait for notification events (`METHOD_BUFFERED`).
pub const SAR_IOCTL_WAIT_NOTIFICATION_EVENTS: u32 = 0x0022_C00C;

/// One 28-byte SAR register record (section 6 / appendix A.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SarRegisterRecord {
    pub generation: u32,
    pub position: u32,
    pub buffer_offset: u32,
    pub buffer_size: u32,
    pub notification_count: u32,
    pub active_channels: u32,
}

impl SarRegisterRecord {
    /// Parse a little-endian 28-byte register record.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; SAR_REGISTER_RECORD_SIZE] = bytes.try_into().ok()?;
        let u32_at = |offset: usize| -> u32 {
            let start = offset * 4;
            u32::from_le_bytes([
                bytes[start],
                bytes[start + 1],
                bytes[start + 2],
                bytes[start + 3],
            ])
        };
        Some(Self {
            generation: u32_at(0),
            position: u32_at(1),
            buffer_offset: u32_at(3),
            buffer_size: u32_at(4),
            notification_count: u32_at(5),
            active_channels: u32_at(6),
        })
    }

    /// Encode this record as little-endian bytes (tests/diagnostics).
    #[must_use]
    pub fn encode(&self) -> [u8; SAR_REGISTER_RECORD_SIZE] {
        let mut out = [0u8; SAR_REGISTER_RECORD_SIZE];
        out[0..4].copy_from_slice(&self.generation.to_le_bytes());
        out[4..8].copy_from_slice(&self.position.to_le_bytes());
        out[12..16].copy_from_slice(&self.buffer_offset.to_le_bytes());
        out[16..20].copy_from_slice(&self.buffer_size.to_le_bytes());
        out[20..24].copy_from_slice(&self.notification_count.to_le_bytes());
        out[24..28].copy_from_slice(&self.active_channels.to_le_bytes());
        out
    }

    /// Whether generation bit 0 says the stream is running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.generation & 1 == 1
    }

    /// Generation counter without the running bit.
    #[must_use]
    pub fn stream_counter(&self) -> u32 {
        self.generation >> 1
    }
}

/// Whether an event's recorded generation belongs to the current stream
/// generation. SAR generation bit 0 is the running bit, so only the counter
/// bits are compared; a stream stop/start keeps the same stream counter until
/// the stream closes or changes.
#[must_use]
pub fn sar_generation_matches_event(generation: u32, event_generation: u32) -> bool {
    (generation >> 1) == (event_generation >> 1)
}

/// Split a 64-bit `associatedData` event record into `(endpoint_index,
/// generation)`.
#[must_use]
pub fn sar_event_associated_data(associated_data: u64) -> (usize, u32) {
    let generation = u32::try_from(associated_data & u64::from(u32::MAX)).unwrap_or(0);
    let index = usize::try_from(associated_data >> 32).unwrap_or(usize::MAX);
    (index, generation)
}

/// One host-clock period plan for a validated register record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SarPeriodPlan {
    pub buffer_offset: u32,
    pub buffer_size: u32,
    pub start: u32,
    pub step: u32,
    pub first_chunk: u32,
    pub second_chunk: u32,
    pub next_position: u32,
    pub crosses_end: bool,
    pub crosses_middle: bool,
    pub active_channels: u32,
}

/// Validate a register record and compute the copy/wrap/notification plan for
/// one host period. Returns `None` when the endpoint is not running, a field is
/// out of bounds or the period does not fit the stream buffer.
#[must_use]
pub fn plan_sar_period(
    record: &SarRegisterRecord,
    register_base: u32,
    period_size_bytes: u32,
    sample_size: u32,
) -> Option<SarPeriodPlan> {
    if !record.is_running()
        || record.buffer_size == 0
        || !record.buffer_size.is_multiple_of(2)
        || record.position >= record.buffer_size
        || !record.position.is_multiple_of(2)
        || record.active_channels == 0
        || record.active_channels > SAR_MAX_CHANNELS
        || sample_size == 0
        || sample_size > 4
        || period_size_bytes == 0
        || !period_size_bytes.is_multiple_of(sample_size)
    {
        return None;
    }
    if u64::from(record.buffer_offset) + u64::from(record.buffer_size) > u64::from(register_base) {
        return None;
    }
    let step_u64 = u64::from(period_size_bytes).checked_mul(u64::from(record.active_channels))?;
    if step_u64 == 0 || step_u64 > u64::from(record.buffer_size) {
        return None;
    }
    let step = u32::try_from(step_u64).ok()?;
    let pos = record.position;
    let buf_size = record.buffer_size;
    let raw_end = pos.checked_add(step)?;
    let crosses_end = raw_end >= buf_size;
    let next_position = if crosses_end {
        raw_end - buf_size
    } else {
        raw_end
    };
    let mid = buf_size / 2;
    let crosses_mid_before_wrap = pos < mid && raw_end >= mid;
    let crosses_mid_after_wrap = crosses_end && raw_end >= buf_size.saturating_add(mid);
    let crosses_middle =
        record.notification_count == 2 && (crosses_mid_before_wrap || crosses_mid_after_wrap);
    let first_chunk = step.min(buf_size - pos);
    let second_chunk = step - first_chunk;
    Some(SarPeriodPlan {
        buffer_offset: record.buffer_offset,
        buffer_size: buf_size,
        start: pos,
        step,
        first_chunk,
        second_chunk,
        next_position,
        crosses_end,
        crosses_middle,
        active_channels: record.active_channels,
    })
}

/// Pop exactly one mono period (`out.len()` samples) from `queue`, filling
/// underrun samples with silence. Returns the number of silence frames.
#[must_use]
pub fn pop_sar_period(queue: &PcmQueue, out: &mut [i16]) -> u32 {
    let mut underrun = 0u32;
    for slot in out {
        if let Some(sample) = queue.pop() {
            *slot = sample;
        } else {
            *slot = 0;
            underrun = underrun.saturating_add(1);
        }
    }
    underrun
}

/// SAR buffer layout parameters for the single endpoint on a control handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SarBufferLayout {
    pub buffer_size: u32,
    pub period_size_bytes: u32,
    pub sample_rate: u32,
    pub sample_size: u32,
    pub minimum_frame_count: u32,
}

impl SarBufferLayout {
    /// Default P.A.W. layout: 48 kHz mono PCM16, 10 ms periods, one 64 KiB
    /// audio cell plus the 64 KiB register table per device handle.
    #[must_use]
    pub const fn paw_default() -> Self {
        Self {
            buffer_size: SAR_AUDIO_AREA_BYTES,
            period_size_bytes: SAR_PERIOD_SIZE_BYTES,
            sample_rate: SAR_SAMPLE_RATE,
            sample_size: SAR_SAMPLE_SIZE,
            minimum_frame_count: SAR_MINIMUM_FRAME_COUNT,
        }
    }

    /// Validate the ranges the SAR driver accepts for `set buffer layout`.
    pub fn validate(&self) -> Result<(), SinkError> {
        if self.buffer_size == 0 || self.buffer_size > 134_217_728 {
            return Err(SinkError::Sar(format!(
                "buffer_size {} out of range",
                self.buffer_size
            )));
        }
        if !(1..=4).contains(&self.sample_size) {
            return Err(SinkError::Sar(format!(
                "sample_size {} out of range",
                self.sample_size
            )));
        }
        if !(8_000..=192_000).contains(&self.sample_rate) {
            return Err(SinkError::Sar(format!(
                "sample_rate {} out of range",
                self.sample_rate
            )));
        }
        if self.period_size_bytes == 0 || self.period_size_bytes > self.buffer_size {
            return Err(SinkError::Sar(format!(
                "period_size_bytes {} out of range",
                self.period_size_bytes
            )));
        }
        Ok(())
    }
}

/// Configuration for one per-device SAR recording endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SarEndpointConfig {
    /// Endpoint id (part of the Windows filter reference string; no `\` or `/`).
    pub id: String,
    /// Endpoint display name (`P.A.W: <device name>`, UTF-16 <= 63 units).
    pub name: String,
}

impl SarEndpointConfig {
    /// Build a sanitized config for a device identity and slot.
    #[must_use]
    pub fn for_device(device_name: &str, device_identity: &[u8], slot: u16) -> Self {
        Self {
            id: sar_endpoint_id(device_identity, slot),
            name: sar_display_name(device_name),
        }
    }

    /// Validate SAR endpoint id/name constraints before opening the driver.
    pub fn validate(&self) -> Result<(), SinkError> {
        if self.id.is_empty()
            || self.id.encode_utf16().count() > SAR_ENDPOINT_ID_MAX_UTF16_UNITS
            || self.id.chars().any(|c| c == '\0' || c == '\\' || c == '/')
        {
            return Err(SinkError::Sar(
                "SAR endpoint id is empty, too long or contains invalid characters".to_owned(),
            ));
        }
        if self.name.is_empty()
            || self.name.encode_utf16().count() > SAR_MAX_NAME_UTF16_UNITS
            || self.name.chars().any(char::is_control)
        {
            return Err(SinkError::Sar(
                "SAR endpoint name is empty, too long or contains control characters".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Live status snapshot for one SAR endpoint/thread.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SarEndpointStatus {
    pub endpoint_created: bool,
    pub stream_running: bool,
    pub active_channels: u32,
    pub buffer_size: u32,
    pub notification_count: u32,
    pub periods_fed: u64,
    pub underrun_periods: u64,
    pub notification_events: u64,
    pub last_error: Option<String>,
}

/// Truncate a UTF-16 string to `max_units` code units without splitting a
/// surrogate pair.
fn truncate_utf16(input: &str, max_units: usize) -> String {
    let mut units = 0usize;
    let mut end = 0usize;
    for (index, ch) in input.char_indices() {
        let len = ch.len_utf16();
        if units.saturating_add(len) > max_units {
            break;
        }
        units += len;
        end = index + ch.len_utf8();
    }
    input[..end].trim_end().to_owned()
}

/// Format a phone device name as `P.A.W: <cleaned name>`, truncated safely to
/// the SAR 63 UTF-16-unit limit.
#[must_use]
pub fn sar_display_name(device_name: &str) -> String {
    let cleaned = device_name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let trimmed = cleaned.trim();
    let base = if trimmed.is_empty() {
        SAR_DEFAULT_DEVICE_NAME
    } else {
        trimmed
    };
    truncate_utf16(
        &format!("{SAR_NAME_PREFIX}{base}"),
        SAR_MAX_NAME_UTF16_UNITS,
    )
}

/// Apply [`sar_display_name`] to several device names, appending deterministic
/// ` (2)`, ` (3)` ... suffixes to collisions while respecting the 63-unit limit.
#[must_use]
pub fn sar_display_names(device_names: &[String]) -> Vec<String> {
    let mut used = BTreeSet::new();
    let mut out = Vec::with_capacity(device_names.len());
    for name in device_names {
        let base = sar_display_name(name);
        if used.insert(base.clone()) {
            out.push(base);
            continue;
        }
        let mut suffix_n = 2u32;
        let unique = loop {
            let suffix = format!(" ({suffix_n})");
            let suffix_units = suffix.encode_utf16().count();
            let prefix_budget = SAR_MAX_NAME_UTF16_UNITS.saturating_sub(suffix_units);
            let candidate = format!("{}{}", truncate_utf16(&base, prefix_budget), suffix);
            if used.insert(candidate.clone()) {
                break candidate;
            }
            suffix_n = suffix_n.saturating_add(1);
        };
        out.push(unique);
    }
    out
}

/// Deterministic stable SAR endpoint id from a device identity and slot.
/// Output is ASCII, contains no `/` or `\`, and fits the SAR 63-unit limit.
#[must_use]
pub fn sar_endpoint_id(device_identity: &[u8], slot: u16) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in device_identity {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= u64::from(slot);
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    format!("paw-{hash:016x}-{slot}")
}

fn lock_status(status: &Arc<Mutex<SarEndpointStatus>>) -> MutexGuard<'_, SarEndpointStatus> {
    match status.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// One per-device SAR recording endpoint. Dropping it stops its scheduler
/// thread and closes the control handle, which withdraws only this endpoint.
pub struct SarEndpoint {
    #[cfg(windows)]
    inner: Option<win::EndpointInner>,
    #[cfg(not(windows))]
    _private: (),
    status: Arc<Mutex<SarEndpointStatus>>,
}

impl SarEndpoint {
    /// Open the SAR control interface, create this device's recording endpoint
    /// and start the host-clock scheduler feeding from `pcm`.
    pub fn start(config: SarEndpointConfig, pcm: PcmQueue) -> Result<Self, SinkError> {
        config.validate()?;
        let status = Arc::new(Mutex::new(SarEndpointStatus::default()));
        #[cfg(windows)]
        {
            let inner = win::EndpointInner::start(config, pcm, Arc::clone(&status))?;
            Ok(Self {
                inner: Some(inner),
                status,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (config, pcm);
            Err(SinkError::Sar(
                "Synchronous Audio Router endpoints are only supported on Windows".to_owned(),
            ))
        }
    }

    /// Snapshot current endpoint/stream status.
    #[must_use]
    pub fn status(&self) -> SarEndpointStatus {
        lock_status(&self.status).clone()
    }

    /// Shared status handle for diagnostics/testing.
    #[must_use]
    pub fn status_handle(&self) -> Arc<Mutex<SarEndpointStatus>> {
        Arc::clone(&self.status)
    }

    /// Stop the scheduler, close the control handle and join the thread.
    pub fn shutdown(mut self) -> Result<(), SinkError> {
        self.stop();
        let err = lock_status(&self.status).last_error.clone();
        if let Some(message) = err {
            return Err(SinkError::Sar(message));
        }
        Ok(())
    }

    fn stop(&mut self) {
        #[cfg(windows)]
        if let Some(inner) = self.inner.take() {
            inner.stop();
        }
    }
}

impl Drop for SarEndpoint {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win {
    use std::{
        ffi::{
            c_void,
            OsStr,
        },
        io,
        mem::size_of,
        os::windows::ffi::OsStrExt,
        ptr,
        sync::{
            atomic::{
                AtomicBool,
                Ordering,
            },
            mpsc,
            Arc,
            Mutex,
        },
        thread,
        time::{
            Duration,
            Instant,
        },
    };

    use phone_as_webcam_media::PcmQueue;
    use windows_sys::{
        core::GUID,
        Win32::{
            Devices::DeviceAndDriverInstallation::{
                SetupDiDestroyDeviceInfoList,
                SetupDiEnumDeviceInterfaces,
                SetupDiGetClassDevsW,
                SetupDiGetDeviceInterfaceDetailW,
                DIGCF_DEVICEINTERFACE,
                DIGCF_PRESENT,
                HDEVINFO,
                SP_DEVICE_INTERFACE_DATA,
                SP_DEVICE_INTERFACE_DETAIL_DATA_W,
            },
            Foundation::{
                CloseHandle,
                GetLastError,
                ERROR_IO_PENDING,
                GENERIC_READ,
                GENERIC_WRITE,
                HANDLE,
                INVALID_HANDLE_VALUE,
            },
            Storage::FileSystem::{
                CreateFileW,
                FILE_FLAG_OVERLAPPED,
                FILE_SHARE_READ,
                FILE_SHARE_WRITE,
                OPEN_EXISTING,
            },
            System::{
                Threading::{
                    CreateEventW,
                    ResetEvent,
                    SetEvent,
                    WaitForSingleObject,
                },
                IO::{
                    DeviceIoControl,
                    GetOverlappedResult,
                    OVERLAPPED,
                },
            },
        },
    };

    use super::{
        lock_status,
        plan_sar_period,
        pop_sar_period,
        sar_event_associated_data,
        sar_generation_matches_event,
        SarBufferLayout,
        SarEndpointConfig,
        SarEndpointStatus,
        SarRegisterRecord,
        SAR_ENDPOINT_CHANNELS,
        SAR_IOCTL_CREATE_ENDPOINT,
        SAR_IOCTL_SET_BUFFER_LAYOUT,
        SAR_IOCTL_WAIT_NOTIFICATION_EVENTS,
        SAR_PERIOD_FRAMES,
        SAR_PERIOD_SIZE_BYTES,
        SAR_REGISTER_RECORD_SIZE,
        SAR_REGISTER_TABLE_BYTES,
        SAR_SAMPLE_SIZE,
    };
    use crate::error::SinkError;

    const SAR_CONTROL_INTERFACE_CLASS: GUID = GUID {
        data1: 0xC16E_8D6C,
        data2: 0xC4CC,
        data3: 0x4C76,
        data4: [0xB1, 0x1C, 0x79, 0xB8, 0x41, 0x4E, 0xA9, 0x68],
    };
    const WAIT_OBJECT_0: u32 = 0;
    const MAX_EVENT_RECORDS: usize = 32;
    const EVENT_RECORD_BYTES: usize = 16;
    const CREATE_ENDPOINT_TIMEOUT_MS: u32 = 15_000;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct LayoutInput {
        buffer_size: u32,
        period_size_bytes: u32,
        sample_rate: u32,
        sample_size: u32,
        minimum_frame_count: u32,
    }

    #[repr(C)]
    struct LayoutOutput {
        virtual_address: *mut c_void,
        actual_size: u32,
        register_base: u32,
    }

    #[repr(C)]
    struct CreateEndpointInput {
        endpoint_type: u32,
        index: u32,
        channel_count: u32,
        id: [u16; 64],
        name: [u16; 64],
    }

    struct OwnedHandle(HANDLE);

    impl OwnedHandle {
        fn new(handle: HANDLE) -> Option<Self> {
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                None
            } else {
                Some(Self(handle))
            }
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: this handle was created/opened by this thread and is
                // owned exclusively by this guard.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn wide_null(text: &str) -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn last_error(context: &str) -> SinkError {
        SinkError::Sar(format!("{context}: {}", io::Error::last_os_error()))
    }

    fn find_control_interface_path() -> Result<String, SinkError> {
        let class = SAR_CONTROL_INTERFACE_CLASS;
        // SAFETY: `class` is a valid GUID pointer; the returned set is checked
        // and destroyed before returning.
        let set: HDEVINFO = unsafe {
            SetupDiGetClassDevsW(
                &raw const class,
                ptr::null(),
                ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if set == 0 || set == -1isize {
            return Err(last_error("SetupDiGetClassDevsW(SAR control interface)"));
        }
        let set_guard = SetGuard(set);
        let mut index = 0u32;
        loop {
            let mut interface = SP_DEVICE_INTERFACE_DATA {
                cbSize: u32::try_from(size_of::<SP_DEVICE_INTERFACE_DATA>()).unwrap_or(u32::MAX),
                InterfaceClassGuid: class,
                Flags: 0,
                Reserved: 0,
            };
            // SAFETY: `set_guard` owns a valid HDEVINFO and `interface` is a
            // valid writable SP_DEVICE_INTERFACE_DATA for this call.
            let found = unsafe {
                SetupDiEnumDeviceInterfaces(
                    set_guard.0,
                    ptr::null(),
                    &raw const class,
                    index,
                    &raw mut interface,
                )
            };
            if found == 0 {
                return Err(SinkError::Sar(
                    "Synchronous Audio Router control interface not found (is the driver installed and service running?)"
                        .to_owned(),
                ));
            }
            let mut required = 0u32;
            // First query the required detail-buffer size.
            // SAFETY: null detail buffer requests only the required size.
            let first = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set_guard.0,
                    &raw const interface,
                    ptr::null_mut(),
                    0,
                    &raw mut required,
                    ptr::null_mut(),
                )
            };
            if first == 0 && required == 0 {
                index = index.saturating_add(1);
                continue;
            }
            let required_usize = usize::try_from(required.max(16))
                .map_err(|_| SinkError::Sar("device interface path too large".to_owned()))?;
            let words = required_usize.div_ceil(2);
            let mut buffer = vec![0u16; words];
            let detail_ptr = buffer
                .as_mut_ptr()
                .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            // SAFETY: `buffer` is at least `required` bytes and aligned; on
            // x64 SP_DEVICE_INTERFACE_DETAIL_DATA_W's cbSize is 8 bytes.
            unsafe {
                (*detail_ptr).cbSize = {
                    let size = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
                    u32::try_from(size).unwrap_or(8)
                };
            }
            // SAFETY: buffer pointer/length are valid for the driver to fill.
            let ok = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set_guard.0,
                    &raw const interface,
                    detail_ptr,
                    required,
                    &raw mut required,
                    ptr::null_mut(),
                )
            };
            if ok != 0 {
                // DevicePath starts at byte offset 4 (after cbSize).
                let start_word = 2usize;
                let mut end_word = start_word;
                while end_word < buffer.len() && buffer[end_word] != 0 {
                    end_word += 1;
                }
                let path = String::from_utf16_lossy(&buffer[start_word..end_word]);
                return Ok(path);
            }
            index = index.saturating_add(1);
        }
    }

    struct SetGuard(HDEVINFO);

    impl Drop for SetGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a valid HDEVINFO owned by this guard.
            unsafe {
                let _ = SetupDiDestroyDeviceInfoList(self.0);
            }
        }
    }

    fn overlapped_ioctl(
        handle: HANDLE,
        code: u32,
        input: *const c_void,
        input_len: u32,
        output: *mut c_void,
        output_len: u32,
        timeout_ms: u32,
    ) -> Result<u32, SinkError> {
        // SAFETY: CreateEventW with null attributes/name returns a fresh
        // auto-reset event or null on failure.
        let event = OwnedHandle::new(unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) })
            .ok_or_else(|| last_error("CreateEventW(SAR ioctl)"))?;
        let mut overlapped = OVERLAPPED {
            hEvent: event.0,
            ..OVERLAPPED::default()
        };
        let mut bytes = 0u32;
        // SAFETY: input/output pointers and lengths are supplied by the caller
        // and valid for the duration of the call; `overlapped` is valid until
        // the request completes.
        let ok = unsafe {
            DeviceIoControl(
                handle,
                code,
                input,
                input_len,
                output,
                output_len,
                &raw mut bytes,
                &raw mut overlapped,
            )
        };
        if ok != 0 {
            return Ok(bytes);
        }
        let err = unsafe { GetLastError() };
        if err != ERROR_IO_PENDING {
            return Err(SinkError::Sar(format!(
                "DeviceIoControl 0x{code:X}: {}",
                io::Error::from_raw_os_error(i32::try_from(err).unwrap_or(-1))
            )));
        }
        // SAFETY: `event.0` is valid; wait for the asynchronous completion.
        let wait = unsafe { WaitForSingleObject(event.0, timeout_ms) };
        if wait != WAIT_OBJECT_0 {
            return Err(SinkError::Sar(format!(
                "SAR control request 0x{code:X} timed out or failed (wait={wait})"
            )));
        }
        // SAFETY: completion was signaled on this event; retrieve result.
        let ok = unsafe { GetOverlappedResult(handle, &raw const overlapped, &raw mut bytes, 0) };
        if ok == 0 {
            return Err(last_error("GetOverlappedResult(SAR ioctl)"));
        }
        Ok(bytes)
    }

    struct EventWait {
        event: OwnedHandle,
        overlapped: OVERLAPPED,
        output: [u8; MAX_EVENT_RECORDS * EVENT_RECORD_BYTES],
        events: Vec<(HANDLE, u64)>,
        pending: bool,
    }

    impl EventWait {
        fn new() -> Result<Self, SinkError> {
            // SAFETY: null attributes/name returns a fresh auto-reset event.
            let event = OwnedHandle::new(unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) })
                .ok_or_else(|| last_error("CreateEventW(SAR wait)"))?;
            Ok(Self {
                event,
                overlapped: OVERLAPPED::default(),
                output: [0u8; MAX_EVENT_RECORDS * EVENT_RECORD_BYTES],
                events: Vec::with_capacity(MAX_EVENT_RECORDS),
                pending: false,
            })
        }

        fn issue(&mut self, handle: HANDLE) -> Result<(), SinkError> {
            self.pending = false;
            // SAFETY: resetting our owned event handle.
            unsafe {
                let _ = ResetEvent(self.event.0);
            }
            self.overlapped = OVERLAPPED {
                hEvent: self.event.0,
                ..OVERLAPPED::default()
            };
            let mut bytes = 0u32;
            // SAFETY: output buffer is owned by `self` and stays alive while
            // the pending request is outstanding; handle is owned by caller.
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    SAR_IOCTL_WAIT_NOTIFICATION_EVENTS,
                    ptr::null(),
                    0,
                    self.output.as_mut_ptr().cast::<c_void>(),
                    u32::try_from(self.output.len()).unwrap_or(0),
                    &raw mut bytes,
                    &raw mut self.overlapped,
                )
            };
            if ok != 0 {
                self.process(bytes);
                // More events may already be queued; issue again until pending.
                return self.issue(handle);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_IO_PENDING {
                self.pending = true;
                Ok(())
            } else {
                Err(SinkError::Sar(format!(
                    "SAR wait-events issue failed: {}",
                    io::Error::from_raw_os_error(i32::try_from(err).unwrap_or(-1))
                )))
            }
        }

        fn poll(&mut self, handle: HANDLE) -> Result<(), SinkError> {
            if !self.pending {
                return Ok(());
            }
            // SAFETY: our owned event handle.
            let wait = unsafe { WaitForSingleObject(self.event.0, 0) };
            if wait != WAIT_OBJECT_0 {
                return Ok(());
            }
            let mut bytes = 0u32;
            // SAFETY: `handle` and `overlapped` refer to the pending request.
            let ok = unsafe {
                GetOverlappedResult(handle, &raw const self.overlapped, &raw mut bytes, 0)
            };
            self.pending = false;
            if ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(SinkError::Sar(format!(
                    "SAR wait-events completion failed: {}",
                    io::Error::from_raw_os_error(i32::try_from(err).unwrap_or(-1))
                )));
            }
            self.process(bytes);
            self.issue(handle)
        }

        fn process(&mut self, bytes: u32) {
            let count = usize::try_from(bytes / u32::try_from(EVENT_RECORD_BYTES).unwrap_or(16))
                .unwrap_or(0)
                .min(MAX_EVENT_RECORDS);
            for index in 0..count {
                let base = index * EVENT_RECORD_BYTES;
                let handle_bytes = &self.output[base..base + 8];
                let data_bytes = &self.output[base + 8..base + 16];
                let handle_word = usize::from_le_bytes(handle_bytes.try_into().unwrap_or([0u8; 8]));
                let handle = handle_word as HANDLE;
                let associated = u64::from_le_bytes(data_bytes.try_into().unwrap_or([0u8; 8]));
                self.events.push((handle, associated));
            }
        }

        fn take_batch(&mut self) -> Vec<(HANDLE, u64)> {
            std::mem::take(&mut self.events)
        }
    }

    /// Per-device endpoint thread resources.
    pub(super) struct EndpointInner {
        stop: Arc<AtomicBool>,
        join: Option<thread::JoinHandle<()>>,
    }

    impl EndpointInner {
        pub(super) fn start(
            config: SarEndpointConfig,
            pcm: PcmQueue,
            status: Arc<Mutex<SarEndpointStatus>>,
        ) -> Result<Self, SinkError> {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_thread = Arc::clone(&stop);
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), SinkError>>(1);
            let join = thread::Builder::new()
                .name("paw-sar-endpoint".to_owned())
                .spawn(move || {
                    thread_main(config, pcm, status, stop_thread, ready_tx);
                })
                .map_err(|e| SinkError::Sar(format!("spawn SAR endpoint thread: {e}")))?;
            match ready_rx.recv() {
                Ok(Ok(())) => Ok(Self {
                    stop,
                    join: Some(join),
                }),
                Ok(Err(err)) => {
                    let _ = join.join();
                    Err(err)
                }
                Err(e) => {
                    let _ = join.join();
                    Err(SinkError::Sar(format!(
                        "SAR endpoint thread failed to start: {e}"
                    )))
                }
            }
        }

        pub(super) fn stop(mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    struct Device {
        control: OwnedHandle,
        section: *mut u8,
        register_base: u32,
        endpoint_index: usize,
        wait: EventWait,
        event_handle: Option<OwnedHandle>,
        event_generation: u32,
    }

    impl Device {
        fn open(
            config: &SarEndpointConfig,
            layout: SarBufferLayout,
            status: &Arc<Mutex<SarEndpointStatus>>,
        ) -> Result<Box<Self>, SinkError> {
            let path = find_control_interface_path()?;
            let wide_path = wide_null(&path);
            // SAFETY: `wide_path` is NUL-terminated UTF-16; CreateFileW opens
            // the SAR control interface read/write with overlapped I/O.
            let raw_handle = unsafe {
                CreateFileW(
                    wide_path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    ptr::null_mut(),
                )
            };
            let control = OwnedHandle::new(raw_handle)
                .ok_or_else(|| last_error("CreateFileW(SAR control interface)"))?;

            let input = LayoutInput {
                buffer_size: layout.buffer_size,
                period_size_bytes: layout.period_size_bytes,
                sample_rate: layout.sample_rate,
                sample_size: layout.sample_size,
                minimum_frame_count: layout.minimum_frame_count,
            };
            let mut output = LayoutOutput {
                virtual_address: ptr::null_mut(),
                actual_size: 0,
                register_base: 0,
            };
            let bytes = overlapped_ioctl(
                control.0,
                SAR_IOCTL_SET_BUFFER_LAYOUT,
                (&raw const input).cast::<c_void>(),
                u32::try_from(size_of::<LayoutInput>()).unwrap_or(20),
                (&raw mut output).cast::<c_void>(),
                u32::try_from(size_of::<LayoutOutput>()).unwrap_or(16),
                5_000,
            )?;
            if bytes < u32::try_from(size_of::<LayoutOutput>()).unwrap_or(16)
                || output.virtual_address.is_null()
                || output.actual_size < output.register_base
                || output.register_base < SAR_REGISTER_TABLE_BYTES
                || output.actual_size
                    < output
                        .register_base
                        .saturating_add(SAR_REGISTER_TABLE_BYTES)
            {
                return Err(SinkError::Sar(
                    "SAR set-buffer-layout returned an invalid section".to_owned(),
                ));
            }
            let mut endpoint_input = CreateEndpointInput {
                endpoint_type: 1, // recording
                index: 0,
                channel_count: SAR_ENDPOINT_CHANNELS,
                id: [0u16; 64],
                name: [0u16; 64],
            };
            fill_utf16(&mut endpoint_input.id, &config.id)?;
            fill_utf16(&mut endpoint_input.name, &config.name)?;
            let create_bytes = overlapped_ioctl(
                control.0,
                SAR_IOCTL_CREATE_ENDPOINT,
                (&raw const endpoint_input).cast::<c_void>(),
                u32::try_from(size_of::<CreateEndpointInput>()).unwrap_or(268),
                ptr::null_mut(),
                0,
                CREATE_ENDPOINT_TIMEOUT_MS,
            )?;
            let _ = create_bytes;
            let wait = EventWait::new()?;
            let mut device = Box::new(Self {
                control,
                section: output.virtual_address.cast::<u8>(),
                register_base: output.register_base,
                endpoint_index: 0,
                wait,
                event_handle: None,
                event_generation: 0,
            });
            // Pin the EventWait/OVERLAPPED/output memory behind the Box before
            // issuing the asynchronous wait request; the driver keeps pointers
            // to these fields until completion.
            let control_handle = device.control.0;
            device.wait.issue(control_handle)?;
            {
                let mut guard = lock_status(status);
                guard.endpoint_created = true;
            }
            Ok(device)
        }

        fn register_ptr(&self) -> *mut u8 {
            let offset = usize::try_from(self.register_base)
                .unwrap_or(0)
                .saturating_add(self.endpoint_index.saturating_mul(SAR_REGISTER_RECORD_SIZE));
            // SAFETY: offset was validated <= actual_size when the endpoint was
            // created and the section remains mapped while this handle lives.
            unsafe { self.section.add(offset) }
        }

        // SAFETY helper: register section base is page-aligned and each 28-byte
        // record's 4-byte fields are 4-byte aligned per the driver contract
        // (behavior.md A.6/A.7); offsets passed here are multiples of 4.
        #[allow(clippy::cast_ptr_alignment)]
        fn read_register_u32(ptr: *mut u8, offset: usize) -> u32 {
            // SAFETY: `ptr + offset` is valid mapped, 4-byte-aligned register memory.
            unsafe { ptr.add(offset).cast::<u32>().read_volatile() }
        }

        #[allow(clippy::cast_ptr_alignment)]
        fn write_register_u32(ptr: *mut u8, offset: usize, value: u32) {
            // SAFETY: `ptr + offset` is valid mapped, 4-byte-aligned register memory.
            unsafe {
                ptr.add(offset).cast::<u32>().write_volatile(value);
            }
        }

        fn read_register_consistent(&self) -> Option<SarRegisterRecord> {
            let ptr = self.register_ptr();
            for _ in 0..4 {
                let generation = Self::read_register_u32(ptr, 0);
                let position = Self::read_register_u32(ptr, 4);
                let buffer_offset = Self::read_register_u32(ptr, 12);
                let buffer_size = Self::read_register_u32(ptr, 16);
                let notification_count = Self::read_register_u32(ptr, 20);
                let active_channels = Self::read_register_u32(ptr, 24);
                std::sync::atomic::fence(Ordering::SeqCst);
                let generation2 = Self::read_register_u32(ptr, 0);
                if generation == generation2 {
                    return Some(SarRegisterRecord {
                        generation,
                        position,
                        buffer_offset,
                        buffer_size,
                        notification_count,
                        active_channels,
                    });
                }
            }
            None
        }

        fn drain_events(
            &mut self,
            status: &Arc<Mutex<SarEndpointStatus>>,
        ) -> Result<(), SinkError> {
            self.wait.poll(self.control.0)?;
            for (handle, associated) in self.wait.take_batch() {
                let (index, generation) = sar_event_associated_data(associated);
                let owned = OwnedHandle(handle);
                if index != self.endpoint_index {
                    // Not this endpoint's event; dropping the guard closes it.
                    continue;
                }
                self.event_handle = Some(owned);
                self.event_generation = generation;
                let mut guard = lock_status(status);
                guard.notification_events = guard.notification_events.saturating_add(1);
            }
            Ok(())
        }

        fn tick(&mut self, pcm: &PcmQueue, status: &Arc<Mutex<SarEndpointStatus>>) {
            let Some(record) = self.read_register_consistent() else {
                return;
            };
            {
                let mut guard = lock_status(status);
                guard.stream_running = record.is_running();
                guard.active_channels = record.active_channels;
                guard.buffer_size = record.buffer_size;
                guard.notification_count = record.notification_count;
            }
            let Some(plan) = plan_sar_period(
                &record,
                self.register_base,
                SAR_PERIOD_SIZE_BYTES,
                SAR_SAMPLE_SIZE,
            ) else {
                return;
            };
            let frames = usize::try_from(SAR_PERIOD_FRAMES).unwrap_or(0);
            let mut samples = [0i16; SAR_PERIOD_FRAMES as usize];
            let underrun = pop_sar_period(pcm, &mut samples[..frames]);
            if underrun > 0 {
                let mut guard = lock_status(status);
                guard.underrun_periods = guard.underrun_periods.saturating_add(1);
            }
            let channels = usize::try_from(plan.active_channels).unwrap_or(1).max(1);
            let buf_size = u64::from(plan.buffer_size);
            let buffer_base_offset = u64::from(plan.buffer_offset);
            for (frame, sample) in samples[..frames].iter().enumerate() {
                let bytes = sample.to_le_bytes();
                for channel in 0..channels {
                    let rel = (u64::from(plan.start).saturating_add(
                        (frame.saturating_mul(channels).saturating_add(channel) * 2) as u64,
                    )) % buf_size;
                    let offset = buffer_base_offset.saturating_add(rel);
                    // SAFETY: offset is < register_base and the section is at
                    // least register_base bytes; copy 2 PCM16 bytes.
                    unsafe {
                        ptr::copy_nonoverlapping(
                            bytes.as_ptr(),
                            self.section.add(usize::try_from(offset).unwrap_or(0)),
                            2,
                        );
                    }
                }
            }
            std::sync::atomic::fence(Ordering::SeqCst);
            let ptr = self.register_ptr();
            let generation2 = Self::read_register_u32(ptr, 0);
            if generation2 != record.generation {
                return;
            }
            Self::write_register_u32(ptr, 4, plan.next_position);
            let notify = plan.crosses_end || plan.crosses_middle;
            if notify {
                if let Some(event) = self.event_handle.as_ref() {
                    if sar_generation_matches_event(record.generation, self.event_generation) {
                        // SAFETY: event handle was returned by the driver's
                        // wait-events request for this process and is owned
                        // by `self.event_handle`.
                        unsafe {
                            let _ = SetEvent(event.0);
                        }
                    }
                }
            }
            let mut guard = lock_status(status);
            guard.periods_fed = guard.periods_fed.saturating_add(1);
        }
    }

    fn fill_utf16(buffer: &mut [u16; 64], text: &str) -> Result<(), SinkError> {
        let mut count = 0usize;
        for unit in text.encode_utf16() {
            if count >= buffer.len().saturating_sub(1) {
                return Err(SinkError::Sar(
                    "UTF-16 string exceeds 63 code units".to_owned(),
                ));
            }
            buffer[count] = unit;
            count = count.saturating_add(1);
        }
        buffer[count] = 0;
        Ok(())
    }

    // Thread entry owns its captured config/queue/status/driver handle for the
    // lifetime of the endpoint thread; references would require lifetime
    // plumbing through `thread::spawn`'s 'static closure.
    #[allow(clippy::needless_pass_by_value)]
    fn thread_main(
        config: SarEndpointConfig,
        pcm: PcmQueue,
        status: Arc<Mutex<SarEndpointStatus>>,
        stop: Arc<AtomicBool>,
        ready: mpsc::SyncSender<Result<(), SinkError>>,
    ) {
        let layout = SarBufferLayout::paw_default();
        let mut device = match Device::open(&config, layout, &status) {
            Ok(device) => {
                let _ = ready.send(Ok(()));
                device
            }
            Err(err) => {
                let _ = ready.send(Err(err));
                return;
            }
        };
        let result = run_loop(&mut device, &pcm, &status, &stop);
        if let Err(err) = result {
            let mut guard = lock_status(&status);
            guard.last_error = Some(err.to_string());
        }
        drop(device);
    }

    fn run_loop(
        device: &mut Device,
        pcm: &PcmQueue,
        status: &Arc<Mutex<SarEndpointStatus>>,
        stop: &AtomicBool,
    ) -> Result<(), SinkError> {
        let period = Duration::from_millis(10);
        let mut next_tick = Instant::now() + period;
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            device.drain_events(status)?;
            let now = Instant::now();
            if now >= next_tick {
                device.tick(pcm, status);
                next_tick += period;
                if now > next_tick + period.saturating_mul(50) {
                    next_tick = now + period;
                }
            } else {
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use phone_as_webcam_media::PcmQueue;

    use super::{
        plan_sar_period,
        pop_sar_period,
        sar_display_name,
        sar_display_names,
        sar_endpoint_id,
        sar_event_associated_data,
        sar_generation_matches_event,
        SarBufferLayout,
        SarEndpointConfig,
        SarRegisterRecord,
        SAR_DEFAULT_DEVICE_NAME,
        SAR_MAX_NAME_UTF16_UNITS,
        SAR_NAME_PREFIX,
        SAR_PERIOD_SIZE_BYTES,
        SAR_REGISTER_TABLE_BYTES,
        SAR_SAMPLE_SIZE,
    };

    fn running_record(position: u32, buffer_size: u32, notif: u32) -> SarRegisterRecord {
        SarRegisterRecord {
            generation: 0b1011,
            position,
            buffer_offset: 0,
            buffer_size,
            notification_count: notif,
            active_channels: 1,
        }
    }

    #[test]
    fn display_name_prefix_fallback_and_truncation() {
        assert_eq!(sar_display_name("Pixel 7"), "P.A.W: Pixel 7");
        assert_eq!(
            sar_display_name("   \t "),
            format!("{SAR_NAME_PREFIX}{SAR_DEFAULT_DEVICE_NAME}")
        );
        let long = "x".repeat(100);
        let out = sar_display_name(&long);
        assert_eq!(out.encode_utf16().count(), SAR_MAX_NAME_UTF16_UNITS);
        assert!(out.starts_with(SAR_NAME_PREFIX));
        assert!(out.chars().all(|c| !c.is_control()));
    }

    #[test]
    fn display_names_disambiguate_deterministically() {
        let names = vec![
            "Pixel 7".to_owned(),
            "Pixel 7".to_owned(),
            "Pixel 8".to_owned(),
        ];
        let out = sar_display_names(&names);
        assert_eq!(out[0], "P.A.W: Pixel 7");
        assert_eq!(out[1], "P.A.W: Pixel 7 (2)");
        assert_eq!(out[2], "P.A.W: Pixel 8");
        assert_eq!(out, sar_display_names(&names));
        assert!(out
            .iter()
            .all(|n| n.encode_utf16().count() <= SAR_MAX_NAME_UTF16_UNITS));
    }

    #[test]
    fn endpoint_id_is_stable_safe_and_fits() {
        let a = sar_endpoint_id(b"device-a", 0);
        assert_eq!(a, sar_endpoint_id(b"device-a", 0));
        assert_ne!(a, sar_endpoint_id(b"device-b", 0));
        assert_ne!(a, sar_endpoint_id(b"device-a", 1));
        assert!(!a.contains('/') && !a.contains('\\'));
        assert!(a.encode_utf16().count() <= 63);
        let config = SarEndpointConfig::for_device("Pixel 7", b"uid", 0);
        assert!(config.validate().is_ok());
        assert_eq!(config.name, "P.A.W: Pixel 7");
        let bad = SarEndpointConfig {
            id: "a/b".to_owned(),
            name: "ok".to_owned(),
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn layout_validation_matches_sar_ranges() {
        assert!(SarBufferLayout::paw_default().validate().is_ok());
        let mut bad = SarBufferLayout::paw_default();
        bad.buffer_size = 0;
        assert!(bad.validate().is_err());
        let mut bad = SarBufferLayout::paw_default();
        bad.sample_rate = 7_999;
        assert!(bad.validate().is_err());
        let mut bad = SarBufferLayout::paw_default();
        bad.period_size_bytes = bad.buffer_size + 1;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn register_record_round_trip_and_plan() {
        let rec = running_record(0, 3_840, 2);
        let parsed = SarRegisterRecord::parse(&rec.encode()).expect("record parse");
        assert_eq!(parsed, rec);
        let plan =
            plan_sar_period(&rec, 1_048_576, SAR_PERIOD_SIZE_BYTES, SAR_SAMPLE_SIZE).expect("plan");
        assert_eq!(plan.step, 960);
        assert_eq!(plan.next_position, 960);
        assert_eq!(plan.first_chunk, 960);
        assert!(!plan.crosses_end && !plan.crosses_middle);
    }

    #[test]
    fn plan_rejects_untrusted_register_values() {
        let mut rec = running_record(0, 3_840, 2);
        rec.active_channels = 0;
        assert!(plan_sar_period(&rec, 1_048_576, SAR_PERIOD_SIZE_BYTES, SAR_SAMPLE_SIZE).is_none());
        let mut rec = running_record(0, 3_840, 2);
        rec.buffer_offset = 1_048_000;
        assert!(plan_sar_period(&rec, 1_048_576, SAR_PERIOD_SIZE_BYTES, SAR_SAMPLE_SIZE).is_none());
        let mut rec = running_record(0, 3_840, 2);
        rec.generation = 0;
        assert!(plan_sar_period(&rec, 1_048_576, SAR_PERIOD_SIZE_BYTES, SAR_SAMPLE_SIZE).is_none());
        let rec = running_record(0, 100, 2);
        assert!(plan_sar_period(&rec, 1_048_576, SAR_PERIOD_SIZE_BYTES, SAR_SAMPLE_SIZE).is_none());
    }

    #[test]
    fn plan_wraps_and_marks_notifications() {
        let buf = 3_840;
        let rec = running_record(2_880, buf, 2);
        let plan = plan_sar_period(
            &rec,
            SAR_REGISTER_TABLE_BYTES,
            SAR_PERIOD_SIZE_BYTES,
            SAR_SAMPLE_SIZE,
        )
        .expect("plan");
        assert!(plan.crosses_end);
        assert!(!plan.crosses_middle);
        assert_eq!(plan.next_position, 0);
        assert_eq!(plan.second_chunk, 0);
        let rec = running_record(960, buf, 2);
        let plan = plan_sar_period(
            &rec,
            SAR_REGISTER_TABLE_BYTES,
            SAR_PERIOD_SIZE_BYTES,
            SAR_SAMPLE_SIZE,
        )
        .expect("plan");
        assert!(plan.crosses_middle);
        assert!(!plan.crosses_end);
    }

    #[test]
    fn event_generation_matches_counter_and_index() {
        assert!(sar_generation_matches_event(0b1011, 0b1010));
        assert!(!sar_generation_matches_event(0b1011, 0b1100));
        let associated = (2u64 << 32) | 0b1010u64;
        assert_eq!(sar_event_associated_data(associated), (2, 0b1010));
    }

    #[test]
    fn pop_period_fills_underrun_silence() {
        let queue = PcmQueue::new(8);
        let _ = queue.push_samples(&[100, 200]);
        let mut out = [7i16; 4];
        let underrun = pop_sar_period(&queue, &mut out);
        assert_eq!(out, [100, 200, 0, 0]);
        assert_eq!(underrun, 2);
    }
}
