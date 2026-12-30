//! Pure shell/background-integration logic (FR-008): close-to-tray preference,
//! global hotkey parsing/bindings, tray menu/tooltip state mapping and action
//! gating. Platform calls (tray icon, `RegisterHotKey`, window show/hide) stay
//! in the UI entry points so a later cross-platform backend can reuse this.

use std::fmt::Write as _;

use nsh_core::{
    desktop::{
        Key,
        Shortcut,
    },
    keymap::Modifiers,
};
use phone_as_webcam_host::UiPhase;

use crate::model::{
    phase_label,
    saved_device_label,
    SavedDevice,
    APP_TITLE,
};

/// Maximum tooltip length accepted by the Windows tray, in UTF-16 units
/// including the terminating NUL. Leave one unit spare.
pub const TRAY_TOOLTIP_MAX_UTF16: usize = 127;

/// What closing the main window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseBehavior {
    /// Hide the window to the tray; session, audio and virtual endpoints keep
    /// running until an explicit Quit.
    #[default]
    HideToTray,
    /// Quit the application.
    QuitApplication,
}

impl CloseBehavior {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HideToTray => "hide-to-tray",
            Self::QuitApplication => "quit",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "hide-to-tray" | "hide_to_tray" | "tray" => Some(Self::HideToTray),
            "quit" | "quit-application" | "quit_application" => Some(Self::QuitApplication),
            _ => None,
        }
    }
}

/// An action a global hotkey can trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HotkeyAction {
    ShowHideWindow,
    ToggleStreaming,
    ToggleMic,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 3] = [
        HotkeyAction::ShowHideWindow,
        HotkeyAction::ToggleStreaming,
        HotkeyAction::ToggleMic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ShowHideWindow => "Show / hide window",
            Self::ToggleStreaming => "Toggle streaming",
            Self::ToggleMic => "Mute microphone",
        }
    }

    pub fn config_key(self) -> &'static str {
        match self {
            Self::ShowHideWindow => "show_hide",
            Self::ToggleStreaming => "toggle_streaming",
            Self::ToggleMic => "toggle_mic",
        }
    }

    pub fn from_config_key(key: &str) -> Option<Self> {
        match key.trim() {
            "show_hide" => Some(Self::ShowHideWindow),
            "toggle_streaming" => Some(Self::ToggleStreaming),
            "toggle_mic" => Some(Self::ToggleMic),
            _ => None,
        }
    }
}

/// Persisted hotkey bindings. Each value is a canonical nsh keystroke
/// (`"ctrl+alt+w"`) already validated by [`normalize_hotkey`]; `None` means
/// unset/disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBindings {
    show_hide: Option<String>,
    toggle_streaming: Option<String>,
    toggle_mic: Option<String>,
}

impl Default for HotkeyBindings {
    /// Defaults documented in the README: Ctrl+Alt+W / S / M. Registration
    /// failures (for example a shortcut held by another app) are surfaced,
    /// and users can clear or rebind them in Settings.
    fn default() -> Self {
        Self {
            show_hide: Some("ctrl+alt+w".to_owned()),
            toggle_streaming: Some("ctrl+alt+s".to_owned()),
            toggle_mic: Some("ctrl+alt+m".to_owned()),
        }
    }
}

impl HotkeyBindings {
    pub fn get(&self, action: HotkeyAction) -> Option<&str> {
        match action {
            HotkeyAction::ShowHideWindow => self.show_hide.as_deref(),
            HotkeyAction::ToggleStreaming => self.toggle_streaming.as_deref(),
            HotkeyAction::ToggleMic => self.toggle_mic.as_deref(),
        }
    }

    pub fn set_raw(&mut self, action: HotkeyAction, value: Option<String>) {
        match action {
            HotkeyAction::ShowHideWindow => self.show_hide = value,
            HotkeyAction::ToggleStreaming => self.toggle_streaming = value,
            HotkeyAction::ToggleMic => self.toggle_mic = value,
        }
    }

    /// Sets `action` to `normalized` (already canonical), rejecting a
    /// shortcut already assigned to another action.
    pub fn assign_normalized(
        &mut self,
        action: HotkeyAction,
        normalized: Option<String>,
    ) -> Result<(), String> {
        if let Some(candidate) = normalized.as_deref() {
            if let Some(other) = HotkeyAction::ALL
                .into_iter()
                .find(|other| *other != action && self.get(*other) == Some(candidate))
            {
                return Err(format!(
                    "{} is already used by {}",
                    hotkey_label(candidate),
                    other.label()
                ));
            }
        }
        self.set_raw(action, normalized);
        Ok(())
    }

    /// Active bindings in a stable order.
    pub fn entries(&self) -> impl Iterator<Item = (HotkeyAction, &str)> {
        HotkeyAction::ALL
            .into_iter()
            .filter_map(|action| self.get(action).map(|keystroke| (action, keystroke)))
    }
}

/// Persisted shell preferences.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShellSettings {
    pub close_behavior: CloseBehavior,
    pub hotkeys: HotkeyBindings,
}

impl ShellSettings {
    /// Serializes preferences as `key=value` lines.
    pub fn serialize(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "close={}", self.close_behavior.as_str());
        for action in HotkeyAction::ALL {
            let _ = writeln!(
                out,
                "{}={}",
                action.config_key(),
                self.hotkeys.get(action).unwrap_or_default()
            );
        }
        out
    }

    /// Parses persisted preferences. Missing files/keys keep defaults; unknown
    /// lines are ignored; invalid values fall back to the default for that
    /// field (and duplicate/colliding hotkeys to the later-failing action's
    /// default or `None`) rather than failing the app.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        let mut saw_hotkey_line = false;
        let mut invalid_actions = Vec::new();
        for raw in text.replace("\r\n", "\n").lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if key == "close" {
                if let Some(behavior) = CloseBehavior::parse(value) {
                    settings.close_behavior = behavior;
                }
                continue;
            }
            let Some(action) = HotkeyAction::from_config_key(key) else {
                continue;
            };
            saw_hotkey_line = true;
            if value.is_empty() {
                settings.hotkeys.set_raw(action, None);
                continue;
            }
            match normalize_hotkey(value) {
                Ok(normalized) => settings.hotkeys.set_raw(action, Some(normalized)),
                Err(_) => invalid_actions.push(action),
            }
        }
        // If the file had hotkey lines but none were usable, reset to defaults
        // so a corrupt file does not silently disable every shortcut.
        if saw_hotkey_line && invalid_actions.len() == HotkeyAction::ALL.len() {
            settings.hotkeys = HotkeyBindings::default();
        } else {
            for action in invalid_actions {
                settings.hotkeys.set_raw(action, None);
            }
        }
        // Resolve collisions deterministically: keep the first action in
        // HotkeyAction::ALL order, clear the later duplicate.
        let mut seen: Vec<String> = Vec::new();
        for action in HotkeyAction::ALL {
            let Some(binding) = settings.hotkeys.get(action).map(str::to_owned) else {
                continue;
            };
            if seen.contains(&binding) {
                settings.hotkeys.set_raw(action, None);
            } else {
                seen.push(binding);
            }
        }
        settings
    }
}

/// Canonical lowercase keystroke for a parsed shortcut, accepted by nsh's
/// `register_global_shortcut`.
pub fn shortcut_to_keystroke(shortcut: Shortcut) -> String {
    let mut out = String::new();
    for (on, name) in [
        (shortcut.ctrl, "ctrl"),
        (shortcut.alt, "alt"),
        (shortcut.shift, "shift"),
        (shortcut.meta, "win"),
    ] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(&key_to_keystroke(shortcut.key));
    out
}

fn key_to_keystroke(key: Key) -> String {
    match key {
        Key::Char(c) => c.to_ascii_lowercase().to_string(),
        Key::Enter => "enter".to_owned(),
        Key::Escape => "escape".to_owned(),
        Key::Tab => "tab".to_owned(),
        Key::Backspace => "backspace".to_owned(),
        Key::Delete => "delete".to_owned(),
        Key::Insert => "insert".to_owned(),
        Key::Space => "space".to_owned(),
        Key::Up => "up".to_owned(),
        Key::Down => "down".to_owned(),
        Key::Left => "left".to_owned(),
        Key::Right => "right".to_owned(),
        Key::Home => "home".to_owned(),
        Key::End => "end".to_owned(),
        Key::PageUp => "pageup".to_owned(),
        Key::PageDown => "pagedown".to_owned(),
        Key::F(n) => format!("f{n}"),
        Key::PrintScreen => "printscreen".to_owned(),
    }
}

/// Validates and normalizes a user-entered or captured hotkey.
///
/// Global hotkeys must include Ctrl, Alt or Win, or be a function key
/// (F1–F24), so a bare typing key cannot steal input from other apps.
pub fn normalize_hotkey(input: &str) -> Result<String, String> {
    let text = input.trim();
    if text.is_empty() {
        return Err("Hotkey is empty".to_owned());
    }
    let shortcut = Shortcut::parse(text, false).map_err(|error| error.to_string())?;
    if !(shortcut.ctrl || shortcut.alt || shortcut.meta || matches!(shortcut.key, Key::F(_))) {
        return Err(
            "Include Ctrl, Alt, Win or a function key (F1–F24) in a global hotkey".to_owned(),
        );
    }
    Ok(shortcut_to_keystroke(shortcut))
}

/// Human-readable label for a normalized hotkey (`Ctrl+Alt+W`).
pub fn hotkey_label(canonical: &str) -> String {
    Shortcut::parse(canonical, false).map_or_else(|_| canonical.to_owned(), |s| s.label())
}

/// Builds a canonical hotkey from a captured key event. Returns `None` for
/// modifier-only keys, `AltGr` text input, or keys nsh cannot bind globally.
pub fn hotkey_from_key_event(code: &str, key: &str, modifiers: &Modifiers) -> Option<String> {
    if modifiers.alt_graph {
        return None;
    }
    let mapped = key_from_event(code, key)?;
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.ctrl {
        parts.push("ctrl");
    }
    if modifiers.alt {
        parts.push("alt");
    }
    if modifiers.shift {
        parts.push("shift");
    }
    if modifiers.cmd {
        parts.push("win");
    }
    let candidate = if parts.is_empty() {
        mapped
    } else {
        format!("{}+{mapped}", parts.join("+"))
    };
    normalize_hotkey(&candidate).ok()
}

fn key_from_event(code: &str, key: &str) -> Option<String> {
    if let Some(rest) = code.strip_prefix("Key") {
        if rest.len() == 1 && rest.as_bytes()[0].is_ascii_alphabetic() {
            return Some(rest.to_ascii_lowercase());
        }
    }
    if let Some(rest) = code.strip_prefix("Digit") {
        if rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit() {
            return Some(rest.to_owned());
        }
    }
    if let Some(rest) = code.strip_prefix('F') {
        if let Ok(number) = rest.parse::<u8>() {
            if (1..=24).contains(&number) {
                return Some(format!("f{number}"));
            }
        }
    }
    let by_code = match code {
        "ArrowUp" => Some("up"),
        "ArrowDown" => Some("down"),
        "ArrowLeft" => Some("left"),
        "ArrowRight" => Some("right"),
        "Enter" | "NumpadEnter" => Some("enter"),
        "Space" => Some("space"),
        "Escape" => Some("escape"),
        "Tab" => Some("tab"),
        "Backspace" => Some("backspace"),
        "Delete" => Some("delete"),
        "Insert" => Some("insert"),
        "Home" => Some("home"),
        "End" => Some("end"),
        "PageUp" => Some("pageup"),
        "PageDown" => Some("pagedown"),
        "PrintScreen" => Some("printscreen"),
        "Minus" => Some("-"),
        "Equal" | "NumpadAdd" => Some("="),
        "BracketLeft" => Some("["),
        "BracketRight" => Some("]"),
        "Backslash" => Some("\\"),
        "Semicolon" => Some(";"),
        "Quote" => Some("'"),
        "Comma" => Some(","),
        "Period" => Some("."),
        "Slash" => Some("/"),
        "Backquote" => Some("`"),
        _ => None,
    };
    if let Some(mapped) = by_code {
        return Some(mapped.to_owned());
    }
    // Fallback for hosts without a physical code: use the logical key name.
    let by_key = match key {
        "ArrowUp" | "Up" => Some("up"),
        "ArrowDown" | "Down" => Some("down"),
        "ArrowLeft" | "Left" => Some("left"),
        "ArrowRight" | "Right" => Some("right"),
        "Enter" => Some("enter"),
        " " | "Spacebar" => Some("space"),
        "Escape" | "Esc" => Some("escape"),
        "Tab" => Some("tab"),
        "Backspace" => Some("backspace"),
        "Delete" | "Del" => Some("delete"),
        "Insert" | "Ins" => Some("insert"),
        "Home" => Some("home"),
        "End" => Some("end"),
        "PageUp" => Some("pageup"),
        "PageDown" => Some("pagedown"),
        _ => None,
    };
    if let Some(mapped) = by_key {
        return Some(mapped.to_owned());
    }
    let mut chars = key.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let lower = ch.to_ascii_lowercase();
    if lower.is_ascii_graphic() {
        return Some(
            match lower {
                '!' => "1",
                '@' => "2",
                '#' => "3",
                '$' => "4",
                '%' => "5",
                '^' => "6",
                '&' => "7",
                '*' => "8",
                '(' => "9",
                ')' => "0",
                '_' => "-",
                '+' => "=",
                '{' => "[",
                '}' => "]",
                '|' => "\\",
                ':' => ";",
                '"' => "'",
                '<' => ",",
                '>' => ".",
                '?' => "/",
                '~' => "`",
                other => return Some(other.to_string()),
            }
            .to_owned(),
        );
    }
    None
}

/// A tray/menu action. `device_id` is reserved for FR-005/FR-006 multi-device
/// routing; it is `None` in the single-device UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellAction {
    ToggleWindow,
    ToggleStreaming {
        device_id: Option<String>,
    },
    ToggleMic {
        device_id: Option<String>,
    },
    ConnectSaved {
        device_id: Option<String>,
        endpoint: String,
    },
    Quit,
}

/// Reactive state projected into tray/menu labels and action gating.
#[derive(Debug, Clone, PartialEq)]
pub struct ShellState {
    pub phase: UiPhase,
    pub active: bool,
    pub stopping: bool,
    pub endpoint: String,
    pub peer_name: Option<String>,
    pub selected_label: Option<String>,
    pub mic_on: bool,
    pub mic_available: bool,
    pub saved_devices: Vec<SavedDevice>,
    pub window_visible: bool,
    pub last_error: Option<String>,
}

/// Whether `action` is currently valid. Disabled tray items never dispatch,
/// and hotkeys use the same gate so double presses while connecting/stopping
/// are ignored.
pub fn action_enabled(state: &ShellState, action: &ShellAction) -> bool {
    match action {
        ShellAction::ToggleWindow | ShellAction::Quit => true,
        ShellAction::ToggleStreaming { .. } => {
            !state.stopping && (state.active || !state.endpoint.trim().is_empty())
        }
        ShellAction::ToggleMic { .. } => state.mic_available && !state.stopping,
        ShellAction::ConnectSaved { endpoint, .. } => {
            !state.active && !state.stopping && !endpoint.trim().is_empty()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEntry {
    Status(String),
    Separator,
    Action {
        label: String,
        action: ShellAction,
        enabled: bool,
        shortcut: Option<String>,
    },
    Submenu {
        label: String,
        enabled: bool,
        entries: Vec<TrayEntry>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayModel {
    pub tooltip: String,
    pub status: String,
    pub entries: Vec<TrayEntry>,
}

/// Truncates to at most `max_units` UTF-16 code units, appending `…` when
/// shortened.
pub fn truncate_utf16(text: &str, max_units: usize) -> String {
    if text.encode_utf16().count() <= max_units {
        return text.to_owned();
    }
    if max_units == 0 {
        return String::new();
    }
    let budget = max_units.saturating_sub(1);
    let mut used = 0usize;
    let mut out = String::new();
    for ch in text.chars() {
        let units = ch.len_utf16();
        if used + units > budget {
            break;
        }
        out.push(ch);
        used += units;
    }
    out.push('…');
    out
}

/// Builds the live tray tooltip/status and menu entries from shell state.
pub fn tray_model(state: &ShellState, hotkeys: &HotkeyBindings) -> TrayModel {
    let phase = phase_label(state.phase);
    let device = state
        .peer_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let endpoint = state.endpoint.trim();
            (!endpoint.is_empty()).then(|| endpoint.to_owned())
        });
    let mut base = format!("{APP_TITLE} · {phase}");
    if let Some(device) = &device {
        if state.active || !matches!(state.phase, UiPhase::Idle | UiPhase::Ended) {
            let _ = write!(base, " · {device}");
        }
    }
    if let Some(format) = state.selected_label.as_deref() {
        if !format.is_empty() && state.active {
            let _ = write!(base, " · {format}");
        }
    }
    if state.stopping {
        base.push_str(" · stopping");
    }
    let mut error_suffix = String::new();
    if let Some(error) = state.last_error.as_deref() {
        let error = error.trim();
        if !error.is_empty() {
            let _ = write!(error_suffix, " · error: {error}");
        }
    }
    // Keep the error visible even when a long device name fills the status.
    let error_units = error_suffix.encode_utf16().count();
    let base_budget = 96usize.saturating_sub(error_units).max(16);
    let base = truncate_utf16(&base, base_budget);
    let status = truncate_utf16(&format!("{base}{error_suffix}"), 96);
    let tooltip = truncate_utf16(
        &format!("{status} — Mic {}", if state.mic_on { "on" } else { "off" }),
        TRAY_TOOLTIP_MAX_UTF16,
    );

    let show_hide_label = if state.window_visible {
        "Hide window"
    } else {
        "Show window"
    };
    let streaming_label = if state.stopping {
        "Stopping…"
    } else if state.active {
        "Stop streaming"
    } else {
        "Start streaming"
    };
    let mic_label = if state.mic_on {
        "Mute microphone"
    } else {
        "Unmute microphone"
    };

    let action_entry = |label: &str, action: ShellAction, hotkey_action: Option<HotkeyAction>| {
        let enabled = action_enabled(state, &action);
        TrayEntry::Action {
            label: label.to_owned(),
            action,
            enabled,
            shortcut: hotkey_action.and_then(|action| hotkeys.get(action).map(str::to_owned)),
        }
    };

    let mut entries = vec![
        TrayEntry::Status(status.clone()),
        TrayEntry::Separator,
        action_entry(
            show_hide_label,
            ShellAction::ToggleWindow,
            Some(HotkeyAction::ShowHideWindow),
        ),
        action_entry(
            streaming_label,
            ShellAction::ToggleStreaming { device_id: None },
            Some(HotkeyAction::ToggleStreaming),
        ),
        action_entry(
            mic_label,
            ShellAction::ToggleMic { device_id: None },
            Some(HotkeyAction::ToggleMic),
        ),
    ];

    if !state.saved_devices.is_empty() {
        let device_entries = state
            .saved_devices
            .iter()
            .map(|device| {
                let action = ShellAction::ConnectSaved {
                    device_id: None,
                    endpoint: device.endpoint.clone(),
                };
                TrayEntry::Action {
                    label: saved_device_label(device),
                    enabled: action_enabled(state, &action),
                    action,
                    shortcut: None,
                }
            })
            .collect();
        entries.push(TrayEntry::Submenu {
            label: "Devices".to_owned(),
            enabled: !state.active && !state.stopping,
            entries: device_entries,
        });
    }
    entries.push(TrayEntry::Separator);
    entries.push(action_entry("Quit", ShellAction::Quit, None));

    TrayModel {
        tooltip,
        status,
        entries,
    }
}
