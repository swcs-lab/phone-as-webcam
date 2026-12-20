# Workflow: desktop host, CLI or GUI change

## Flow

```mermaid
flowchart LR
    A["Read host session.rs, ui.rs, args.rs and plan sections 4-5"] --> B{"Change type"}
    B -->|session, queue or decode| C["Keep bounded queues, never-block RX and 0x0b resync heuristics"]
    B -->|CLI flag| D["Edit args.rs HELP and parser with tests, update README"]
    B -->|GUI| E["Update controller, model, panels and widgets with model tests"]
    C --> F["Add unit and integration tests"]
    D --> G["cargo test -p phone-as-webcam-host, --help and example invocation"]
    E --> H["cargo run -p phone-as-webcam-ui on a real session"]
    F --> I["Workspace fmt, test and clippy plus honest session report"]
    G --> I
    H --> I
```

## Read first

- Host session loop, state and sink wiring: `crates/host/src/session.rs` (the largest file; RX/TX, queues, `UiSnapshot`), `args.rs` (CLI), `media.rs`, `decode.rs`, `ui.rs`.
- Design rationale: [`docs/IMPLEMENTATION_PLAN.md`](../../docs/IMPLEMENTATION_PLAN.md) §4–5 (threads, queues, safety).
- GUI: [`crates/ui/README.md`](../../crates/ui/README.md), `ui/src/{controller,model,app,panels,renderer,widgets}.rs`, tests in `ui/tests/model_tests.rs`.
- Rules: [`rules/wire-compatibility.md`](../rules/wire-compatibility.md), [`rules/memory-safety.md`](../rules/memory-safety.md).

## For a host/session change

1. Understand the queues and threads you are touching: the RX loop must keep draining, the compressed video queue is byte-bounded (~7 MB; on overflow drop and wait for the next IDR or force `0x0b`), audio and decoded-frame queues are bounded. No new globals or background threads unless shutdown/error paths are handled and tested.
2. Preserve mid-stream `0x0b` resync heuristics (stale frames from the old encoder, timestamps restarting near 0, parameter-set changes) in `session.rs`/`decode.rs`/`media.rs`.
3. Keep audio semantics: 48 kHz mono → output device rate with watermark drift control; mono→stereo mapping belongs in the sink, not the decoder.
4. `UiSnapshot`/`ControlCommand` in `host/src/ui.rs` is the only GUI bridge contract. Add a dedicated field instead of overloading unrelated state.
5. Add unit/integration tests; run a real or synthetic session where needed.

## For a CLI flag

1. Edit `host/src/args.rs` (`HELP` text and parser) and add tests in the same file.
2. Update the README quick usage where the flag is documented.
3. Verify `cargo test -p phone-as-webcam-host` and run `--help` plus the example invocation.

## For a GUI change

1. Map/format values in `ui/src/model.rs` and wire signals from `UiSnapshot` in `controller.rs`; render in `app.rs`/`panels.rs` following existing `widgets.rs` styling.
2. Add model tests and run the GUI on a real session where possible.
3. Keep brand text/colors consistent with [`rules/brand.md`](../rules/brand.md) and `brand/guidelines.md`.

## Verify

- [ ] `cargo fmt --all -- --check` (or format touched files)
- [ ] `cargo test --workspace`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo run -p phone-as-webcam-host -- --help` and the subcommand you changed
- [ ] Count-only diagnostics when relevant: `--audio-output none --video-sink none`
- [ ] Real or synthetic session; state exactly what ran and on which OS/device

Always run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`. See also [`skills/host-session/SKILL.md`](../skills/host-session/SKILL.md) / [`skills/desktop-gui/SKILL.md`](../skills/desktop-gui/SKILL.md).
