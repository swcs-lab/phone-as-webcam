//! Pure UI state, host-config builders and formatting helpers.
//!
//! Nothing in this module touches nsh or wgpu, so every rule here is covered
//! by ordinary unit tests.

use std::{
    fmt::Write as _,
    sync::OnceLock,
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_host::{
    AudioOutputMode,
    AudioOutputSummary,
    BatteryLevel,
    ControlCommand,
    DecoderKind,
    DoctorReport,
    HostConfig,
    PhoneBattery,
    SelectedFormat,
    UiAudioStatus,
    UiPhase,
    VideoSinkMode,
    DEFAULT_SHM_NAME,
};
use phone_as_webcam_proto::{
    FocusAction,
    FormatEntry,
};
use phone_as_webcam_sinks::AudioDeviceInfo;
use qrcode::{
    Color as QrColor,
    EcLevel,
    QrCode,
};

/// Quiet-zone width in modules around a rendered QR code.
pub const QR_QUIET_ZONE: usize = 4;

/// Pure boolean matrix of a QR code (including the quiet zone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    /// Width and height in modules (square).
    pub width: usize,
    /// Row-major modules; `true` = dark.
    pub cells: Vec<bool>,
}

impl QrMatrix {
    /// Returns whether the module at `(x, y)` is dark (out-of-bounds = light).
    #[must_use]
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        if x >= self.width || y >= self.width {
            return false;
        }
        self.cells
            .get(y.saturating_mul(self.width).saturating_add(x))
            .copied()
            .unwrap_or(false)
    }
}

/// Encodes a pairing payload as a medium-error-correction QR matrix with a
/// four-module quiet zone.
///
/// # Errors
///
/// Returns a human-readable error when the payload cannot fit in a QR symbol.
pub fn encode_qr_matrix(text: &str) -> Result<QrMatrix, String> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|error| format!("QR encoding failed: {error}"))?;
    let base = code.width();
    let width = base + QR_QUIET_ZONE * 2;
    let mut cells = vec![false; width * width];
    let colors = code.to_colors();
    for y in 0..base {
        for x in 0..base {
            if matches!(colors.get(y * base + x), Some(QrColor::Dark)) {
                let dst_y = y + QR_QUIET_ZONE;
                let dst_x = x + QR_QUIET_ZONE;
                cells[dst_y * width + dst_x] = true;
            }
        }
    }
    Ok(QrMatrix { width, cells })
}

/// Window title and product name (clean-room `phone-as-webcam`).
pub const APP_TITLE: &str = "phone-as-webcam";
/// Endpoint shown by default in the connection panel.
pub const DEFAULT_ENDPOINT: &str = "192.168.1.8:4699";
/// Shared-memory mapping the host publishes canonical NV12 frames into.
pub const SHM_NAME: &str = DEFAULT_SHM_NAME;
/// Hint shown next to the shared-memory name.
pub const SHM_HINT: &str = "The phone-as-webcam Virtual Camera shim consumes decoded NV12 frames from this shared-memory mapping.";

/// Preview viewport width in points (16:9).
pub const PREVIEW_W: f32 = 700.0;
/// Preview viewport height in points.
pub const PREVIEW_H: f32 = 394.0;
/// Minimum sidebar width in points.
pub const SIDEBAR_MIN_W: f32 = 348.0;
/// Width of the clickable zoom track in points.
pub const ZOOM_TRACK_W: f32 = 190.0;
/// Maximum zoom value accepted by phone button 4.
pub const ZOOM_MAX: i32 = 100;
/// Zoom step for the `-` / `+` buttons.
pub const ZOOM_STEP: i32 = 5;
// Phone button ids come straight from the protocol crate (single source of truth).
pub use phone_as_webcam_proto::{
    BUTTON_AE_AWB_LOCK,
    BUTTON_FLASH,
    BUTTON_MIC,
    BUTTON_MIRROR,
    BUTTON_NEXT_CAMERA,
    BUTTON_SELECT_CAMERA,
    BUTTON_ZOOM,
};

static APP_START: OnceLock<Instant> = OnceLock::new();

/// Process start instant used for the in-app activity log timestamps.
pub fn app_started() -> Instant {
    *APP_START.get_or_init(Instant::now)
}

/// Formats an elapsed duration as `mm:ss`.
pub fn format_elapsed(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

/// Formats a pairing countdown in whole seconds as `m:ss`.
#[must_use]
pub fn format_pairing_countdown(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Audio playback selection exposed by the connection panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioChoice {
    /// Decode audio without opening a playback device.
    None,
    /// Play to the system default output device.
    Default,
    /// A saved device disappeared; do not silently route to speakers.
    NotRouted,
    /// Play to the enumerated device with this name.
    Device(String),
}

impl AudioChoice {
    /// Short label for the selector button.
    pub fn label(&self) -> String {
        match self {
            Self::None => "None (no playback)".to_owned(),
            Self::Default => "System default".to_owned(),
            Self::NotRouted => "Not routed (saved output unavailable)".to_owned(),
            Self::Device(name) => name.clone(),
        }
    }

    /// Host configuration mode for this choice.
    pub fn to_mode(&self) -> AudioOutputMode {
        match self {
            Self::None | Self::NotRouted => AudioOutputMode::None,
            Self::Default => AudioOutputMode::Default,
            Self::Device(name) => AudioOutputMode::Device(name.clone()),
        }
    }
}

/// Serializes an audio selection for the persisted settings file.
#[must_use]
pub fn serialize_audio_choice(choice: &AudioChoice) -> String {
    match choice {
        AudioChoice::None => "none".to_owned(),
        AudioChoice::Default => "default".to_owned(),
        AudioChoice::NotRouted => "not-routed".to_owned(),
        AudioChoice::Device(name) => format!("device:{name}"),
    }
}

/// Parses a persisted audio selection. Returns `None` for malformed input.
#[must_use]
pub fn parse_audio_choice(text: &str) -> Option<AudioChoice> {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    match trimmed {
        "none" => Some(AudioChoice::None),
        "default" => Some(AudioChoice::Default),
        "not-routed" => Some(AudioChoice::NotRouted),
        _ => {
            let name = trimmed.strip_prefix("device:")?;
            (!name.trim().is_empty()).then(|| AudioChoice::Device(name.to_owned()))
        }
    }
}

/// Persisted audio route with stable endpoint identifiers alongside the
/// human-readable selection. IDs survive endpoint friendly-name renames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAudioChoice {
    pub choice: AudioChoice,
    pub device_id: Option<String>,
    pub capture_name: Option<String>,
    pub capture_id: Option<String>,
}

impl Default for SavedAudioChoice {
    fn default() -> Self {
        Self {
            choice: AudioChoice::Default,
            device_id: None,
            capture_name: None,
            capture_id: None,
        }
    }
}

/// Serializes a saved audio route. The first line stays compatible with the
/// old `device:<name>` format; optional metadata follows on separate lines.
#[must_use]
pub fn serialize_audio_settings(saved: &SavedAudioChoice) -> String {
    let mut text = serialize_audio_choice(&saved.choice);
    if let Some(id) = &saved.device_id {
        text.push_str("\nid:");
        text.push_str(id);
    }
    if let Some(name) = &saved.capture_name {
        text.push_str("\ncapture:");
        text.push_str(name);
    }
    if let Some(id) = &saved.capture_id {
        text.push_str("\ncapture-id:");
        text.push_str(id);
    }
    text
}

/// Parses a persisted audio route, accepting the legacy single-line format.
#[must_use]
pub fn parse_audio_settings(text: &str) -> Option<SavedAudioChoice> {
    let normalized = text.replace("\r\n", "\n");
    let trimmed = normalized.trim_end_matches(['\r', '\n']);
    let mut lines = trimmed.split('\n');
    let first = lines.next()?.trim_end_matches('\r');
    let choice = parse_audio_choice(first)?;
    let mut saved = SavedAudioChoice {
        choice,
        ..SavedAudioChoice::default()
    };
    for line in lines {
        let line = line.trim_end_matches('\r');
        if let Some(value) = line.strip_prefix("id:") {
            if !value.is_empty() {
                saved.device_id = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("capture:") {
            if !value.trim().is_empty() {
                saved.capture_name = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("capture-id:") {
            if !value.is_empty() {
                saved.capture_id = Some(value.to_owned());
            }
        }
    }
    Some(saved)
}

/// Builds the persisted form of an enumerated device choice, including render
/// and capture endpoint IDs.
#[must_use]
pub fn saved_audio_choice_for(
    choice: &AudioChoice,
    devices: &[AudioDeviceInfo],
) -> SavedAudioChoice {
    let mut saved = SavedAudioChoice {
        choice: choice.clone(),
        ..SavedAudioChoice::default()
    };
    if let AudioChoice::Device(name) = choice {
        if let Some(device) = devices.iter().find(|device| device.name == *name) {
            saved.device_id.clone_from(&device.id);
            saved.capture_name.clone_from(&device.microphone_capture);
            saved.capture_id.clone_from(&device.microphone_capture_id);
        }
    }
    saved
}

fn normalized_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Resolves a saved route against current devices: endpoint ID first, then
/// exact friendly name, then the known VB-Cable baseline/renamed alias pair.
#[must_use]
pub fn resolve_audio_choice(
    saved: &SavedAudioChoice,
    devices: &[AudioDeviceInfo],
) -> Option<AudioChoice> {
    let AudioChoice::Device(saved_name) = &saved.choice else {
        return Some(saved.choice.clone());
    };
    if let Some(id) = saved.device_id.as_deref() {
        if let Some(device) = devices
            .iter()
            .find(|device| device.id.as_deref() == Some(id))
        {
            return Some(AudioChoice::Device(device.name.clone()));
        }
    }
    if let Some(device) = devices.iter().find(|device| device.name == *saved_name) {
        return Some(AudioChoice::Device(device.name.clone()));
    }
    let saved_norm = normalized_name(saved_name);
    let saved_is_cable =
        saved_norm.contains("cable input") || saved_norm.contains("phone as webcam playback");
    if saved_is_cable {
        if let Some(device) = devices
            .iter()
            .find(|device| normalized_name(&device.name).contains("phone as webcam playback"))
        {
            return Some(AudioChoice::Device(device.name.clone()));
        }
        if saved_norm.contains("phone as webcam playback") {
            if let Some(device) = devices
                .iter()
                .find(|device| normalized_name(&device.name).contains("cable input"))
            {
                return Some(AudioChoice::Device(device.name.clone()));
            }
        }
    }
    None
}

/// Warning shown when the selected microphone route is also the Windows
/// default playback endpoint, which can leak desktop audio into meetings.
#[must_use]
pub fn microphone_route_default_playback_warning(
    choice: &AudioChoice,
    devices: &[AudioDeviceInfo],
) -> Option<String> {
    let device = match choice {
        AudioChoice::Device(name) => devices
            .iter()
            .find(|device| device.name == *name && device.microphone_capable),
        AudioChoice::Default => devices
            .iter()
            .find(|device| device.is_default && device.microphone_capable),
        AudioChoice::None | AudioChoice::NotRouted => None,
    }?;
    device.is_default.then(|| {
        format!(
            "Warning: \"{}\" is currently your Windows default playback device. Set speakers/headphones as the default so other apps do not send sound into the phone microphone route.",
            device.name
        )
    })
}

/// Whether any enumerated output is a virtual cable whose capture side can be
/// selected as a system microphone.
#[must_use]
pub fn has_microphone_target(devices: &[AudioDeviceInfo]) -> bool {
    devices.iter().any(|device| device.microphone_capable)
}

/// The detected microphone-capable output to suggest: prefer the system
/// default cable when it is one, otherwise the first microphone-capable
/// output. Shared by the one-click action and the capture-endpoint hint so
/// both always refer to the same cable.
fn preferred_microphone_device(devices: &[AudioDeviceInfo]) -> Option<&AudioDeviceInfo> {
    devices
        .iter()
        .find(|device| device.is_default && device.microphone_capable)
        .or_else(|| devices.iter().find(|device| device.microphone_capable))
}

/// Suggested output choice that can act as a system microphone (a virtual
/// cable render endpoint paired with a capture endpoint).
#[must_use]
pub fn suggested_microphone_choice(devices: &[AudioDeviceInfo]) -> Option<AudioChoice> {
    preferred_microphone_device(devices).map(|device| AudioChoice::Device(device.name.clone()))
}

/// Whether `choice` already targets a microphone-capable output. `Default`
/// counts only when the enumerated system default is itself microphone-capable.
#[must_use]
pub fn is_microphone_route(choice: &AudioChoice, devices: &[AudioDeviceInfo]) -> bool {
    match choice {
        AudioChoice::None | AudioChoice::NotRouted => false,
        AudioChoice::Default => devices
            .iter()
            .any(|device| device.is_default && device.microphone_capable),
        AudioChoice::Device(name) => devices
            .iter()
            .any(|device| device.name == *name && device.microphone_capable),
    }
}

/// All audio choices for a dropdown: None, Default, then microphone-capable
/// devices first, then the remaining enumerated devices.
pub fn audio_choices(devices: &[AudioDeviceInfo]) -> Vec<AudioChoice> {
    let mut choices = vec![AudioChoice::None, AudioChoice::Default];
    for device in devices.iter().filter(|device| device.microphone_capable) {
        let choice = AudioChoice::Device(device.name.clone());
        if !choices.contains(&choice) {
            choices.push(choice);
        }
    }
    for device in devices.iter().filter(|device| !device.microphone_capable) {
        let choice = AudioChoice::Device(device.name.clone());
        if !choices.contains(&choice) {
            choices.push(choice);
        }
    }
    choices
}

/// Label for an audio choice, annotating the system default, a microphone
/// route, or a missing device.
pub fn audio_choice_label(choice: &AudioChoice, devices: &[AudioDeviceInfo]) -> String {
    match choice {
        AudioChoice::None | AudioChoice::Default | AudioChoice::NotRouted => choice.label(),
        AudioChoice::Device(name) => match devices.iter().find(|device| device.name == *name) {
            Some(device) if device.microphone_capable => format!(
                "Microphone: {name} → {}{}",
                device
                    .microphone_capture
                    .as_deref()
                    .unwrap_or("capture endpoint"),
                if device.is_default {
                    " (system default)"
                } else {
                    ""
                }
            ),
            Some(device) if device.is_default => format!("{name} (system default)"),
            Some(_) => name.clone(),
            None => format!("{name} (not found)"),
        },
    }
}

/// Hint naming the capture endpoint to pick inside a meeting app for the
/// selected/active microphone route.
#[must_use]
pub fn microphone_capture_hint(
    choice: &AudioChoice,
    devices: &[AudioDeviceInfo],
    audio_status: Option<&UiAudioStatus>,
) -> String {
    if let Some(capture) = audio_status.and_then(|status| status.microphone_capture.as_deref()) {
        return capture.to_owned();
    }
    if let AudioChoice::Device(name) = choice {
        if let Some(capture) = devices
            .iter()
            .find(|device| device.name == *name && device.microphone_capable)
            .and_then(|device| device.microphone_capture.as_deref())
        {
            return capture.to_owned();
        }
    }
    // No live route yet: suggest the paired capture endpoint of the same
    // preferred cable the one-click action would select.
    preferred_microphone_device(devices)
        .and_then(|device| device.microphone_capture.as_deref())
        .unwrap_or("the cable's capture endpoint (for example phone as webcam microphone)")
        .to_owned()
}

/// Microphone status shown in the Audio & microphone panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicState {
    Live,
    Muted,
    Unavailable,
    NotRouted,
}

/// Observable inputs used to derive the honest microphone status.
#[derive(Debug, Clone, Copy)]
pub struct MicObservation<'a> {
    pub active: bool,
    pub controls_ready: bool,
    /// `audio_enable` of the selected format (`None` before selection).
    pub audio_enabled: Option<bool>,
    /// `audio_available` advertised by the phone's `0x0a` format list.
    pub audio_available: Option<bool>,
    /// Sender-echoed button-10 state (`Some(true)` = capture running).
    pub echo: Option<bool>,
    /// Optimistic local toggle state used only until the first echo arrives.
    pub optimistic_on: bool,
    /// Error opening the selected output device, if any.
    pub audio_error: Option<&'a str>,
    /// No decoded audio frames arrived while the sender reports mic on.
    pub audio_stalled: bool,
    /// Live audio output route state from the host snapshot.
    pub audio_status: Option<&'a UiAudioStatus>,
}

/// Derived microphone status for the GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicStatus {
    pub state: MicState,
    pub label: String,
    pub detail: Option<String>,
    pub toggle_enabled: bool,
}

impl MicStatus {
    /// Whether the phone microphone is effectively on according to the sender
    /// echo (falling back to the optimistic state before the first echo).
    #[must_use]
    pub fn is_on(&self, observation: &MicObservation<'_>) -> bool {
        match self.state {
            MicState::Live => true,
            MicState::Muted => false,
            MicState::Unavailable | MicState::NotRouted => {
                observation.echo.unwrap_or(observation.optimistic_on)
            }
        }
    }
}

/// Derives the honest microphone status: unavailable when audio was not
/// negotiated or the phone reported it could not start capture, not routed
/// when no healthy microphone-capable output is active, otherwise live/muted
/// following the sender's button-10 echo.
#[must_use]
pub fn microphone_status(observation: &MicObservation<'_>) -> MicStatus {
    if !observation.active || !observation.controls_ready {
        return MicStatus {
            state: MicState::NotRouted,
            label: "Not routed".to_owned(),
            detail: Some("Connect to route phone audio to a microphone.".to_owned()),
            toggle_enabled: false,
        };
    }
    if observation.audio_enabled == Some(false) {
        return MicStatus {
            state: MicState::Unavailable,
            label: "Microphone unavailable".to_owned(),
            detail: Some("Audio is disabled in the negotiated format.".to_owned()),
            toggle_enabled: false,
        };
    }
    if observation.audio_available == Some(false) {
        return MicStatus {
            state: MicState::Unavailable,
            label: "Microphone unavailable".to_owned(),
            detail: Some(
                "Phone reports audio capture unavailable (RECORD_AUDIO permission denied or encoder unavailable)."
                    .to_owned(),
            ),
            toggle_enabled: false,
        };
    }
    if let Some(error) = observation.audio_error {
        return MicStatus {
            state: MicState::Unavailable,
            label: "Microphone unavailable".to_owned(),
            detail: Some(format!("Audio output unavailable: {error}")),
            toggle_enabled: false,
        };
    }
    let Some(status) = observation.audio_status else {
        return MicStatus {
            state: MicState::NotRouted,
            label: "Not routed".to_owned(),
            detail: Some(
                "Audio output is not open. Choose a microphone output and reconnect.".to_owned(),
            ),
            toggle_enabled: true,
        };
    };
    if status.stream_errors > 0 {
        let reason = status
            .last_stream_error
            .as_deref()
            .unwrap_or("audio output device is unavailable");
        return MicStatus {
            state: MicState::NotRouted,
            label: "Not routed".to_owned(),
            detail: Some(format!("Audio output error: {reason}")),
            toggle_enabled: true,
        };
    }
    if !status.microphone_capable {
        return MicStatus {
            state: MicState::NotRouted,
            label: "Not routed".to_owned(),
            detail: Some(
                "Choose a microphone output (virtual audio cable) to use the phone as a system microphone. Speakers/headphones still work."
                    .to_owned(),
            ),
            toggle_enabled: true,
        };
    }
    if observation.audio_stalled && observation.echo == Some(true) {
        return MicStatus {
            state: MicState::Unavailable,
            label: "Microphone unavailable".to_owned(),
            detail: Some(
                "No audio frames received from the phone while the microphone reports on."
                    .to_owned(),
            ),
            toggle_enabled: true,
        };
    }
    let on = observation.echo.unwrap_or(observation.optimistic_on);
    if on {
        MicStatus {
            state: MicState::Live,
            label: format!("Mic live · {}", status.device),
            detail: None,
            toggle_enabled: true,
        }
    } else {
        MicStatus {
            state: MicState::Muted,
            label: "Mic muted".to_owned(),
            detail: None,
            toggle_enabled: true,
        }
    }
}

/// One-line description of the finished session's audio sink.
pub fn audio_output_summary_label(summary: &AudioOutputSummary) -> String {
    format!(
        "{} ({} Hz, {} ch)",
        summary.device, summary.sample_rate, summary.channels
    )
}

/// A phone remembered from QR pairing or a completed connection so the user
/// can reconnect from the device list without scanning a new QR code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedDevice {
    pub endpoint: String,
    pub name: Option<String>,
    pub uid: Option<String>,
}

fn sanitize_device_field(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if matches!(c, '\t' | '\r' | '\n') {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn clean_device_optional(value: Option<&str>) -> Option<String> {
    value
        .map(sanitize_device_field)
        .filter(|value| !value.is_empty())
}

/// Serializes known devices as one tab-separated `endpoint\tname\tuid` line
/// per device. Empty names/uids are kept as empty fields.
#[must_use]
pub fn serialize_saved_devices(devices: &[SavedDevice]) -> String {
    devices
        .iter()
        .filter_map(|device| {
            let endpoint = sanitize_device_field(&device.endpoint);
            if endpoint.is_empty() || endpoint.chars().any(char::is_whitespace) {
                return None;
            }
            let name = clean_device_optional(device.name.as_deref()).unwrap_or_default();
            let uid = clean_device_optional(device.uid.as_deref()).unwrap_or_default();
            Some(format!("{endpoint}\t{name}\t{uid}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses the saved-device file, ignoring malformed lines and merging
/// duplicate endpoints/UIDs deterministically.
#[must_use]
pub fn parse_saved_devices(text: &str) -> Vec<SavedDevice> {
    let mut devices = Vec::new();
    for raw in text.replace("\r\n", "\n").lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let mut fields = line.splitn(3, '\t');
        let endpoint = sanitize_device_field(fields.next().unwrap_or_default());
        if endpoint.is_empty() || endpoint.chars().any(char::is_whitespace) {
            continue;
        }
        let name = clean_device_optional(fields.next());
        let uid = clean_device_optional(fields.next());
        upsert_saved_device(
            &mut devices,
            SavedDevice {
                endpoint,
                name,
                uid,
            },
        );
    }
    devices
}

/// Inserts a device or updates the existing entry with the same endpoint or
/// UID (so reconnecting on a new IP keeps the same saved device).
pub fn upsert_saved_device(devices: &mut Vec<SavedDevice>, device: SavedDevice) {
    let endpoint = sanitize_device_field(&device.endpoint);
    if endpoint.is_empty() {
        return;
    }
    let device = SavedDevice {
        endpoint,
        name: clean_device_optional(device.name.as_deref()),
        uid: clean_device_optional(device.uid.as_deref()),
    };
    let position = devices.iter().position(|existing| {
        existing.endpoint == device.endpoint
            || match (&existing.uid, &device.uid) {
                (Some(left), Some(right)) => left == right,
                _ => false,
            }
    });
    match position {
        Some(index) => devices[index] = device,
        None => devices.push(device),
    }
}

/// Primary label for a saved device row: `Name — endpoint` when the phone
/// identified itself, otherwise the endpoint alone.
#[must_use]
pub fn saved_device_label(device: &SavedDevice) -> String {
    match device
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        Some(name) => format!("{name} — {}", device.endpoint),
        None => device.endpoint.clone(),
    }
}

/// Connection form contents, converted into a [`HostConfig`] at connect time.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectForm {
    pub endpoint: String,
    pub passcode: String,
    pub codec_raw: u32,
    pub audio: AudioChoice,
}

impl ConnectForm {
    /// Validates the user-editable fields before a session is started.
    pub fn validate(&self) -> Result<(), String> {
        let endpoint = self.endpoint.trim();
        if endpoint.is_empty() {
            return Err("Endpoint is required (for example 192.168.1.8:4699)".to_owned());
        }
        if endpoint.chars().any(char::is_whitespace) {
            return Err("Endpoint must not contain whitespace".to_owned());
        }
        if !matches!(self.codec_raw, 1 | 2) {
            return Err(format!("Unsupported codec id {}", self.codec_raw));
        }
        Ok(())
    }

    /// Builds the [`HostConfig`] for a UI session.
    ///
    /// `seconds` is `None` (stream until the peer closes or Disconnect is
    /// pressed), the video sink is always the canonical NV12 shared memory
    /// mapping, and `read_timeout_ms` is 100 so Stop and controls stay
    /// responsive.
    pub fn to_host_config(&self) -> Result<HostConfig, String> {
        self.validate()?;
        let passcode = self.passcode.trim();
        Ok(HostConfig {
            connect: self.endpoint.trim().to_owned(),
            codec_raw: self.codec_raw,
            audio: true,
            passcode: if passcode.is_empty() {
                None
            } else {
                Some(passcode.to_owned())
            },
            seconds: None,
            audio_output: self.audio.to_mode(),
            video_sink: VideoSinkMode::Shm,
            shm_name: SHM_NAME.to_owned(),
            decoder: DecoderKind::Native,
            read_timeout_ms: 100,
            ..HostConfig::default()
        })
    }
}

/// Clean-room codec label (`1` = H.264, `2` = HEVC).
pub fn codec_name(codec_raw: u32) -> &'static str {
    match codec_raw {
        1 => "H.264",
        2 => "HEVC",
        _ => "unknown codec",
    }
}

/// Human-readable phase label.
pub fn phase_label(phase: UiPhase) -> &'static str {
    match phase {
        UiPhase::Idle => "Idle",
        UiPhase::Connecting => "Connecting",
        UiPhase::Connected => "Connected",
        UiPhase::Streaming => "Streaming",
        UiPhase::Ended => "Ended",
        UiPhase::Error => "Error",
    }
}

/// Formats an fps value without trailing `.0` noise (30, 29.97, ...).
pub fn format_fps(fps: f32) -> String {
    if !fps.is_finite() {
        return "?".to_owned();
    }
    if (fps - fps.round()).abs() < 0.005 {
        format!("{fps:.0}")
    } else {
        let text = format!("{fps:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// `1280x720 @ 30 fps` label for a format button or selection line.
pub fn format_label(width: u32, height: u32, fps: f32) -> String {
    format!("{width}x{height} @ {} fps", format_fps(fps))
}

/// Format entry label (`1280x720 @ 30 fps`).
pub fn format_entry_label(entry: &FormatEntry) -> String {
    format_label(entry.width, entry.height, entry.fps)
}

/// FPS values closer than this are treated as the same advertised rate
/// (matching [`SelectedInfo::matches`]).
pub const FPS_TOLERANCE: f32 = 0.05;

/// A distinct advertised frame size `(width, height)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Resolution {
    /// Label shown in the Resolution dropdown (`1280x720`).
    pub fn label(self) -> String {
        format!("{}x{}", self.width, self.height)
    }

    /// Stable dropdown value (`1280x720`).
    pub fn value(self) -> String {
        self.label()
    }

    /// Parses a dropdown value produced by [`Resolution::value`].
    pub fn parse(value: &str) -> Option<Self> {
        let (width, height) = value.split_once('x')?;
        Some(Self {
            width: width.parse().ok()?,
            height: height.parse().ok()?,
        })
    }
}

/// Whether an advertised format entry is usable by the dropdowns.
pub fn valid_format_entry(entry: &FormatEntry) -> bool {
    entry.width > 0 && entry.height > 0 && entry.fps.is_finite() && entry.fps > 0.0
}

/// Distinct advertised resolutions, ordered by descending pixel count with
/// width as the tie-break. Invalid or duplicate entries are skipped.
pub fn resolutions(formats: &[FormatEntry]) -> Vec<Resolution> {
    let mut list: Vec<Resolution> = formats
        .iter()
        .filter(|entry| valid_format_entry(entry))
        .map(|entry| Resolution {
            width: entry.width,
            height: entry.height,
        })
        .collect();
    list.sort_by(|a, b| {
        let pixels_a = u64::from(a.width) * u64::from(a.height);
        let pixels_b = u64::from(b.width) * u64::from(b.height);
        pixels_b
            .cmp(&pixels_a)
            .then_with(|| b.width.cmp(&a.width))
            .then_with(|| b.height.cmp(&a.height))
    });
    list.dedup();
    list
}

/// Distinct advertised FPS values for one resolution, highest first.
/// Rates within [`FPS_TOLERANCE`] collapse into one option; invalid entries
/// are skipped.
pub fn fps_for(formats: &[FormatEntry], width: u32, height: u32) -> Vec<f32> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut rates: Vec<f32> = formats
        .iter()
        .filter(|entry| valid_format_entry(entry) && entry.width == width && entry.height == height)
        .map(|entry| entry.fps)
        .collect();
    rates.sort_by(|a, b| b.total_cmp(a));
    rates.dedup_by(|next, kept| (*next - *kept).abs() < FPS_TOLERANCE);
    rates
}

/// Nearest advertised rate to `target`; ties go toward the higher rate.
pub fn nearest_fps(options: &[f32], target: f32) -> Option<f32> {
    let mut best: Option<f32> = None;
    for &fps in options {
        let Some(current) = best else {
            best = Some(fps);
            continue;
        };
        let distance = (fps - target).abs();
        let best_distance = (current - target).abs();
        if distance < best_distance - f32::EPSILON
            || ((distance - best_distance).abs() <= f32::EPSILON && fps > current)
        {
            best = Some(fps);
        }
    }
    best
}

/// Resolves an advertised `(resolution, fps)` pair: keeps `preferred_fps`
/// when it is advertised (within tolerance), otherwise falls back to the
/// nearest advertised rate (ties toward the higher rate). A non-finite
/// preference selects the highest advertised rate.
pub fn resolve_format(
    formats: &[FormatEntry],
    resolution: Resolution,
    preferred_fps: f32,
) -> Option<FormatEntry> {
    let rates = fps_for(formats, resolution.width, resolution.height);
    let chosen = if preferred_fps.is_finite() && preferred_fps > 0.0 {
        rates
            .iter()
            .copied()
            .find(|fps| (fps - preferred_fps).abs() < FPS_TOLERANCE)
            .or_else(|| nearest_fps(&rates, preferred_fps))?
    } else {
        *rates.first()?
    };
    Some(FormatEntry::new(
        resolution.width,
        resolution.height,
        chosen,
    ))
}

/// Resolution currently shown in the Resolution dropdown: the active
/// selection when still advertised, otherwise the first advertised one.
pub fn current_resolution(
    formats: &[FormatEntry],
    selected: Option<&SelectedInfo>,
) -> Option<Resolution> {
    let list = resolutions(formats);
    if let Some(selected) = selected {
        let active = Resolution {
            width: selected.width,
            height: selected.height,
        };
        if list.contains(&active) {
            return Some(active);
        }
    }
    list.into_iter().next()
}

/// FPS value currently shown in the FPS dropdown for `resolution`: follows
/// the active selection when it is for that resolution, otherwise the
/// resolved fallback (nearest advertised or highest).
pub fn current_fps(
    formats: &[FormatEntry],
    selected: Option<&SelectedInfo>,
    resolution: Resolution,
) -> Option<f32> {
    let preferred = selected.map_or(f32::NAN, |selected| {
        if selected.width == resolution.width && selected.height == resolution.height {
            selected.fps
        } else {
            f32::NAN
        }
    });
    let resolved = if preferred.is_nan() {
        resolve_format(formats, resolution, f32::NAN)?
    } else {
        resolve_format(formats, resolution, preferred)?
    };
    Some(resolved.fps)
}

/// Snapshot-friendly copy of the selected format (`SelectedFormat` only
/// derives `Debug + Clone`).
#[derive(Debug, Clone, PartialEq)]
pub struct SelectedInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub codec_raw: u32,
    pub audio_enable: bool,
}

impl SelectedInfo {
    /// Projects a host [`SelectedFormat`] into UI state.
    pub fn from_selected(selected: &SelectedFormat) -> Self {
        let selection = selected.selection;
        Self {
            width: selection.width,
            height: selection.height,
            fps: selection.fps,
            codec_raw: selection.codec.to_raw(),
            audio_enable: selection.audio_enable,
        }
    }

    /// Whether `entry` is the selected format (fps compared with a small tolerance).
    pub fn matches(&self, entry: &FormatEntry) -> bool {
        self.width == entry.width
            && self.height == entry.height
            && (self.fps - entry.fps).abs() < 0.05
    }

    /// `1280x720 @ 30 fps · H.264 · audio on`
    pub fn label(&self) -> String {
        format!(
            "{} · {} · audio {}",
            format_label(self.width, self.height, self.fps),
            codec_name(self.codec_raw),
            if self.audio_enable { "on" } else { "off" }
        )
    }
}

/// First status line: phase, endpoint and peer identity when known.
pub fn status_headline(
    phase: UiPhase,
    endpoint: &str,
    peer_name: Option<&str>,
    peer_uid: Option<&str>,
) -> String {
    let endpoint = if endpoint.is_empty() {
        "not connected"
    } else {
        endpoint
    };
    let mut line = format!("{} · {endpoint}", phase_label(phase));
    if let Some(name) = peer_name {
        let _ = write!(line, " · Peer {name}");
    }
    if let Some(uid) = peer_uid {
        let _ = write!(line, " · UID {uid}");
    }
    line
}

/// Second status line: selected format/codec/audio plus the audio output choice.
pub fn selected_line(selected: Option<&SelectedInfo>, audio_output_label: &str) -> String {
    match selected {
        Some(selected) => format!(
            "Selected: {} · output {audio_output_label}",
            selected.label()
        ),
        None => format!("Selected: — · output {audio_output_label}"),
    }
}

/// Describes a phone-originated button state event for the status panel.
pub fn last_button_description(button: u32, value_bits: u32) -> String {
    let name = match button {
        BUTTON_AE_AWB_LOCK => "AE/AWB lock",
        BUTTON_FLASH => "Flash",
        BUTTON_MIRROR => "Mirror",
        BUTTON_ZOOM => "Zoom",
        BUTTON_NEXT_CAMERA => "Next camera",
        6 => "ISO",
        7 => "Exposure time",
        8 => "Exposure bias",
        9 => "White balance",
        BUTTON_MIC => "Mic",
        11 => "Close app",
        12 => "Focus enable",
        13 => "Battery",
        BUTTON_SELECT_CAMERA => "Select camera",
        _ => return format!("Button {button}: {value_bits} (0x{value_bits:08x})"),
    };
    match button {
        7 | 8 => {
            let value = f32::from_bits(value_bits);
            if value.is_finite() {
                format!("{name}: {value:.3}")
            } else {
                format!("{name}: 0x{value_bits:08x}")
            }
        }
        _ => format!("{name}: {}", value_bits.cast_signed()),
    }
}

/// `Last phone button: Zoom: 50` or `Last phone button: —`.
pub fn last_button_line(last: Option<(u32, u32)>) -> String {
    match last {
        Some((button, value_bits)) => {
            format!(
                "Last phone button: {}",
                last_button_description(button, value_bits)
            )
        }
        None => "Last phone button: —".to_owned(),
    }
}

/// Presentation state for the persistent phone battery readout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryDisplay {
    /// Compact status-card text, e.g. `Phone battery 87% · Low battery`.
    pub text: String,
    /// Warning level of the last valid reading.
    pub level: BatteryLevel,
    /// No update arrived for more than five seconds.
    pub stale: bool,
    /// Age of the last reading in whole seconds (zero until stale, so fresh
    /// readings do not churn reactive signals every second).
    pub age_secs: u64,
    /// Filled battery-glyph segments (0..=4); zero while stale.
    pub fill_segments: u8,
}

/// Builds the persistent battery readout. Returns `None` before the first valid
/// reading; stale readings hide the old number and show how old it is.
pub fn battery_display(battery: Option<PhoneBattery>, now: Instant) -> Option<BatteryDisplay> {
    let battery = battery?;
    let stale = battery.is_stale(now);
    let (age_secs, fill_segments) = if stale {
        (battery.age(now).as_secs(), 0)
    } else {
        let segments = (u16::from(battery.percent()) * 4).div_ceil(100);
        (0, u8::try_from(segments).unwrap_or(4))
    };
    let level = battery.level();
    let text = if stale {
        format!("Phone battery — · last seen {age_secs} s ago")
    } else {
        let suffix = match level {
            BatteryLevel::Normal => String::new(),
            BatteryLevel::Low => " · Low battery".to_owned(),
            BatteryLevel::Critical => " · Critical battery".to_owned(),
        };
        format!("Phone battery {}%{suffix}", battery.percent())
    };
    Some(BatteryDisplay {
        text,
        level,
        stale,
        age_secs,
        fill_segments,
    })
}

/// Summary line for the Camera doctor results in Settings (`No issues found`
/// or `N issue(s), M warning(s)`).
#[must_use]
pub fn doctor_summary(report: &DoctorReport) -> String {
    let failures = report.failures();
    let warnings = report.warnings();
    if failures == 0 && warnings == 0 {
        "No issues found".to_owned()
    } else {
        format!("{failures} issue(s), {warnings} warning(s)")
    }
}

/// Collapses multi-line doctor fix hints (including indented commands) into
/// one compact line for the Settings drawer.
#[must_use]
pub fn doctor_fix_text(fix: &str) -> String {
    fix.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Short activity-log entry after running the Camera doctor, with or without
/// `--fix` style repair.
#[must_use]
pub fn doctor_activity_message(report: &DoctorReport, fix: bool) -> String {
    let failures = report.failures();
    let warnings = report.warnings();
    let repaired = report.checks.iter().any(|check| check.fixed);
    if failures == 0 && warnings == 0 {
        if fix && repaired {
            "Camera doctor: virtual camera re-registered — no issues found".to_owned()
        } else if fix {
            "Camera doctor: repair ran — no issues found".to_owned()
        } else {
            "Camera doctor: no issues found".to_owned()
        }
    } else if fix && repaired {
        format!(
            "Camera doctor: camera re-registered, but {failures} issue(s), {warnings} warning(s) remain — open Settings to inspect"
        )
    } else if fix {
        format!(
            "Camera doctor: repair still failing — {failures} issue(s), {warnings} warning(s) — open Settings to inspect"
        )
    } else {
        format!(
            "Camera doctor: {failures} issue(s), {warnings} warning(s) — open Settings to inspect"
        )
    }
}

/// Placeholder title shown over the dark preview while no frame is displayed.
pub fn placeholder_title(phase: UiPhase) -> &'static str {
    match phase {
        UiPhase::Idle => "No preview yet",
        UiPhase::Connecting => "Connecting to phone…",
        UiPhase::Connected => "Connected — waiting for video",
        UiPhase::Streaming => "Waiting for the first frame…",
        UiPhase::Ended => "Session ended",
        UiPhase::Error => "Session error",
    }
}

/// Placeholder hint shown under [`placeholder_title`].
pub fn placeholder_hint(phase: UiPhase, endpoint: &str) -> String {
    let where_to = if endpoint.is_empty() {
        "the phone"
    } else {
        endpoint
    };
    match phase {
        UiPhase::Idle => "Connect to a phone to see its live camera feed here.".to_owned(),
        UiPhase::Connecting => format!("Opening a TCP session to {where_to}…"),
        UiPhase::Connected => {
            "Handshake done. Frames appear as soon as the phone starts encoding.".to_owned()
        }
        UiPhase::Streaming => "The phone is streaming; decoding the first frame.".to_owned(),
        UiPhase::Ended => "Press Connect to start a new session.".to_owned(),
        UiPhase::Error => "See the status panel below for the error details.".to_owned(),
    }
}

/// Truncates `text` to at most `max_chars` characters, appending `…` when cut.
pub fn truncate_label(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Maps a press at `x` points on a track `width` points wide to zoom `0..=100`.
pub fn zoom_from_track_x(x: f32, width: f32) -> i32 {
    if width <= 0.0 || !x.is_finite() || !width.is_finite() {
        return 0;
    }
    let fraction = (x / width).clamp(0.0, 1.0);
    (fraction * 100.0).round() as i32
}

/// Converts a press in preview-view coordinates to normalized coordinates
/// (`0..=1`) inside the aspect-fit video image. Returns `None` when the press
/// lands on the letterbox bars or the frame size is invalid.
pub fn normalize_preview_point(
    px: f32,
    py: f32,
    view_w: f32,
    view_h: f32,
    frame_w: u32,
    frame_h: u32,
) -> Option<(f32, f32)> {
    if !px.is_finite() || !py.is_finite() || view_w <= 0.0 || view_h <= 0.0 {
        return None;
    }
    if frame_w == 0 || frame_h == 0 {
        return None;
    }
    let frame_w = frame_w as f32;
    let frame_h = frame_h as f32;
    let scale = (view_w / frame_w).min(view_h / frame_h);
    let disp_w = frame_w * scale;
    let disp_h = frame_h * scale;
    let x0 = (view_w - disp_w) / 2.0;
    let y0 = (view_h - disp_h) / 2.0;
    if px < x0 || px > x0 + disp_w || py < y0 || py > y0 + disp_h {
        return None;
    }
    let nx = ((px - x0) / disp_w).clamp(0.0, 1.0);
    let ny = ((py - y0) / disp_h).clamp(0.0, 1.0);
    Some((nx, ny))
}

/// Validates canonical tightly-packed NV12 dimensions and data length.
pub fn valid_nv12_layout(width: u32, height: u32, len: usize) -> bool {
    if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return false;
    }
    let Some(luma) = (width as usize).checked_mul(height as usize) else {
        return false;
    };
    luma.checked_mul(3).is_some_and(|bytes| len == bytes / 2)
}

/// Builds a tap/lock focus command for normalized coordinates, or `None` for
/// non-finite input.
pub fn focus_tap_command(x: f32, y: f32) -> Option<ControlCommand> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(ControlCommand::FocusPoint {
        x: x.clamp(0.0, 1.0),
        y: y.clamp(0.0, 1.0),
        action: FocusAction::TapLock,
    })
}

/// Builds the "auto / unlock" focus distance command.
pub fn focus_auto_command() -> ControlCommand {
    ControlCommand::FocusDistance {
        flags: 0,
        distance: -1.0,
    }
}

/// UI-local state for the phone controls (optimistic, reset on every connect).
#[derive(Debug, Clone, PartialEq)]
pub struct ClientState {
    pub zoom: i32,
    pub ae_locked: bool,
    pub mic_on: bool,
    pub mirror: bool,
    pub flash_on: bool,
}

impl Default for ClientState {
    fn default() -> Self {
        Self {
            zoom: 0,
            ae_locked: false,
            mic_on: true,
            mirror: false,
            flash_on: false,
        }
    }
}

impl ClientState {
    /// Clamps and stores the zoom value.
    pub fn set_zoom(&mut self, value: i32) -> i32 {
        self.zoom = value.clamp(0, ZOOM_MAX);
        self.zoom
    }

    /// Applies a relative zoom step and returns the clamped value.
    pub fn step_zoom(&mut self, delta: i32) -> i32 {
        self.set_zoom(self.zoom.saturating_add(delta))
    }
}

/// Sliding-window FPS estimator driven by the host's decoded-frame counter.
#[derive(Debug, Clone, Default)]
pub struct RateMeter {
    last_counter: u64,
    window_start: Option<Instant>,
    window_frames: u64,
    fps: f32,
}

impl RateMeter {
    /// Clears all state (new session or after disconnect).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Feeds the latest cumulative counter at `now` and returns the smoothed FPS.
    pub fn update(&mut self, counter: u64, now: Instant) -> f32 {
        if counter < self.last_counter {
            self.last_counter = counter;
            self.window_start = Some(now);
            self.window_frames = 0;
            self.fps = 0.0;
            return self.fps;
        }
        let delta = counter - self.last_counter;
        self.last_counter = counter;
        let start = *self.window_start.get_or_insert(now);
        self.window_frames = self.window_frames.saturating_add(delta);
        let elapsed = now.saturating_duration_since(start).as_secs_f32();
        if elapsed >= 0.5 {
            let sample = self.window_frames as f32 / elapsed;
            self.fps = if self.fps <= 0.0 {
                sample
            } else {
                self.fps * 0.6 + sample * 0.4
            };
            self.window_frames = 0;
            self.window_start = Some(now);
        }
        self.fps
    }

    /// Last smoothed estimate.
    pub fn fps(&self) -> f32 {
        self.fps
    }
}
