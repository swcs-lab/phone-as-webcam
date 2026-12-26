//! Error type for output sinks.

use std::fmt;

/// Sink initialization or runtime error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkError {
    AudioDevice(String),
    AudioConfig(String),
    AudioStream(String),
    AudioPipeline(String),
    SharedMemory(String),
    Frame(String),
    Sar(String),
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AudioDevice(s) => write!(f, "audio device error: {s}"),
            Self::AudioConfig(s) => write!(f, "audio config error: {s}"),
            Self::AudioStream(s) => write!(f, "audio stream error: {s}"),
            Self::AudioPipeline(s) => write!(f, "audio pipeline error: {s}"),
            Self::SharedMemory(s) => write!(f, "shared memory error: {s}"),
            Self::Frame(s) => write!(f, "frame sink error: {s}"),
            Self::Sar(s) => write!(f, "SAR host error: {s}"),
        }
    }
}

impl std::error::Error for SinkError {}
