//! OS-facing media output sinks for the phone-as-webcam clean-room host.
//!
//! - [`audio`]: bounded PCM playback via `cpal` (WASAPI on Windows) with
//!   resampling and clock-drift control supplied by [`phone_as_webcam_media`].
//! - [`shm`]: triple-buffered canonical NV12 frame publisher over named
//!   shared memory, plus a reader for sinks/tests.
//!
//! This crate confines its `unsafe` code to the shared-memory mapping/atomic
//! access in [`shm`]; `phone-as-webcam-winmedia` separately confines its
//! Media Foundation COM/D3D11 `unsafe` code to its `mf` module, and the core
//! proto, media, transport, host, ui, and wire-probe crates remain
//! `#![forbid(unsafe_code)]`.

#![deny(unsafe_code)]
#![allow(clippy::doc_markdown, clippy::missing_errors_doc)]

pub mod audio;
pub mod audio_shm;
pub mod error;
pub mod shm;

pub use audio::{
    is_virtual_cable_name,
    list_capture_devices,
    list_output_devices,
    pair_capture_for_output,
    AudioDeviceInfo,
    AudioOutput,
    AudioSelection,
    AudioStreamErrorMonitor,
    AudioStreamErrors,
    PAW_CAPTURE_ENDPOINT_NAME,
    PAW_PLAYBACK_ENDPOINT_NAME,
};
pub use audio_shm::{
    audio_shm_dir,
    AudioShmPublisher,
    AUDIO_SHM_CHANNELS,
    AUDIO_SHM_DIR_ENV,
    AUDIO_SHM_HEADER_SIZE,
    AUDIO_SHM_MAGIC,
    AUDIO_SHM_NAME,
    AUDIO_SHM_SAMPLE_RATE,
    AUDIO_SHM_VERSION,
    DEFAULT_AUDIO_RING_CAPACITY_FRAMES,
    DEFAULT_AUDIO_SHM_DIR,
    MAX_AUDIO_RING_CAPACITY_FRAMES,
    MIN_AUDIO_RING_CAPACITY_FRAMES,
};
pub use error::SinkError;
pub use shm::{
    cross_session_shm_dir,
    reader_lock_dir,
    validate_shm_name,
    CrossSessionShmPublisher,
    CrossSessionShmReader,
    ShmFrameInfo,
    ShmFramePublisher,
    ShmFrameReader,
    ShmLayout,
    CROSS_SHM_DIR_ENV,
    DEFAULT_CROSS_SHM_DIR,
    SHM_HEADER_SIZE,
    SHM_MAGIC,
    SHM_SLOT_COUNT,
    SHM_VERSION,
};
