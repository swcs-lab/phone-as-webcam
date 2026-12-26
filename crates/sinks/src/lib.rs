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
pub mod mac_audio;
pub mod sar;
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
pub use mac_audio::{
    mac_audio_header,
    mac_audio_mapping_size,
    mac_audio_shm_name,
    MacAudioPublisher,
    MAC_AUDIO_CAPACITY_FRAMES,
    MAC_AUDIO_CHANNELS,
    MAC_AUDIO_HEADER_SIZE,
    MAC_AUDIO_MAGIC,
    MAC_AUDIO_SAMPLE_RATE,
    MAC_AUDIO_SHM_PREFIX,
    MAC_AUDIO_VERSION,
};
pub use sar::{
    plan_sar_period,
    pop_sar_period,
    sar_display_name,
    sar_display_names,
    sar_endpoint_id,
    SarBufferLayout,
    SarEndpoint,
    SarEndpointConfig,
    SarEndpointStatus,
    SarPeriodPlan,
    SarRegisterRecord,
    SAR_AUDIO_AREA_BYTES,
    SAR_DEFAULT_DEVICE_NAME,
    SAR_ENDPOINT_CHANNELS,
    SAR_ENDPOINT_ID_MAX_UTF16_UNITS,
    SAR_MAX_CHANNELS,
    SAR_MAX_NAME_UTF16_UNITS,
    SAR_MINIMUM_FRAME_COUNT,
    SAR_NAME_PREFIX,
    SAR_PERIOD_FRAMES,
    SAR_PERIOD_SIZE_BYTES,
    SAR_REGISTER_RECORD_COUNT,
    SAR_REGISTER_RECORD_SIZE,
    SAR_REGISTER_TABLE_BYTES,
    SAR_SAMPLE_RATE,
    SAR_SAMPLE_SIZE,
};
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
