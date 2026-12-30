//! UI-thread controller: reactive signals, session actions and polling.
//!
//! [`Ui`] is the single bridge between nsh's reactive UI (which runs on the
//! engine thread) and the background [`Backend`]. It is `Clone` (signals are
//! `Copy` handles and the backend/meter are shared via `Arc`/`Rc`), so every
//! widget closure can capture its own copy.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{
        Duration,
        Instant,
    },
};

use nsh_base::{
    alert_dialog,
    AlertDialogInput,
};
use nsh_core::{
    element::desktop,
    prelude::*,
};
use phone_as_webcam_host::{
    ControlCommand,
    DoctorOptions,
    DoctorReport,
    HostStats,
    PairingListener,
    PhoneBattery,
    UiAudioStatus,
    UiPhase,
    UiSnapshot,
};
use phone_as_webcam_proto::FormatEntry;

use crate::{
    backend::{
        Backend,
        Completion,
    },
    model::{
        app_started,
        audio_choice_label,
        audio_output_summary_label,
        battery_display,
        codec_name,
        current_resolution,
        doctor_activity_message,
        focus_auto_command,
        focus_tap_command,
        format_elapsed,
        format_label,
        is_microphone_route,
        normalize_preview_point,
        parse_audio_settings,
        parse_saved_devices,
        resolve_audio_choice,
        resolve_format,
        saved_audio_choice_for,
        saved_device_label,
        serialize_audio_settings,
        serialize_saved_devices,
        suggested_microphone_choice,
        upsert_saved_device,
        zoom_from_track_x,
        AudioChoice,
        BatteryDisplay,
        ClientState,
        ConnectForm,
        RateMeter,
        Resolution,
        SavedAudioChoice,
        SavedDevice,
        SelectedInfo,
        BUTTON_AE_AWB_LOCK,
        BUTTON_FLASH,
        BUTTON_MIC,
        BUTTON_MIRROR,
        BUTTON_NEXT_CAMERA,
        BUTTON_SELECT_CAMERA,
        BUTTON_ZOOM,
        DEFAULT_ENDPOINT,
        PREVIEW_H,
        PREVIEW_W,
        ZOOM_MAX,
        ZOOM_TRACK_W,
    },
    shell::{
        action_enabled,
        hotkey_from_key_event,
        hotkey_label,
        normalize_hotkey,
        CloseBehavior,
        HotkeyAction,
        ShellAction,
        ShellSettings,
        ShellState,
    },
};

#[derive(Debug, Default)]
struct MicTracker {
    last_synced_echo: Option<bool>,
}

#[derive(Debug, Default)]
struct AudioFlowTracker {
    last_rx: u64,
    conditions_since: Option<Instant>,
    stalled: bool,
}

fn non_empty_absolute_env_path(name: &str) -> Option<PathBuf> {
    let value = std::env::var_os(name)?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn config_file_path(file_name: &str) -> Option<PathBuf> {
    if let Some(appdata) = non_empty_absolute_env_path("APPDATA") {
        return Some(appdata.join("phone-as-webcam").join(file_name));
    }
    if let Some(config) = non_empty_absolute_env_path("XDG_CONFIG_HOME") {
        return Some(config.join("phone-as-webcam").join(file_name));
    }
    non_empty_absolute_env_path("HOME")
        .map(|home| home.join(".config").join("phone-as-webcam").join(file_name))
}

fn audio_settings_path() -> Option<PathBuf> {
    config_file_path("audio-output.txt")
}

fn audio_pairings_path() -> Option<PathBuf> {
    config_file_path("audio-pairings.txt")
}

fn saved_devices_path() -> Option<PathBuf> {
    config_file_path("devices.txt")
}

fn shell_settings_path() -> Option<PathBuf> {
    config_file_path("shell-settings.txt")
}

fn is_modifier_key(key: &str) -> bool {
    matches!(
        key,
        "Control"
            | "Shift"
            | "Alt"
            | "Meta"
            | "AltGraph"
            | "OS"
            | "CapsLock"
            | "Fn"
            | "ContextMenu"
    )
}

/// All reactive state and actions of the application.
#[derive(Clone)]
pub struct Ui {
    pub backend: Arc<Backend>,
    // Connection form.
    pub endpoint: Signal<String>,
    pub passcode: Signal<String>,
    /// False = QR pairing shown by default; true = manual endpoint form.
    pub manual_connect: Signal<bool>,
    /// Phones remembered from pairing/connection (endpoint, name, UID).
    pub saved_devices: Signal<Vec<SavedDevice>>,
    pub codec_raw: Signal<u32>,
    pub audio_choice: Signal<AudioChoice>,
    pub audio_devices: Signal<Vec<phone_as_webcam_sinks::AudioDeviceInfo>>,
    pub audio_captures: Signal<Vec<String>>,
    pub audio_open: Signal<bool>,
    pub audio_manual_open: Signal<bool>,
    pub audio_error: Signal<Option<String>>,
    // Session state (from host snapshots).
    pub active: Signal<bool>,
    pub stopping: Signal<bool>,
    pub phase: Signal<UiPhase>,
    pub endpoint_connected: Signal<String>,
    pub peer_name: Signal<Option<String>>,
    pub peer_uid: Signal<Option<String>>,
    pub formats: Signal<Vec<FormatEntry>>,
    pub selected: Signal<Option<SelectedInfo>>,
    pub cameras: Signal<Vec<String>>,
    pub camera_index: Signal<u32>,
    pub stats: Signal<HostStats>,
    pub last_button: Signal<Option<(u32, u32)>>,
    pub phone_battery: Signal<Option<PhoneBattery>>,
    pub battery_display: Signal<Option<BatteryDisplay>>,
    pub phone_mic_echo: Signal<Option<bool>>,
    pub format_audio_available: Signal<Option<bool>>,
    pub audio_open_error: Signal<Option<String>>,
    pub audio_stalled: Signal<bool>,
    pub audio_status: Signal<Option<UiAudioStatus>>,
    pub last_error: Signal<Option<String>>,
    pub stop_reason: Signal<Option<String>>,
    pub audio_summary: Signal<Option<String>>,
    // Local control state and preview bookkeeping.
    pub client: Signal<ClientState>,
    pub has_preview: Signal<bool>,
    pub preview_dims: Signal<Option<(u32, u32)>>,
    pub tick: Signal<u64>,
    pub fps: Signal<f32>,
    pub log_lines: Signal<Vec<String>>,
    // Passcode modal.
    pub passcode_prompt: Signal<bool>,
    pub passcode_draft: Signal<String>,
    pub passcode_error: Signal<Option<String>>,
    // QR pairing modal.
    pub pairing_open: Signal<bool>,
    pub pairing_qr: Signal<Option<String>>,
    pub pairing_error: Signal<Option<String>>,
    pub pairing_remaining: Signal<u64>,
    // Shell / background integration (FR-008).
    pub shell: Signal<ShellSettings>,
    pub hotkey_errors: Signal<BTreeMap<HotkeyAction, String>>,
    pub capture_hotkey: Signal<Option<HotkeyAction>>,
    pub settings_open: Signal<bool>,
    pub doctor_report: Signal<Option<DoctorReport>>,
    pub window_visible: Signal<bool>,
    window_handle: Rc<RefCell<Option<desktop::WindowRef>>>,
    pairing_listener: Rc<RefCell<Option<PairingListener>>>,
    fps_meter: Rc<RefCell<RateMeter>>,
    mic_tracker: Rc<RefCell<MicTracker>>,
    audio_flow: Rc<RefCell<AudioFlowTracker>>,
    manual_pairs: Rc<RefCell<BTreeMap<String, String>>>,
}

impl Ui {
    /// Creates the reactive state and enumerates audio output devices once.
    pub fn new(backend: Arc<Backend>) -> Self {
        let ui = Self {
            backend,
            endpoint: signal(DEFAULT_ENDPOINT.to_owned()),
            passcode: signal(String::new()),
            manual_connect: signal(false),
            saved_devices: signal(Self::load_saved_devices()),
            codec_raw: signal(1),
            audio_choice: signal(AudioChoice::Default),
            audio_devices: signal(Vec::new()),
            audio_captures: signal(Vec::new()),
            audio_open: signal(false),
            audio_manual_open: signal(false),
            audio_error: signal(None),
            active: signal(false),
            stopping: signal(false),
            phase: signal(UiPhase::Idle),
            endpoint_connected: signal(String::new()),
            peer_name: signal(None),
            peer_uid: signal(None),
            formats: signal(Vec::new()),
            selected: signal(None),
            cameras: signal(Vec::new()),
            camera_index: signal(0),
            stats: signal(HostStats::default()),
            last_button: signal(None),
            phone_battery: signal(None),
            battery_display: signal(None),
            phone_mic_echo: signal(None),
            format_audio_available: signal(None),
            audio_open_error: signal(None),
            audio_stalled: signal(false),
            audio_status: signal(None),
            last_error: signal(None),
            stop_reason: signal(None),
            audio_summary: signal(None),
            client: signal(ClientState::default()),
            has_preview: signal(false),
            preview_dims: signal(None),
            tick: signal(0),
            fps: signal(0.0),
            log_lines: signal(Vec::new()),
            passcode_prompt: signal(false),
            passcode_draft: signal(String::new()),
            passcode_error: signal(None),
            pairing_open: signal(false),
            pairing_qr: signal(None),
            pairing_error: signal(None),
            pairing_remaining: signal(0),
            shell: signal(Self::load_shell_settings()),
            hotkey_errors: signal(BTreeMap::new()),
            capture_hotkey: signal(None),
            settings_open: signal(false),
            doctor_report: signal(None),
            window_visible: signal(true),
            window_handle: Rc::new(RefCell::new(None)),
            pairing_listener: Rc::new(RefCell::new(None)),
            fps_meter: Rc::new(RefCell::new(RateMeter::default())),
            mic_tracker: Rc::new(RefCell::new(MicTracker::default())),
            audio_flow: Rc::new(RefCell::new(AudioFlowTracker::default())),
            manual_pairs: Rc::new(RefCell::new(Self::load_manual_pairs())),
        };
        ui.refresh_audio(false);
        ui.restore_audio_choice();
        let devices = ui.audio_devices.get_untracked();
        let choice = ui.audio_choice.get_untracked();
        if let Some(detected) = suggested_microphone_choice(&devices) {
            if !is_microphone_route(&choice, &devices) {
                if let AudioChoice::Device(name) = detected {
                    ui.log(format!(
                        "Virtual audio cable detected: {name} — choose it as the audio output (or press Use as microphone) to route the phone into meeting apps."
                    ));
                }
            }
        } else if ui.audio_error.get_untracked().is_none() {
            ui.log(
                "No virtual audio cable detected — speakers/headphones still work; install a signed virtual cable (for example VB-Cable) to use the phone as a microphone.",
            );
        }
        if ui.saved_devices.get_untracked().is_empty() {
            ui.log("Ready. Scan a phone's QR code to pair, or switch to Manual connect.");
        } else {
            ui.log("Ready. Choose a saved phone or scan a new QR code.");
        }
        ui
    }

    /// Appends a timestamped line to the in-app activity log and the log file.
    pub fn log(&self, message: impl Into<String>) {
        let message = message.into();
        log::info!("{message}");
        let stamp = format_elapsed(app_started().elapsed());
        let mut lines = self.log_lines.get_untracked();
        lines.insert(0, format!("[{stamp}] {message}"));
        lines.truncate(40);
        self.log_lines.set(lines);
    }

    // ----- reactive predicates used by widget bindings -------------------

    /// Ticker guard: poll while a session thread, a displayed preview or the QR
    /// pairing modal is active.
    pub fn should_tick(&self) -> bool {
        self.active.get_untracked()
            || self.has_preview.get_untracked()
            || self.pairing_open.get_untracked()
    }

    /// Controls are accepted once the handshake completed and not while stopping.
    pub fn controls_ready(&self) -> bool {
        self.active.get_untracked()
            && !self.stopping.get_untracked()
            && matches!(
                self.phase.get_untracked(),
                UiPhase::Connected | UiPhase::Streaming
            )
    }

    /// Whether live frames are arriving.
    pub fn streaming(&self) -> bool {
        self.active.get_untracked() && self.phase.get_untracked() == UiPhase::Streaming
    }

    // ----- audio device enumeration --------------------------------------

    /// Re-enumerates audio output devices (synchronous, fast on WASAPI),
    /// resolves saved routes by endpoint ID/alias, and keeps a missing saved
    /// route unrouted instead of silently falling back to speakers.
    pub fn refresh_audio(&self, announce: bool) {
        match phone_as_webcam_sinks::list_output_devices() {
            Ok(mut devices) => {
                let captures = phone_as_webcam_sinks::list_capture_devices().unwrap_or_default();
                {
                    let pairs = self.manual_pairs.borrow();
                    for device in &mut devices {
                        if let Some(capture) = pairs.get(&device.name) {
                            if captures.iter().any(|name| name == capture) {
                                device.microphone_capable = true;
                                device.microphone_capture = Some(capture.clone());
                                device.microphone_capture_id = None;
                            }
                        }
                    }
                }
                let previous_devices = self.audio_devices.get_untracked();
                let count = devices.len();
                let microphone_targets = devices
                    .iter()
                    .filter(|device| device.microphone_capable)
                    .count();
                self.audio_devices.set(devices.clone());
                self.audio_captures.set(captures);
                self.audio_error.set(None);
                let current = self.audio_choice.get_untracked();
                if !self.active.get_untracked() {
                    match &current {
                        AudioChoice::Device(name) => {
                            let saved = previous_devices
                                .iter()
                                .find(|device| device.name == *name)
                                .map_or_else(
                                    || saved_audio_choice_for(&current, &devices),
                                    |device| SavedAudioChoice {
                                        choice: current.clone(),
                                        device_id: device.id.clone(),
                                        capture_name: device.microphone_capture.clone(),
                                        capture_id: device.microphone_capture_id.clone(),
                                    },
                                );
                            if let Some(resolved) = resolve_audio_choice(&saved, &devices) {
                                if resolved != current {
                                    let label = audio_choice_label(&resolved, &devices);
                                    self.audio_choice.set(resolved.clone());
                                    self.audio_error.set(None);
                                    Self::persist_audio_choice(&resolved, &devices);
                                    self.log(format!("Audio output route updated: {label}"));
                                }
                            } else {
                                let message = format!(
                                    "Audio output \"{name}\" was not found. Not routing audio to speakers; reconnect the virtual cable or choose another output."
                                );
                                self.audio_choice.set(AudioChoice::NotRouted);
                                self.audio_summary.set(None);
                                self.audio_error.set(Some(message.clone()));
                                self.log(message);
                            }
                        }
                        AudioChoice::NotRouted => {
                            if let Some(saved) = Self::read_saved_audio_settings() {
                                if let Some(resolved) = resolve_audio_choice(&saved, &devices) {
                                    if matches!(resolved, AudioChoice::Device(_)) {
                                        let label = audio_choice_label(&resolved, &devices);
                                        self.audio_choice.set(resolved.clone());
                                        self.audio_error.set(None);
                                        Self::persist_audio_choice(&resolved, &devices);
                                        self.log(format!("Audio output route restored: {label}"));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if announce {
                    self.log(format!(
                        "Audio output devices refreshed: {count} found, {microphone_targets} microphone target(s)"
                    ));
                } else {
                    log::info!(
                        "audio output enumeration: {count} device(s), {microphone_targets} microphone target(s)"
                    );
                }
            }
            Err(error) => {
                self.audio_devices.set(Vec::new());
                self.audio_captures.set(Vec::new());
                let message = format!("Audio device enumeration failed: {error}");
                self.audio_error.set(Some(message.clone()));
                self.log(message);
            }
        }
    }

    fn read_saved_audio_settings() -> Option<SavedAudioChoice> {
        let path = audio_settings_path()?;
        let text = std::fs::read_to_string(path).ok()?;
        parse_audio_settings(&text)
    }

    fn restore_audio_choice(&self) {
        let Some(saved) = Self::read_saved_audio_settings() else {
            return;
        };
        let devices = self.audio_devices.get_untracked();
        if let Some(choice) = resolve_audio_choice(&saved, &devices) {
            let label = audio_choice_label(&choice, &devices);
            if saved_audio_choice_for(&choice, &devices) != saved {
                Self::persist_audio_choice(&choice, &devices);
            }
            self.audio_choice.set(choice);
            log::info!("restored audio output: {label}");
        } else {
            let name = match &saved.choice {
                AudioChoice::Device(name) => name.clone(),
                _ => "saved output".to_owned(),
            };
            let message = format!(
                "Saved audio output \"{name}\" was not found. Not routing audio to speakers; reconnect the virtual cable or choose another output."
            );
            self.audio_choice.set(AudioChoice::NotRouted);
            self.audio_error.set(Some(message.clone()));
            self.log(message);
        }
    }

    fn persist_audio_choice(
        choice: &AudioChoice,
        devices: &[phone_as_webcam_sinks::AudioDeviceInfo],
    ) {
        let Some(path) = audio_settings_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                log::warn!("failed to create audio settings directory: {error}");
                return;
            }
        }
        let temp = path.with_extension("tmp");
        let text = serialize_audio_settings(&saved_audio_choice_for(choice, devices));
        if let Err(error) = std::fs::write(&temp, text) {
            let _ = std::fs::remove_file(&temp);
            log::warn!("failed to save audio output setting: {error}");
            return;
        }
        if let Err(error) = std::fs::rename(&temp, &path) {
            let _ = std::fs::remove_file(&temp);
            log::warn!("failed to replace audio output setting: {error}");
        }
    }

    fn load_manual_pairs() -> BTreeMap<String, String> {
        let Some(path) = audio_pairings_path() else {
            return BTreeMap::new();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return BTreeMap::new();
        };
        text.lines()
            .filter_map(|line| {
                let (render, capture) = line.split_once('\t')?;
                (!render.trim().is_empty() && !capture.trim().is_empty())
                    .then(|| (render.to_owned(), capture.to_owned()))
            })
            .collect()
    }

    fn persist_manual_pairs(pairs: &BTreeMap<String, String>) {
        let Some(path) = audio_pairings_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                log::warn!("failed to create audio settings directory: {error}");
                return;
            }
        }
        let text = pairs
            .iter()
            .map(|(render, capture)| format!("{render}\t{capture}"))
            .collect::<Vec<_>>()
            .join("\n");
        if let Err(error) = std::fs::write(&path, text) {
            log::warn!("failed to save manual audio pairing: {error}");
        }
    }

    fn load_saved_devices() -> Vec<SavedDevice> {
        let Some(path) = saved_devices_path() else {
            return Vec::new();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        parse_saved_devices(&text)
    }

    fn persist_saved_devices(devices: &[SavedDevice]) {
        let Some(path) = saved_devices_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                log::warn!("failed to create device list directory: {error}");
                return;
            }
        }
        let temp = path.with_extension("tmp");
        let text = serialize_saved_devices(devices);
        if let Err(error) = std::fs::write(&temp, text) {
            let _ = std::fs::remove_file(&temp);
            log::warn!("failed to save device list: {error}");
            return;
        }
        if let Err(error) = std::fs::rename(&temp, &path) {
            let _ = std::fs::remove_file(&temp);
            log::warn!("failed to replace device list: {error}");
        }
    }

    fn load_shell_settings() -> ShellSettings {
        let Some(path) = shell_settings_path() else {
            return ShellSettings::default();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return ShellSettings::default();
        };
        ShellSettings::parse(&text)
    }

    fn persist_shell_settings(settings: &ShellSettings) {
        let Some(path) = shell_settings_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                log::warn!("failed to create shell settings directory: {error}");
                return;
            }
        }
        let temp = path.with_extension("tmp");
        if let Err(error) = std::fs::write(&temp, settings.serialize()) {
            let _ = std::fs::remove_file(&temp);
            log::warn!("failed to save shell settings: {error}");
            return;
        }
        if let Err(error) = std::fs::rename(&temp, &path) {
            let _ = std::fs::remove_file(&temp);
            log::warn!("failed to replace shell settings: {error}");
        }
    }

    /// Adds/updates a saved device, merging name/UID with any existing entry
    /// for the same endpoint or UID and persisting the list.
    fn remember_device(&self, endpoint: &str, name: Option<String>, uid: Option<String>) {
        if endpoint.trim().is_empty() {
            return;
        }
        let existing = {
            let devices = self.saved_devices.get_untracked();
            devices
                .iter()
                .find(|device| {
                    device.endpoint == endpoint
                        || match (&device.uid, &uid) {
                            (Some(left), Some(right)) => left == right,
                            _ => false,
                        }
                })
                .cloned()
        };
        let merged = SavedDevice {
            endpoint: endpoint.trim().to_owned(),
            name: name.or_else(|| existing.as_ref().and_then(|device| device.name.clone())),
            uid: uid.or_else(|| existing.as_ref().and_then(|device| device.uid.clone())),
        };
        let mut devices = self.saved_devices.get_untracked();
        upsert_saved_device(&mut devices, merged);
        if devices != self.saved_devices.get_untracked() {
            self.saved_devices.set(devices.clone());
            Self::persist_saved_devices(&devices);
        }
    }

    /// Toggles the manual capture-pairing list below the audio guidance.
    pub fn toggle_manual_capture_list(&self) {
        if self.active.get_untracked() {
            self.log("Audio output can only be changed while disconnected");
            return;
        }
        let opening = !self.audio_manual_open.get_untracked();
        if opening {
            self.refresh_audio(false);
        }
        self.audio_manual_open.set(opening);
    }

    /// Pairs the currently selected render device with a capture endpoint
    /// chosen by the user, for cables whose names automatic detection misses.
    pub fn pair_capture_manually(&self, capture: String) {
        if self.active.get_untracked() {
            self.log("Audio output can only be changed while disconnected");
            return;
        }
        let AudioChoice::Device(render) = self.audio_choice.get_untracked() else {
            self.log(
                "Select the cable's playback device under Audio output, then pair its capture endpoint",
            );
            return;
        };
        {
            let mut pairs = self.manual_pairs.borrow_mut();
            pairs.insert(render.clone(), capture.clone());
            Self::persist_manual_pairs(&pairs);
        }
        self.audio_manual_open.set(false);
        self.refresh_audio(false);
        self.log(format!(
            "Manually paired \"{render}\" with capture endpoint \"{capture}\""
        ));
    }

    /// Toggles the audio output dropdown (only while disconnected). Opening it
    /// re-enumerates devices so a virtual cable installed meanwhile appears
    /// without a manual Refresh.
    pub fn toggle_audio_list(&self) {
        if self.active.get_untracked() {
            self.log("Audio output can only be changed while disconnected");
            return;
        }
        let opening = !self.audio_open.get_untracked();
        if opening {
            self.refresh_audio(false);
        }
        self.audio_open.set(opening);
    }

    /// One-click setup when a virtual audio cable is detected: selects its
    /// render endpoint as the host audio output (only while disconnected).
    pub fn use_microphone_route(&self) {
        if self.active.get_untracked() {
            self.log("Audio output can only be changed while disconnected");
            return;
        }
        self.refresh_audio(false);
        let devices = self.audio_devices.get_untracked();
        match suggested_microphone_choice(&devices) {
            Some(choice) => self.set_audio_choice(choice),
            None => self.log(
                "No virtual audio cable detected; install one (for example VB-Cable) and press Rescan",
            ),
        }
    }

    /// Selects an audio output choice and closes the dropdown.
    pub fn set_audio_choice(&self, choice: AudioChoice) {
        if self.active.get_untracked() {
            self.log("Audio output can only be changed while disconnected");
            return;
        }
        let devices = self.audio_devices.get_untracked();
        let label = audio_choice_label(&choice, &devices);
        self.audio_choice.set(choice);
        // Drop any previous session's sink summary so the status line reflects
        // the new selection immediately.
        self.audio_summary.set(None);
        self.audio_error.set(None);
        self.audio_open.set(false);
        Self::persist_audio_choice(&self.audio_choice.get_untracked(), &devices);
        self.log(format!("Audio output selected: {label}"));
    }

    // ----- connection mode and saved devices --------------------------------

    /// Shows the QR pairing controls (the default connection mode).
    pub fn show_qr_pairing(&self) {
        if self.manual_connect.get_untracked() {
            self.manual_connect.set(false);
        }
    }

    /// Shows the manual endpoint/passcode fields and Connect button.
    pub fn show_manual_connect(&self) {
        if !self.manual_connect.get_untracked() {
            self.manual_connect.set(true);
        }
    }

    /// Connects to a previously paired device from the device list without
    /// asking the user to scan a new QR code.
    pub fn connect_saved_device(&self, endpoint: String) {
        if self.active.get_untracked() || self.stopping.get_untracked() {
            self.log("Disconnect the current session before connecting another phone.");
            return;
        }
        if self.pairing_open.get_untracked() {
            self.stop_pairing_offer();
            self.pairing_error.set(None);
        }
        self.endpoint.set(endpoint.clone());
        self.log(format!(
            "Connecting to saved phone {}",
            saved_device_label(&SavedDevice {
                endpoint,
                name: None,
                uid: None,
            })
        ));
        if let Err(error) = self.try_connect(None) {
            self.log(error);
        }
    }

    // ----- QR pairing -------------------------------------------------------

    /// Opens the pairing modal and starts a fresh local QR offer.
    pub fn open_pairing(&self) {
        if self.active.get_untracked() || self.stopping.get_untracked() {
            self.log("Disconnect the current session before pairing another phone with QR.");
            return;
        }
        self.start_pairing_offer();
    }

    /// Replaces the current QR offer with a new token/expiry.
    pub fn regenerate_pairing(&self) {
        if self.active.get_untracked() || self.stopping.get_untracked() {
            self.log("Disconnect the current session before pairing another phone with QR.");
            return;
        }
        self.start_pairing_offer();
    }

    fn start_pairing_offer(&self) {
        *self.pairing_listener.borrow_mut() = None;
        self.pairing_open.set(true);
        self.pairing_error.set(None);
        self.pairing_qr.set(None);
        self.pairing_remaining.set(0);
        match PairingListener::start() {
            Ok(listener) => {
                let qr = listener.qr_string().to_owned();
                let remaining = listener.expires_in().as_secs();
                self.pairing_qr.set(Some(qr));
                self.pairing_remaining.set(remaining);
                *self.pairing_listener.borrow_mut() = Some(listener);
                self.log("Pairing QR ready — scan it with the phone-as-webcam Android app");
            }
            Err(error) => {
                let message = format!("Could not start QR pairing: {error}");
                self.pairing_error.set(Some(message.clone()));
                self.log(message);
            }
        }
    }

    /// Closes the pairing modal and invalidates the current QR offer.
    pub fn cancel_pairing(&self) {
        let was_open = self.pairing_open.get_untracked();
        self.stop_pairing_offer();
        if was_open {
            self.log("Pairing cancelled");
        }
    }

    fn stop_pairing_offer(&self) {
        *self.pairing_listener.borrow_mut() = None;
        self.pairing_open.set(false);
        self.pairing_qr.set(None);
        self.pairing_remaining.set(0);
    }

    fn poll_pairing(&self) {
        if !self.pairing_open.get_untracked() {
            return;
        }
        let (paired, expired, remaining) = {
            let listener = self.pairing_listener.borrow();
            match listener.as_ref() {
                Some(listener) => (
                    listener.poll(),
                    listener.is_expired(),
                    listener.expires_in().as_secs(),
                ),
                None => (None, false, 0),
            }
        };
        if let Some(endpoint) = paired {
            *self.pairing_listener.borrow_mut() = None;
            self.pairing_open.set(false);
            self.pairing_qr.set(None);
            self.pairing_remaining.set(0);
            self.pairing_error.set(None);
            let endpoint = endpoint.to_string();
            self.endpoint.set(endpoint.clone());
            self.remember_device(&endpoint, None, None);
            self.log(format!(
                "Paired with phone at {endpoint} — saved to devices, connecting"
            ));
            if let Err(error) = self.try_connect(None) {
                self.log(error);
            }
            return;
        }
        if expired {
            if self.pairing_qr.get_untracked().is_some() {
                *self.pairing_listener.borrow_mut() = None;
                self.pairing_qr.set(None);
                self.pairing_remaining.set(0);
                let message = "Pairing QR expired — press Regenerate to show a new code".to_owned();
                self.pairing_error.set(Some(message.clone()));
                self.log(message);
            }
            return;
        }
        if remaining != self.pairing_remaining.get_untracked() {
            self.pairing_remaining.set(remaining);
        }
    }

    /// Selects the codec for the next connection (only while disconnected).
    pub fn select_codec(&self, codec: u32) {
        if self.active.get_untracked() {
            self.log("Codec can only be changed while disconnected");
            return;
        }
        if self.codec_raw.get_untracked() == codec {
            return;
        }
        self.codec_raw.set(codec);
        self.audio_open.set(false);
        self.log(format!("Codec selected: {}", codec_name(codec)));
    }

    // ----- session lifecycle ---------------------------------------------

    /// Connects using the form's current values, optionally overriding the
    /// passcode (used by the passcode-required reconnect flow).
    pub fn connect(&self, passcode_override: Option<String>) -> bool {
        match self.try_connect(passcode_override) {
            Ok(()) => true,
            Err(error) => {
                self.log(error);
                false
            }
        }
    }

    /// Starts a session using the current form values (with an optional
    /// passcode override). Returns the user-facing error text on failure; on
    /// success the override becomes the form passcode, the connecting state is
    /// shown immediately and the passcode modal state is cleared.
    fn try_connect(&self, passcode_override: Option<String>) -> Result<(), String> {
        if self.pairing_open.get_untracked() {
            self.stop_pairing_offer();
            self.pairing_error.set(None);
        }
        let form = ConnectForm {
            endpoint: self.endpoint.get_untracked(),
            passcode: passcode_override
                .clone()
                .unwrap_or_else(|| self.passcode.get_untracked()),
            codec_raw: self.codec_raw.get_untracked(),
            audio: self.audio_choice.get_untracked(),
        };
        let cfg = form
            .to_host_config()
            .map_err(|error| format!("Cannot connect: {error}"))?;
        self.backend
            .start(&cfg)
            .map_err(|error| format!("Cannot start session: {error}"))?;

        // Only adopt the override once a session actually started, so a failed
        // passcode reconnect attempt does not overwrite the form value.
        if let Some(code) = passcode_override {
            self.passcode.set(code);
        }
        self.client.set(ClientState::default());
        self.audio_open.set(false);
        self.passcode_prompt.set(false);
        self.passcode_draft.set(String::new());
        self.passcode_error.set(None);
        self.fps_meter.borrow_mut().reset();
        self.fps.set(0.0);
        self.has_preview.set(false);
        self.preview_dims.set(None);
        // Optimistically show the connecting state immediately so the Connect
        // button is disabled before the next poll tick.
        self.active.set(true);
        self.stopping.set(false);
        self.phase.set(UiPhase::Connecting);
        self.endpoint_connected.set(cfg.connect.clone());
        self.peer_name.set(None);
        self.peer_uid.set(None);
        self.formats.set(Vec::new());
        self.selected.set(None);
        self.cameras.set(Vec::new());
        self.camera_index.set(0);
        self.stats.set(HostStats::default());
        self.last_button.set(None);
        self.phone_battery.set(None);
        self.battery_display.set(None);
        self.phone_mic_echo.set(None);
        self.format_audio_available.set(None);
        self.audio_open_error.set(None);
        self.audio_stalled.set(false);
        self.audio_status.set(None);
        *self.mic_tracker.borrow_mut() = MicTracker::default();
        *self.audio_flow.borrow_mut() = AudioFlowTracker::default();
        self.last_error.set(None);
        self.stop_reason.set(None);
        self.audio_summary.set(None);
        // One render with the cleared preview slot.
        self.tick.update(|tick| *tick = tick.wrapping_add(1));
        self.log(format!(
            "Connecting to {} · {} · audio output {}",
            cfg.connect,
            codec_name(cfg.codec_raw),
            form.audio.label()
        ));
        Ok(())
    }

    /// Requests a clean disconnect of the active session.
    pub fn disconnect(&self) {
        match self.backend.stop() {
            Ok(()) => {
                self.stopping.set(true);
                self.audio_open.set(false);
                self.log("Disconnect requested — stopping session");
            }
            Err(error) => self.log(format!("Disconnect failed: {error}")),
        }
    }

    /// Forwards a control command to the active session.
    fn send_raw(&self, command: ControlCommand, description: impl Into<String>) -> bool {
        match self.backend.send(command) {
            Ok(()) => {
                self.log(format!("Sent: {}", description.into()));
                true
            }
            Err(error) => {
                self.log(format!("Command failed: {error}"));
                false
            }
        }
    }

    /// Sends a control command only while connected and streaming-ready.
    fn send_ready(&self, command: ControlCommand, description: impl Into<String>) -> bool {
        if !self.controls_ready() {
            let phase = self.phase.get_untracked();
            self.log(format!(
                "Control ignored: not connected ({})",
                crate::model::phase_label(phase)
            ));
            return false;
        }
        self.send_raw(command, description)
    }

    // ----- phone controls ------------------------------------------------

    /// Toggles the phone's AE/AWB lock (button 1: 1 = lock, 0 = unlock).
    pub fn toggle_ae_lock(&self) {
        let next = !self.client.get_untracked().ae_locked;
        let value = i32::from(next);
        let description = if next {
            "AE/AWB lock on"
        } else {
            "AE/AWB lock off"
        };
        if self.send_ready(
            ControlCommand::Button {
                button: BUTTON_AE_AWB_LOCK,
                value,
            },
            description,
        ) {
            self.client.update(|state| state.ae_locked = next);
        }
    }

    /// Toggles microphone capture (button 10; the host forces value 0).
    /// Prefers the sender's echoed button-10 state as the current state so a
    /// dropped toggle cannot drift the optimistic copy.
    pub fn toggle_mic(&self) {
        let current = self
            .phone_mic_echo
            .get_untracked()
            .unwrap_or_else(|| self.client.get_untracked().mic_on);
        let next = !current;
        let description = if next {
            "Mic toggle (expect on)"
        } else {
            "Mic toggle (expect off)"
        };
        if self.send_ready(
            ControlCommand::Button {
                button: BUTTON_MIC,
                value: 0,
            },
            description,
        ) {
            self.client.update(|state| state.mic_on = next);
        }
    }

    /// Toggles horizontal mirror (button 3; the host forces value 0).
    pub fn toggle_mirror(&self) {
        let next = !self.client.get_untracked().mirror;
        let description = if next {
            "Mirror toggle (expect on)"
        } else {
            "Mirror toggle (expect off)"
        };
        if self.send_ready(
            ControlCommand::Button {
                button: BUTTON_MIRROR,
                value: 0,
            },
            description,
        ) {
            self.client.update(|state| state.mirror = next);
        }
    }

    /// Toggles flash (button 2; the host forces value 0).
    pub fn toggle_flash(&self) {
        let next = !self.client.get_untracked().flash_on;
        let description = if next {
            "Flash toggle (expect on)"
        } else {
            "Flash toggle (expect off)"
        };
        if self.send_ready(
            ControlCommand::Button {
                button: BUTTON_FLASH,
                value: 0,
            },
            description,
        ) {
            self.client.update(|state| state.flash_on = next);
        }
    }

    /// Sets zoom (`0..=100`) and sends button 4 when the value changed.
    pub fn set_zoom(&self, value: i32) {
        let value = value.clamp(0, ZOOM_MAX);
        if self.client.get_untracked().zoom == value {
            return;
        }
        if !self.controls_ready() {
            let phase = self.phase.get_untracked();
            self.log(format!(
                "Zoom ignored: not connected ({})",
                crate::model::phase_label(phase)
            ));
            return;
        }
        if self.send_raw(
            ControlCommand::Button {
                button: BUTTON_ZOOM,
                value,
            },
            format!("Zoom {value}"),
        ) {
            self.client.update(|state| {
                state.set_zoom(value);
            });
        }
    }

    /// Steps zoom by `delta` (clamped to `0..=100`).
    pub fn step_zoom(&self, delta: i32) {
        let mut state = self.client.get_untracked();
        let target = state.step_zoom(delta);
        self.set_zoom(target);
    }

    /// Maps a press at `x` points along the zoom track to a zoom value.
    pub fn zoom_from_track(&self, x: f32) {
        let zoom = zoom_from_track_x(x, ZOOM_TRACK_W);
        self.set_zoom(zoom);
    }

    /// Sends "auto / unlock" focus distance.
    pub fn focus_auto(&self) {
        self.send_ready(focus_auto_command(), "Focus auto (unlock)");
    }

    /// Sends a tap/lock focus point in normalized `0..=1` coordinates.
    pub fn focus_point(&self, x: f32, y: f32) {
        let Some(command) = focus_tap_command(x, y) else {
            self.log("Focus tap ignored: invalid coordinates");
            return;
        };
        let x = x.clamp(0.0, 1.0);
        let y = y.clamp(0.0, 1.0);
        self.send_ready(command, format!("Focus tap ({x:.2}, {y:.2})"));
    }

    /// Taps focus at the center of the frame.
    pub fn focus_center(&self) {
        self.focus_point(0.5, 0.5);
    }

    /// Handles a click on the preview: maps to normalized frame coordinates
    /// (ignoring letterbox bars) and sends a tap/lock focus point while
    /// streaming.
    pub fn preview_clicked(&self, x: f32, y: f32) {
        let Some((frame_w, frame_h)) = self.preview_dims.get_untracked() else {
            self.log("Focus tap ignored: no preview frame yet");
            return;
        };
        if !self.streaming() {
            self.log("Focus tap ignored: available only while streaming");
            return;
        }
        match normalize_preview_point(x, y, PREVIEW_W, PREVIEW_H, frame_w, frame_h) {
            Some((nx, ny)) => self.focus_point(nx, ny),
            None => self.log("Focus tap ignored: press was outside the video image"),
        }
    }

    // ----- formats and cameras -------------------------------------------

    /// Requests a mid-stream format change (same codec) for an advertised format.
    pub fn select_format(&self, entry: FormatEntry) {
        if !self.controls_ready() {
            let phase = self.phase.get_untracked();
            self.log(format!(
                "Format change ignored: not connected ({})",
                crate::model::phase_label(phase)
            ));
            return;
        }
        if self
            .selected
            .get_untracked()
            .as_ref()
            .is_some_and(|selected| selected.matches(&entry))
        {
            return;
        }
        let label = format_label(entry.width, entry.height, entry.fps);
        self.send_raw(
            ControlCommand::ChangeFormat {
                width: entry.width,
                height: entry.height,
                fps: entry.fps,
            },
            format!("Format change → {label}"),
        );
    }

    /// Selects a resolution from the Resolution dropdown: keeps the current
    /// fps when advertised for the new resolution, otherwise falls back to
    /// the nearest advertised rate (ties toward the higher rate).
    pub fn select_resolution(&self, resolution: Resolution) {
        let formats = self.formats.get_untracked();
        let preferred = self
            .selected
            .get_untracked()
            .map_or(f32::NAN, |selected| selected.fps);
        if let Some(entry) = resolve_format(&formats, resolution, preferred) {
            self.select_format(entry);
        }
    }

    /// Selects an fps from the FPS dropdown for the current resolution.
    pub fn select_fps(&self, fps: f32) {
        let formats = self.formats.get_untracked();
        let selected = self.selected.get_untracked();
        let Some(resolution) = current_resolution(&formats, selected.as_ref()) else {
            return;
        };
        if let Some(entry) = resolve_format(&formats, resolution, fps) {
            self.select_format(entry);
        }
    }

    /// Selects a camera by index (button 14).
    pub fn select_camera(&self, index: usize) {
        let Ok(value) = i32::try_from(index) else {
            self.log("Camera index is too large");
            return;
        };
        self.send_ready(
            ControlCommand::Button {
                button: BUTTON_SELECT_CAMERA,
                value,
            },
            format!("Select camera #{index}"),
        );
    }

    /// Cycles to the next camera (button 5).
    pub fn next_camera(&self) {
        self.send_ready(
            ControlCommand::Button {
                button: BUTTON_NEXT_CAMERA,
                value: 0,
            },
            "Next camera",
        );
    }

    // ----- passcode modal --------------------------------------------------

    /// Opens the in-app passcode prompt (used when the native alert has no
    /// text field, as on Windows, or cannot be shown).
    pub fn open_passcode_modal(&self) {
        self.passcode_draft.set(String::new());
        self.passcode_error.set(None);
        self.passcode_prompt.set(true);
    }

    /// Closes the passcode modal without reconnecting (no-op when it is
    /// already closed, so a same-batch Cancel + Escape logs only once).
    pub fn cancel_passcode_modal(&self) {
        if !self.passcode_prompt.get_untracked() {
            return;
        }
        self.passcode_prompt.set(false);
        self.passcode_error.set(None);
        self.log("Passcode prompt cancelled — enter the passcode in Connection and press Connect");
    }

    /// Submits the passcode modal and reconnects with the entered passcode.
    pub fn submit_passcode_modal(&self) {
        let code = self.passcode_draft.get_untracked();
        let code = code.trim().to_owned();
        if code.is_empty() {
            self.passcode_error
                .set(Some("Enter the passcode required by the phone.".to_owned()));
            return;
        }
        self.reconnect_with_passcode(code);
    }

    /// Tries to reconnect with `code`. On failure the in-app modal stays (or
    /// becomes) open with the specific error and the entered code preserved;
    /// the Connection form's passcode is only updated after a successful start.
    fn reconnect_with_passcode(&self, code: String) {
        self.log(format!(
            "Passcode entered ({} chars) — reconnecting",
            code.chars().count()
        ));
        match self.try_connect(Some(code.clone())) {
            // `try_connect` already closed the modal and cleared its draft/error.
            Ok(()) => {}
            Err(error) => {
                self.log(error.clone());
                self.passcode_draft.set(code);
                self.passcode_error.set(Some(error));
                self.passcode_prompt.set(true);
            }
        }
    }

    /// Shows the nsh alert dialog with an input field. Platforms without alert
    /// text input (Windows/Linux) resolve with `value = None`; in that case the
    /// in-app passcode modal is opened so the user can still type the code.
    fn prompt_passcode(&self) {
        // A background/hidden session that needs a passcode must be visible so
        // the dialog is not lost behind other windows.
        if !self.window_visible.get_untracked() {
            self.set_window_visible(true);
        }
        let endpoint = self.endpoint_connected.get_untracked();
        let description = if endpoint.is_empty() {
            "The phone requires a passcode to connect. Enter it to reconnect.".to_owned()
        } else {
            format!(
                "The phone at {endpoint} requires a passcode to connect. Enter it to reconnect."
            )
        };
        let dialog = alert_dialog()
            .title("Passcode required")
            .description(description)
            .input(
                AlertDialogInput::new()
                    .placeholder("Passcode")
                    .select_text_on_focus(true),
            )
            .cancel("cancel", "Cancel")
            .action("connect", "Connect");
        let answer = dialog.show();
        let ui = self.clone();
        spawn(async move {
            match answer.await {
                Ok(result) if result.action.as_deref() == Some("connect") => {
                    let code = result.value.as_deref().map_or("", str::trim);
                    if code.is_empty() {
                        ui.log("Passcode dialog returned no text — opening in-app passcode prompt");
                        ui.open_passcode_modal();
                    } else {
                        ui.reconnect_with_passcode(code.to_owned());
                    }
                }
                Ok(_) => {
                    ui.log("Passcode prompt cancelled — enter the passcode in Connection and press Connect");
                }
                Err(error) => {
                    ui.log(format!(
                        "Passcode dialog unavailable ({error}) — opening in-app passcode prompt"
                    ));
                    ui.open_passcode_modal();
                }
            }
        });
    }

    // ----- polling and completion ----------------------------------------

    /// Applies a host snapshot to the reactive signals (equal writes are
    /// ignored by nsh signals, so calling this every tick is cheap).
    fn apply_snapshot(&self, snapshot: &UiSnapshot, active: bool, stopping: bool) {
        self.active.set(active);
        self.stopping.set(stopping);
        self.phase.set(snapshot.phase);
        self.endpoint_connected.set(snapshot.endpoint.clone());
        self.peer_name.set(snapshot.peer_name.clone());
        self.peer_uid.set(snapshot.peer_uid.clone());
        if matches!(snapshot.phase, UiPhase::Connected | UiPhase::Streaming)
            && !snapshot.endpoint.is_empty()
            && (snapshot.peer_name.is_some() || snapshot.peer_uid.is_some())
        {
            self.remember_device(
                &snapshot.endpoint,
                snapshot.peer_name.clone(),
                snapshot.peer_uid.clone(),
            );
        }
        self.formats.set(snapshot.formats.clone());
        self.selected
            .set(snapshot.selected.as_ref().map(SelectedInfo::from_selected));
        self.cameras.set(snapshot.cameras.clone());
        self.camera_index.set(snapshot.camera_index);
        self.stats.set(snapshot.stats);
        self.last_button.set(snapshot.last_button);
        self.phone_battery.set(snapshot.phone_battery);
        self.phone_mic_echo.set(snapshot.phone_mic_echo);
        self.format_audio_available
            .set(snapshot.format_audio_available);
        self.audio_open_error.set(snapshot.audio_open_error.clone());
        self.audio_status.set(snapshot.audio_status.clone());
        if let Some(echo) = snapshot.phone_mic_echo {
            let mut tracker = self.mic_tracker.borrow_mut();
            if tracker.last_synced_echo != Some(echo) {
                tracker.last_synced_echo = Some(echo);
                drop(tracker);
                self.client.update(|state| state.mic_on = echo);
            }
        }
        self.last_error.set(snapshot.last_error.clone());
        self.stop_reason
            .set(snapshot.summary.as_ref().map(|s| s.stop_reason.to_string()));
        self.audio_summary.set(
            snapshot
                .summary
                .as_ref()
                .and_then(|s| s.audio_output.as_ref())
                .map(audio_output_summary_label),
        );
    }

    /// One ticker step: polls the session backend, applies the snapshot,
    /// updates the FPS estimate and requests a GPU render only when a new
    /// preview frame arrived or the preview was cleared (demand-driven).
    pub fn poll(&self) {
        let outcome = self.backend.poll();
        if let Some(snapshot) = &outcome.snapshot {
            self.apply_snapshot(snapshot, outcome.active, outcome.stopping);
        }
        if outcome.preview_updated {
            self.preview_dims.set(outcome.preview_dims);
            self.has_preview.set(outcome.preview_dims.is_some());
            // New frame published or preview cleared (session ended): one
            // render is enough; the renderer re-uploads only when its slot
            // sequence changed. While hidden to tray, skip the preview redraw:
            // the host session, audio and SHM/virtual-camera path keep running.
            if self.window_visible.get_untracked() {
                self.tick.update(|tick| *tick = tick.wrapping_add(1));
            }
        }
        if let Some(completion) = outcome.completion {
            self.on_completion(completion);
        }
        if outcome.active {
            let decoded = self.stats.get_untracked().video_decoded;
            let estimate = self.fps_meter.borrow_mut().update(decoded, Instant::now());
            let rounded = (estimate * 10.0).round() / 10.0;
            self.fps.set(rounded);
        }
        let display = battery_display(self.phone_battery.get_untracked(), Instant::now());
        self.battery_display.set(display);
        self.update_audio_stall();
        self.poll_pairing();
    }

    fn update_audio_stall(&self) {
        let now = Instant::now();
        let rx = self.stats.get_untracked().audio_rx;
        let audio_enabled = self
            .selected
            .get_untracked()
            .map(|selected| selected.audio_enable);
        let available = self.format_audio_available.get_untracked();
        let echo = self.phone_mic_echo.get_untracked();
        let streaming =
            self.active.get_untracked() && self.phase.get_untracked() == UiPhase::Streaming;
        let expecting_audio = streaming
            && audio_enabled == Some(true)
            && available != Some(false)
            && echo == Some(true);
        let stalled = {
            let mut tracker = self.audio_flow.borrow_mut();
            if !expecting_audio {
                tracker.conditions_since = None;
                tracker.last_rx = rx;
                tracker.stalled = false;
            } else if tracker.conditions_since.is_none() || rx != tracker.last_rx {
                tracker.last_rx = rx;
                tracker.conditions_since = Some(now);
                tracker.stalled = false;
            } else if tracker
                .conditions_since
                .is_some_and(|since| now.duration_since(since) > Duration::from_secs(3))
            {
                tracker.stalled = true;
            }
            tracker.stalled
        };
        self.audio_stalled.set(stalled);
    }

    fn on_completion(&self, completion: Completion) {
        self.fps_meter.borrow_mut().reset();
        self.fps.set(0.0);
        self.phone_battery.set(None);
        self.battery_display.set(None);
        self.phone_mic_echo.set(None);
        self.format_audio_available.set(None);
        self.audio_open_error.set(None);
        self.audio_stalled.set(false);
        self.audio_status.set(None);
        *self.mic_tracker.borrow_mut() = MicTracker::default();
        *self.audio_flow.borrow_mut() = AudioFlowTracker::default();
        self.refresh_audio(false);
        match &completion.error {
            Some(_) if completion.passcode_required => {
                log::info!(
                    "passcode required (0x17 challenge) for {}",
                    completion.endpoint
                );
                self.log("Passcode required by the phone — enter the passcode to reconnect");
                self.prompt_passcode();
            }
            Some(error) => {
                log::warn!("session error: {error}");
                self.log(format!("Session error: {error}"));
            }
            None => {
                let reason = completion
                    .stop_reason
                    .map_or_else(|| "closed".to_owned(), |reason| reason.to_string());
                let (frames, audio_frames) =
                    completion.summary.as_ref().map_or((0, 0), |summary| {
                        (summary.stats.video_decoded, summary.stats.audio_decoded)
                    });
                self.log(format!(
                    "Session ended ({reason}) — {frames} video frames, {audio_frames} audio frames decoded"
                ));
            }
        }
    }

    // ----- shell / background integration (FR-008) -----------------------

    /// Stores the native window handle used by hide/show and close-to-tray.
    pub fn attach_window(&self, window: desktop::WindowRef) {
        let mut slot = self.window_handle.borrow_mut();
        if slot.is_none() {
            *slot = Some(window);
        }
    }

    /// Projects reactive state for the tray menu/tooltip. Reads are tracked so
    /// an `effect` using it updates whenever the projected state changes.
    pub fn shell_state(&self) -> ShellState {
        let phase = self.phase.get();
        let active = self.active.get();
        let stopping = self.stopping.get();
        let connected = self.endpoint_connected.get();
        let endpoint = if active && !connected.is_empty() {
            connected
        } else {
            self.endpoint.get()
        };
        let peer_name = self.peer_name.get();
        let selected_label = self
            .selected
            .get()
            .map(|selected| format_label(selected.width, selected.height, selected.fps));
        let mic_on = self
            .phone_mic_echo
            .get()
            .unwrap_or_else(|| self.client.get().mic_on);
        let mic_available = active
            && !stopping
            && matches!(phase, UiPhase::Connected | UiPhase::Streaming)
            && self.format_audio_available.get() != Some(false);
        ShellState {
            phase,
            active,
            stopping,
            endpoint,
            peer_name,
            selected_label,
            mic_on,
            mic_available,
            saved_devices: self.saved_devices.get(),
            window_visible: self.window_visible.get(),
            last_error: self.last_error.get(),
        }
    }

    fn shell_state_untracked(&self) -> ShellState {
        let phase = self.phase.get_untracked();
        let active = self.active.get_untracked();
        let stopping = self.stopping.get_untracked();
        let connected = self.endpoint_connected.get_untracked();
        let endpoint = if active && !connected.is_empty() {
            connected
        } else {
            self.endpoint.get_untracked()
        };
        let selected_label = self
            .selected
            .get_untracked()
            .map(|selected| format_label(selected.width, selected.height, selected.fps));
        let mic_on = self
            .phone_mic_echo
            .get_untracked()
            .unwrap_or_else(|| self.client.get_untracked().mic_on);
        let mic_available = active
            && !stopping
            && matches!(phase, UiPhase::Connected | UiPhase::Streaming)
            && self.format_audio_available.get_untracked() != Some(false);
        ShellState {
            phase,
            active,
            stopping,
            endpoint,
            peer_name: self.peer_name.get_untracked(),
            selected_label,
            mic_on,
            mic_available,
            saved_devices: self.saved_devices.get_untracked(),
            window_visible: self.window_visible.get_untracked(),
            last_error: self.last_error.get_untracked(),
        }
    }

    /// Shows/restores and focuses or hides the main window. Hiding only pauses
    /// preview redraws; the session and SHM/virtual-camera path keep running.
    pub fn set_window_visible(&self, visible: bool) {
        let changed = self.window_visible.get_untracked() != visible;
        let handle = self.window_handle.borrow().clone();
        if let Some(window) = handle {
            if visible {
                window.show();
                window.focus();
            } else {
                window.hide();
            }
        }
        self.window_visible.set(visible);
        if visible && self.has_preview.get_untracked() {
            self.tick.update(|tick| *tick = tick.wrapping_add(1));
        }
        if changed {
            self.log(if visible {
                "Window shown"
            } else {
                "Window hidden to tray — streaming continues; Quit from the tray to exit"
            });
        }
    }

    pub fn toggle_window(&self) {
        let visible = self.window_visible.get_untracked();
        self.set_window_visible(!visible);
    }

    /// Second launch / OS reopen: bring the existing window back instead of
    /// starting another instance.
    pub fn handle_reopen(&self) {
        self.log("Second launch requested — showing the existing window");
        self.set_window_visible(true);
    }

    /// Applies the persisted close-button preference.
    pub fn handle_close_request(&self) {
        match self.shell.get_untracked().close_behavior {
            CloseBehavior::HideToTray => self.set_window_visible(false),
            CloseBehavior::QuitApplication => self.request_quit(),
        }
    }

    /// Explicit Quit (tray item, window close with Quit preference, shortcut).
    pub fn request_quit(&self) {
        self.log("Quit requested");
        desktop::quit();
    }

    fn toggle_streaming(&self) {
        if self.stopping.get_untracked() {
            self.log("Streaming toggle ignored: session is stopping");
            return;
        }
        if self.active.get_untracked() {
            self.disconnect();
        } else {
            self.connect(None);
        }
    }

    fn toggle_mic_action(&self) {
        if self.controls_ready() {
            self.toggle_mic();
        } else {
            self.log("Microphone toggle ignored: no active stream");
        }
    }

    /// Single dispatch path for tray items and global hotkeys.
    pub fn dispatch_shell_action(&self, action: ShellAction) {
        let state = self.shell_state_untracked();
        if !action_enabled(&state, &action) {
            self.log("Tray/hotkey action ignored in the current state");
            return;
        }
        match action {
            ShellAction::ToggleWindow => self.toggle_window(),
            ShellAction::ToggleStreaming { .. } => self.toggle_streaming(),
            ShellAction::ToggleMic { .. } => self.toggle_mic_action(),
            ShellAction::ConnectSaved { endpoint, .. } => self.connect_saved_device(endpoint),
            ShellAction::Quit => self.request_quit(),
        }
    }

    /// Dispatch for a registered global hotkey.
    pub fn dispatch_hotkey(&self, action: HotkeyAction) {
        let shell_action = match action {
            HotkeyAction::ShowHideWindow => ShellAction::ToggleWindow,
            HotkeyAction::ToggleStreaming => ShellAction::ToggleStreaming { device_id: None },
            HotkeyAction::ToggleMic => ShellAction::ToggleMic { device_id: None },
        };
        self.dispatch_shell_action(shell_action);
    }

    pub fn set_close_behavior(&self, behavior: CloseBehavior) {
        let mut settings = self.shell.get_untracked();
        if settings.close_behavior == behavior {
            return;
        }
        settings.close_behavior = behavior;
        self.shell.set(settings.clone());
        Self::persist_shell_settings(&settings);
        self.log(match behavior {
            CloseBehavior::HideToTray => "Close button preference: hide to tray",
            CloseBehavior::QuitApplication => "Close button preference: quit application",
        });
    }

    pub fn open_settings(&self) {
        self.settings_open.set(true);
        if self.doctor_report.get_untracked().is_none() {
            self.run_doctor(false);
        }
    }

    /// Runs the host's Windows virtual-camera doctor and stores the latest
    /// report for the Settings drawer. Synchronous and fast (hidden `reg` /
    /// registrar probes on Windows); `fix` attempts the unelevated per-user
    /// camera re-registration.
    pub fn run_doctor(&self, fix: bool) {
        let report = phone_as_webcam_host::run_doctor(&DoctorOptions { fix, json: false });
        let message = doctor_activity_message(&report, fix);
        self.doctor_report.set(Some(report));
        self.log(message);
    }

    pub fn close_settings(&self) {
        if !self.settings_open.get_untracked() {
            return;
        }
        self.cancel_hotkey_capture();
        self.settings_open.set(false);
    }

    pub fn begin_hotkey_capture(&self, action: HotkeyAction) {
        self.capture_hotkey.set(Some(action));
        self.log(format!(
            "Capturing hotkey for {} — press the shortcut, Esc to cancel",
            action.label()
        ));
    }

    pub fn cancel_hotkey_capture(&self) {
        if self.capture_hotkey.get_untracked().is_some() {
            self.capture_hotkey.set(None);
            self.log("Hotkey capture cancelled");
        }
    }

    pub fn capture_hotkey_event(&self, event: &KeyEvent) {
        let Some(action) = self.capture_hotkey.get_untracked() else {
            return;
        };
        if event.repeat {
            return;
        }
        let key = event.key.as_ref();
        if key == "Escape" || key == "Esc" {
            self.cancel_hotkey_capture();
            return;
        }
        let Some(candidate) = hotkey_from_key_event(event.code.as_ref(), key, &event.modifiers)
        else {
            if !is_modifier_key(key) {
                self.log("Global hotkeys need Ctrl, Alt, Win or a function key (F1–F24)");
            }
            return;
        };
        if self.assign_hotkey(action, &candidate).is_ok() {
            self.capture_hotkey.set(None);
        }
    }

    /// Validates, normalizes and saves a binding; conflicts are reported and
    /// leave the previous binding unchanged.
    pub fn assign_hotkey(&self, action: HotkeyAction, raw: &str) -> Result<(), String> {
        let normalized = normalize_hotkey(raw).inspect_err(|error| {
            self.record_hotkey_error(action, error.clone());
        })?;
        let mut settings = self.shell.get_untracked();
        if let Err(error) = settings
            .hotkeys
            .assign_normalized(action, Some(normalized.clone()))
        {
            self.record_hotkey_error(action, error.clone());
            return Err(error);
        }
        self.shell.set(settings.clone());
        Self::persist_shell_settings(&settings);
        self.clear_hotkey_error(action);
        self.log(format!(
            "Hotkey set: {} = {}",
            action.label(),
            hotkey_label(&normalized)
        ));
        Ok(())
    }

    pub fn clear_hotkey(&self, action: HotkeyAction) {
        let mut settings = self.shell.get_untracked();
        if settings.hotkeys.get(action).is_none() {
            return;
        }
        settings.hotkeys.set_raw(action, None);
        self.shell.set(settings.clone());
        Self::persist_shell_settings(&settings);
        self.clear_hotkey_error(action);
        self.log(format!("Hotkey cleared: {}", action.label()));
    }

    fn record_hotkey_error(&self, action: HotkeyAction, message: String) {
        let mut errors = self.hotkey_errors.get_untracked();
        if errors.get(&action) != Some(&message) {
            errors.insert(action, message.clone());
            self.hotkey_errors.set(errors);
            self.log(format!("Hotkey error ({}): {message}", action.label()));
            log::warn!("hotkey {}: {message}", action.label());
        }
    }

    fn clear_hotkey_error(&self, action: HotkeyAction) {
        let mut errors = self.hotkey_errors.get_untracked();
        if errors.remove(&action).is_some() {
            self.hotkey_errors.set(errors);
        }
    }

    /// Records the OS registration result for a binding (from the shortcut
    /// registration effect). Results for stale bindings are ignored.
    pub fn record_hotkey_registration(
        &self,
        action: HotkeyAction,
        keystroke: &str,
        registered: bool,
    ) {
        if self.capture_hotkey.get_untracked().is_some() {
            return;
        }
        if self.shell.get_untracked().hotkeys.get(action) != Some(keystroke) {
            return;
        }
        if registered {
            self.clear_hotkey_error(action);
            self.log(format!(
                "Global hotkey active: {} = {}",
                action.label(),
                hotkey_label(keystroke)
            ));
        } else {
            self.record_hotkey_error(
                action,
                format!(
                    "{} ({}) could not be registered — already in use by another app or reserved by Windows",
                    hotkey_label(keystroke),
                    action.label()
                ),
            );
        }
    }

    /// Called from the app-quit listener: asks the session to stop and waits
    /// briefly for the thread to finish (bounded by the nsh quit timeout).
    pub fn shutdown(&self) {
        desktop::unregister_all_global_shortcuts();
        *self.pairing_listener.borrow_mut() = None;
        self.settings_open.set(false);
        self.capture_hotkey.set(None);
        self.pairing_open.set(false);
        self.pairing_qr.set(None);
        self.pairing_error.set(None);
        self.pairing_remaining.set(0);
        if let Some(report) = self.backend.shutdown(Duration::from_millis(150)) {
            log::info!("app quit: {report}");
        }
        self.has_preview.set(false);
        self.preview_dims.set(None);
        self.active.set(false);
        self.stopping.set(false);
    }
}
