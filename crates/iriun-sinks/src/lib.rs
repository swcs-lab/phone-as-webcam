//! OS-facing media output sinks for the clean-room Iriun host.
//!
//! - [`audio`]: bounded PCM playback via `cpal` (WASAPI on Windows) with
//!   resampling and clock-drift control supplied by [`iriun_media`].
//! - [`shm`]: triple-buffered canonical NV12 frame publisher over named
//!   shared memory, plus a reader for sinks/tests.
//!
//! This crate contains the only `unsafe` code in the workspace (the shared
//! memory mapping/atomic access in [`shm`]); the core protocol, media, and
//! host crates remain `#![forbid(unsafe_code)]`.

#![deny(unsafe_code)]
#![allow(clippy::doc_markdown, clippy::missing_errors_doc)]

pub mod audio;
pub mod error;
pub mod shm;

pub use audio::{
    list_output_devices, AudioDeviceInfo, AudioOutput, AudioSelection, AudioStreamErrorMonitor,
    AudioStreamErrors,
};
pub use error::SinkError;
pub use shm::{
    reader_lock_dir, validate_shm_name, ShmFrameInfo, ShmFramePublisher, ShmFrameReader, ShmLayout,
    SHM_HEADER_SIZE, SHM_MAGIC, SHM_SLOT_COUNT, SHM_VERSION,
};
