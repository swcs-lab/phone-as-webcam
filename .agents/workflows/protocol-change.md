# Workflow: change the wire protocol or a parsed control

## Flow

```mermaid
flowchart TD
    A["Read matching spec section"] --> B["Note compatibility with older and desktop peers"]
    B --> C["Add or extend codec in phone-as-webcam-proto with tests"]
    C --> D["Update both specs when semantics change"]
    D --> E["Handle message in host session.rs with a dedicated UiSnapshot field"]
    E --> F["Map and format in UI controller, model and panels with model tests"]
    F --> G["Update README, spec and UI docs"]
    G --> H["Verify proto tests, workspace tests, clippy and real device or wire-probe"]
    H --> I["Open PR with spec reference, compatibility notes and observed evidence"]
```

1. **Read the spec first.** Open the matching paragraph in [`docs/ANDROID_PROTOCOL_SPEC.md`](../../docs/ANDROID_PROTOCOL_SPEC.md) and/or [`docs/DESKTOP_PROTOCOL_SPEC.md`](../../docs/DESKTOP_PROTOCOL_SPEC.md), plus [`AGENTS.md`](../AGENTS.md) §5 for orientation. Do not work from memory of the crib sheet.
2. **Design for compatibility.** Note what Android v2.9.7 / desktop peers do with the current bytes and what an older or unexpected peer should tolerate. Prefer tolerant decoding (ignore unknown/trailing bytes where the reference does). Any wire change needs both specs updated and a compatibility note. See [`rules/wire-compatibility.md`](../rules/wire-compatibility.md).
3. **Add or extend the codec in `phone-as-webcam-proto`** with tests: bounds, negative values, trailing bytes, round-trip and malformed input. `proto` stays pure, zero-I/O and `#![forbid(unsafe_code)]`; no panics on untrusted input. Use checked arithmetic for counts (`0x0a`: `12 + 12*count`, `0x18`: `12 + 0x100*count`).
4. **Handle the message in the host** (`crates/phone-as-webcam-host/src/session.rs`). Add a dedicated field to `UiSnapshot` instead of overloading `last_button` (FR-001 is exactly this for battery). Preserve bounded queues, never-block RX and mid-stream `0x0b` resync heuristics.
5. **Map and format it in the GUI** (`crates/phone-as-webcam-ui/src/{controller,model,app,panels}.rs`) and add model tests in `ui/tests/model_tests.rs`.
6. **Update docs.** Update the relevant spec paragraph if semantics were not already documented, and README/UI text if user-visible.
7. **Verify** with `cargo test -p phone-as-webcam-proto`, `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`; run a real device session or `tools/wire-probe` when hardware behavior is involved. Report the device, Android version and command honestly.
8. **Open the PR** referencing the spec section/issue/FR ID, with compatibility notes and what you observed.

## Protocol cheat sheet (memory aid only)

- Framing: 4-byte LE header `(type << 24) | total_len`, total includes header, valid `4..=0x4c4b40`; no checksum/sequence/encryption/compression.
- Phone → host: `0x01` device block (0x118 B), `0x17` passcode challenge, `0x0a` format list, `0x18` camera list, `0x08` video (Annex B access unit), `0x07` audio (Opus 48 kHz mono 20 ms), `0x13`–`0x16` ISO/exposure/WB telemetry.
- Host → phone: `0x11` informational `{12, 17}` before first `0x0b`, `0x0b` select format (codec 1=H.264 / 2=HEVC, never 0), `0x09` timing ack, `0x10` buttons, `0x12` focus point, `0x19` focus distance, `0x1a` status icon (optional), `0x0c` log-only (optional), `0x04` legacy stream-clock reset reply.
- Buttons: 1 AE/AWB lock, 2 torch, 3 mirror, 4 zoom, 5 next camera, 6 ISO, 7 exposure time, 8 exposure bias, 9 white balance, 10 mic toggle, 11 close request, 12 focus-enable (phone→host), 13 battery % (phone→host), 14 select camera index. Host helper rules live in `proto`'s `Button::from_host_ui`; read tests before changing scaling.

For task-level pointers, see [`skills/wire-codec/SKILL.md`](../skills/wire-codec/SKILL.md).
