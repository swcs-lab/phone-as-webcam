//! Desktop GUI for the clean-room `phone-as-webcam` host, built with nsh 0.10.
//!
//! The UI embeds the host's UI bridge: every Connect spawns one background
//! session thread (`run_session_ui`), decoded NV12 preview frames are handed
//! to a wgpu `gpu_view` renderer, and phone controls, format changes, camera
//! selection and a passcode-required reconnect flow are driven through
//! `ControlCommand`s.
//!
//! Module map:
//! - [`model`]: pure state, host-config builders and formatting helpers (unit-tested)
//! - [`backend`]: session thread lifecycle, preview slot and non-blocking polling
//! - [`controller`]: reactive signals and UI-thread actions
//! - [`renderer`]: NV12 -> wgpu `GpuRenderer`
//! - [`widgets`]: shared nsh style helpers
//! - `panels`: sidebar panels and the passcode modal
//! - [`app`]: the nsh component tree (root, left preview column, ticker, tray, quit)

#![forbid(unsafe_code)]
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::missing_const_for_fn,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::struct_excessive_bools,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::unreadable_literal
)]

pub mod app;
pub mod backend;
pub mod controller;
pub mod model;
mod panels;
pub mod renderer;
pub mod shell;
pub mod widgets;

pub use app::App;
pub use model::APP_TITLE;
