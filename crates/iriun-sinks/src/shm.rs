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

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use fs2::FileExt;
use iriun_media::PixelFormat;
use shared_memory::{Shmem, ShmemConf};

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
/// `/dev/shm/iriun-sinks-locks` (where `shared_memory` places mappings) so
/// processes with different `TMPDIR` values still share the lock; elsewhere
/// it uses `<temp>/iriun-sinks-locks`.
#[must_use]
pub fn reader_lock_dir() -> PathBuf {
    #[cfg(unix)]
    {
        let dev_shm = PathBuf::from("/dev/shm");
        if dev_shm.is_dir() {
            return dev_shm.join("iriun-sinks-locks");
        }
    }
    std::env::temp_dir().join("iriun-sinks-locks")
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
    shmem: Shmem,
}

// SAFETY: `Mapping` exclusively owns the shared-memory handle; raw pointer
// access is confined to its methods and cross-process/thread data exchange
// uses the atomic triple-buffer protocol and slot ownership rules. Moving
// ownership of a mapping (and its `&mut`-gated publisher/reader) to another
// thread does not create aliasing.
#[allow(unsafe_code)]
unsafe impl Send for Mapping {}

impl Mapping {
    fn create(name: &str, size: usize) -> Result<Self, SinkError> {
        let shmem = ShmemConf::new()
            .size(size)
            .os_id(name)
            .create()
            .map_err(|e| SinkError::SharedMemory(format!("create '{name}': {e}")))?;
        if shmem.len() < size {
            return Err(SinkError::SharedMemory(format!(
                "mapping '{name}' is {} bytes, expected at least {size}",
                shmem.len()
            )));
        }
        Ok(Self { shmem })
    }

    fn open(name: &str) -> Result<Self, SinkError> {
        let shmem = ShmemConf::new()
            .os_id(name)
            .open()
            .map_err(|e| SinkError::SharedMemory(format!("open '{name}': {e}")))?;
        if shmem.len() < SHM_HEADER_SIZE {
            return Err(SinkError::SharedMemory(format!(
                "mapping '{name}' is too small ({} bytes)",
                shmem.len()
            )));
        }
        Ok(Self { shmem })
    }

    fn len(&self) -> usize {
        self.shmem.len()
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
        unsafe { &*self.shmem.as_ptr().add(offset).cast::<AtomicU32>() }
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
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                self.shmem.as_ptr().add(offset),
                data.len(),
            );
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
            std::ptr::copy_nonoverlapping(
                self.shmem.as_ptr().add(offset),
                out.as_mut_ptr(),
                out.len(),
            );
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_name(label: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("iriun_test_{label}_{}_{nanos}", std::process::id())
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
        assert!(validate_shm_name("iriun_open_nv12_v1").is_ok());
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
        let writer_done = done.clone();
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
            ShmFrameReader::open("iriun_definitely_missing_mapping"),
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
            Some("iriun-sinks-locks")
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
}
