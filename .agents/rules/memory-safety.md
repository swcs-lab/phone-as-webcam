# Rule: memory safety, bounded queues and the unsafe fence

## Parsing untrusted input

- Treat every length, count and string from the socket as hostile: checked arithmetic, explicit bounds, validation before indexing or slicing.
- `phone-as-webcam-proto` is pure and zero-I/O for this reason; keep it deterministic, allocation-light and free of globals or threads.
- Never rely on a NUL terminator being present in `0x01`/`0x18`/`0x0c` byte arrays; treat strings as bounded byte arrays.
- Use checked multiplication/addition when parsing counts, e.g. `0x0a` (`12 + 12*count`) and `0x18` (`12 + 0x100*count`).
- No panics on untrusted input. No silent `unwrap()`/`expect()` on I/O or wire data; errors are explicit and validated at boundaries.
- Every codec change needs round-trip and malformed-input tests.

## Bounded queues, never-block RX

- The TCP receive loop must keep draining or the phone's pacing/backpressure stalls audio and controls.
- Compressed video queue is byte-bounded (~7 MB). On true overflow, drop and wait for the next IDR (or force a new `0x0b`); never block RX.
- Audio and decoded-frame queues are small and bounded.
- No new global state or background threads unless the lifecycle (shutdown and error paths) is handled and tested.

## Unsafe stays fenced

- Core crates (`proto`, `media`, `transport`, `host`, `ui`, `wire-probe`) are `#![forbid(unsafe_code)]`.
- `phone-as-webcam-sinks` and `phone-as-webcam-winmedia` keep crate-level `#![deny(unsafe_code)]` and allow `unsafe` only in narrowly scoped, documented, audited helpers (shared-memory mapping in `sinks/src/shm.rs`; COM/D3D11 Media Foundation in `winmedia/src/mf/`).
- The C++ virtual cameras in `sinks/win-vcam` and `sinks/win-vcam-mf` have their own scoped COM/DirectShow/Media Foundation interface code; keep it audited and minimal.
- Workspace lints (`Cargo.toml`) deny `unsafe_code` and run Clippy `all` + `pedantic` at warn level; `-D warnings` makes them blocking. `#[allow(clippy::...)]` needs a nearby justification.
- Do not remove or widen these boundaries without a strong reason and reviewer sign-off.

See [`SECURITY.md`](../../SECURITY.md) for the threat model and reporting process.
