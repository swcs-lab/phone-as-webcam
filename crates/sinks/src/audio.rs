//! `cpal` audio output sink: selects an output device, opens a stream at the
//! device's default format, and feeds it from an [`AudioPipeline`].
//!
//! Mono 48 kHz PCM is pushed into the shared [`PcmQueue`] by the host audio
//! worker. The device callback pulls one resampled mono sample per output
//! frame (adaptively rate-corrected for clock drift) and copies it to every
//! device channel (mono → stereo/duplicate mapping).

use std::{
    fmt,
    sync::{
        Arc,
        Mutex,
        PoisonError,
    },
};

use cpal::{
    traits::{
        DeviceTrait,
        HostTrait,
        StreamTrait,
    },
    FromSample,
    SampleFormat,
    SizedSample,
    Stream,
    StreamConfig,
    SupportedStreamConfig,
};
use phone_as_webcam_media::{
    AudioPipeline,
    AudioPipelineMonitor,
    DriftConfig,
    PcmQueue,
};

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
    /// Stable backend device identifier (WASAPI endpoint ID on Windows), when
    /// available. Endpoint IDs survive friendly-name renames.
    pub id: Option<String>,
    pub name: String,
    pub is_default: bool,
    pub sample_format: String,
    pub channels: u16,
    pub sample_rate: u32,
    /// True when this render endpoint belongs to a virtual audio cable or
    /// similar loopback device whose capture side can be used as a system
    /// microphone.
    pub microphone_capable: bool,
    /// Matching capture endpoint name (for example `CABLE Output (VB-Audio
    /// Virtual Cable)` or `phone as webcam microphone`) when available.
    pub microphone_capture: Option<String>,
    /// Stable backend device identifier for the paired capture endpoint.
    pub microphone_capture_id: Option<String>,
}

fn device_name(device: &cpal::Device) -> String {
    match device.description() {
        Ok(description) => description.name().to_owned(),
        Err(_) => device.to_string(),
    }
}

/// Friendly name applied to the VB-Cable render endpoint by the bundled
/// Windows setup.
pub const PAW_PLAYBACK_ENDPOINT_NAME: &str = "phone as webcam playback";
/// Friendly name applied to the VB-Cable capture endpoint by the bundled
/// Windows setup.
pub const PAW_CAPTURE_ENDPOINT_NAME: &str = "phone as webcam microphone";

const VIRTUAL_CABLE_MARKERS: &[&str] = &[
    "vb-audio",
    "vb-cable",
    "virtual cable",
    "virtual audio cable",
    "voicemeeter",
    "voice meeter",
    "cable input",
    "cable output",
    "phone as webcam microphone",
    "phone as webcam playback",
];

/// Whether a device name looks like a virtual audio cable / loopback endpoint
/// that exposes a paired capture endpoint usable as a system microphone.
#[must_use]
pub fn is_virtual_cable_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    VIRTUAL_CABLE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

fn normalize_device_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Flip whole `input` / `output` words, e.g. `CABLE Input (VB-Audio)` ->
/// `cable output (vb-audio)`.
fn swap_direction_token(name: &str) -> Option<String> {
    let normalized = normalize_device_name(name);
    let mut changed = false;
    let tokens: Vec<String> = normalized
        .split(' ')
        .map(|token| {
            let core = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
            let replacement = match core {
                "input" => {
                    changed = true;
                    Some("output")
                }
                "output" => {
                    changed = true;
                    Some("input")
                }
                _ => None,
            };
            replacement.map_or_else(|| token.to_owned(), |r| token.replace(core, r))
        })
        .collect();
    changed.then(|| tokens.join(" "))
}

/// Known alias pairs that cannot be derived by swapping `Input`/`Output`.
///
/// The bundled setup renames the VB-Cable endpoints to P.A.W. names; newer
/// Voicemeeter versions use `Out B1`/`Out B2` instead of `Output`. Matching by
/// `contains` tolerates the vendor suffix cpal appends to some friendly names.
fn alias_capture_match(output_norm: &str, capture_norm: &str) -> bool {
    let renamed_pair = output_norm.contains(PAW_PLAYBACK_ENDPOINT_NAME)
        && capture_norm.contains(PAW_CAPTURE_ENDPOINT_NAME);
    let voicemeeter_b1 =
        output_norm.contains("voicemeeter input") && capture_norm.contains("voicemeeter out b1");
    let voicemeeter_b2 = output_norm.contains("voicemeeter aux input")
        && capture_norm.contains("voicemeeter out b2");
    let voicemeeter_vaio_out = output_norm.contains("voicemeeter input")
        && capture_norm.contains("voicemeeter output")
        && capture_norm.contains("vaio");
    renamed_pair || voicemeeter_b1 || voicemeeter_b2 || voicemeeter_vaio_out
}

/// Finds the capture endpoint paired with a render endpoint, matching by
/// normalized name, swapped `Input`/`Output` wording, or a known renamed alias.
#[must_use]
pub fn pair_capture_for_output(output_name: &str, capture_names: &[String]) -> Option<String> {
    let normalized: Vec<(String, &String)> = capture_names
        .iter()
        .map(|name| (normalize_device_name(name), name))
        .collect();
    let output = normalize_device_name(output_name);
    if let Some((_, original)) = normalized.iter().find(|(name, _)| *name == output) {
        return Some((*original).clone());
    }
    if let Some(swapped) = swap_direction_token(output_name) {
        if let Some((_, original)) = normalized.iter().find(|(name, _)| *name == swapped) {
            return Some((*original).clone());
        }
    }
    if let Some((_, original)) = normalized
        .iter()
        .find(|(name, _)| alias_capture_match(&output, name))
    {
        return Some((*original).clone());
    }
    None
}

fn list_input_devices(host: &cpal::Host) -> Vec<(String, Option<String>)> {
    host.input_devices().map_or_else(
        |_| Vec::new(),
        |devices| {
            devices
                .map(|device| {
                    let id = device.id().ok().map(|id| id.to_string());
                    (device_name(&device), id)
                })
                .collect()
        },
    )
}

fn pair_capture_info_for_output(
    output_name: &str,
    capture_devices: &[(String, Option<String>)],
) -> Option<(String, Option<String>)> {
    let names: Vec<String> = capture_devices
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let capture = pair_capture_for_output(output_name, &names)?;
    let capture_id = capture_devices
        .iter()
        .find(|(name, _)| *name == capture)
        .and_then(|(_, id)| id.clone());
    Some((capture, capture_id))
}

fn classify_microphone_target(
    output_name: &str,
    capture_devices: &[(String, Option<String>)],
) -> (bool, Option<String>, Option<String>) {
    let Some((capture, capture_id)) = pair_capture_info_for_output(output_name, capture_devices)
    else {
        return (false, None, None);
    };
    if is_virtual_cable_name(&capture) {
        (true, Some(capture), capture_id)
    } else {
        (false, None, None)
    }
}

/// List available capture endpoint names on the default host, for manual
/// pairing when automatic virtual-cable detection cannot identify the pair.
pub fn list_capture_devices() -> Result<Vec<String>, SinkError> {
    let host = cpal::default_host();
    let devices = host
        .input_devices()
        .map_err(|e| SinkError::AudioDevice(e.to_string()))?;
    let mut names = Vec::new();
    for device in devices {
        let name = device_name(&device);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

/// List available output devices on the default host (WASAPI on Windows).
pub fn list_output_devices() -> Result<Vec<AudioDeviceInfo>, SinkError> {
    let host = cpal::default_host();
    let default_id = host.default_output_device().and_then(|d| d.id().ok());
    let capture_devices = list_input_devices(&host);
    let devices = host
        .output_devices()
        .map_err(|e| SinkError::AudioDevice(e.to_string()))?;
    let mut out = Vec::new();
    for (index, device) in devices.enumerate() {
        let name = device_name(&device);
        let device_id = device.id().ok();
        let id = device_id.as_ref().map(ToString::to_string);
        let default_cfg = device.default_output_config().ok();
        let is_default = match (&default_id, &device_id) {
            (Some(default), Some(id)) => *default == *id,
            _ => false,
        };
        let (microphone_capable, microphone_capture, microphone_capture_id) =
            classify_microphone_target(&name, &capture_devices);
        out.push(AudioDeviceInfo {
            index,
            id,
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
            microphone_capable,
            microphone_capture,
            microphone_capture_id,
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
/// host reads a consistent snapshot from its session thread while the stream is
/// running (for live UI status) and again after joining the stream.
#[derive(Default)]
struct StreamErrorState {
    inner: Mutex<AudioStreamErrors>,
}

/// Cloneable handle for reading cpal stream error counters live or after the
/// stream is dropped/joined (mirrors `AudioPipelineMonitor`).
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
    microphone_capable: bool,
    microphone_capture: Option<String>,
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
        let capture_devices = list_input_devices(&host);
        let (microphone_capable, microphone_capture, _) =
            classify_microphone_target(&name, &capture_devices);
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
        let stream = build_stream_for_format(&device, &supported, pipeline, Arc::clone(&errors))?;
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
            microphone_capable,
            microphone_capture,
            errors,
        })
    }

    /// True when the opened render endpoint belongs to a virtual cable whose
    /// capture side can be selected as a system microphone.
    #[must_use]
    pub const fn is_microphone_capable(&self) -> bool {
        self.microphone_capable
    }

    /// Matching capture endpoint name for the virtual cable, if discovered.
    #[must_use]
    pub fn microphone_capture(&self) -> Option<&str> {
        self.microphone_capture.as_deref()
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
            state: Arc::clone(&self.errors),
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
    use std::time::{
        Duration,
        Instant,
    };

    use super::*;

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
    #[allow(clippy::too_many_lines)]
    fn virtual_cable_classification_and_capture_pairing() {
        assert!(is_virtual_cable_name(
            "CABLE Input (VB-Audio Virtual Cable)"
        ));
        assert!(is_virtual_cable_name(
            "CABLE Output (VB-Audio Virtual Cable)"
        ));
        assert!(is_virtual_cable_name(
            "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)"
        ));
        assert!(is_virtual_cable_name("Line 1 (Virtual Audio Cable)"));
        assert!(!is_virtual_cable_name("Speakers (Realtek(R) Audio)"));
        assert!(!is_virtual_cable_name("Headphones (USB Audio)"));

        let captures = vec![
            "Microphone (Realtek(R) Audio)".to_owned(),
            "CABLE Output (VB-Audio Virtual Cable)".to_owned(),
        ];
        assert_eq!(
            pair_capture_for_output("CABLE Input (VB-Audio Virtual Cable)", &captures).as_deref(),
            Some("CABLE Output (VB-Audio Virtual Cable)")
        );
        assert_eq!(
            pair_capture_for_output("Speakers (Realtek(R) Audio)", &captures),
            None
        );

        // VoiceMeeter-style names pair by swapping Input/Output wording.
        let voicemeeter = vec![
            "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)".to_owned(),
            "VoiceMeeter Aux Output (VB-Audio VoiceMeeter AUX VAIO)".to_owned(),
        ];
        assert_eq!(
            pair_capture_for_output(
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                &voicemeeter
            )
            .as_deref(),
            Some("VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)")
        );
        assert_eq!(
            pair_capture_for_output(
                "VoiceMeeter Aux Input (VB-Audio VoiceMeeter AUX VAIO)",
                &voicemeeter
            )
            .as_deref(),
            Some("VoiceMeeter Aux Output (VB-Audio VoiceMeeter AUX VAIO)")
        );
        // Same-name virtual cable render/capture pair.
        let vac = vec!["Line 1 (Virtual Audio Cable)".to_owned()];
        assert_eq!(
            pair_capture_for_output("Line 1 (Virtual Audio Cable)", &vac).as_deref(),
            Some("Line 1 (Virtual Audio Cable)")
        );
        // No cross-vendor fallback: an unrelated capture endpoint must not pair.
        assert!(pair_capture_for_output(
            "VoiceMeeter Aux Input (VB-Audio VoiceMeeter AUX VAIO)",
            &captures
        )
        .is_none());

        let capture_devices = vec![
            (
                "Microphone (Realtek(R) Audio)".to_owned(),
                Some("capture-realtek".to_owned()),
            ),
            (
                "CABLE Output (VB-Audio Virtual Cable)".to_owned(),
                Some("capture-cable".to_owned()),
            ),
        ];
        let (capable, pair, pair_id) =
            classify_microphone_target("CABLE Input (VB-Audio Virtual Cable)", &capture_devices);
        assert!(capable);
        assert_eq!(
            pair.as_deref(),
            Some("CABLE Output (VB-Audio Virtual Cable)")
        );
        assert_eq!(pair_id.as_deref(), Some("capture-cable"));
        let (capable, pair, pair_id) =
            classify_microphone_target("Speakers (Realtek(R) Audio)", &capture_devices);
        assert!(!capable);
        assert_eq!(pair, None);
        assert_eq!(pair_id, None);
        // A same-name non-virtual render/capture pair (e.g. a USB headset) is
        // not a virtual microphone target and exposes no capture tip.
        let headset = vec![("Headset (USB Audio)".to_owned(), None)];
        let (capable, pair, _) = classify_microphone_target("Headset (USB Audio)", &headset);
        assert!(!capable);
        assert_eq!(pair, None);
        // A virtual-cable render endpoint with its capture side missing is not
        // microphone-capable.
        let usb_names = vec!["Microphone (USB)".to_owned()];
        let usb = vec![("Microphone (USB)".to_owned(), None)];
        let (capable, pair, _) =
            classify_microphone_target("CABLE Input (VB-Audio Virtual Cable)", &usb);
        assert!(!capable);
        assert_eq!(pair, None);
        assert!(
            pair_capture_for_output("CABLE Input (VB-Audio Virtual Cable)", &usb_names).is_none()
        );

        // P.A.W. renamed endpoints pair through the explicit alias, with or
        // without the VB-Audio adapter suffix cpal adds on some systems.
        let renamed_with_vendor =
            vec!["phone as webcam microphone (VB-Audio Virtual Cable)".to_owned()];
        let renamed_bare = vec!["phone as webcam microphone".to_owned()];
        assert_eq!(
            pair_capture_for_output(
                "phone as webcam playback (VB-Audio Virtual Cable)",
                &renamed_with_vendor
            )
            .as_deref(),
            Some("phone as webcam microphone (VB-Audio Virtual Cable)")
        );
        assert_eq!(
            pair_capture_for_output("phone as webcam playback", &renamed_bare).as_deref(),
            Some("phone as webcam microphone")
        );
        assert!(is_virtual_cable_name("phone as webcam microphone"));
        assert!(is_virtual_cable_name(
            "phone as webcam microphone (VB-Audio Virtual Cable)"
        ));
        let renamed_devices = vec![(
            "phone as webcam microphone".to_owned(),
            Some("capture-renamed".to_owned()),
        )];
        let (capable, pair, pair_id) =
            classify_microphone_target("phone as webcam playback", &renamed_devices);
        assert!(capable);
        assert_eq!(pair.as_deref(), Some("phone as webcam microphone"));
        assert_eq!(pair_id.as_deref(), Some("capture-renamed"));

        // Newer Voicemeeter capture naming.
        let voicemeeter_new = vec!["VoiceMeeter Out B1".to_owned()];
        assert_eq!(
            pair_capture_for_output(
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                &voicemeeter_new
            )
            .as_deref(),
            Some("VoiceMeeter Out B1")
        );
    }

    #[test]
    fn audio_stream_error_monitor_snapshot_reports_count_and_last() {
        let state = Arc::new(StreamErrorState::default());
        let monitor = AudioStreamErrorMonitor {
            state: Arc::clone(&state),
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
