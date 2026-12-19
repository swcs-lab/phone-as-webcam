---
name: host-session
description: Work on the phone-as-webcam Rust host session engine, queues, negotiation, CLI, decoder wiring and audio pipeline in crates/phone-as-webcam-host. Use for connection/session, backpressure, resync, UiSnapshot fields, CLI flags or decode/audio routing changes.
---

# Skill: host session engine

## Use when

- You are changing negotiation, the TCP RX/TX loop, bounded queues, decode/sink wiring, timing acks, mid-stream resync, CLI flags or `UiSnapshot`/`ControlCommand`.
- You are adding a new parsed control or host state value (recipe below).

## Read first

- `crates/phone-as-webcam-host/src/session.rs` (largest file; RX/TX, queues, `UiSnapshot`), `args.rs` (CLI), `media.rs`, `decode.rs`, `ui.rs`.
- [`docs/IMPLEMENTATION_PLAN.md`](../../../docs/IMPLEMENTATION_PLAN.md) §4–5 (threads, queues, mid-stream races, safety notes).
- [`rules/memory-safety.md`](../../rules/memory-safety.md), [`rules/wire-compatibility.md`](../../rules/wire-compatibility.md).
- [`workflows/desktop-change.md`](../../workflows/desktop-change.md).

## Invariants to preserve

- RX never blocks and always keeps draining; byte-bounded compressed video queue (~7 MB); on true overflow drop and wait for next IDR or force a new `0x0b`. Audio and decoded-frame queues stay small and bounded.
- Mid-stream `0x0b`: stale frames from the old encoder can arrive after the host sends `0x0b`, timestamps restart near 0, parameter sets can change — keep and test the resync heuristics.
- Audio: 48 kHz mono → output device rate with watermark drift control; mono→stereo mapping lives in the sink, not the decoder.
- `UiSnapshot`/`ControlCommand` in `host/src/ui.rs` is the only GUI bridge contract; add dedicated fields instead of overloading `last_button`.
- Core crates are `#![forbid(unsafe_code)]`; no silent `unwrap()`/`expect()` on I/O or wire data; no new global state/threads without tested lifecycle.

## Recipe: new parsed control / host state value

1. Add/extend the codec/helper in `phone-as-webcam-proto` with tests (bounds, negative values, round-trip).
2. Handle the message in `host/src/session.rs`; add a dedicated field to `UiSnapshot`.
3. Map/format in `ui/src/model.rs` + `controller.rs`, render in `app.rs`/`panels.rs`; add model tests.
4. Update the spec paragraph if semantics were not documented, and README/UI text if user-visible.

## CLI flags

Edit `args.rs` (`HELP` text and parser) plus tests in the same file; update README quick usage. Verify with `cargo test -p phone-as-webcam-host`, `--help`, and the example invocation.

## Verify

- `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check` on touched code.
- `cargo run -p phone-as-webcam-host -- --help` and the changed subcommand.
- Real or synthetic session; count-only diagnostics: `--audio-output none --video-sink none`; synthetic SHM writer for camera data. Report OS/device honestly.
