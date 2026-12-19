//! `cpal` audio output sink: selects an output device, opens a stream at the
//! device's default format, and feeds it from an [`AudioPipeline`].
//!
//! Mono 48 kHz PCM is pushed into the shared [`PcmQueue`] by the host audio
//! worker. The device callback pulls one resampled mono sample per output
//! frame (adaptively rate-corrected for clock drift) and copies it to every
//! device channel (mono → stereo/duplicate mapping).

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig, SupportedStreamConfig};
use phone_as_webcam_media::{AudioPipeline, AudioPipelineMonitor, DriftConfig, PcmQueue};

use crate::error::SinkError;

/// Output device selection for [`AudioOutput::start`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSelection {
    /// System default output device.
    Default,
    /// First output device whose name contains this substring (ASCII
    /// case-insensitive).
    DeviceName(String),
}

impl fmt::Display for AudioSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => f.write_str("default"),
            Self::DeviceName(name) => write!(f, "device:{name}"),
        }
    }
}

/// Enumerated output device summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub index: usize,
    pub name: String,
    pub is_default: bool,
    pub sample_format: String,
    pub channels: u16,
    pub sample_rate: u32,
}

fn device_name(device: &cpal::Device) -> String {
    match device.description() {
        Ok(description) => description.name().to_owned(),
        Err(_) => device.to_string(),
    }
}

/// List available output devices on the default host (WASAPI on Windows).
pub fn list_output_devices() -> Result<Vec<AudioDeviceInfo>, SinkError> {
    let host = cpal::default_host();
    let default_id = host.default_output_device().and_then(|d| d.id().ok());
    let devices = host
        .output_devices()
        .map_err(|e| SinkError::AudioDevice(e.to_string()))?;
    let mut out = Vec::new();
    for (index, device) in devices.enumerate() {
        let name = device_name(&device);
        let default_cfg = device.default_output_config().ok();
        let is_default = match (&default_id, device.id().ok()) {
            (Some(default), Some(id)) => *default == id,
            _ => false,
        };
        out.push(AudioDeviceInfo {
            index,
            name,
            is_default,
            sample_format: default_cfg
                .as_ref()
                .map_or_else(|| "?".to_owned(), |c| format!("{:?}", c.sample_format())),
            channels: default_cfg
                .as_ref()
                .map_or(0, SupportedStreamConfig::channels),
            sample_rate: default_cfg
                .as_ref()
                .map_or(0, SupportedStreamConfig::sample_rate),
        });
    }
    Ok(out)
}

fn select_device(host: &cpal::Host, selection: &AudioSelection) -> Result<cpal::Device, SinkError> {
    match selection {
        AudioSelection::Default => host
            .default_output_device()
            .ok_or_else(|| SinkError::AudioDevice("no default output device available".to_owned())),
        AudioSelection::DeviceName(query) => {
            let needle = query.trim().to_ascii_lowercase();
            if needle.is_empty() {
                return Err(SinkError::AudioDevice(
                    "output device name must not be empty".to_owned(),
                ));
            }
            let devices = host
                .output_devices()
                .map_err(|e| SinkError::AudioDevice(e.to_string()))?;
            for device in devices {
                let name = device_name(&device);
                if name.to_ascii_lowercase().contains(&needle) {
                    return Ok(device);
                }
            }
            Err(SinkError::AudioDevice(format!(
                "no output device matching '{query}'"
            )))
        }
    }
}

/// Snapshot of errors reported by the cpal stream error callback.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioStreamErrors {
    pub count: u64,
    pub last: Option<String>,
}

/// Error state reported by the cpal stream error callback. The callback runs on
/// a backend thread, so it only updates this small mutex-guarded snapshot; the
/// host reads a consistent snapshot from its session thread after joining the
/// stream.
#[derive(Default)]
struct StreamErrorState {
    inner: Mutex<AudioStreamErrors>,
}

/// Cloneable handle for reading cpal stream error counters after the stream is
/// dropped/joined (mirrors `AudioPipelineMonitor`).
#[derive(Clone, Default)]
pub struct AudioStreamErrorMonitor {
    state: Arc<StreamErrorState>,
}

impl AudioStreamErrorMonitor {
    /// Consistent count + last-message snapshot (both updated under one lock).
    #[must_use]
    pub fn snapshot(&self) -> AudioStreamErrors {
        self.state
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    mut pipeline: AudioPipeline,
    errors: Arc<StreamErrorState>,
) -> Result<Stream, SinkError>
where
    T: SizedSample + FromSample<f32>,
{
    if channels == 0 {
        return Err(SinkError::AudioConfig(
            "output device reported zero channels".to_owned(),
        ));
    }
    let error_state = errors;
    let error_callback = move |err: cpal::Error| {
        if let Ok(mut state) = error_state.inner.lock() {
            state.count = state.count.saturating_add(1);
            state.last = Some(err.to_string());
        }
    };
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _info: &cpal::OutputCallbackInfo| {
                for frame in data.chunks_mut(channels) {
                    let mono = pipeline.next_sample();
                    let value = f32::from(mono) / 32768.0;
                    let sample = T::from_sample(value);
                    for slot in frame {
                        *slot = sample;
                    }
                }
            },
            error_callback,
            None,
        )
        .map_err(|e| SinkError::AudioStream(e.to_string()))
}

fn build_stream_for_format(
    device: &cpal::Device,
    supported: &SupportedStreamConfig,
    pipeline: AudioPipeline,
    errors: Arc<StreamErrorState>,
) -> Result<Stream, SinkError> {
    let config: StreamConfig = supported.config();
    let channels = usize::from(supported.channels());
    match supported.sample_format() {
        SampleFormat::I8 => build_stream::<i8>(device, config, channels, pipeline, errors),
        SampleFormat::I16 => build_stream::<i16>(device, config, channels, pipeline, errors),
        SampleFormat::I24 => build_stream::<cpal::I24>(device, config, channels, pipeline, errors),
        SampleFormat::I32 => build_stream::<i32>(device, config, channels, pipeline, errors),
        SampleFormat::I64 => build_stream::<i64>(device, config, channels, pipeline, errors),
        SampleFormat::U8 => build_stream::<u8>(device, config, channels, pipeline, errors),
        SampleFormat::U16 => build_stream::<u16>(device, config, channels, pipeline, errors),
        SampleFormat::U24 => build_stream::<cpal::U24>(device, config, channels, pipeline, errors),
        SampleFormat::U32 => build_stream::<u32>(device, config, channels, pipeline, errors),
        SampleFormat::U64 => build_stream::<u64>(device, config, channels, pipeline, errors),
        SampleFormat::F32 => build_stream::<f32>(device, config, channels, pipeline, errors),
        SampleFormat::F64 => build_stream::<f64>(device, config, channels, pipeline, errors),
        other => Err(SinkError::AudioStream(format!(
            "unsupported output sample format {other:?}"
        ))),
    }
}

/// Active `cpal` output stream plus its producer queue handle and monitor.
///
/// Dropping this value stops playback, joins the backend thread, and releases
/// the device stream. The data callback is lock-free/allocation-free; stream
/// error callbacks only update a small mutex-guarded [`AudioStreamErrors`]
/// snapshot exposed through [`AudioOutput::error_monitor`] for host-side
/// reporting. [`AudioOutput::pause`] is best-effort/asynchronous; dropping the
/// output is the synchronization barrier before final snapshots.
pub struct AudioOutput {
    stream: Stream,
    queue: PcmQueue,
    monitor: AudioPipelineMonitor,
    device_name: String,
    sample_format: String,
    sample_rate: u32,
    channels: u16,
    errors: Arc<StreamErrorState>,
}

impl AudioOutput {
    /// Open the selected output device, start its stream, and return the sink
    /// together with a producer-side [`PcmQueue`] handle (`queue()`).
    pub fn start(
        selection: &AudioSelection,
        capacity_samples: usize,
        drift: DriftConfig,
    ) -> Result<Self, SinkError> {
        let host = cpal::default_host();
        let device = select_device(&host, selection)?;
        let name = device_name(&device);
        let supported = device
            .default_output_config()
            .map_err(|e| SinkError::AudioConfig(e.to_string()))?;
        let sample_format = format!("{:?}", supported.sample_format());
        let channels = supported.channels();
        let sample_rate = supported.sample_rate();
        let queue = PcmQueue::new(capacity_samples);
        let (pipeline, monitor) = AudioPipeline::new(queue.clone(), sample_rate, drift)
            .map_err(|e| SinkError::AudioPipeline(e.to_string()))?;
        let errors = Arc::new(StreamErrorState::default());
        let stream = build_stream_for_format(&device, &supported, pipeline, errors.clone())?;
        stream
            .play()
            .map_err(|e| SinkError::AudioStream(e.to_string()))?;
        Ok(Self {
            stream,
            queue,
            monitor,
            device_name: name,
            sample_format,
            sample_rate,
            channels,
            errors,
        })
    }

    /// Producer-side queue handle for decoded 48 kHz mono PCM.
    #[must_use]
    pub fn queue(&self) -> PcmQueue {
        self.queue.clone()
    }

    /// Live playback pipeline counters.
    #[must_use]
    pub fn monitor(&self) -> AudioPipelineMonitor {
        self.monitor.clone()
    }

    /// Request that the output stream pause (best-effort). On WASAPI this is
    /// asynchronous (it enqueues a pause command); dropping [`AudioOutput`]
    /// joins the backend thread and is the synchronization barrier that
    /// guarantees no further callbacks before a final snapshot.
    pub fn pause(&self) -> Result<(), SinkError> {
        self.stream
            .pause()
            .map_err(|e| SinkError::AudioStream(e.to_string()))
    }

    #[must_use]
    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    #[must_use]
    pub fn sample_format(&self) -> &str {
        &self.sample_format
    }

    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    #[must_use]
    pub const fn channels(&self) -> u16 {
        self.channels
    }

    /// Cloneable error monitor for consistent post-drop error snapshots.
    #[must_use]
    pub fn error_monitor(&self) -> AudioStreamErrorMonitor {
        AudioStreamErrorMonitor {
            state: self.errors.clone(),
        }
    }

    /// Number of errors reported by the cpal stream error callback so far.
    #[must_use]
    pub fn stream_error_count(&self) -> u64 {
        self.error_monitor().snapshot().count
    }

    /// Last error message reported by the cpal stream error callback, if any.
    #[must_use]
    pub fn last_stream_error(&self) -> Option<String> {
        self.error_monitor().snapshot().last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn unknown_device_name_is_reported() {
        match AudioOutput::start(
            &AudioSelection::DeviceName("__no_such_phone_as_webcam_test_device__".to_owned()),
            4_800,
            DriftConfig::default(),
        ) {
            Err(SinkError::AudioDevice(message)) => {
                assert_ne!(message.len(), 0);
            }
            Err(other) => panic!("expected AudioDevice error, got {other}"),
            Ok(_) => panic!("unexpectedly matched a nonexistent device name"),
        }
        // Empty/whitespace names are rejected before touching devices.
        assert!(matches!(
            AudioOutput::start(
                &AudioSelection::DeviceName("   ".to_owned()),
                4_800,
                DriftConfig::default()
            ),
            Err(SinkError::AudioDevice(_))
        ));
    }

    #[test]
    fn default_output_stream_starts_and_renders_silence_if_available() {
        let selection = AudioSelection::Default;
        let output = match AudioOutput::start(&selection, 4_800, DriftConfig::default()) {
            Ok(output) => output,
            // Headless/CI machines or busy/missing audio services are expected.
            Err(
                SinkError::AudioDevice(_) | SinkError::AudioConfig(_) | SinkError::AudioStream(_),
            ) => return,
            Err(other) => panic!("unexpected audio output start error: {other}"),
        };
        assert!(output.channels() > 0);
        assert!(output.sample_rate() > 0);
        assert_ne!(output.device_name().len(), 0);
        assert_eq!(output.stream_error_count(), 0);
        // No PCM pushed: the pipeline should emit prefill silence. Poll up to
        // 2 seconds for the backend callback thread to run.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snap = output.monitor().snapshot();
            if snap.total_frames > 0 {
                assert_eq!(snap.audio_frames, 0);
                break;
            }
            assert!(Instant::now() < deadline, "audio callback did not run");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn audio_stream_error_monitor_snapshot_reports_count_and_last() {
        let state = Arc::new(StreamErrorState::default());
        let monitor = AudioStreamErrorMonitor {
            state: state.clone(),
        };
        assert_eq!(monitor.snapshot(), AudioStreamErrors::default());
        {
            let mut inner = state.inner.lock().unwrap();
            inner.count = 2;
            inner.last = Some("device lost".to_owned());
        }
        let snapshot = monitor.snapshot();
        assert_eq!(snapshot.count, 2);
        assert_eq!(snapshot.last.as_deref(), Some("device lost"));
    }
}
