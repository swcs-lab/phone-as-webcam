//! macOS virtual-microphone PCM publisher.
//!
//! The clean-room `PhoneAsWebcamMic.driver` Audio Server Plug-in creates a POSIX
//! shared-memory ring named `/pawaudio<index>` and exposes it as the
//! `P.A.W. Microphone` input device. The host only attaches to an existing
//! segment (retrying lazily) and publishes 48 kHz mono float32 samples. The
//! layout is deliberately lock-free and single-writer/single-reader:
//!
//! ```text
//! offset  size  field
//! 0       4     magic = 0x50415741 ("PAWA" little-endian)
//! 4       4     version = 2
//! 8       4     sample_rate = 48000
//! 12      4     channels = 1
//! 16      4     capacity_frames = 48000
//! 20      4     flags (bit 0 = host streaming enabled)
//! 24      4     write_pos: monotonic count of mono frames ever written
//! 28      36    reserved (zero)
//! 64      ...   float32 ring[capacity_frames]; index = logical % capacity
//! ```
//!
//! The writer stores samples into the ring before publishing a new
//! `write_pos` with release ordering; the plug-in loads it with acquire
//! ordering and drops old data when the writer laps it.

use crate::error::SinkError;

/// Prefix of the virtual-microphone POSIX shared-memory object.
pub const MAC_AUDIO_SHM_PREFIX: &str = "/pawaudio";
/// Sample rate of the ring (Hz).
pub const MAC_AUDIO_SAMPLE_RATE: u32 = 48_000;
/// Channel count of the ring.
pub const MAC_AUDIO_CHANNELS: u32 = 1;
/// Default ring capacity in mono frames (1 second).
pub const MAC_AUDIO_CAPACITY_FRAMES: u32 = 48_000;
/// Shared-memory header magic `"PAWA"` little-endian.
pub const MAC_AUDIO_MAGIC: u32 = 0x5041_5741;
/// Shared-memory layout version.
pub const MAC_AUDIO_VERSION: u32 = 2;
/// Fixed header size in bytes.
pub const MAC_AUDIO_HEADER_SIZE: usize = 64;

const OFF_MAGIC: usize = 0;
const OFF_VERSION: usize = 4;
const OFF_SAMPLE_RATE: usize = 8;
const OFF_CHANNELS: usize = 12;
const OFF_CAPACITY: usize = 16;
const OFF_FLAGS: usize = 20;
const OFF_WRITE_POS: usize = 24;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const FLAG_STREAMING: u32 = 1;
const MIN_CAPACITY_FRAMES: u32 = 1_024;
const MAX_CAPACITY_FRAMES: u32 = 48_000 * 4;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

/// POSIX shared-memory name for `device_index` (0..=3).
///
/// # Errors
///
/// Returns [`SinkError::SharedMemory`] when `device_index` is greater than 3.
pub fn mac_audio_shm_name(device_index: u32) -> Result<String, SinkError> {
    if device_index > 3 {
        return Err(SinkError::SharedMemory(format!(
            "virtual microphone device index {device_index} is outside 0..=3"
        )));
    }
    Ok(format!("{MAC_AUDIO_SHM_PREFIX}{device_index}"))
}

/// Total mapping size for a ring of `capacity_frames` mono float32 frames.
///
/// # Errors
///
/// Returns [`SinkError::SharedMemory`] when the capacity is outside the
/// contract range.
pub fn mac_audio_mapping_size(capacity_frames: u32) -> Result<usize, SinkError> {
    if !(MIN_CAPACITY_FRAMES..=MAX_CAPACITY_FRAMES).contains(&capacity_frames) {
        return Err(SinkError::SharedMemory(format!(
            "virtual microphone ring capacity {capacity_frames} is outside {MIN_CAPACITY_FRAMES}..={MAX_CAPACITY_FRAMES}"
        )));
    }
    let header_size = u32::try_from(MAC_AUDIO_HEADER_SIZE)
        .map_err(|_| SinkError::SharedMemory("audio header size overflow".to_owned()))?;
    let bytes = capacity_frames
        .checked_mul(4)
        .and_then(|ring| ring.checked_add(header_size))
        .ok_or_else(|| SinkError::SharedMemory("audio ring size overflow".to_owned()))?;
    usize::try_from(bytes)
        .map_err(|_| SinkError::SharedMemory("audio ring size does not fit usize".to_owned()))
}

/// Build the initial 64-byte header for a freshly created segment.
#[must_use]
pub fn mac_audio_header() -> [u8; MAC_AUDIO_HEADER_SIZE] {
    let mut header = [0u8; MAC_AUDIO_HEADER_SIZE];
    header[OFF_MAGIC..OFF_MAGIC + 4].copy_from_slice(&MAC_AUDIO_MAGIC.to_le_bytes());
    header[OFF_VERSION..OFF_VERSION + 4].copy_from_slice(&MAC_AUDIO_VERSION.to_le_bytes());
    header[OFF_SAMPLE_RATE..OFF_SAMPLE_RATE + 4]
        .copy_from_slice(&MAC_AUDIO_SAMPLE_RATE.to_le_bytes());
    header[OFF_CHANNELS..OFF_CHANNELS + 4].copy_from_slice(&MAC_AUDIO_CHANNELS.to_le_bytes());
    header[OFF_CAPACITY..OFF_CAPACITY + 4]
        .copy_from_slice(&MAC_AUDIO_CAPACITY_FRAMES.to_le_bytes());
    header[OFF_FLAGS..OFF_FLAGS + 4].copy_from_slice(&0u32.to_le_bytes());
    header[OFF_WRITE_POS..OFF_WRITE_POS + 4].copy_from_slice(&0u32.to_le_bytes());
    header
}

/// Writer side of the virtual-microphone ring. Attaches lazily when the HAL
/// plug-in's segment exists; before that, PCM writes are accepted and dropped.
pub struct MacAudioPublisher {
    #[cfg(target_os = "macos")]
    inner: macos::Inner,
    #[cfg(not(target_os = "macos"))]
    device_index: u32,
}

impl MacAudioPublisher {
    /// Create a publisher for `device_index` (0..=3). The segment is attached
    /// lazily on the first write attempt (and retried at most twice a second).
    #[must_use]
    pub fn new(device_index: u32) -> Self {
        #[cfg(target_os = "macos")]
        {
            Self {
                inner: macos::Inner::new(device_index),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self { device_index }
        }
    }

    /// True once the shared-memory segment is mapped.
    #[must_use]
    pub fn is_attached(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.inner.is_attached()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = self.device_index;
            false
        }
    }

    /// Publish decoded 48 kHz mono i16 PCM. Samples are converted to float32
    /// normalized to `-1.0..=1.0` and written into the ring; if the plug-in
    /// segment is not present this is a silent no-op (the host retries lazily).
    pub fn write_pcm(&mut self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            self.inner.write_pcm(samples);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = samples;
        }
    }

    /// Update the streaming-enable flag (`flags` bit 0) the plug-in reads.
    pub fn set_streaming(&mut self, enabled: bool) {
        #[cfg(target_os = "macos")]
        {
            self.inner.set_streaming(enabled);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = enabled;
        }
    }
}

impl Drop for MacAudioPublisher {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.inner.set_streaming(false);
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        ffi::CString,
        ptr,
        sync::atomic::{
            AtomicU32,
            Ordering,
        },
        time::Instant,
    };

    use super::{
        mac_audio_mapping_size,
        mac_audio_shm_name,
        FLAG_STREAMING,
        MAC_AUDIO_CHANNELS,
        MAC_AUDIO_MAGIC,
        MAC_AUDIO_SAMPLE_RATE,
        MAC_AUDIO_VERSION,
        OFF_CAPACITY,
        OFF_CHANNELS,
        OFF_FLAGS,
        OFF_MAGIC,
        OFF_SAMPLE_RATE,
        OFF_VERSION,
        OFF_WRITE_POS,
        RETRY_INTERVAL,
    };
    use crate::error::SinkError;

    struct Mapping {
        ptr: *mut u8,
        len: usize,
    }

    // SAFETY: the mapping is exclusively owned by the publisher, which is
    // moved to one writer thread; cross-process exchange uses the atomic
    // header fields and single-writer ring contract.
    #[allow(unsafe_code)]
    unsafe impl Send for Mapping {}

    #[allow(unsafe_code)]
    impl Mapping {
        /// Attach to an existing segment created by the HAL plug-in.
        fn attach(name: &str) -> Result<Self, SinkError> {
            let c_name = CString::new(name)
                .map_err(|_| SinkError::SharedMemory("invalid audio shm name".to_owned()))?;
            // SAFETY: `c_name` is a valid NUL-terminated string. O_RDWR does
            // not create the segment; the plug-in owns its lifecycle.
            let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDWR, 0) };
            if fd < 0 {
                return Err(SinkError::SharedMemory(format!(
                    "attach '{name}': {}",
                    std::io::Error::last_os_error()
                )));
            }
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: `fd` is a valid descriptor and `stat` is a valid
            // out-pointer for the duration of the call.
            if unsafe { libc::fstat(fd, &raw mut stat) } != 0 {
                let err = std::io::Error::last_os_error();
                // SAFETY: `fd` was opened above and is not used afterwards.
                unsafe { libc::close(fd) };
                return Err(SinkError::SharedMemory(format!("stat '{name}': {err}")));
            }
            let len = usize::try_from(stat.st_size).unwrap_or(0);
            if len < super::MAC_AUDIO_HEADER_SIZE {
                // SAFETY: `fd` was opened above and is not used afterwards.
                unsafe { libc::close(fd) };
                return Err(SinkError::SharedMemory(format!(
                    "audio shm '{name}' is too small ({len} bytes)"
                )));
            }
            // SAFETY: `fd` is valid; `len` comes from fstat; mapping is
            // shared read/write and checked against MAP_FAILED below.
            let raw = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            };
            // The mapping remains valid after close; close the descriptor now.
            // SAFETY: `fd` is open and not used after this call.
            unsafe { libc::close(fd) };
            if raw == libc::MAP_FAILED || raw.is_null() {
                return Err(SinkError::SharedMemory(format!(
                    "map '{name}': {}",
                    std::io::Error::last_os_error()
                )));
            }
            let mapping = Self {
                ptr: raw.cast::<u8>(),
                len,
            };
            mapping.validate()?;
            Ok(mapping)
        }

        fn validate(&self) -> Result<(), SinkError> {
            let header = self.load(OFF_MAGIC);
            if header != MAC_AUDIO_MAGIC {
                return Err(SinkError::SharedMemory(format!(
                    "audio shm has invalid magic 0x{header:08x}"
                )));
            }
            let version = self.load(OFF_VERSION);
            if version != MAC_AUDIO_VERSION {
                return Err(SinkError::SharedMemory(format!(
                    "audio shm version {version} is not {MAC_AUDIO_VERSION}"
                )));
            }
            let rate = self.load(OFF_SAMPLE_RATE);
            let channels = self.load(OFF_CHANNELS);
            let capacity = self.load(OFF_CAPACITY);
            if rate != MAC_AUDIO_SAMPLE_RATE || channels != MAC_AUDIO_CHANNELS {
                return Err(SinkError::SharedMemory(format!(
                    "audio shm format {rate} Hz/{channels} ch is not 48000 Hz/1 ch"
                )));
            }
            let expected = mac_audio_mapping_size(capacity)?;
            if self.len < expected {
                return Err(SinkError::SharedMemory(format!(
                    "audio shm is {} bytes, expected at least {expected} for {capacity} frames",
                    self.len
                )));
            }
            Ok(())
        }

        #[allow(clippy::cast_ptr_alignment)]
        fn atomic(&self, offset: usize) -> &AtomicU32 {
            debug_assert!(offset.is_multiple_of(4) && offset + 4 <= self.len);
            // SAFETY: mapping is page aligned and valid for `self.len` bytes;
            // all header offsets are 4-byte aligned constants validated above.
            #[allow(unsafe_code)]
            unsafe {
                &*self.ptr.add(offset).cast::<AtomicU32>()
            }
        }

        fn load(&self, offset: usize) -> u32 {
            self.atomic(offset).load(Ordering::Acquire)
        }

        fn store(&self, offset: usize, value: u32, ordering: Ordering) {
            self.atomic(offset).store(value, ordering);
        }

        fn capacity(&self) -> u32 {
            self.load(OFF_CAPACITY)
        }

        fn write_ring_sample(&self, index: u32, bits: u32) {
            let capacity = self.capacity();
            let slot = index % capacity.max(1);
            let offset = super::MAC_AUDIO_HEADER_SIZE + (slot as usize) * 4;
            debug_assert!(offset + 4 <= self.len);
            // Offset is validated by the ring-capacity check in `validate()`;
            // the single writer owns this slot until it publishes write_pos.
            self.atomic(offset).store(bits, Ordering::Relaxed);
        }
    }

    #[allow(unsafe_code)]
    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: mapping was obtained from mmap with `self.len` bytes and
            // is not used after this call.
            #[allow(unsafe_code)]
            unsafe {
                libc::munmap(self.ptr.cast::<libc::c_void>(), self.len);
            }
        }
    }

    pub(super) struct Inner {
        name: Result<String, SinkError>,
        mapping: Option<Mapping>,
        write_pos: u32,
        streaming: bool,
        last_attempt: Option<Instant>,
    }

    impl Inner {
        pub(super) fn new(device_index: u32) -> Self {
            Self {
                name: mac_audio_shm_name(device_index),
                mapping: None,
                write_pos: 0,
                streaming: true,
                last_attempt: None,
            }
        }

        pub(super) const fn is_attached(&self) -> bool {
            self.mapping.is_some()
        }

        fn ensure_attached(&mut self) {
            if self.mapping.is_some() {
                return;
            }
            let now = Instant::now();
            if self
                .last_attempt
                .is_some_and(|at| now.duration_since(at) < RETRY_INTERVAL)
            {
                return;
            }
            self.last_attempt = Some(now);
            let Ok(name) = &self.name else {
                return;
            };
            let name = name.clone();
            if let Ok(mapping) = Mapping::attach(&name) {
                self.write_pos = mapping.load(OFF_WRITE_POS);
                println!("[audio-vmic] attached macOS microphone shm \"{name}\"");
                self.mapping = Some(mapping);
                self.apply_streaming_flag();
            }
            // Otherwise the HAL plug-in may not be installed or coreaudiod may
            // still be starting; retry quietly from future writes.
        }

        fn apply_streaming_flag(&mut self) {
            let Some(mapping) = self.mapping.as_ref() else {
                return;
            };
            let flags = mapping.load(OFF_FLAGS);
            let desired = if self.streaming {
                flags | FLAG_STREAMING
            } else {
                flags & !FLAG_STREAMING
            };
            if desired != flags {
                mapping.store(OFF_FLAGS, desired, Ordering::Release);
            }
        }

        pub(super) fn set_streaming(&mut self, enabled: bool) {
            self.streaming = enabled;
            if self.mapping.is_none() && enabled {
                self.last_attempt = None;
                self.ensure_attached();
            }
            self.apply_streaming_flag();
        }

        pub(super) fn write_pcm(&mut self, samples: &[i16]) {
            self.ensure_attached();
            let Some(mapping) = self.mapping.as_ref() else {
                return;
            };
            let mut pos = self.write_pos;
            for &sample in samples {
                let normalized = (f32::from(sample) / 32768.0).clamp(-1.0, 1.0);
                mapping.write_ring_sample(pos, normalized.to_bits());
                pos = pos.wrapping_add(1);
            }
            self.write_pos = pos;
            // Release publishes all ring stores before the new write position.
            mapping.store(OFF_WRITE_POS, pos, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shm_names_and_header_contract() {
        assert_eq!(mac_audio_shm_name(0).unwrap(), "/pawaudio0");
        assert_eq!(mac_audio_shm_name(3).unwrap(), "/pawaudio3");
        assert!(mac_audio_shm_name(4).is_err());
        assert_eq!(
            mac_audio_mapping_size(MAC_AUDIO_CAPACITY_FRAMES).unwrap(),
            64 + 48_000 * 4
        );
        assert!(mac_audio_mapping_size(0).is_err());
        let header = mac_audio_header();
        assert_eq!(&header[0..4], &MAC_AUDIO_MAGIC.to_le_bytes());
        assert_eq!(&header[4..8], &MAC_AUDIO_VERSION.to_le_bytes());
        assert_eq!(&header[8..12], &48_000u32.to_le_bytes());
        assert_eq!(&header[12..16], &1u32.to_le_bytes());
        assert_eq!(&header[16..20], &48_000u32.to_le_bytes());
        assert_eq!(&header[20..24], &0u32.to_le_bytes());
        assert_eq!(&header[24..28], &0u32.to_le_bytes());
    }
}
