//! Triple-buffered canonical NV12 shared-memory frame publisher.
//!
//! Layout (native little-endian; all header fields are atomics):
//!
//! ```text
//! offset  size  field
//! 0       4     magic = 0x4952_4E46 ("IRNF")
//! 4       4     version = 1
//! 8       4     width (even)
//! 12      4     height (even)
//! 16      4     pixel_format (0 = NV12 tightly packed)
//! 20      4     slot_count (= 3)
//! 24      4     slot_size  (= width*height*3/2)
//! 28      4     slot_stride (slot_size rounded up to 64)
//! 32      4     slots_offset (= 64)
//! 36      4     reserved
//! 40      4     state: packed `(middle << 2) | reader_slot` (2 bits each;
//!               initial value `(1 << 2) | 2 = 6`)
//! 44      4     reserved
//! 48      4     slot_seq[0] (0 = never published)
//! 52      4     slot_seq[1]
//! 56      4     slot_seq[2]
//! 60      4     reserved
//! 64      ...   slot[0], slot[1], slot[2] (each slot_stride bytes, 64-byte aligned)
//! ```
//!
//! Protocol (single writer, single reader): lock-free triple buffer whose
//! shared ownership word packs both `middle` (`m`) and the reader's slot (`r`)
//! into one atomic `state = (m << 2) | r`, updated via compare-exchange.
//!
//! - The writer owns a local `write_slot` (`w`); the reader owns a local
//!   `read_slot` (`r`). Initially `(w, m, r) = (0, 1, 2)`.
//! - Writer: write frame bytes into slot `w`, store `slot_seq[w] = seq`
//!   (release), then CAS-loop on `state` replacing `m` with `w` while preserving
//!   `r` (`desired = (w << 2) | r`). On success the old `m` becomes the next
//!   `w`; the new frame is published into `m`. If the reader swapped
//!   concurrently the CAS fails and the writer retries using the new `(m, r)`.
//! - Reader: CAS-loop on `state` swapping `m` and `r` atomically
//!   (`desired = (r << 2) | m`); on success the old `m` becomes the reader's
//!   local `r` and the old `r` becomes the new shared `m`. Load `slot_seq[r]`
//!   (acquire); if newer than the last returned sequence, copy slot `r`;
//!   otherwise return `Ok(None)` (an older/stale slot, harmless).
//! - Every successful writer/reader CAS preserves the invariant that `w`, `m`
//!   and `r` are a permutation of `{0, 1, 2}`: the writer only writes `w`, the
//!   reader only reads `r`, and `w != r` always. All state updates use
//!   `SeqCst` CAS plus release/acquire slot sequences, so data copies are
//!   visible before a reader accepts a frame and prior reader reads
//!   happen-before a later writer overwrite of that slot.
//! - Reader reconnect/crash safety: the shared state word always records the
//!   reader's currently owned slot (`r`), atomically with `m`. A new reader
//!   adopts `r` from `state` at open, so dropping or even hard-killing a reader
//!   and reconnecting another cannot lose a slot or break the invariant.
//! - Skipped frames: if the writer publishes several times before the reader
//!   swaps, older frames are overwritten by the writer and the reader receives
//!   the latest one from `m`.
//! - Single reader: [`ShmFrameReader::open`] takes an exclusive OS file lock
//!   keyed by the mapping name (`<lock-dir>/<name>.lock`, see
//!   [`reader_lock_dir`]) so a second concurrent reader (same or another
//!   process) is rejected. The OS releases the lock if the process exits/crashes.
//!
//! Slots contain tightly packed NV12 frames (`width * height` Y bytes then
//! `width * height / 2` interleaved U/V bytes).

use std::{
    fs::{
        File,
        OpenOptions,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::atomic::{
        AtomicU32,
        AtomicU64,
        Ordering,
    },
    time::{
        Duration,
        Instant,
        SystemTime,
        UNIX_EPOCH,
    },
};

use fs2::FileExt;
use phone_as_webcam_media::PixelFormat;

use crate::error::SinkError;

/// Magic value at header offset 0 ("IRNF" little-endian).
pub const SHM_MAGIC: u32 = 0x4952_4E46;
/// Shared-memory layout version.
pub const SHM_VERSION: u32 = 1;
/// Number of frame slots (classic triple buffer).
pub const SHM_SLOT_COUNT: u32 = 3;
/// Header size in bytes (also the slot data offset).
pub const SHM_HEADER_SIZE: usize = 64;

const PIXEL_FORMAT_NV12: u32 = 0;
const INITIAL_WRITE_SLOT: u32 = 0;
const INITIAL_MIDDLE_SLOT: u32 = 1;
const INITIAL_READ_SLOT: u32 = 2;
const INITIAL_STATE: u32 = pack_state(INITIAL_MIDDLE_SLOT, INITIAL_READ_SLOT);
const MAX_DIMENSION: u32 = 8_192;

const OFF_MAGIC: usize = 0;
const OFF_VERSION: usize = 4;
const OFF_WIDTH: usize = 8;
const OFF_HEIGHT: usize = 12;
const OFF_PIXEL_FORMAT: usize = 16;
const OFF_SLOT_COUNT: usize = 20;
const OFF_SLOT_SIZE: usize = 24;
const OFF_SLOT_STRIDE: usize = 28;
const OFF_SLOTS_OFFSET: usize = 32;
#[cfg_attr(not(unix), allow(dead_code))]
const OFF_OWNER_PID: usize = 36;
const OFF_STATE: usize = 40;
const OFF_SLOT_SEQ_BASE: usize = 48;

const fn pack_state(middle: u32, reader: u32) -> u32 {
    ((middle & 0x3) << 2) | (reader & 0x3)
}

const fn state_middle(state: u32) -> u32 {
    (state >> 2) & 0x3
}

const fn state_reader(state: u32) -> u32 {
    state & 0x3
}

/// True when `state` uses only the lower 4 bits and packs a valid permutation
/// pair `(middle, reader)` of distinct slot indices in `0..3`.
const fn valid_state(state: u32) -> bool {
    if state & !0xF != 0 {
        return false;
    }
    let middle = state_middle(state);
    let reader = state_reader(state);
    middle < SHM_SLOT_COUNT && reader < SHM_SLOT_COUNT && middle != reader
}

const fn next_seq(seq: u32) -> u32 {
    if seq == u32::MAX {
        1
    } else {
        seq + 1
    }
}

/// True when `seq` is strictly newer than `last` in a wrapping u32 sequence.
/// Sequence 0 means "never published" and is never newer.
const fn seq_is_newer(seq: u32, last: u32) -> bool {
    if seq == 0 {
        return false;
    }
    if last == 0 {
        return true;
    }
    let diff = seq.wrapping_sub(last);
    diff != 0 && diff < 0x8000_0000
}

fn is_windows_reserved_name(name: &str) -> bool {
    // Windows device names are reserved case-insensitively and even with an
    // extension (`CON.txt`). Check the portion before the first dot.
    let base = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = base.as_bytes();
    bytes.len() == 4
        && (base.starts_with("COM") || base.starts_with("LPT"))
        && (b'1'..=b'9').contains(&bytes[3])
}

/// Validate a shared-memory mapping name (1-128 ASCII letters, digits, `_`,
/// `-`, `.`). Rejected if it ends with `.` (avoids Windows path normalization
/// aliases such as `.`, `..`, `foo.`) or uses a Windows reserved device name
/// (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`, with or without
/// an extension).
pub fn validate_shm_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 128
        || name.ends_with('.')
        || is_windows_reserved_name(name)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(format!(
            "invalid shared memory name '{name}' (use 1-128 ASCII chars: letters, digits, '_', '-', '.', not ending with '.', and not a Windows reserved device name)"
        ));
    }
    Ok(())
}

/// Directory holding per-mapping reader lock files. On Unix this prefers
/// `/dev/shm/phone-as-webcam-sinks-locks` (where `shared_memory` places mappings) so
/// processes with different `TMPDIR` values still share the lock; elsewhere
/// it uses `<temp>/phone-as-webcam-sinks-locks`.
#[must_use]
pub fn reader_lock_dir() -> PathBuf {
    #[cfg(unix)]
    {
        let dev_shm = PathBuf::from("/dev/shm");
        if dev_shm.is_dir() {
            return dev_shm.join("phone-as-webcam-sinks-locks");
        }
    }
    std::env::temp_dir().join("phone-as-webcam-sinks-locks")
}

/// Geometry/layout of an NV12 shared-memory frame buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShmLayout {
    pub width: u32,
    pub height: u32,
    pub slot_size: u32,
    pub slot_stride: u32,
    pub slots_offset: u32,
    pub total_size: usize,
}

impl ShmLayout {
    /// Compute the triple-buffered NV12 layout for `width` x `height`.
    pub fn nv12(width: u32, height: u32) -> Result<Self, SinkError> {
        if width == 0 || height == 0 {
            return Err(SinkError::Frame(
                "shared-memory frame dimensions must be non-zero".to_owned(),
            ));
        }
        if !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(SinkError::Frame(format!(
                "NV12 dimensions must be even, got {width}x{height}"
            )));
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(SinkError::Frame(format!(
                "frame dimensions {width}x{height} exceed maximum {MAX_DIMENSION}"
            )));
        }
        let pixels = u64::from(width) * u64::from(height);
        let slot_size_u64 = pixels + pixels / 2;
        let slot_size = u32::try_from(slot_size_u64)
            .map_err(|_| SinkError::Frame("frame size overflow".to_owned()))?;
        let stride_u64 = (u64::from(slot_size) + 63) & !63;
        let slot_stride = u32::try_from(stride_u64)
            .map_err(|_| SinkError::Frame("slot stride overflow".to_owned()))?;
        let slots_offset = u32::try_from(SHM_HEADER_SIZE)
            .map_err(|_| SinkError::Frame("header size overflow".to_owned()))?;
        let total = u64::from(slots_offset)
            .checked_add(u64::from(slot_stride) * u64::from(SHM_SLOT_COUNT))
            .ok_or_else(|| SinkError::Frame("shared memory size overflow".to_owned()))?;
        if total > u64::from(u32::MAX) {
            return Err(SinkError::Frame(
                "shared memory mapping exceeds u32 size".to_owned(),
            ));
        }
        let total_size = usize::try_from(total)
            .map_err(|_| SinkError::Frame("mapping size does not fit usize".to_owned()))?;
        Ok(Self {
            width,
            height,
            slot_size,
            slot_stride,
            slots_offset,
            total_size,
        })
    }

    fn slot_offset(&self, slot: u32) -> Result<usize, SinkError> {
        if slot >= SHM_SLOT_COUNT {
            return Err(SinkError::Frame(format!("invalid slot index {slot}")));
        }
        let base = usize::try_from(self.slots_offset)
            .map_err(|_| SinkError::Frame("slot offset overflow".to_owned()))?;
        let stride = usize::try_from(self.slot_stride)
            .map_err(|_| SinkError::Frame("slot stride overflow".to_owned()))?;
        let slot_index = usize::try_from(slot)
            .map_err(|_| SinkError::Frame("slot index overflow".to_owned()))?;
        let slot_size = usize::try_from(self.slot_size)
            .map_err(|_| SinkError::Frame("slot size overflow".to_owned()))?;
        let offset = slot_index
            .checked_mul(stride)
            .and_then(|delta| base.checked_add(delta))
            .ok_or_else(|| SinkError::Frame("slot offset overflow".to_owned()))?;
        if offset
            .checked_add(slot_size)
            .is_none_or(|end| end > self.total_size)
        {
            return Err(SinkError::Frame("slot extends past mapping".to_owned()));
        }
        Ok(offset)
    }
}

/// Thin wrapper over the OS shared-memory mapping. Raw-pointer access is
/// confined to the scoped `#[allow(unsafe_code)]` helper methods.
struct Mapping {
    ptr: *mut u8,
    len: usize,
    #[cfg(windows)]
    section_handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    file_handle: Option<windows_sys::Win32::Foundation::HANDLE>,
    #[cfg(unix)]
    unlink_name: Option<std::ffi::CString>,
}

// SAFETY: `Mapping` exclusively owns the shared-memory handle and view; raw
// pointer access is confined to its methods and cross-process/thread data
// exchange uses the atomic triple-buffer protocol and slot ownership rules.
// Moving ownership of a mapping (and its `&mut`-gated publisher/reader) to
// another thread does not create aliasing.
#[allow(unsafe_code)]
unsafe impl Send for Mapping {}

#[cfg(windows)]
#[allow(unsafe_code)]
mod os_shm {
    use std::{
        ffi::OsStr,
        fs,
        io,
        os::windows::ffi::OsStrExt,
        path::PathBuf,
        ptr,
    };

    use windows_sys::Win32::{
        Foundation::{
            CloseHandle,
            GetLastError,
            ERROR_ALREADY_EXISTS,
            GENERIC_READ,
            GENERIC_WRITE,
            HANDLE,
            INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{
            CreateFileW,
            CREATE_NEW,
            FILE_ATTRIBUTE_TEMPORARY,
            FILE_FLAG_DELETE_ON_CLOSE,
            FILE_SHARE_DELETE,
            FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
        System::Memory::{
            CreateFileMappingW,
            MapViewOfFile,
            OpenFileMappingW,
            UnmapViewOfFile,
            VirtualQuery,
            FILE_MAP_READ,
            FILE_MAP_WRITE,
            MEMORY_BASIC_INFORMATION,
            MEMORY_MAPPED_VIEW_ADDRESS,
            PAGE_READWRITE,
        },
    };

    use super::Mapping;
    use crate::error::SinkError;

    fn wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn backing_path(name: &str) -> Result<PathBuf, SinkError> {
        // Keep the `%TEMP%\shared_memory-rs\<name>` path so existing Windows
        // virtual-camera readers (`sinks/win-vcam/src/vcam_shm.cpp`) continue
        // to find the backing file identity unchanged.
        let dir = std::env::temp_dir().join("shared_memory-rs");
        fs::create_dir_all(&dir).map_err(|e| {
            SinkError::SharedMemory(format!("create SHM dir '{}': {e}", dir.display()))
        })?;
        Ok(dir.join(name))
    }

    fn map_and_query(mapping_handle: HANDLE, name: &str) -> Result<(*mut u8, usize), SinkError> {
        // SAFETY: `mapping_handle` is a valid, open file-mapping handle owned
        // by the caller; `MapViewOfFile` returns a null `Value` on failure.
        let view =
            unsafe { MapViewOfFile(mapping_handle, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0) };
        if view.Value.is_null() {
            let err = io::Error::last_os_error();
            return Err(SinkError::SharedMemory(format!(
                "MapViewOfFile '{name}': {err}"
            )));
        }
        let mut mbi = std::mem::MaybeUninit::<MEMORY_BASIC_INFORMATION>::zeroed();
        let mbi_size = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
        // SAFETY: `view.Value` is a freshly mapped base pointer and `mbi` is
        // valid writable storage of size `mbi_size`.
        let queried = unsafe { VirtualQuery(view.Value, mbi.as_mut_ptr(), mbi_size) };
        if queried == 0 {
            let err = io::Error::last_os_error();
            // SAFETY: `view` was successfully mapped above and is not used after unmap.
            unsafe {
                let _ = UnmapViewOfFile(view);
            }
            return Err(SinkError::SharedMemory(format!(
                "VirtualQuery '{name}': {err}"
            )));
        }
        // SAFETY: `VirtualQuery` succeeded and initialized `mbi`.
        let mbi = unsafe { mbi.assume_init() };
        Ok((view.Value.cast::<u8>(), mbi.RegionSize))
    }

    pub fn create(name: &str, size: usize) -> Result<Mapping, SinkError> {
        let path = backing_path(name)?;
        let wide_path = wide_null(path.as_os_str());
        let wide_name = wide_null(OsStr::new(name));
        let size_u64 = u64::try_from(size)
            .map_err(|_| SinkError::SharedMemory(format!("size overflow for '{name}'")))?;
        let size_high = u32::try_from(size_u64 >> 32).unwrap_or(0);
        let size_low = u32::try_from(size_u64 & u64::from(u32::MAX)).unwrap_or(0);

        // SAFETY: `wide_path` is NUL-terminated UTF-16; `CREATE_NEW` ensures we
        // do not overwrite an existing live host's backing file, and
        // `FILE_FLAG_DELETE_ON_CLOSE` cleans it up when the host exits.
        let file_handle = unsafe {
            CreateFileW(
                wide_path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                CREATE_NEW,
                FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE,
                ptr::null_mut(),
            )
        };
        if file_handle == INVALID_HANDLE_VALUE {
            let err = io::Error::last_os_error();
            return Err(SinkError::SharedMemory(format!("create '{name}': {err}")));
        }

        // SAFETY: `file_handle` is valid and `wide_name` is NUL-terminated UTF-16.
        let mapping_handle = unsafe {
            CreateFileMappingW(
                file_handle,
                ptr::null(),
                PAGE_READWRITE,
                size_high,
                size_low,
                wide_name.as_ptr(),
            )
        };
        if mapping_handle.is_null() {
            let err = io::Error::last_os_error();
            // SAFETY: `file_handle` is valid and not used afterwards.
            unsafe {
                let _ = CloseHandle(file_handle);
            }
            return Err(SinkError::SharedMemory(format!("create '{name}': {err}")));
        }
        // SAFETY: reads the thread-local Win32 error set by `CreateFileMappingW`.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: both handles are valid and owned by this function.
            unsafe {
                let _ = CloseHandle(mapping_handle);
                let _ = CloseHandle(file_handle);
            }
            return Err(SinkError::SharedMemory(format!(
                "create '{name}': mapping already exists"
            )));
        }

        match map_and_query(mapping_handle, name) {
            Ok((ptr, len)) => Ok(Mapping {
                ptr,
                len,
                section_handle: mapping_handle,
                file_handle: Some(file_handle),
            }),
            Err(err) => {
                // SAFETY: both handles are valid and owned by this function.
                unsafe {
                    let _ = CloseHandle(mapping_handle);
                    let _ = CloseHandle(file_handle);
                }
                Err(err)
            }
        }
    }

    pub fn open(name: &str) -> Result<Mapping, SinkError> {
        let wide_name = wide_null(OsStr::new(name));
        // SAFETY: `wide_name` is NUL-terminated UTF-16. `OpenFileMappingW`
        // never creates a mapping if the host is absent.
        let mapping_handle =
            unsafe { OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, 0, wide_name.as_ptr()) };
        if mapping_handle.is_null() {
            let err = io::Error::last_os_error();
            return Err(SinkError::SharedMemory(format!("open '{name}': {err}")));
        }
        match map_and_query(mapping_handle, name) {
            Ok((ptr, len)) => Ok(Mapping {
                ptr,
                len,
                section_handle: mapping_handle,
                file_handle: None,
            }),
            Err(err) => {
                // SAFETY: `mapping_handle` is valid and owned by this function.
                unsafe {
                    let _ = CloseHandle(mapping_handle);
                }
                Err(err)
            }
        }
    }

    pub fn drop_mapping(mapping: &mut Mapping) {
        if !mapping.ptr.is_null() {
            let addr = MEMORY_MAPPED_VIEW_ADDRESS {
                Value: mapping.ptr.cast(),
            };
            // SAFETY: `mapping.ptr` was returned by `MapViewOfFile` and is
            // nulled out so it cannot be unmapped twice.
            unsafe {
                let _ = UnmapViewOfFile(addr);
            }
            mapping.ptr = ptr::null_mut();
        }
        if !mapping.section_handle.is_null() {
            // SAFETY: `section_handle` is valid and cleared afterwards.
            unsafe {
                let _ = CloseHandle(mapping.section_handle);
            }
            mapping.section_handle = ptr::null_mut();
        }
        if let Some(file_handle) = mapping.file_handle.take() {
            // SAFETY: `file_handle` is valid and removed via `take()`.
            unsafe {
                let _ = CloseHandle(file_handle);
            }
        }
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod os_shm {
    use std::{
        ffi::CString,
        io,
        ptr,
    };

    use super::Mapping;
    use crate::error::SinkError;

    fn shm_c_name(name: &str) -> Result<CString, SinkError> {
        CString::new(format!("/{name}"))
            .map_err(|_| SinkError::SharedMemory(format!("invalid NUL in SHM name '{name}'")))
    }

    fn mapping_is_live(name: &str) -> bool {
        let Ok(existing) = open(name) else {
            return false;
        };
        if existing.len() < super::SHM_HEADER_SIZE {
            return false;
        }
        // SAFETY: the mapping is valid for at least the 64-byte header (checked
        // above); both reads are 4-byte aligned offsets inside it.
        let (magic, owner_pid) = unsafe {
            let base = existing.ptr;
            (
                base.cast::<u32>().read_unaligned(),
                base.add(super::OFF_OWNER_PID)
                    .cast::<u32>()
                    .read_unaligned(),
            )
        };
        if magic != super::SHM_MAGIC || owner_pid == 0 {
            return false;
        }
        // SAFETY: signal 0 only checks whether the PID exists and is ours; it
        // delivers no signal.
        unsafe { libc::kill(i32::try_from(owner_pid).unwrap_or(i32::MAX), 0) == 0 }
    }

    fn create_exclusive(c_name: &CString, name: &str, size: usize) -> Result<Mapping, SinkError> {
        let size_off = libc::off_t::try_from(size)
            .map_err(|_| SinkError::SharedMemory(format!("size overflow for '{name}'")))?;

        // SAFETY: `c_name` is a valid NUL-terminated ASCII string.
        let fd = unsafe {
            libc::shm_open(
                c_name.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600,
            )
        };
        if fd < 0 {
            let err = io::Error::last_os_error();
            return Err(SinkError::SharedMemory(format!("create '{name}': {err}")));
        }

        // SAFETY: `fd` is an open shared-memory descriptor owned here.
        if unsafe { libc::ftruncate(fd, size_off) } != 0 {
            let err = io::Error::last_os_error();
            // SAFETY: cleanup on failure path.
            unsafe {
                libc::close(fd);
                libc::shm_unlink(c_name.as_ptr());
            }
            return Err(SinkError::SharedMemory(format!(
                "ftruncate '{name}': {err}"
            )));
        }

        // SAFETY: `fd` is open and sized to `size` bytes.
        let ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        // SAFETY: POSIX allows closing `fd` immediately after `mmap`.
        unsafe {
            libc::close(fd);
        }
        if ptr == libc::MAP_FAILED {
            let err = io::Error::last_os_error();
            // SAFETY: unlink the newly created object since mapping failed.
            unsafe {
                libc::shm_unlink(c_name.as_ptr());
            }
            return Err(SinkError::SharedMemory(format!("mmap '{name}': {err}")));
        }
        Ok(Mapping {
            ptr: ptr.cast::<u8>(),
            len: size,
            unlink_name: Some(c_name.clone()),
        })
    }

    pub fn create(name: &str, size: usize) -> Result<Mapping, SinkError> {
        let c_name = shm_c_name(name)?;
        match create_exclusive(&c_name, name, size) {
            Ok(mapping) => Ok(mapping),
            Err(first_error) => {
                // On POSIX a hard-killed process leaves its shm object behind.
                // Remove a stale segment and retry once; keep failing if a live
                // host still owns a valid mapping.
                if mapping_is_live(name) {
                    return Err(first_error);
                }
                // SAFETY: `c_name` is a valid NUL-terminated ASCII string.
                unsafe {
                    libc::shm_unlink(c_name.as_ptr());
                }
                create_exclusive(&c_name, name, size)
            }
        }
    }

    pub fn open(name: &str) -> Result<Mapping, SinkError> {
        let c_name = shm_c_name(name)?;
        // SAFETY: `c_name` is a valid NUL-terminated ASCII string.
        let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDWR, 0) };
        if fd < 0 {
            let err = io::Error::last_os_error();
            return Err(SinkError::SharedMemory(format!("open '{name}': {err}")));
        }

        let mut stat = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `fd` is open and `stat` is valid writable storage.
        if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
            let err = io::Error::last_os_error();
            // SAFETY: cleanup on failure path.
            unsafe {
                libc::close(fd);
            }
            return Err(SinkError::SharedMemory(format!("fstat '{name}': {err}")));
        }
        // SAFETY: `fstat` succeeded and initialized `stat`.
        let stat = unsafe { stat.assume_init() };
        let Ok(len) = usize::try_from(stat.st_size) else {
            // SAFETY: cleanup on failure path.
            unsafe {
                libc::close(fd);
            }
            return Err(SinkError::SharedMemory(format!(
                "invalid mapping size for '{name}'"
            )));
        };
        if len == 0 {
            // SAFETY: cleanup on failure path.
            unsafe {
                libc::close(fd);
            }
            return Err(SinkError::SharedMemory(format!(
                "mapping '{name}' is empty"
            )));
        }

        // SAFETY: `fd` is open and `len > 0`.
        let ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        // SAFETY: POSIX allows closing `fd` immediately after `mmap`.
        unsafe {
            libc::close(fd);
        }
        if ptr == libc::MAP_FAILED {
            let err = io::Error::last_os_error();
            return Err(SinkError::SharedMemory(format!("mmap '{name}': {err}")));
        }
        Ok(Mapping {
            ptr: ptr.cast::<u8>(),
            len,
            unlink_name: None,
        })
    }

    pub fn drop_mapping(mapping: &mut Mapping) {
        if !mapping.ptr.is_null() {
            // SAFETY: `mapping.ptr` was returned by `mmap` with length `mapping.len`.
            unsafe {
                libc::munmap(mapping.ptr.cast(), mapping.len);
            }
            mapping.ptr = ptr::null_mut();
        }
        if let Some(c_name) = mapping.unlink_name.take() {
            // SAFETY: `c_name` is a valid NUL-terminated ASCII string owned by creator.
            unsafe {
                libc::shm_unlink(c_name.as_ptr());
            }
        }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        os_shm::drop_mapping(self);
    }
}

impl Mapping {
    fn create(name: &str, size: usize) -> Result<Self, SinkError> {
        let mapping = os_shm::create(name, size)?;
        if mapping.len() < size {
            return Err(SinkError::SharedMemory(format!(
                "mapping '{name}' is {} bytes, expected at least {size}",
                mapping.len()
            )));
        }
        Ok(mapping)
    }

    fn open(name: &str) -> Result<Self, SinkError> {
        let mapping = os_shm::open(name)?;
        if mapping.len() < SHM_HEADER_SIZE {
            return Err(SinkError::SharedMemory(format!(
                "mapping '{name}' is too small ({} bytes)",
                mapping.len()
            )));
        }
        Ok(mapping)
    }

    const fn len(&self) -> usize {
        self.len
    }

    /// Safety: `offset` must be 4-byte aligned and within the mapping; the
    /// header is initialized once and only accessed atomically afterwards.
    #[allow(unsafe_code, clippy::cast_ptr_alignment)]
    fn atomic_u32(&self, offset: usize) -> &AtomicU32 {
        debug_assert!(offset.is_multiple_of(4) && offset + 4 <= self.len());
        // SAFETY: mapping base is page-aligned and valid for `len()` bytes for
        // the lifetime of `self`; `offset` is a 4-aligned header constant
        // checked by the caller/debug assert. Atomics allow concurrent access
        // from the writer and reader processes.
        unsafe { &*self.ptr.add(offset).cast::<AtomicU32>() }
    }

    /// Safety: caller must guarantee no reader is accessing the destination
    /// range (writer owns the chosen slot; header is written before magic).
    #[allow(unsafe_code)]
    fn write_bytes(&self, offset: usize, data: &[u8]) {
        debug_assert!(offset
            .checked_add(data.len())
            .is_some_and(|end| end <= self.len()));
        // SAFETY: `offset..offset+data.len()` is inside the mapping (validated
        // by layout); source and destination are distinct allocations; the
        // protocol guarantees this slot is the writer's exclusive `write_slot`.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr.add(offset), data.len());
        }
    }

    /// Safety: caller must own the source slot exclusively for the duration
    /// of the copy so the writer cannot modify it concurrently.
    #[allow(unsafe_code)]
    fn read_bytes(&self, offset: usize, out: &mut [u8]) {
        debug_assert!(offset
            .checked_add(out.len())
            .is_some_and(|end| end <= self.len()));
        // SAFETY: range validated against mapping; destination is a distinct
        // owned buffer; the protocol guarantees this slot is the reader's
        // exclusive `read_slot` (writer's slot always differs).
        unsafe {
            std::ptr::copy_nonoverlapping(self.ptr.add(offset), out.as_mut_ptr(), out.len());
        }
    }
}

/// Metadata of a published/read frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShmFrameInfo {
    pub seq: u32,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
}

/// Single-writer triple-buffered NV12 shared-memory publisher.
pub struct ShmFramePublisher {
    mapping: Mapping,
    layout: ShmLayout,
    seq: u32,
    write_slot: u32,
    poisoned: bool,
}

impl ShmFramePublisher {
    /// Create a named shared-memory frame buffer for `width` x `height` NV12.
    /// Fails if a mapping with this name already exists. On Windows the
    /// underlying mapping is backed by `%TEMP%\shared_memory-rs\<name>`; if a
    /// previous host crashed hard without running `Drop`, delete that leftover
    /// file or choose a different name.
    pub fn create(name: &str, width: u32, height: u32) -> Result<Self, SinkError> {
        validate_shm_name(name).map_err(SinkError::SharedMemory)?;
        let layout = ShmLayout::nv12(width, height)?;
        let mapping = Mapping::create(name, layout.total_size)?;
        // Header initialization: fields are written before magic is published
        // with release ordering; readers load magic with acquire ordering.
        mapping
            .atomic_u32(OFF_VERSION)
            .store(SHM_VERSION, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_WIDTH)
            .store(width, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_HEIGHT)
            .store(height, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_PIXEL_FORMAT)
            .store(PIXEL_FORMAT_NV12, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOT_COUNT)
            .store(SHM_SLOT_COUNT, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOT_SIZE)
            .store(layout.slot_size, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOT_STRIDE)
            .store(layout.slot_stride, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOTS_OFFSET)
            .store(layout.slots_offset, Ordering::Relaxed);
        #[cfg(unix)]
        mapping
            .atomic_u32(OFF_OWNER_PID)
            .store(std::process::id(), Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_STATE)
            .store(INITIAL_STATE, Ordering::Relaxed);
        for seq_index in 0..SHM_SLOT_COUNT {
            let offset = OFF_SLOT_SEQ_BASE
                + usize::try_from(seq_index).unwrap_or(0) * std::mem::size_of::<u32>();
            mapping.atomic_u32(offset).store(0, Ordering::Relaxed);
        }
        mapping
            .atomic_u32(OFF_MAGIC)
            .store(SHM_MAGIC, Ordering::Release);
        Ok(Self {
            mapping,
            layout,
            seq: 0,
            write_slot: INITIAL_WRITE_SLOT,
            poisoned: false,
        })
    }

    #[must_use]
    pub const fn layout(&self) -> ShmLayout {
        self.layout
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.layout.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.layout.height
    }

    /// Sequence number of the most recently published frame (0 before first).
    #[must_use]
    pub const fn seq(&self) -> u32 {
        self.seq
    }

    /// Publish one tightly packed NV12 frame. The data length must equal
    /// `width * height * 3 / 2` for the dimensions passed to [`create`].
    /// Returns the published sequence number.
    pub fn publish_nv12(&mut self, frame: &[u8]) -> Result<u32, SinkError> {
        if self.poisoned {
            return Err(SinkError::SharedMemory(
                "frame publisher is poisoned after corrupt header state".to_owned(),
            ));
        }
        let expected = usize::try_from(self.layout.slot_size)
            .map_err(|_| SinkError::Frame("slot size overflow".to_owned()))?;
        if frame.len() != expected {
            return Err(SinkError::Frame(format!(
                "NV12 frame is {} bytes, expected {expected} for {}x{}",
                frame.len(),
                self.layout.width,
                self.layout.height
            )));
        }
        if self.write_slot >= SHM_SLOT_COUNT {
            self.poisoned = true;
            return Err(SinkError::SharedMemory(format!(
                "corrupt triple-buffer write slot {}",
                self.write_slot
            )));
        }
        let slot = self.write_slot;
        let offset = self.layout.slot_offset(slot)?;
        self.mapping.write_bytes(offset, frame);
        let published_seq = next_seq(self.seq);
        let seq_offset = OFF_SLOT_SEQ_BASE
            + usize::try_from(slot).map_err(|_| SinkError::Frame("slot overflow".to_owned()))?
                * std::mem::size_of::<u32>();
        self.mapping
            .atomic_u32(seq_offset)
            .store(published_seq, Ordering::Release);
        // Publish: CAS-loop replacing the shared middle slot with our write
        // slot while preserving the reader's slot. If the reader swaps
        // concurrently, retry with the updated (middle, reader) pair.
        let state_word = self.mapping.atomic_u32(OFF_STATE);
        loop {
            let state = state_word.load(Ordering::SeqCst);
            let middle = state_middle(state);
            let reader = state_reader(state);
            if !valid_state(state)
                || self.write_slot >= SHM_SLOT_COUNT
                || self.write_slot == middle
                || self.write_slot == reader
            {
                self.poisoned = true;
                return Err(SinkError::SharedMemory(format!(
                    "corrupt triple-buffer state 0x{state:08x} (write slot {})",
                    self.write_slot
                )));
            }
            let desired = pack_state(self.write_slot, reader);
            if state_word
                .compare_exchange(state, desired, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                // Published our write slot as the new middle; the old middle
                // becomes our next exclusive write slot.
                self.seq = published_seq;
                self.write_slot = middle;
                return Ok(published_seq);
            }
        }
    }
}

fn acquire_reader_lock(name: &str) -> Result<File, SinkError> {
    let lock_dir = reader_lock_dir();
    std::fs::create_dir_all(&lock_dir).map_err(|e| {
        SinkError::SharedMemory(format!(
            "create reader lock directory '{}': {e}",
            lock_dir.display()
        ))
    })?;
    let lock_path = lock_dir.join(format!("{name}.lock"));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| {
            SinkError::SharedMemory(format!("open reader lock '{}': {e}", lock_path.display()))
        })?;
    file.try_lock_exclusive().map_err(|e| {
        SinkError::SharedMemory(format!(
            "a frame reader is already active for mapping '{name}': {e}"
        ))
    })?;
    Ok(file)
}

/// Reader for a [`ShmFramePublisher`] mapping (used by frame sinks/previews
/// and tests). Exclusive single reader: [`open`](Self::open) holds an OS file
/// lock for the mapping name, so opening a second reader (in this process or
/// another) fails until the first reader is dropped. The lock is released by
/// the OS if the process exits.
pub struct ShmFrameReader {
    mapping: Mapping,
    layout: ShmLayout,
    lock_file: File,
    read_slot: u32,
    last_seq: u32,
    poisoned: bool,
}

impl Drop for ShmFrameReader {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.lock_file);
    }
}

impl ShmFrameReader {
    /// Open an existing named shared-memory frame mapping, take the exclusive
    /// reader lock, and validate its header/layout. The new reader adopts the
    /// shared `reader_slot` from the mapping state, so reconnecting after a
    /// previous reader exited/crashed preserves the three-slot invariant.
    /// The mapping is opened before creating the lock file so a missing mapping
    /// does not leave an orphan lock file; no header/slot bytes are read before
    /// the exclusive lock is held.
    pub fn open(name: &str) -> Result<Self, SinkError> {
        validate_shm_name(name).map_err(SinkError::SharedMemory)?;
        let mapping = Mapping::open(name)?;
        let lock_file = acquire_reader_lock(name)?;
        let magic = mapping.atomic_u32(OFF_MAGIC).load(Ordering::Acquire);
        if magic != SHM_MAGIC {
            return Err(SinkError::SharedMemory(format!(
                "invalid shared memory magic 0x{magic:08x} (expected 0x{SHM_MAGIC:08x})"
            )));
        }
        let version = mapping.atomic_u32(OFF_VERSION).load(Ordering::Relaxed);
        if version != SHM_VERSION {
            return Err(SinkError::SharedMemory(format!(
                "unsupported shared memory version {version} (expected {SHM_VERSION})"
            )));
        }
        let width = mapping.atomic_u32(OFF_WIDTH).load(Ordering::Relaxed);
        let height = mapping.atomic_u32(OFF_HEIGHT).load(Ordering::Relaxed);
        let pixel_format = mapping.atomic_u32(OFF_PIXEL_FORMAT).load(Ordering::Relaxed);
        if pixel_format != PIXEL_FORMAT_NV12 {
            return Err(SinkError::SharedMemory(format!(
                "unsupported pixel format {pixel_format} (expected NV12=0)"
            )));
        }
        let slot_count = mapping.atomic_u32(OFF_SLOT_COUNT).load(Ordering::Relaxed);
        if slot_count != SHM_SLOT_COUNT {
            return Err(SinkError::SharedMemory(format!(
                "unsupported slot count {slot_count} (expected {SHM_SLOT_COUNT})"
            )));
        }
        let layout = ShmLayout::nv12(width, height)?;
        let header_slot_size = mapping.atomic_u32(OFF_SLOT_SIZE).load(Ordering::Relaxed);
        let header_slot_stride = mapping.atomic_u32(OFF_SLOT_STRIDE).load(Ordering::Relaxed);
        let header_slots_offset = mapping.atomic_u32(OFF_SLOTS_OFFSET).load(Ordering::Relaxed);
        if header_slot_size != layout.slot_size
            || header_slot_stride != layout.slot_stride
            || header_slots_offset != layout.slots_offset
        {
            return Err(SinkError::SharedMemory(
                "shared memory header layout does not match NV12 geometry".to_owned(),
            ));
        }
        let state = mapping.atomic_u32(OFF_STATE).load(Ordering::Acquire);
        if !valid_state(state) {
            return Err(SinkError::SharedMemory(format!(
                "corrupt triple-buffer state 0x{state:08x}"
            )));
        }
        let reader_slot = state_reader(state);
        if mapping.len() < layout.total_size {
            return Err(SinkError::SharedMemory(format!(
                "mapping is {} bytes, expected at least {}",
                mapping.len(),
                layout.total_size
            )));
        }
        Ok(Self {
            mapping,
            layout,
            lock_file,
            read_slot: reader_slot,
            last_seq: 0,
            poisoned: false,
        })
    }

    #[must_use]
    pub const fn layout(&self) -> ShmLayout {
        self.layout
    }

    /// Copy the latest frame into `out` if it is newer than the previously
    /// returned frame. Returns `Ok(None)` when no new frame is available.
    /// Reuses `out`'s allocation via `resize`.
    pub fn read_into(&mut self, out: &mut Vec<u8>) -> Result<Option<ShmFrameInfo>, SinkError> {
        if self.poisoned {
            return Err(SinkError::SharedMemory(
                "frame reader is poisoned after corrupt header state".to_owned(),
            ));
        }
        // Atomically swap the shared middle slot with our read slot, keeping
        // the packed state (middle, reader) consistent even if the writer CASes
        // concurrently. On success the old middle becomes our new read slot.
        let state_word = self.mapping.atomic_u32(OFF_STATE);
        let slot = loop {
            let state = state_word.load(Ordering::SeqCst);
            let middle = state_middle(state);
            let reader = state_reader(state);
            if !valid_state(state) || reader != self.read_slot {
                self.poisoned = true;
                return Err(SinkError::SharedMemory(format!(
                    "corrupt triple-buffer state 0x{state:08x}"
                )));
            }
            // New middle = old reader slot; new reader slot = old middle.
            let desired = pack_state(reader, middle);
            if state_word
                .compare_exchange(state, desired, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                self.read_slot = middle;
                break middle;
            }
        };
        let slot_index =
            usize::try_from(slot).map_err(|_| SinkError::Frame("slot overflow".to_owned()))?;
        let seq_offset = OFF_SLOT_SEQ_BASE + slot_index * std::mem::size_of::<u32>();
        let seq = self.mapping.atomic_u32(seq_offset).load(Ordering::Acquire);
        if !seq_is_newer(seq, self.last_seq) {
            return Ok(None);
        }
        let offset = self.layout.slot_offset(slot)?;
        let size = usize::try_from(self.layout.slot_size)
            .map_err(|_| SinkError::Frame("slot size overflow".to_owned()))?;
        out.resize(size, 0);
        self.mapping.read_bytes(offset, out.as_mut_slice());
        self.last_seq = seq;
        Ok(Some(ShmFrameInfo {
            seq,
            width: self.layout.width,
            height: self.layout.height,
            format: PixelFormat::Nv12,
        }))
    }

    /// Convenience wrapper allocating a fresh `Vec` for each returned frame.
    pub fn read_latest(&mut self) -> Result<Option<(ShmFrameInfo, Vec<u8>)>, SinkError> {
        let mut data = Vec::new();
        match self.read_into(&mut data)? {
            Some(info) => Ok(Some((info, data))),
            None => Ok(None),
        }
    }
}

// ---------------------------------------------------------------------------
// Cross-session file-backed SHM mirror (for the Media Foundation virtual camera)
// ---------------------------------------------------------------------------
//
// Windows Media Foundation virtual camera media sources run inside the
// FrameServer service (LocalService, session 0), which cannot see the host's
// per-session named mapping (`shared_memory-rs` under the user's %TEMP%) or
// its BaseNamedObjects namespace. For those readers the host mirrors decoded
// frames into a machine-wide IPC directory (default
// `C:\ProgramData\phone-as-webcam\shm`, created by the elevated installer with
// an ACL granting the interactive user and LOCAL SERVICE modify access):
//
//   <dir>\<name>.lock            single-reader lock file (LockFileEx / fs2)
//   <dir>\<name>.current         pointer to the current backing file name
//   <dir>\<name>.<id>.shm        unnamed file mapping with the same 64-byte
//                                header + triple-buffer layout/protocol
//
// Each host instance creates a fresh backing file and atomically republishes
// `<name>.current`. Readers keep the lock file open across host restarts and
// re-open a new backing file when the pointer changes, so a restarted host
// never races with a still-mapped old view or a reset sequence number.

/// Environment override for the machine-wide cross-session SHM directory.
pub const CROSS_SHM_DIR_ENV: &str = "PHONE_AS_WEBCAM_CROSS_SHM_DIR";
/// Default machine-wide IPC directory created by the MF virtual-camera setup.
pub const DEFAULT_CROSS_SHM_DIR: &str = r"C:\ProgramData\phone-as-webcam\shm";
const CROSS_POINTER_CHECK_INTERVAL: Duration = Duration::from_millis(400);

/// Returns the configured cross-session SHM directory when present.
///
/// An explicit `PHONE_AS_WEBCAM_CROSS_SHM_DIR` value is returned as-is (the
/// publisher/reader report a clear error if the directory is unusable). On
/// Windows the default `C:\ProgramData\phone-as-webcam\shm` is used only when
/// the installer has already created it.
#[must_use]
pub fn cross_session_shm_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(CROSS_SHM_DIR_ENV) {
        let path = PathBuf::from(dir);
        if !path.as_os_str().is_empty() {
            return Some(path);
        }
    }
    #[cfg(windows)]
    {
        let path = PathBuf::from(DEFAULT_CROSS_SHM_DIR);
        if path.is_dir() {
            return Some(path);
        }
    }
    None
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod os_file_mapping {
    use std::{
        ffi::c_void,
        fs::File,
        io,
        os::windows::io::AsRawHandle,
    };

    const PAGE_READWRITE: u32 = 0x04;
    const FILE_MAP_READ: u32 = 0x0004;
    const FILE_MAP_WRITE: u32 = 0x0002;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileMappingW(
            file: *mut c_void,
            attributes: *mut c_void,
            protect: u32,
            size_high: u32,
            size_low: u32,
            name: *const u16,
        ) -> *mut c_void;
        fn MapViewOfFile(
            mapping: *mut c_void,
            access: u32,
            offset_high: u32,
            offset_low: u32,
            bytes_to_map: usize,
        ) -> *mut c_void;
        fn UnmapViewOfFile(base: *const c_void) -> i32;
        fn CloseHandle(object: *mut c_void) -> i32;
    }

    pub(super) struct RawFileMapping {
        handle: *mut c_void,
        view: *mut u8,
        len: usize,
    }

    // SAFETY: RawFileMapping owns its mapping handle/view exclusively; raw
    // pointer access is confined to the scoped helpers in `FileMapping`, and
    // cross-process/thread sharing uses the triple-buffer atomic protocol.
    #[allow(unsafe_code)]
    unsafe impl Send for RawFileMapping {}

    impl RawFileMapping {
        pub(super) fn map_file(file: &File, expected_len: usize) -> io::Result<Self> {
            if expected_len == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "cannot map a zero-length file",
                ));
            }
            // SAFETY: `file` owns a valid open handle for the duration of the
            // call; passing a null name creates an unnamed file-backed section
            // shared by every process that maps the same file.
            let handle = unsafe {
                CreateFileMappingW(
                    file.as_raw_handle().cast(),
                    std::ptr::null_mut(),
                    PAGE_READWRITE,
                    0,
                    0,
                    std::ptr::null(),
                )
            };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `handle` is a valid mapping object; zero bytes maps the
            // whole current file size, which the caller validated as >= expected_len.
            let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0) };
            if view.is_null() {
                let err = io::Error::last_os_error();
                // SAFETY: `handle` was just created and is not mapped.
                unsafe {
                    CloseHandle(handle);
                }
                return Err(err);
            }
            Ok(Self {
                handle,
                view: view.cast::<u8>(),
                len: expected_len,
            })
        }

        pub(super) const fn as_ptr(&self) -> *const u8 {
            self.view
        }

        pub(super) const fn len(&self) -> usize {
            self.len
        }
    }

    impl Drop for RawFileMapping {
        fn drop(&mut self) {
            // SAFETY: `view` was returned by MapViewOfFile and is unmapped
            // once; `handle` was returned by CreateFileMappingW and is closed
            // once.
            unsafe {
                if !self.view.is_null() {
                    UnmapViewOfFile(self.view.cast::<c_void>());
                }
                if !self.handle.is_null() {
                    CloseHandle(self.handle);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod os_file_mapping {
    use std::{
        fs::File,
        io,
    };

    pub(super) struct RawFileMapping {
        view: *mut u8,
        len: usize,
    }

    // SAFETY: the non-Windows stub never produces a valid mapping (map_file
    // always fails) and holds no OS resources.
    #[allow(unsafe_code)]
    unsafe impl Send for RawFileMapping {}

    impl RawFileMapping {
        pub(super) fn map_file(_file: &File, _expected_len: usize) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "cross-session file mappings require Windows",
            ))
        }

        pub(super) const fn as_ptr(&self) -> *const u8 {
            self.view
        }

        pub(super) const fn len(&self) -> usize {
            self.len
        }
    }
}

/// File-backed unnamed mapping with the same raw-access helpers as `Mapping`.
struct FileMapping {
    raw: os_file_mapping::RawFileMapping,
}

impl FileMapping {
    fn map(file: &File, len: usize) -> Result<Self, SinkError> {
        let raw = os_file_mapping::RawFileMapping::map_file(file, len)
            .map_err(|e| SinkError::SharedMemory(format!("map cross-session file: {e}")))?;
        Ok(Self { raw })
    }

    fn len(&self) -> usize {
        self.raw.len()
    }

    /// Safety: `offset` must be 4-byte aligned and within the mapping; header
    /// fields are accessed atomically by the writer/reader processes.
    #[allow(unsafe_code, clippy::cast_ptr_alignment)]
    fn atomic_u32(&self, offset: usize) -> &AtomicU32 {
        debug_assert!(offset.is_multiple_of(4) && offset + 4 <= self.len());
        // SAFETY: mapping base is page-aligned and valid for `len()` bytes for
        // the lifetime of `self`; `offset` is a 4-aligned header constant.
        // Atomics allow concurrent access from writer and reader processes.
        unsafe { &*self.raw.as_ptr().add(offset).cast::<AtomicU32>() }
    }

    /// Safety: caller must guarantee no reader is accessing the destination
    /// range (writer owns the chosen slot; header is written before magic).
    #[allow(unsafe_code)]
    fn write_bytes(&self, offset: usize, data: &[u8]) {
        debug_assert!(offset
            .checked_add(data.len())
            .is_some_and(|end| end <= self.len()));
        // SAFETY: range validated by layout; source and destination are
        // distinct; the protocol guarantees this slot is writer-exclusive.
        unsafe {
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                self.raw.as_ptr().add(offset).cast_mut(),
                data.len(),
            );
        }
    }

    /// Safety: caller must own the source slot exclusively for the copy so
    /// the writer cannot modify it concurrently.
    #[allow(unsafe_code)]
    fn read_bytes(&self, offset: usize, out: &mut [u8]) {
        debug_assert!(offset
            .checked_add(out.len())
            .is_some_and(|end| end <= self.len()));
        // SAFETY: range validated by layout; destination is distinct; the
        // protocol guarantees this slot is reader-exclusive.
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.raw.as_ptr().add(offset),
                out.as_mut_ptr(),
                out.len(),
            );
        }
    }
}

static NEXT_CROSS_INSTANCE: AtomicU64 = AtomicU64::new(1);

fn cross_pointer_file_name(name: &str) -> String {
    format!("{name}.current")
}

fn cross_lock_file_name(name: &str) -> String {
    format!("{name}.lock")
}

fn validate_cross_backing_name(name: &str, candidate: &str) -> bool {
    let prefix = format!("{name}.");
    let Some(rest) = candidate.strip_prefix(&prefix) else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".shm") else {
        return false;
    };
    let mut parts = stem.split('.');
    let (Some(pid), Some(nanos), Some(count), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    !pid.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && !nanos.is_empty()
        && nanos.bytes().all(|b| b.is_ascii_hexdigit())
        && !count.is_empty()
        && count.bytes().all(|b| b.is_ascii_digit())
}

fn read_cross_pointer(dir: &Path, name: &str) -> Option<String> {
    let content = std::fs::read_to_string(dir.join(cross_pointer_file_name(name))).ok()?;
    content.lines().map(str::trim).find_map(|candidate| {
        (!candidate.is_empty() && validate_cross_backing_name(name, candidate))
            .then(|| candidate.to_owned())
    })
}

fn cleanup_stale_cross_files(dir: &Path, name: &str, keep_backing: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let tmp_prefix = format!("{name}.current.");
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(candidate) = file_name.to_str() else {
            continue;
        };
        let is_stale_backing =
            candidate != keep_backing && validate_cross_backing_name(name, candidate);
        let is_stale_tmp =
            candidate.starts_with(&tmp_prefix) && candidate.as_bytes().ends_with(b".tmp");
        if is_stale_backing || is_stale_tmp {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn write_cross_pointer(dir: &Path, name: &str, backing_name: &str) -> Result<(), SinkError> {
    let pointer_path = dir.join(cross_pointer_file_name(name));
    let count = NEXT_CROSS_INSTANCE.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!("{name}.current.{}.{count}.tmp", std::process::id()));
    std::fs::write(&tmp_path, format!("{backing_name}\n")).map_err(|e| {
        SinkError::SharedMemory(format!(
            "write cross-session pointer '{}': {e}",
            tmp_path.display()
        ))
    })?;
    if std::fs::rename(&tmp_path, &pointer_path).is_err() {
        let _ = std::fs::remove_file(&pointer_path);
        if let Err(e) = std::fs::rename(&tmp_path, &pointer_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(SinkError::SharedMemory(format!(
                "publish cross-session pointer '{}': {e}",
                pointer_path.display()
            )));
        }
    }
    Ok(())
}

/// Single-writer, triple-buffered NV12 publisher writing a machine-wide,
/// file-backed unnamed mapping for cross-session readers (Media Foundation
/// virtual camera in FrameServer). Protocol/layout match [`ShmFramePublisher`].
pub struct CrossSessionShmPublisher {
    pointer_path: PathBuf,
    backing_path: PathBuf,
    file_name: String,
    #[allow(dead_code)]
    file: Option<File>,
    mapping: Option<FileMapping>,
    layout: ShmLayout,
    seq: u32,
    write_slot: u32,
    poisoned: bool,
}

impl CrossSessionShmPublisher {
    /// Creates a fresh backing file in `dir` and publishes it through
    /// `<name>.current`. `dir` must already exist (the elevated installer
    /// creates the ProgramData IPC directory with the required ACL).
    pub fn create(dir: &Path, name: &str, width: u32, height: u32) -> Result<Self, SinkError> {
        validate_shm_name(name).map_err(SinkError::SharedMemory)?;
        let layout = ShmLayout::nv12(width, height)?;
        if !dir.is_dir() {
            return Err(SinkError::SharedMemory(format!(
                "cross-session shm directory '{}' does not exist",
                dir.display()
            )));
        }
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        let count = NEXT_CROSS_INSTANCE.fetch_add(1, Ordering::Relaxed);
        let file_name = format!("{name}.{}.{nanos:x}.{count}.shm", std::process::id());
        let backing_path = dir.join(&file_name);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&backing_path)
            .map_err(|e| {
                SinkError::SharedMemory(format!(
                    "create cross-session backing '{}': {e}",
                    backing_path.display()
                ))
            })?;
        if let Err(e) = file.set_len(layout.total_size as u64) {
            let _ = std::fs::remove_file(&backing_path);
            return Err(SinkError::SharedMemory(format!(
                "size cross-session backing '{}': {e}",
                backing_path.display()
            )));
        }
        let mapping = match FileMapping::map(&file, layout.total_size) {
            Ok(mapping) => mapping,
            Err(e) => {
                let _ = std::fs::remove_file(&backing_path);
                return Err(e);
            }
        };
        initialize_mapping_header(&mapping, &layout, width, height);
        if let Err(e) = write_cross_pointer(dir, name, &file_name) {
            #[cfg(windows)]
            drop(mapping);
            drop(file);
            let _ = std::fs::remove_file(&backing_path);
            return Err(e);
        }
        // Best-effort cleanup of stale backing/temp files left by a crashed
        // previous host. Readers holding an old mapping keep it valid; they
        // switch to the new pointer on their next refresh.
        cleanup_stale_cross_files(dir, name, &file_name);
        Ok(Self {
            pointer_path: dir.join(cross_pointer_file_name(name)),
            backing_path,
            file_name,
            file: Some(file),
            mapping: Some(mapping),
            layout,
            seq: 0,
            write_slot: INITIAL_WRITE_SLOT,
            poisoned: false,
        })
    }

    #[must_use]
    pub const fn layout(&self) -> ShmLayout {
        self.layout
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.layout.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.layout.height
    }

    #[must_use]
    pub const fn seq(&self) -> u32 {
        self.seq
    }

    #[must_use]
    pub fn backing_path(&self) -> &Path {
        &self.backing_path
    }

    /// Publish one tightly packed NV12 frame (same protocol as
    /// [`ShmFramePublisher::publish_nv12`]).
    pub fn publish_nv12(&mut self, frame: &[u8]) -> Result<u32, SinkError> {
        if self.poisoned {
            return Err(SinkError::SharedMemory(
                "frame publisher is poisoned after corrupt header state".to_owned(),
            ));
        }
        let expected = usize::try_from(self.layout.slot_size)
            .map_err(|_| SinkError::Frame("slot size overflow".to_owned()))?;
        if frame.len() != expected {
            return Err(SinkError::Frame(format!(
                "NV12 frame is {} bytes, expected {expected} for {}x{}",
                frame.len(),
                self.layout.width,
                self.layout.height
            )));
        }
        if self.write_slot >= SHM_SLOT_COUNT {
            self.poisoned = true;
            return Err(SinkError::SharedMemory(format!(
                "corrupt triple-buffer write slot {}",
                self.write_slot
            )));
        }
        let mapping = self.mapping.as_ref().ok_or_else(|| {
            SinkError::SharedMemory("cross-session publisher mapping is closed".to_owned())
        })?;
        let slot = self.write_slot;
        let offset = self.layout.slot_offset(slot)?;
        mapping.write_bytes(offset, frame);
        let published_seq = next_seq(self.seq);
        let seq_offset = OFF_SLOT_SEQ_BASE
            + usize::try_from(slot).map_err(|_| SinkError::Frame("slot overflow".to_owned()))?
                * std::mem::size_of::<u32>();
        mapping
            .atomic_u32(seq_offset)
            .store(published_seq, Ordering::Release);
        let state_word = mapping.atomic_u32(OFF_STATE);
        loop {
            let state = state_word.load(Ordering::SeqCst);
            let middle = state_middle(state);
            let reader = state_reader(state);
            if !valid_state(state)
                || self.write_slot >= SHM_SLOT_COUNT
                || self.write_slot == middle
                || self.write_slot == reader
            {
                self.poisoned = true;
                return Err(SinkError::SharedMemory(format!(
                    "corrupt triple-buffer state 0x{state:08x} (write slot {})",
                    self.write_slot
                )));
            }
            let desired = pack_state(self.write_slot, reader);
            if state_word
                .compare_exchange(state, desired, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                self.seq = published_seq;
                self.write_slot = middle;
                return Ok(published_seq);
            }
        }
    }
}

impl Drop for CrossSessionShmPublisher {
    fn drop(&mut self) {
        self.mapping = None;
        self.file = None;
        if let Ok(content) = std::fs::read_to_string(&self.pointer_path) {
            if content.trim() == self.file_name {
                let _ = std::fs::remove_file(&self.pointer_path);
            }
        }
        let _ = std::fs::remove_file(&self.backing_path);
    }
}

/// Reader for [`CrossSessionShmPublisher`]. Holds the single-reader lock in
/// the IPC directory across host restarts and follows `<name>.current` to a
/// new backing file. `open` succeeds even while no host is publishing; reads
/// return `Ok(None)` until a host attaches.
pub struct CrossSessionShmReader {
    dir: PathBuf,
    name: String,
    lock_file: File,
    current_file_name: Option<String>,
    backing_path: Option<PathBuf>,
    #[allow(dead_code)]
    file: Option<File>,
    mapping: Option<FileMapping>,
    layout: Option<ShmLayout>,
    read_slot: u32,
    last_seq: u32,
    poisoned: bool,
    last_pointer_check: Option<Instant>,
}

impl Drop for CrossSessionShmReader {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.lock_file);
    }
}

impl CrossSessionShmReader {
    /// Takes the exclusive reader lock `<dir>/<name>.lock` and makes a
    /// best-effort initial attach to the current backing file.
    pub fn open(dir: &Path, name: &str) -> Result<Self, SinkError> {
        validate_shm_name(name).map_err(SinkError::SharedMemory)?;
        if !dir.is_dir() {
            return Err(SinkError::SharedMemory(format!(
                "cross-session shm directory '{}' does not exist",
                dir.display()
            )));
        }
        let lock_path = dir.join(cross_lock_file_name(name));
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                SinkError::SharedMemory(format!(
                    "open cross-session reader lock '{}': {e}",
                    lock_path.display()
                ))
            })?;
        lock_file.try_lock_exclusive().map_err(|e| {
            SinkError::SharedMemory(format!(
                "a frame reader is already active for cross-session mapping '{name}': {e}"
            ))
        })?;
        let mut reader = Self {
            dir: dir.to_path_buf(),
            name: name.to_owned(),
            lock_file,
            current_file_name: None,
            backing_path: None,
            file: None,
            mapping: None,
            layout: None,
            read_slot: 0,
            last_seq: 0,
            poisoned: false,
            last_pointer_check: None,
        };
        reader.refresh_pointer();
        Ok(reader)
    }

    /// True while a validated backing mapping is attached.
    #[must_use]
    pub const fn is_attached(&self) -> bool {
        self.mapping.is_some()
    }

    #[must_use]
    pub const fn layout(&self) -> Option<ShmLayout> {
        self.layout
    }

    fn close_backing(&mut self) {
        self.mapping = None;
        self.file = None;
        self.layout = None;
        self.current_file_name = None;
        self.backing_path = None;
        self.read_slot = 0;
        self.last_seq = 0;
    }

    fn refresh_pointer(&mut self) {
        let candidate = read_cross_pointer(&self.dir, &self.name);
        let unchanged = match (&candidate, &self.current_file_name) {
            (Some(next), Some(current)) => next == current && self.mapping.is_some(),
            _ => false,
        };
        if unchanged {
            return;
        }
        self.close_backing();
        if let Some(candidate) = candidate {
            self.try_attach(&candidate);
        }
    }

    fn try_attach(&mut self, candidate: &str) {
        let path = self.dir.join(candidate);
        let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
            return;
        };
        let Ok(file_len) = file.metadata().map(|m| m.len()) else {
            return;
        };
        let Ok(file_len) = usize::try_from(file_len) else {
            return;
        };
        if file_len < SHM_HEADER_SIZE {
            return;
        }
        let Ok(mapping) = FileMapping::map(&file, file_len) else {
            return;
        };
        let magic = mapping.atomic_u32(OFF_MAGIC).load(Ordering::Acquire);
        if magic != SHM_MAGIC
            || mapping.atomic_u32(OFF_VERSION).load(Ordering::Relaxed) != SHM_VERSION
            || mapping.atomic_u32(OFF_PIXEL_FORMAT).load(Ordering::Relaxed) != PIXEL_FORMAT_NV12
            || mapping.atomic_u32(OFF_SLOT_COUNT).load(Ordering::Relaxed) != SHM_SLOT_COUNT
        {
            return;
        }
        let width = mapping.atomic_u32(OFF_WIDTH).load(Ordering::Relaxed);
        let height = mapping.atomic_u32(OFF_HEIGHT).load(Ordering::Relaxed);
        let Ok(layout) = ShmLayout::nv12(width, height) else {
            return;
        };
        if mapping.atomic_u32(OFF_SLOT_SIZE).load(Ordering::Relaxed) != layout.slot_size
            || mapping.atomic_u32(OFF_SLOT_STRIDE).load(Ordering::Relaxed) != layout.slot_stride
            || mapping.atomic_u32(OFF_SLOTS_OFFSET).load(Ordering::Relaxed) != layout.slots_offset
            || mapping.len() < layout.total_size
        {
            return;
        }
        let state = mapping.atomic_u32(OFF_STATE).load(Ordering::Acquire);
        if !valid_state(state) {
            return;
        }
        let reader_slot = state_reader(state);
        self.current_file_name = Some(candidate.to_owned());
        self.backing_path = Some(path);
        self.file = Some(file);
        self.mapping = Some(mapping);
        self.layout = Some(layout);
        self.read_slot = reader_slot;
        self.last_seq = 0;
        self.poisoned = false;
    }

    /// Copy the latest frame into `out` if it is newer than the previously
    /// returned frame. Returns `Ok(None)` when no host/frame is available.
    pub fn read_into(&mut self, out: &mut Vec<u8>) -> Result<Option<ShmFrameInfo>, SinkError> {
        if self.poisoned {
            return Err(SinkError::SharedMemory(
                "frame reader is poisoned after corrupt header state".to_owned(),
            ));
        }
        let due = self
            .last_pointer_check
            .is_none_or(|last| last.elapsed() >= CROSS_POINTER_CHECK_INTERVAL);
        if due {
            self.last_pointer_check = Some(Instant::now());
            self.refresh_pointer();
        }
        let Some(mapping) = self.mapping.as_ref() else {
            return Ok(None);
        };
        let Some(layout) = self.layout else {
            return Ok(None);
        };
        let state_word = mapping.atomic_u32(OFF_STATE);
        let mut read_slot = self.read_slot;
        let slot = loop {
            let state = state_word.load(Ordering::SeqCst);
            let middle = state_middle(state);
            let reader = state_reader(state);
            if !valid_state(state) || reader != read_slot {
                self.poisoned = true;
                return Err(SinkError::SharedMemory(format!(
                    "corrupt triple-buffer state 0x{state:08x}"
                )));
            }
            let desired = pack_state(reader, middle);
            if state_word
                .compare_exchange(state, desired, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                read_slot = middle;
                break middle;
            }
        };
        self.read_slot = read_slot;
        let slot_index =
            usize::try_from(slot).map_err(|_| SinkError::Frame("slot overflow".to_owned()))?;
        let seq_offset = OFF_SLOT_SEQ_BASE + slot_index * std::mem::size_of::<u32>();
        let seq = mapping.atomic_u32(seq_offset).load(Ordering::Acquire);
        if !seq_is_newer(seq, self.last_seq) {
            return Ok(None);
        }
        let offset = layout.slot_offset(slot)?;
        let size = usize::try_from(layout.slot_size)
            .map_err(|_| SinkError::Frame("slot size overflow".to_owned()))?;
        out.resize(size, 0);
        mapping.read_bytes(offset, out.as_mut_slice());
        self.last_seq = seq;
        Ok(Some(ShmFrameInfo {
            seq,
            width: layout.width,
            height: layout.height,
            format: PixelFormat::Nv12,
        }))
    }

    /// Convenience wrapper allocating a fresh `Vec` for each returned frame.
    pub fn read_latest(&mut self) -> Result<Option<(ShmFrameInfo, Vec<u8>)>, SinkError> {
        let mut data = Vec::new();
        match self.read_into(&mut data)? {
            Some(info) => Ok(Some((info, data))),
            None => Ok(None),
        }
    }

    #[must_use]
    pub fn backing_path(&self) -> Option<&Path> {
        self.backing_path.as_deref()
    }
}

fn initialize_mapping_header(mapping: &FileMapping, layout: &ShmLayout, width: u32, height: u32) {
    mapping
        .atomic_u32(OFF_VERSION)
        .store(SHM_VERSION, Ordering::Relaxed);
    mapping
        .atomic_u32(OFF_WIDTH)
        .store(width, Ordering::Relaxed);
    mapping
        .atomic_u32(OFF_HEIGHT)
        .store(height, Ordering::Relaxed);
    mapping
        .atomic_u32(OFF_PIXEL_FORMAT)
        .store(PIXEL_FORMAT_NV12, Ordering::Relaxed);
    mapping
        .atomic_u32(OFF_SLOT_COUNT)
        .store(SHM_SLOT_COUNT, Ordering::Relaxed);
    mapping
        .atomic_u32(OFF_SLOT_SIZE)
        .store(layout.slot_size, Ordering::Relaxed);
    mapping
        .atomic_u32(OFF_SLOT_STRIDE)
        .store(layout.slot_stride, Ordering::Relaxed);
    mapping
        .atomic_u32(OFF_SLOTS_OFFSET)
        .store(layout.slots_offset, Ordering::Relaxed);
    mapping
        .atomic_u32(OFF_STATE)
        .store(INITIAL_STATE, Ordering::Relaxed);
    for seq_index in 0..SHM_SLOT_COUNT {
        let offset = OFF_SLOT_SEQ_BASE
            + usize::try_from(seq_index).unwrap_or(0) * std::mem::size_of::<u32>();
        mapping.atomic_u32(offset).store(0, Ordering::Relaxed);
    }
    mapping
        .atomic_u32(OFF_MAGIC)
        .store(SHM_MAGIC, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use std::{
        sync::Arc,
        time::{
            SystemTime,
            UNIX_EPOCH,
        },
    };

    use super::*;

    fn unique_name(label: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!(
            "phone_as_webcam_test_{label}_{}_{nanos}",
            std::process::id()
        )
    }

    #[test]
    fn sequence_helpers_handle_wrap_and_stale_values() {
        assert_eq!(next_seq(0), 1);
        assert_eq!(next_seq(41), 42);
        assert_eq!(next_seq(u32::MAX), 1);
        assert!(!seq_is_newer(0, 0));
        assert!(!seq_is_newer(0, u32::MAX));
        assert!(!seq_is_newer(0, 0x8000_0001));
        assert!(seq_is_newer(1, 0));
        assert!(seq_is_newer(5, 4));
        assert!(!seq_is_newer(4, 4));
        assert!(!seq_is_newer(4, 5));
        assert!(seq_is_newer(1, u32::MAX));
        assert!(!seq_is_newer(u32::MAX, 1));
        // A fresh reader (last == 0) accepts any non-zero sequence, even high
        // sequence numbers whose wrapping diff would look negative.
        assert!(seq_is_newer(0x8000_0000, 0));
        assert!(seq_is_newer(u32::MAX, 0));
        assert_eq!(INITIAL_STATE, 6);
        assert_eq!(state_middle(INITIAL_STATE), 1);
        assert_eq!(state_reader(INITIAL_STATE), 2);
        assert_eq!(pack_state(2, 0), 8);
        assert_eq!(state_middle(pack_state(2, 0)), 2);
        assert_eq!(state_reader(pack_state(2, 0)), 0);
    }

    #[test]
    fn layout_rejects_invalid_dimensions() {
        assert!(ShmLayout::nv12(0, 480).is_err());
        assert!(ShmLayout::nv12(640, 0).is_err());
        assert!(ShmLayout::nv12(641, 480).is_err());
        assert!(ShmLayout::nv12(640, 481).is_err());
        assert!(ShmLayout::nv12(10_000, 480).is_err());
        let l = ShmLayout::nv12(64, 48).unwrap();
        assert_eq!(l.slot_size, 64 * 48 * 3 / 2);
        assert_eq!(l.slot_stride % 64, 0);
        assert_eq!(l.slot_size % 64, 0); // 64*48*3/2 = 4608 = 72*64
        let l = ShmLayout::nv12(2, 2).unwrap();
        assert_eq!(l.slot_size, 6);
        assert_eq!(l.slot_stride, 64);
        assert_eq!(l.total_size, 64 + 3 * 64);
        assert!(l.slot_offset(2).is_ok());
        assert!(l.slot_offset(3).is_err());
    }

    #[test]
    fn valid_and_invalid_shm_names() {
        assert!(validate_shm_name("phone_as_webcam_nv12_v1").is_ok());
        assert!(validate_shm_name("a.b-c_1").is_ok());
        for bad in [
            "",
            ".",
            "..",
            "foo.",
            "../bad name",
            "a b",
            "bad/name",
            "CON",
            "nul",
            "COM1",
            "LPT9",
            "con.txt",
            &"x".repeat(129),
        ] {
            assert!(validate_shm_name(bad).is_err(), "should reject {bad:?}");
            assert!(ShmFramePublisher::create(bad, 16, 16).is_err());
        }
    }

    #[test]
    fn publish_read_and_skip_stale_frames() {
        let name = unique_name("basic");
        let mut publisher = ShmFramePublisher::create(&name, 64, 48).unwrap();
        let mut reader = ShmFrameReader::open(&name).unwrap();
        assert_eq!(reader.layout(), publisher.layout());
        let mut buf = Vec::new();
        assert_eq!(reader.read_into(&mut buf).unwrap(), None);

        let size = publisher.layout().slot_size as usize;
        let bad = vec![0u8; size - 1];
        assert!(publisher.publish_nv12(&bad).is_err());

        let frame1: Vec<u8> = (0..size).map(|i| u8::try_from(i % 251).unwrap()).collect();
        assert_eq!(publisher.publish_nv12(&frame1).unwrap(), 1);
        let info = reader.read_into(&mut buf).unwrap().unwrap();
        assert_eq!(
            info,
            ShmFrameInfo {
                seq: 1,
                width: 64,
                height: 48,
                format: PixelFormat::Nv12
            }
        );
        assert_eq!(buf, frame1);
        assert_eq!(reader.read_into(&mut buf).unwrap(), None);

        // Publish two frames without reading: reader gets the latest (seq 3)
        // and never an older stale frame on the next read.
        let frame2 = vec![0x22u8; size];
        let frame3 = vec![0x33u8; size];
        assert_eq!(publisher.publish_nv12(&frame2).unwrap(), 2);
        assert_eq!(publisher.publish_nv12(&frame3).unwrap(), 3);
        let info = reader.read_into(&mut buf).unwrap().unwrap();
        assert_eq!(info.seq, 3);
        assert_eq!(buf, frame3);
        assert_eq!(reader.read_into(&mut buf).unwrap(), None);
        assert_eq!(publisher.seq(), 3);

        assert!(ShmFramePublisher::create(&name, 64, 48).is_err());
        drop(reader);
        drop(publisher);
        // Owner drop renames/removes the backing mapping; reopening fails.
        assert!(ShmFrameReader::open(&name).is_err());
    }

    #[test]
    fn reader_is_exclusive_and_reconnect_preserves_slot_invariant() {
        let name = unique_name("lock");
        let mut publisher = ShmFramePublisher::create(&name, 16, 16).unwrap();
        let size = usize::try_from(publisher.layout().slot_size).unwrap();
        // Publish three frames so the reader starts from a non-initial slot
        // (the writer alternates slots 0/1 before any reader exists).
        for seq in 1..=3u8 {
            assert_eq!(
                publisher.publish_nv12(&vec![seq; size]).unwrap(),
                u32::from(seq)
            );
        }
        let mut buf = Vec::new();
        let mut reader1 = ShmFrameReader::open(&name).unwrap();
        let err = ShmFrameReader::open(&name).err().unwrap();
        assert!(
            err.to_string().contains("already active"),
            "unexpected error: {err}"
        );
        let first = reader1.read_into(&mut buf).unwrap().unwrap();
        assert_eq!(first.seq, 3);
        drop(reader1);

        // Reconnect a new reader after the first one dropped: it must adopt the
        // shared reader slot rather than hardcoding initial slot 2.
        let mut reader2 = ShmFrameReader::open(&name).unwrap();
        let frame4 = vec![4u8; size];
        let frame5 = vec![5u8; size];
        assert_eq!(publisher.publish_nv12(&frame4).unwrap(), 4);
        assert_eq!(publisher.publish_nv12(&frame5).unwrap(), 5);
        let info = reader2.read_into(&mut buf).unwrap().unwrap();
        assert_eq!(info.seq, 5);
        assert_eq!(buf, frame5);
        // Keep alternating publishes/reads across the reconnect; neither the
        // publisher nor the reader may poison or tear.
        for seq in 6..=20u8 {
            let frame = vec![seq; size];
            assert_eq!(publisher.publish_nv12(&frame).unwrap(), u32::from(seq));
            let info = reader2.read_into(&mut buf).unwrap().unwrap();
            assert_eq!(info.seq, u32::from(seq));
            assert_eq!(buf, frame);
        }
    }

    #[test]
    fn concurrent_publish_and_read_never_tear_frames() {
        let name = unique_name("concurrent");
        let width = 320;
        let height = 240;
        let size = ShmLayout::nv12(width, height).unwrap().slot_size as usize;
        let publisher = ShmFramePublisher::create(&name, width, height).unwrap();
        let reader = ShmFrameReader::open(&name).unwrap();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer_done = Arc::clone(&done);
        let total_frames: u32 = 300;
        let writer = std::thread::spawn(move || {
            let mut publisher = publisher;
            for frame_index in 1..=total_frames {
                let filler = u8::try_from(frame_index % 251).unwrap();
                let mut frame = vec![filler; size];
                let offset = (frame_index as usize * 997) % size;
                frame[offset] = filler.wrapping_add(1);
                publisher.publish_nv12(&frame).unwrap();
                if frame_index.is_multiple_of(16) {
                    std::thread::yield_now();
                }
            }
            writer_done.store(true, Ordering::Release);
        });
        let mut reader = reader;
        let mut buf = Vec::new();
        let mut seen = 0u32;
        let mut last_seq = 0u32;
        let validate = |info: ShmFrameInfo, buf: &[u8], last_seq: &mut u32, seen: &mut u32| {
            assert!(info.seq > *last_seq, "sequence went backwards");
            *last_seq = info.seq;
            *seen += 1;
            let filler = u8::try_from(info.seq % 251).unwrap();
            let offset = (info.seq as usize * 997) % size;
            // No torn frames: every byte matches this sequence's pattern.
            for (idx, &byte) in buf.iter().enumerate() {
                let expected = if idx == offset {
                    filler.wrapping_add(1)
                } else {
                    filler
                };
                assert_eq!(byte, expected, "torn byte at {idx} for seq {}", info.seq);
            }
        };
        loop {
            if let Some(info) = reader.read_into(&mut buf).unwrap() {
                validate(info, &buf, &mut last_seq, &mut seen);
            } else if done.load(Ordering::Acquire) {
                // Writer may have finished after our swap; take one final look.
                if let Some(info) = reader.read_into(&mut buf).unwrap() {
                    validate(info, &buf, &mut last_seq, &mut seen);
                }
                break;
            } else {
                std::thread::yield_now();
            }
        }
        writer.join().unwrap();
        assert!(seen >= 1, "reader never saw a frame");
        assert!(last_seq <= total_frames);
    }

    #[test]
    fn invalid_names_and_missing_mapping_are_rejected() {
        assert!(matches!(
            ShmFrameReader::open("phone_as_webcam_definitely_missing_mapping"),
            Err(SinkError::SharedMemory(_))
        ));
        // Missing mapping must not leave an orphan lock file behind.
        let name = unique_name("missinglock");
        let lock_path = reader_lock_dir().join(format!("{name}.lock"));
        let _ = std::fs::remove_file(&lock_path);
        assert!(ShmFrameReader::open(&name).is_err());
        assert!(!lock_path.exists());
        assert_eq!(
            reader_lock_dir().file_name().and_then(|s| s.to_str()),
            Some("phone-as-webcam-sinks-locks")
        );
    }

    #[test]
    fn reader_detects_corrupt_or_truncated_mappings() {
        let name = unique_name("corrupt");
        let layout = ShmLayout::nv12(16, 16).unwrap();
        let mapping = Mapping::create(&name, layout.total_size).unwrap();
        // Bad magic.
        mapping
            .atomic_u32(OFF_MAGIC)
            .store(0x1234_5678, Ordering::Release);
        assert!(ShmFrameReader::open(&name).is_err());
        mapping
            .atomic_u32(OFF_MAGIC)
            .store(SHM_MAGIC, Ordering::Release);
        // Valid magic/version but uninitialized geometry => layout mismatch.
        mapping
            .atomic_u32(OFF_VERSION)
            .store(SHM_VERSION, Ordering::Relaxed);
        assert!(ShmFrameReader::open(&name).is_err());
        // Populate valid geometry, then break fields one at a time.
        mapping.atomic_u32(OFF_WIDTH).store(16, Ordering::Relaxed);
        mapping.atomic_u32(OFF_HEIGHT).store(16, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_PIXEL_FORMAT)
            .store(PIXEL_FORMAT_NV12, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOT_COUNT)
            .store(SHM_SLOT_COUNT, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOT_SIZE)
            .store(layout.slot_size, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOT_STRIDE)
            .store(layout.slot_stride, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOTS_OFFSET)
            .store(layout.slots_offset, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_STATE)
            .store(INITIAL_STATE, Ordering::Relaxed);
        assert!(ShmFrameReader::open(&name).is_ok());
        // Corrupt middle (3), corrupt reader (3), middle == reader (1,1), and
        // stray upper bits all fail validation.
        for bad_state in [
            pack_state(SHM_SLOT_COUNT, INITIAL_READ_SLOT),
            pack_state(INITIAL_MIDDLE_SLOT, SHM_SLOT_COUNT),
            pack_state(INITIAL_MIDDLE_SLOT, INITIAL_MIDDLE_SLOT),
            INITIAL_STATE | 0x10,
        ] {
            mapping
                .atomic_u32(OFF_STATE)
                .store(bad_state, Ordering::Relaxed);
            assert!(ShmFrameReader::open(&name).is_err(), "state {bad_state}");
        }
        mapping
            .atomic_u32(OFF_STATE)
            .store(INITIAL_STATE, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_VERSION)
            .store(SHM_VERSION + 1, Ordering::Relaxed);
        assert!(ShmFrameReader::open(&name).is_err());
        mapping
            .atomic_u32(OFF_VERSION)
            .store(SHM_VERSION, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_PIXEL_FORMAT)
            .store(7, Ordering::Relaxed);
        assert!(ShmFrameReader::open(&name).is_err());
        mapping
            .atomic_u32(OFF_PIXEL_FORMAT)
            .store(PIXEL_FORMAT_NV12, Ordering::Relaxed);
        mapping
            .atomic_u32(OFF_SLOT_SIZE)
            .store(layout.slot_size + 1, Ordering::Relaxed);
        assert!(ShmFrameReader::open(&name).is_err());
        drop(mapping);

        // Mapping smaller than the header is rejected by open.
        let tiny_name = unique_name("tiny");
        let _tiny = Mapping::create(&tiny_name, 32).unwrap();
        assert!(ShmFrameReader::open(&tiny_name).is_err());

        // A reader that observes corrupt state becomes permanently poisoned.
        let poison_name = unique_name("poisonread");
        let _publisher = ShmFramePublisher::create(&poison_name, 16, 16).unwrap();
        let mut poisoned_reader = ShmFrameReader::open(&poison_name).unwrap();
        poisoned_reader.mapping.atomic_u32(OFF_STATE).store(
            pack_state(SHM_SLOT_COUNT, INITIAL_READ_SLOT),
            Ordering::SeqCst,
        );
        let mut out = Vec::new();
        assert!(poisoned_reader.read_into(&mut out).is_err());
        // Restore a valid state: the poisoned reader still refuses to continue.
        poisoned_reader
            .mapping
            .atomic_u32(OFF_STATE)
            .store(INITIAL_STATE, Ordering::SeqCst);
        assert!(poisoned_reader.read_into(&mut out).is_err());
    }

    #[cfg(windows)]
    fn unique_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(unique_name(label));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(windows)]
    fn poll_cross_frame(
        reader: &mut CrossSessionShmReader,
        want: Option<(u32, u32)>,
    ) -> Option<(ShmFrameInfo, Vec<u8>)> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Some(pair) = reader.read_latest().unwrap() {
                let (info, _) = &pair;
                if want.is_none_or(|(w, h)| info.width == w && info.height == h) {
                    return Some(pair);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[cfg(windows)]
    #[test]
    fn cross_session_publish_read_restart_and_single_reader_lock() {
        let dir = unique_dir("cross");
        let name = "cross_session_test";
        let frame1: Vec<u8> = (0..64 * 48 * 3 / 2)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        // Leave a stale backing file from a simulated crashed host: create()
        // must clean it up.
        let stale = dir.join(format!("{name}.999999.deadbeef.7.shm"));
        std::fs::write(&stale, b"stale").unwrap();
        // A dotted sibling name must not be treated as one of our backing files.
        let sibling = dir.join(format!("{name}.v2.1234.deadbeef.1.shm"));
        std::fs::write(&sibling, b"sibling").unwrap();
        let mut publisher = CrossSessionShmPublisher::create(&dir, name, 64, 48).unwrap();
        let mut reader = CrossSessionShmReader::open(&dir, name).unwrap();
        assert!(reader.is_attached());
        assert!(CrossSessionShmReader::open(&dir, name).is_err());
        assert!(
            !stale.exists(),
            "stale cross-session backing was not cleaned up"
        );
        assert!(sibling.exists(), "dotted sibling name was deleted");
        assert_eq!(publisher.publish_nv12(&frame1).unwrap(), 1);
        let (info, data) = poll_cross_frame(&mut reader, Some((64, 48))).expect("frame1");
        assert_eq!(info.seq, 1);
        assert_eq!(data, frame1);
        // Reading again without a new publish yields no frame.
        assert!(reader.read_latest().unwrap().is_none());
        drop(reader);

        // Host restart: a new backing file/instance and reset sequence numbers;
        // the existing reader follows the pointer without releasing its lock.
        let mut reader = CrossSessionShmReader::open(&dir, name).unwrap();
        drop(publisher);
        let deadline = Instant::now() + Duration::from_secs(2);
        while reader.is_attached() && Instant::now() < deadline {
            let _ = reader.read_into(&mut Vec::new()).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!reader.is_attached(), "reader did not drop removed host");
        let frame2: Vec<u8> = (0..32 * 24 * 3 / 2)
            .map(|i| u8::try_from((i * 3) % 251).unwrap())
            .collect();
        let mut publisher2 = CrossSessionShmPublisher::create(&dir, name, 32, 24).unwrap();
        assert_eq!(publisher2.publish_nv12(&frame2).unwrap(), 1);
        let (info, data) = poll_cross_frame(&mut reader, Some((32, 24))).expect("frame2");
        assert_eq!(info.seq, 1);
        assert_eq!(data, frame2);
        drop(reader);
        drop(publisher2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn cross_session_reader_waits_for_host_and_rejects_bad_pointer() {
        let dir = unique_dir("cross_wait");
        let name = "cross_wait_test";
        let mut reader = CrossSessionShmReader::open(&dir, name).unwrap();
        assert!(!reader.is_attached());
        assert!(reader.read_latest().unwrap().is_none());
        // Invalid pointer names (path traversal / wrong prefix) are ignored.
        std::fs::write(dir.join(cross_pointer_file_name(name)), "../evil.shm\n").unwrap();
        reader.last_pointer_check = None;
        assert!(reader.read_latest().unwrap().is_none());
        let mut publisher = CrossSessionShmPublisher::create(&dir, name, 16, 16).unwrap();
        let frame: Vec<u8> = vec![0x5A; 16 * 16 * 3 / 2];
        publisher.publish_nv12(&frame).unwrap();
        let (info, data) = poll_cross_frame(&mut reader, Some((16, 16))).expect("wait frame");
        assert_eq!(info.seq, 1);
        assert_eq!(data, frame);
        drop(reader);
        drop(publisher);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
