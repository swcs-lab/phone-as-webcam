//! Embeddable UI bridge for the optional desktop GUI.
//!
//! The CLI keeps using [`crate::run_session`] / [`crate::run_session_with_factory`].
//! A GUI can start a session with [`run_session_ui`], poll [`UiHandle::snapshot`]
//! and [`UiHandle::preview`] on its own tick, and send [`ControlCommand`]s
//! through [`UiHandle::send`].

use std::{
    sync::{
        atomic::{
            AtomicU64,
            Ordering,
        },
        mpsc::{
            channel,
            Receiver,
            Sender,
        },
        Arc,
        Mutex,
        PoisonError,
    },
    time::Instant,
};

use phone_as_webcam_proto::{
    Button,
    Codec,
    FocusAction,
    FocusDistance,
    FocusPoint,
    FormatEntry,
    FormatSelect,
};

use crate::{
    battery::PhoneBattery,
    decode::DecodedVideoFrame,
    session::{
        HostStats,
        RunSummary,
        SelectedFormat,
    },
};

/// Most recent decoded NV12 frame, copied for lock-free-ish UI consumption.
#[derive(Debug, Clone)]
pub struct PreviewFrame {
    pub width: u32,
    pub height: u32,
    pub pts_seconds: f32,
    pub received_at: Instant,
    /// Tightly packed NV12 (`width * height * 3 / 2` bytes).
    pub data: Arc<Vec<u8>>,
}

/// Latest-frame slot shared between the host video worker and the GUI.
#[derive(Clone, Default)]
pub struct PreviewHub {
    latest: Arc<Mutex<Option<PreviewFrame>>>,
    seq: Arc<AtomicU64>,
}

impl PreviewHub {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Copy a decoded NV12 frame into the latest slot. The GUI only calls
    /// `latest()` when it is actually rendering, so the copy cost is paid only
    /// when a preview consumer exists.
    pub fn publish(&self, frame: &DecodedVideoFrame) {
        if frame.data.is_empty() || frame.width == 0 || frame.height == 0 {
            return;
        }
        let preview = PreviewFrame {
            width: frame.width,
            height: frame.height,
            pts_seconds: frame.pts_seconds,
            received_at: frame.received_at,
            data: Arc::new(frame.data.clone()),
        };
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        *latest = Some(preview);
        self.seq.fetch_add(1, Ordering::Relaxed);
    }

    #[must_use]
    pub fn latest(&self) -> Option<PreviewFrame> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Monotonic count of published preview frames.
    #[must_use]
    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }
}

/// Coarse session phase for GUI status display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiPhase {
    #[default]
    Idle,
    Connecting,
    Connected,
    Streaming,
    Ended,
    Error,
}

/// Live state of the session's audio output route (microphone capability,
/// decoded signal level and stream errors).
#[derive(Debug, Clone, PartialEq)]
pub struct UiAudioStatus {
    pub device: String,
    pub microphone_capable: bool,
    pub microphone_capture: Option<String>,
    /// Decaying peak level normalized to `0.0..=1.0`.
    pub peak_level: f32,
    pub stream_errors: u64,
    pub last_stream_error: Option<String>,
}

/// Snapshot of session state polled by the GUI.
#[derive(Debug, Clone, Default)]
pub struct UiSnapshot {
    pub phase: UiPhase,
    pub endpoint: String,
    pub peer_name: Option<String>,
    pub peer_uid: Option<String>,
    pub formats: Vec<FormatEntry>,
    pub selected: Option<SelectedFormat>,
    pub cameras: Vec<String>,
    pub camera_index: u32,
    pub stats: HostStats,
    pub last_button: Option<(u32, u32)>,
    /// Most recent valid phone battery percentage (`0x10` button 13).
    pub phone_battery: Option<PhoneBattery>,
    /// Latest sender-echoed microphone state (`0x10` button 10).
    pub phone_mic_echo: Option<bool>,
    /// `audio_available` flag from the phone's `0x0a` format list.
    pub format_audio_available: Option<bool>,
    /// Error opening the selected audio output device, if any.
    pub audio_open_error: Option<String>,
    /// Live audio output route state once the session opened a device.
    pub audio_status: Option<UiAudioStatus>,
    pub last_error: Option<String>,
    pub passcode_required: bool,
    pub summary: Option<RunSummary>,
}

/// Commands sent from the GUI to a running session.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlCommand {
    /// `0x10` button command using host-UI scaling for buttons 6/7/8/9.
    Button { button: u32, value: i32 },
    /// `0x12` tap/lock or unlock focus point (normalized 0..=1).
    FocusPoint { x: f32, y: f32, action: FocusAction },
    /// `0x19` focus distance (`flags & 1` = manual, 0 closest, 1 infinity).
    FocusDistance { flags: u32, distance: f32 },
    /// Mid-stream `0x0b` format change (same codec; GUI limits resolution/fps).
    ChangeFormat { width: u32, height: u32, fps: f32 },
    /// Ask the running session to stop cleanly.
    Stop,
}

/// Cloneable handle used by the GUI to observe and control a session.
#[derive(Clone)]
pub struct UiHandle {
    state: Arc<Mutex<UiSnapshot>>,
    preview: PreviewHub,
    commands: Sender<ControlCommand>,
}

impl UiHandle {
    #[must_use]
    pub fn snapshot(&self) -> UiSnapshot {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn preview(&self) -> PreviewHub {
        self.preview.clone()
    }

    #[must_use]
    pub fn latest_preview(&self) -> Option<PreviewFrame> {
        self.preview.latest()
    }

    /// Send a command to the running session. Returns an error when the
    /// session command loop has already exited.
    pub fn send(&self, command: ControlCommand) -> Result<(), String> {
        self.commands
            .send(command)
            .map_err(|_| "session is not running".to_owned())
    }
}

/// Runtime half of the UI bridge consumed by [`run_session_ui`].
pub struct UiRuntime {
    pub(crate) command_rx: Option<Receiver<ControlCommand>>,
    pub(crate) state: Arc<Mutex<UiSnapshot>>,
    pub(crate) preview: PreviewHub,
}

/// Create a linked `(UiHandle, UiRuntime)` pair for one session.
#[must_use]
pub fn new_ui_session(endpoint: impl Into<String>) -> (UiHandle, UiRuntime) {
    let (command_tx, command_rx) = channel();
    let state = Arc::new(Mutex::new(UiSnapshot {
        phase: UiPhase::Connecting,
        endpoint: endpoint.into(),
        ..UiSnapshot::default()
    }));
    let preview = PreviewHub::new();
    let handle = UiHandle {
        state: state.clone(),
        preview: preview.clone(),
        commands: command_tx,
    };
    let runtime = UiRuntime {
        command_rx: Some(command_rx),
        state,
        preview,
    };
    (handle, runtime)
}

#[allow(clippy::ref_option)]
pub(crate) fn update_state(
    state: &Option<Arc<Mutex<UiSnapshot>>>,
    f: impl FnOnce(&mut UiSnapshot),
) {
    if let Some(state) = state {
        let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut guard);
    }
}

#[allow(clippy::ref_option)]
pub(crate) fn state_handle(runtime: &Option<UiRuntime>) -> Option<Arc<Mutex<UiSnapshot>>> {
    runtime.as_ref().map(|ui| ui.state.clone())
}

#[allow(clippy::ref_option)]
pub(crate) fn preview_handle(runtime: &Option<UiRuntime>) -> Option<PreviewHub> {
    runtime.as_ref().map(|ui| ui.preview.clone())
}

/// Turn one control command into an outbound frame plus a short label.
pub(crate) fn encode_command(
    command: ControlCommand,
    codec: Codec,
    audio_enable: bool,
) -> Result<(phone_as_webcam_proto::Frame, &'static str), String> {
    match command {
        ControlCommand::Button { button, value } => {
            let event = Button::from_host_ui(button, value).unwrap_or_else(|| {
                // Button 1 (AE/AWB lock) is not part of `from_host_ui`'s UI
                // scaling set; send its raw value bits verbatim.
                Button::new(button, u32::from_le_bytes(value.to_le_bytes()))
            });
            let frame = event
                .to_frame()
                .map_err(|e| format!("encode button failed: {e}"))?;
            Ok((frame, "button"))
        }
        ControlCommand::FocusPoint { x, y, action } => {
            let point =
                FocusPoint::new(x, y, action).map_err(|e| format!("invalid focus point: {e}"))?;
            let frame = point
                .to_frame()
                .map_err(|e| format!("encode focus point failed: {e}"))?;
            Ok((frame, "focus-point"))
        }
        ControlCommand::FocusDistance { flags, distance } => {
            let focus = FocusDistance::new(flags, distance)
                .map_err(|e| format!("invalid focus distance: {e}"))?;
            let frame = focus
                .to_frame()
                .map_err(|e| format!("encode focus distance failed: {e}"))?;
            Ok((frame, "focus-distance"))
        }
        ControlCommand::ChangeFormat { width, height, fps } => {
            if width == 0 || height == 0 {
                return Err("format width and height must be greater than zero".to_owned());
            }
            let select = FormatSelect::new(audio_enable, codec, width, height, fps)
                .map_err(|e| format!("invalid format selection: {e}"))?;
            let frame = select
                .to_frame()
                .map_err(|e| format!("encode format select failed: {e}"))?;
            Ok((frame, "format-select"))
        }
        ControlCommand::Stop => Err("Stop is handled by the session control loop".to_owned()),
    }
}
