//! Clean-room webcam desktop host for phone-as-webcam (direct-TCP session
//! layer plus discovery/USB peer discovery).
//!
//! The session layer implements the session handshake, bounded compressed
//! video queue, audio queue, `0x09` timing feedback, and raw media dumps with
//! pluggable decoder traits (native Media Foundation hardware H.264/HEVC with
//! software fallback, `OpenH264` H.264 fallback, and `libopus` Opus audio by
//! default; selectable null decoders). Discovery integrates
//! UDP multicast, DNS-SD browsing, and ADB USB forwarding from
//! `phone-as-webcam-transport` into one peer table, and can run a session against a
//! peer selected by UID.

#![forbid(unsafe_code)]
#![allow(
    clippy::format_push_string,
    clippy::many_single_char_names,
    clippy::missing_errors_doc,
    clippy::needless_pass_by_value,
    clippy::struct_excessive_bools,
    clippy::too_many_arguments,
    clippy::too_many_lines
)]

pub mod ack;
pub mod args;
pub mod battery;
pub mod decode;
pub mod discover;
pub mod doctor;
pub mod interrupt;
pub mod latency;
pub mod media;
pub mod pairing;
pub mod queue;
pub mod session;
pub mod tx;
pub mod ui;

pub use args::{
    parse_args,
    parse_cli,
    AckMode,
    AudioOutputMode,
    CliCommand,
    DecoderKind,
    DiscoverConfig,
    DiscoverSources,
    DoctorOptions,
    HostConfig,
    VideoSinkMode,
    DEFAULT_PREVIEW_SHM_NAME,
    DEFAULT_SHM_NAME,
    HELP,
};
pub use battery::{
    BatteryChangeTracker,
    BatteryLevel,
    BatteryNotice,
    PhoneBattery,
    BATTERY_CRITICAL_PERCENT,
    BATTERY_LOW_PERCENT,
    BATTERY_STALE_AFTER,
};
pub use discover::{
    format_peers,
    run_discover,
    select_session_target,
    session_config_for_target,
};
pub use doctor::{
    run_doctor,
    run_doctor_cli,
    DoctorCheck,
    DoctorReport,
    DoctorStatus,
};
pub use interrupt::{
    clear_interrupt,
    install_ctrl_c_handler,
    interrupt_requested,
    request_interrupt,
};
pub use latency::LatencySummary;
pub use pairing::{
    PairingListener,
    PairingStartError,
    DEFAULT_PAIRING_TTL,
    PHONE_SESSION_PORT,
};
pub use session::{
    run_audio_devices,
    run_session,
    run_session_ui,
    run_session_ui_with_factory,
    run_session_with_factory,
    AudioOutputSummary,
    HostError,
    HostStats,
    RunSummary,
    SelectedFormat,
    StopReason,
};
pub use ui::{
    new_ui_session,
    ControlCommand,
    PreviewFrame,
    PreviewHub,
    UiAudioStatus,
    UiHandle,
    UiPhase,
    UiRuntime,
    UiSnapshot,
};
