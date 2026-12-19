---
name: desktop-gui
description: Work on the phone-as-webcam nsh desktop GUI in crates/phone-as-webcam-ui: controller, model, panels, preview renderer and widgets. Use for UI controls, display formatting, preview rendering or panel changes driven by UiSnapshot.
---

# Skill: desktop GUI (`phone-as-webcam-ui`)

## Use when

- You are changing the Windows desktop GUI: connection/format/audio selection, live NV12 preview, passcode modal, camera/format/zoom/focus/mic controls, stats/activity log or widgets.
- You are surfacing a new `UiSnapshot` field or a new `ControlCommand`.

## Read first

- [`crates/phone-as-webcam-ui/README.md`](../../../crates/phone-as-webcam-ui/README.md) and `crates/phone-as-webcam-ui/src/{controller,model,app,panels,renderer,widgets}.rs`.
- `crates/phone-as-webcam-host/src/ui.rs` — `UiSnapshot` / `ControlCommand` is the only GUI bridge contract.
- Mask/formatting tests in `crates/phone-as-webcam-ui/tests/model_tests.rs`.
- [`rules/brand.md`](../../rules/brand.md) / `brand/guidelines.md` for wording and colors.

## Touch rules

- Map/format values in `model.rs`; wire signals from `UiSnapshot` in `controller.rs`; render in `app.rs`/`panels.rs` following existing `widgets.rs` styling.
- Add a dedicated `UiSnapshot` field instead of overloading `last_button`; host-side parsing belongs in `crates/phone-as-webcam-host/src/session.rs` (see [`../host-session/SKILL.md`](../host-session/SKILL.md)).
- Keep `phone-as-webcam-ui` `#![forbid(unsafe_code)]` and pedantic-Clippy clean; `#[allow(clippy::...)]` needs a nearby justification.
- Keep UI text lowercase-brand-consistent (`phone-as-webcam`); never add vendor/competitor names or logos.
- Preserve the preview renderer's NV12/GPU behavior and passcode modal flow unless the task is specifically about them.

## Verify

- `cargo test -p phone-as-webcam-ui` (including model tests) and `cargo test --workspace`.
- `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check` on touched code.
- Run `cargo run -p phone-as-webcam-ui` and exercise the changed panel on a real session if possible; state what you tested and on which OS/device.

See [`workflows/desktop-change.md`](../../workflows/desktop-change.md).
