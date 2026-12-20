//! Cross-session PCM ring publisher for the Windows virtual microphone driver
//! (`sinks/win-vmic`).
//!
//! The driver's WaveRT capture stream maps a file-backed ring under
//! `C:\ProgramData\phone-as-webcam\audio` and outputs silence when no host is
//! publishing. The contract is defined in `sinks/win-vmic/src/paw_audio_shm.h`:
//!
//! - `<dir>\phone_as_webcam_pcm_v1.current` names the current backing file.
//! - Backing file `phone_as_webcam_pcm_v1.<pid>.<hex>.<n>.shm` has a 64-byte
//!   little-endian header (`magic = 0x41574150`, version 1, 48 kHz mono i16
//!   LE) followed by a ring of `ring_capacity_frames` samples.
//! - Writer writes PCM samples first, then publishes the monotonic
//!   `write_frame` counter at header offset 32.
//!
//! This publisher mirrors the video [`crate::CrossSessionShmPublisher`]
//! lifecycle: a fresh backing file per host run, an atomically replaced pointer
//! file, and stale-file cleanup. It uses ordinary file writes (no new `unsafe`
//! code). Note: the driver maps the same backing file with
//! `ZwMapViewOfSection`; Windows does not guarantee coherence between file I/O
//! and a mapped section view, so the `write_frame` ordering here is not a
//! proven cross-process memory-ordering contract. The driver/transport needs
//! validation before any production claim.

use std::{
    fs::{
        File,
        OpenOptions,
    },
    io::{
        Seek,
        SeekFrom,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::atomic::{
        AtomicU64,
        Ordering,
    },
    time::{
        SystemTime,
        UNIX_EPOCH,
    },
};

use crate::error::SinkError;

/// Environment override for the cross-session PCM directory (tools/tests).
pub const AUDIO_SHM_DIR_ENV: &str = "PHONE_AS_WEBCAM_AUDIO_SHM_DIR";
/// Default machine-wide PCM directory created by the win-vmic installer.
pub const DEFAULT_AUDIO_SHM_DIR: &str = r"C:\ProgramData\phone-as-webcam\audio";
/// Base mapping/pointer name shared with the driver.
pub const AUDIO_SHM_NAME: &str = "phone_as_webcam_pcm_v1";
/// Header magic `"PAWA"` in little-endian order.
pub const AUDIO_SHM_MAGIC: u32 = 0x4157_4150;
/// Contract version.
pub const AUDIO_SHM_VERSION: u32 = 1;
/// Fixed input sample rate (Hz).
pub const AUDIO_SHM_SAMPLE_RATE: u32 = 48_000;
/// Fixed channel count (mono i16 PCM).
pub const AUDIO_SHM_CHANNELS: u32 = 1;
/// Fixed header size in bytes.
pub const AUDIO_SHM_HEADER_SIZE: u32 = 64;
/// Default ring capacity (1 second at 48 kHz).
pub const DEFAULT_AUDIO_RING_CAPACITY_FRAMES: u32 = 48_000;
/// Minimum ring capacity accepted by the contract/driver.
pub const MIN_AUDIO_RING_CAPACITY_FRAMES: u32 = 1_024;
/// Maximum ring capacity accepted by the contract/driver (30 seconds).
pub const MAX_AUDIO_RING_CAPACITY_FRAMES: u32 = 48_000 * 30;

const OFF_STATE: u64 = 28;
const OFF_WRITE_FRAME: u64 = 32;
const STATE_INACTIVE: u32 = 0;
const STATE_ACTIVE: u32 = 1;

static NEXT_AUDIO_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// Returns the configured cross-session PCM directory when present.
///
/// An explicit `PHONE_AS_WEBCAM_AUDIO_SHM_DIR` value is returned as-is. On
/// Windows the default `C:\ProgramData\phone-as-webcam\audio` is used only when
/// the elevated virtual-microphone installer has created it.
#[must_use]
pub fn audio_shm_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(AUDIO_SHM_DIR_ENV) {
        let path = PathBuf::from(dir);
        if !path.as_os_str().is_empty() {
            return Some(path);
        }
    }
    #[cfg(windows)]
    {
        let path = PathBuf::from(DEFAULT_AUDIO_SHM_DIR);
        if path.is_dir() {
            return Some(path);
        }
    }
    None
}

fn pointer_file_name() -> String {
    format!("{AUDIO_SHM_NAME}.current")
}

fn validate_backing_name(candidate: &str) -> bool {
    let prefix = format!("{AUDIO_SHM_NAME}.");
    let Some(rest) = candidate.strip_prefix(&prefix) else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".shm") else {
        return false;
    };
    if candidate.len() > 127 {
        return false;
    }
    let parts: Vec<&str> = stem.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    let digits = |s: &str, max: usize| {
        !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit())
    };
    let hex = |s: &str| !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_hexdigit());
    digits(parts[0], 10) && hex(parts[1]) && digits(parts[2], 10)
}

fn cleanup_stale_files(dir: &Path, keep_backing: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let backing_prefix = format!("{AUDIO_SHM_NAME}.");
    let tmp_prefix = format!("{AUDIO_SHM_NAME}.current.");
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(candidate) = file_name.to_str() else {
            continue;
        };
        let is_stale_backing = candidate != keep_backing
            && candidate.starts_with(&backing_prefix)
            && validate_backing_name(candidate);
        let is_stale_tmp = candidate.starts_with(&tmp_prefix)
            && (Path::new(candidate)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("tmp"))
                || candidate.contains(".tmp."));
        if is_stale_backing || is_stale_tmp {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn write_pointer(dir: &Path, backing_name: &str) -> Result<(), SinkError> {
    let pointer_path = dir.join(pointer_file_name());
    let count = NEXT_AUDIO_INSTANCE.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(
        "{AUDIO_SHM_NAME}.current.{}.{count}.tmp",
        std::process::id()
    ));
    std::fs::write(&tmp_path, format!("{backing_name}\n")).map_err(|e| {
        SinkError::SharedMemory(format!(
            "write audio SHM pointer '{}': {e}",
            tmp_path.display()
        ))
    })?;
    if let Err(e) = std::fs::rename(&tmp_path, &pointer_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(SinkError::SharedMemory(format!(
            "replace audio SHM pointer '{}': {e}",
            pointer_path.display()
        )));
    }
    Ok(())
}

fn write_at(file: &mut File, offset: u64, data: &[u8]) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(data)
}

fn write_u32(file: &mut File, offset: u64, value: u32) -> std::io::Result<()> {
    write_at(file, offset, &value.to_le_bytes())
}

fn build_header(capacity_frames: u32) -> [u8; AUDIO_SHM_HEADER_SIZE as usize] {
    let mut header = [0u8; AUDIO_SHM_HEADER_SIZE as usize];
    header[0..4].copy_from_slice(&AUDIO_SHM_MAGIC.to_le_bytes());
    header[4..8].copy_from_slice(&AUDIO_SHM_VERSION.to_le_bytes());
    header[8..12].copy_from_slice(&AUDIO_SHM_SAMPLE_RATE.to_le_bytes());
    header[12..16].copy_from_slice(&AUDIO_SHM_CHANNELS.to_le_bytes());
    header[16..20].copy_from_slice(&capacity_frames.to_le_bytes());
    header[20..24].copy_from_slice(&AUDIO_SHM_HEADER_SIZE.to_le_bytes());
    header[24..28].copy_from_slice(&AUDIO_SHM_HEADER_SIZE.to_le_bytes());
    header[28..32].copy_from_slice(&STATE_INACTIVE.to_le_bytes());
    // write_frame at 32..40 stays zero; reserved 40..64 stays zero.
    header
}

/// Writer for the cross-session PCM ring consumed by the virtual microphone
/// driver. Single-writer, bounded capacity; PCM is written before `write_frame`
/// is advanced.
pub struct AudioShmPublisher {
    pointer_path: PathBuf,
    backing_path: PathBuf,
    file_name: String,
    file: Option<File>,
    capacity_frames: u64,
    write_frame: u64,
    scratch: Vec<u8>,
}

impl AudioShmPublisher {
    /// Creates a fresh backing file in `dir` and publishes it through
    /// `<dir>\phone_as_webcam_pcm_v1.current`. `dir` must already exist (the
    /// elevated virtual-microphone installer creates it with the required ACL).
    pub fn create(dir: &Path, capacity_frames: u32) -> Result<Self, SinkError> {
        if !(MIN_AUDIO_RING_CAPACITY_FRAMES..=MAX_AUDIO_RING_CAPACITY_FRAMES)
            .contains(&capacity_frames)
        {
            return Err(SinkError::SharedMemory(format!(
                "audio ring capacity {capacity_frames} is outside {MIN_AUDIO_RING_CAPACITY_FRAMES}..={MAX_AUDIO_RING_CAPACITY_FRAMES}"
            )));
        }
        if !dir.is_dir() {
            return Err(SinkError::SharedMemory(format!(
                "audio SHM directory does not exist: '{}'",
                dir.display()
            )));
        }
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let count = NEXT_AUDIO_INSTANCE.fetch_add(1, Ordering::Relaxed);
        let file_name = format!(
            "{AUDIO_SHM_NAME}.{}.{nanos:x}.{count}.shm",
            std::process::id()
        );
        let backing_path = dir.join(&file_name);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&backing_path)
            .map_err(|e| {
                SinkError::SharedMemory(format!(
                    "create audio SHM backing '{}': {e}",
                    backing_path.display()
                ))
            })?;
        let total_bytes = u64::from(AUDIO_SHM_HEADER_SIZE)
            + u64::from(capacity_frames) * u64::from(AUDIO_SHM_CHANNELS) * 2;
        let init = (|| -> std::io::Result<()> {
            file.set_len(total_bytes)?;
            let header = build_header(capacity_frames);
            write_at(&mut file, 0, &header)?;
            // Activate after the header is complete, before the pointer makes
            // the backing file visible to the driver.
            write_u32(&mut file, OFF_STATE, STATE_ACTIVE)
        })();
        if let Err(e) = init {
            drop(file);
            let _ = std::fs::remove_file(&backing_path);
            return Err(SinkError::SharedMemory(format!(
                "initialize audio SHM backing '{}': {e}",
                backing_path.display()
            )));
        }
        if let Err(e) = write_pointer(dir, &file_name) {
            drop(file);
            let _ = std::fs::remove_file(&backing_path);
            return Err(e);
        }
        cleanup_stale_files(dir, &file_name);
        Ok(Self {
            pointer_path: dir.join(pointer_file_name()),
            backing_path,
            file_name,
            file: Some(file),
            capacity_frames: u64::from(capacity_frames),
            write_frame: 0,
            scratch: Vec::new(),
        })
    }

    /// Backing file currently published by this writer.
    #[must_use]
    pub fn backing_path(&self) -> &Path {
        &self.backing_path
    }

    /// Total frames published so far.
    #[must_use]
    pub const fn write_frame(&self) -> u64 {
        self.write_frame
    }

    /// Ring capacity in mono frames.
    #[must_use]
    pub const fn capacity_frames(&self) -> u64 {
        self.capacity_frames
    }

    /// Publishes decoded 48 kHz mono i16 PCM. Samples older than the ring
    /// capacity are overwritten (keep the newest `capacity_frames`), matching
    /// the driver's drop-oldest behaviour.
    pub fn write_pcm(&mut self, samples: &[i16]) -> Result<(), SinkError> {
        let Some(file) = self.file.as_mut() else {
            return Err(SinkError::SharedMemory(
                "audio SHM publisher is closed".to_owned(),
            ));
        };
        if samples.is_empty() {
            return Ok(());
        }
        let total = samples.len() as u64;
        let keep = total.min(self.capacity_frames);
        let skip = total - keep;
        let start_frame = self
            .write_frame
            .saturating_add(skip)
            .checked_rem(self.capacity_frames)
            .unwrap_or(0);
        let tail = &samples[usize::try_from(skip).unwrap_or(usize::MAX)..];
        self.scratch.clear();
        self.scratch.reserve(tail.len() * 2);
        for sample in tail {
            self.scratch.extend_from_slice(&sample.to_le_bytes());
        }
        let data_offset = u64::from(AUDIO_SHM_HEADER_SIZE);
        let capacity = self.capacity_frames;
        let first_frames = (capacity - start_frame).min(keep);
        let first_bytes = usize::try_from(first_frames * 2).unwrap_or(self.scratch.len());
        let ring_offset = data_offset + start_frame * 2;
        write_at(file, ring_offset, &self.scratch[..first_bytes])
            .map_err(|e| SinkError::SharedMemory(format!("write audio SHM ring: {e}")))?;
        if first_bytes < self.scratch.len() {
            write_at(file, data_offset, &self.scratch[first_bytes..])
                .map_err(|e| SinkError::SharedMemory(format!("write audio SHM ring wrap: {e}")))?;
        }
        let next_frame = self.write_frame.wrapping_add(total);
        write_at(file, OFF_WRITE_FRAME, &next_frame.to_le_bytes())
            .map_err(|e| SinkError::SharedMemory(format!("publish audio SHM write_frame: {e}")))?;
        self.write_frame = next_frame;
        Ok(())
    }

    /// Publishes an empty inactive marker so the driver immediately outputs
    /// silence, then removes the pointer/backing files in [`Drop`].
    fn mark_inactive(&mut self) {
        if let Some(file) = self.file.as_mut() {
            let _ = write_u32(file, OFF_STATE, STATE_INACTIVE);
        }
    }
}

impl Drop for AudioShmPublisher {
    fn drop(&mut self) {
        self.mark_inactive();
        self.file = None;
        if let Ok(content) = std::fs::read_to_string(&self.pointer_path) {
            if content.trim() == self.file_name {
                let _ = std::fs::remove_file(&self.pointer_path);
            }
        }
        let _ = std::fs::remove_file(&self.backing_path);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    static TEST_DIR_ID: AtomicU32 = AtomicU32::new(1);

    fn temp_audio_dir(tag: &str) -> PathBuf {
        let id = TEST_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "paw-audio-shm-test-{}-{id}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read_u32(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
    }

    fn read_u64(bytes: &[u8], offset: usize) -> u64 {
        u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
    }

    #[test]
    fn backing_name_validation_is_strict() {
        assert!(validate_backing_name(
            "phone_as_webcam_pcm_v1.1234.deadbeef.1.shm"
        ));
        assert!(!validate_backing_name(
            "phone_as_webcam_pcm_v1.1234.deadbeef.shm"
        ));
        assert!(!validate_backing_name("phone_as_webcam_pcm_v1.1..1.shm"));
        assert!(!validate_backing_name("phone_as_webcam_pcm_v1.1.zz.1.shm"));
        assert!(!validate_backing_name(
            "phone_as_webcam_pcm_v1.../../x.1.shm"
        ));
        assert!(!validate_backing_name("other.1.abc.1.shm"));
    }

    #[test]
    fn create_validates_capacity_and_directory() {
        let dir = temp_audio_dir("validate");
        assert!(AudioShmPublisher::create(&dir, 0).is_err());
        assert!(AudioShmPublisher::create(&dir, MIN_AUDIO_RING_CAPACITY_FRAMES - 1).is_err());
        assert!(AudioShmPublisher::create(&dir, MAX_AUDIO_RING_CAPACITY_FRAMES + 1).is_err());
        let missing = dir.join("missing");
        assert!(AudioShmPublisher::create(&missing, DEFAULT_AUDIO_RING_CAPACITY_FRAMES).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn create_writes_contract_header_and_pointer() {
        let dir = temp_audio_dir("header");
        let capacity = MIN_AUDIO_RING_CAPACITY_FRAMES;
        let publisher = AudioShmPublisher::create(&dir, capacity).unwrap();
        let backing = publisher.backing_path().to_path_buf();
        let name = backing.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(validate_backing_name(&name));
        let pointer = std::fs::read_to_string(dir.join(pointer_file_name())).unwrap();
        assert_eq!(pointer.trim(), name);
        let bytes = std::fs::read(&backing).unwrap();
        assert_eq!(bytes.len(), 64 + capacity as usize * 2);
        assert_eq!(read_u32(&bytes, 0), AUDIO_SHM_MAGIC);
        assert_eq!(read_u32(&bytes, 4), AUDIO_SHM_VERSION);
        assert_eq!(read_u32(&bytes, 8), AUDIO_SHM_SAMPLE_RATE);
        assert_eq!(read_u32(&bytes, 12), AUDIO_SHM_CHANNELS);
        assert_eq!(read_u32(&bytes, 16), capacity);
        assert_eq!(read_u32(&bytes, 20), AUDIO_SHM_HEADER_SIZE);
        assert_eq!(read_u32(&bytes, 24), AUDIO_SHM_HEADER_SIZE);
        assert_eq!(read_u32(&bytes, 28), STATE_ACTIVE);
        assert_eq!(read_u64(&bytes, 32), 0);
        assert!(bytes[40..64].iter().all(|&b| b == 0));
        drop(publisher);
        assert!(!backing.exists());
        assert!(!dir.join(pointer_file_name()).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_pcm_publishes_wrap_and_drop_oldest_contract() {
        let dir = temp_audio_dir("write");
        let capacity = MIN_AUDIO_RING_CAPACITY_FRAMES;
        let mut publisher = AudioShmPublisher::create(&dir, capacity).unwrap();
        let backing = publisher.backing_path().to_path_buf();

        let first: Vec<i16> = (0..600).map(|i| i16::try_from(i).unwrap()).collect();
        publisher.write_pcm(&first).unwrap();
        assert_eq!(publisher.write_frame(), 600);
        let bytes = std::fs::read(&backing).unwrap();
        assert_eq!(read_u64(&bytes, 32), 600);
        assert_eq!(i16::from_le_bytes([bytes[64], bytes[65]]), 0);
        assert_eq!(
            i16::from_le_bytes([bytes[64 + 599 * 2], bytes[64 + 599 * 2 + 1]]),
            599
        );

        // Next 600 samples wrap around the 1024-frame ring.
        let second: Vec<i16> = (0..600).map(|i| i16::try_from(-(i + 1)).unwrap()).collect();
        publisher.write_pcm(&second).unwrap();
        assert_eq!(publisher.write_frame(), 1200);
        let bytes = std::fs::read(&backing).unwrap();
        assert_eq!(read_u64(&bytes, 32), 1200);
        // Frames 0..176 were overwritten by the wrapped tail (samples 176..600
        // of `second`, i.e. values -177..-600) starting at ring slot 600.
        let at = |frame: usize| {
            let off = 64 + frame * 2;
            i16::from_le_bytes([bytes[off], bytes[off + 1]])
        };
        assert_eq!(at(600), -1);
        assert_eq!(at(1023), -424);
        assert_eq!(at(0), -425);
        assert_eq!(at(175), -600);

        // A block larger than the ring keeps only its newest frames.
        let big: Vec<i16> = (0..1500).map(|i| i16::try_from(i).unwrap()).collect();
        publisher.write_pcm(&big).unwrap();
        assert_eq!(publisher.write_frame(), 2700);
        let bytes = std::fs::read(&backing).unwrap();
        assert_eq!(read_u64(&bytes, 32), 2700);
        let start = (2700 - 1024) % 1024;
        let expected_newest = 1500 - 1;
        let slot = (start + 1023) % 1024;
        let off = 64 + slot * 2;
        assert_eq!(
            i16::from_le_bytes([bytes[off], bytes[off + 1]]),
            i16::try_from(expected_newest).unwrap()
        );

        drop(publisher);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drop_is_inactive_and_cleans_stale_files_only() {
        let dir = temp_audio_dir("stale");
        let stale = dir.join("phone_as_webcam_pcm_v1.999999.deadbeef.7.shm");
        let sibling = dir.join("phone_as_webcam_pcm_v1.v2.1234.deadbeef.1.shm");
        std::fs::write(&stale, b"stale").unwrap();
        std::fs::write(&sibling, b"sibling").unwrap();
        let pointer_tmp = dir.join("phone_as_webcam_pcm_v1.current.1.2.tmp");
        std::fs::write(&pointer_tmp, b"tmp").unwrap();

        let publisher = AudioShmPublisher::create(&dir, MIN_AUDIO_RING_CAPACITY_FRAMES).unwrap();
        assert!(!stale.exists());
        assert!(!pointer_tmp.exists());
        assert!(sibling.exists(), "dotted sibling must not be removed");
        drop(publisher);
        assert!(sibling.exists());
        let _ = std::fs::remove_file(sibling);
        let _ = std::fs::remove_dir_all(dir);
    }
}
