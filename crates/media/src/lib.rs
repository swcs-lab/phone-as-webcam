//! Clean-room media decoding for phone-as-webcam.
//!
//! Phase 2B decoders:
//! - H.264 Annex B via OpenH264, converted to canonical tightly packed NV12.
//! - Opus 48 kHz mono via `audiopus`/libopus, producing int16 PCM.
//!
//! This crate deliberately contains no I/O, no device enumeration, and no
//! platform-specific sink code so it can be unit-tested with synthetic frames.

#![forbid(unsafe_code)]
#![allow(clippy::doc_markdown, clippy::missing_errors_doc)]

pub mod audio;
pub mod audio_pipeline;
pub mod error;
pub mod video;

pub use audio::{
    OpusDecoder,
    MAX_OPUS_SAMPLES_48K_MONO,
};
pub use audio_pipeline::{
    drift_adjustment,
    AudioPipeline,
    AudioPipelineMonitor,
    AudioPipelineSnapshot,
    AudioQueueCounters,
    DriftConfig,
    PcmQueue,
    AUDIO_SAMPLE_RATE_HZ,
    DEFAULT_AUDIO_BUFFER_SAMPLES,
    DEFAULT_MAX_RATE_ADJUST,
};
pub use error::MediaError;
pub use video::{
    convert_yuv_to_nv12,
    DecodedFrame,
    H264Decoder,
    PixelFormat,
};
