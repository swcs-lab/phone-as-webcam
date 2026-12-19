---
name: wire-codec
description: Implement, fix or test phone-as-webcam wire codecs and framing in crates/phone-as-webcam-proto. Use for changes to message IDs, offsets, parsing, buttons, discovery records, or any 0x01–0x19 wire behavior.
---

# Skill: wire codecs (`phone-as-webcam-proto`)

## Use when

- You are adding, fixing or testing a wire codec, framing rule, passcode challenge, format/camera list, button scaling, focus or telemetry message.
- You need to decide whether a wire change is compatible with Android v2.9.7 / desktop peers.

## Read first

- Matching section of [`docs/ANDROID_PROTOCOL_SPEC.md`](../../../docs/ANDROID_PROTOCOL_SPEC.md) and/or [`docs/DESKTOP_PROTOCOL_SPEC.md`](../../../docs/DESKTOP_PROTOCOL_SPEC.md); the crib sheet in [`AGENTS.md`](../../AGENTS.md) §5 is a memory aid only.
- [`rules/wire-compatibility.md`](../../rules/wire-compatibility.md), [`rules/memory-safety.md`](../../rules/memory-safety.md).
- `crates/phone-as-webcam-proto/src/{frame,message,device,formats,cameras,session,host,media,button,focus,challenge,telemetry}.rs`.

## Touch

- `crates/phone-as-webcam-proto` only for codecs/state machines. Keep it pure, zero-I/O, zero-dependency, `#![forbid(unsafe_code)]`, deterministic and allocation-light.
- Update the spec(s) if semantics were unclear or changed, and add a compatibility note for older/desktop peers.
- Host-side handling belongs in `crates/phone-as-webcam-host/src/session.rs`; see [`../host-session/SKILL.md`](../host-session/SKILL.md).

## Key rules

- Framing: 4-byte LE header `(type << 24) | total_len`, total includes header, valid `4..=0x4c4b40`; no checksum/sequence/encryption/compression.
- Treat every length/count/string as hostile: checked arithmetic, explicit bounds, validation before indexing/slicing; never rely on a NUL terminator in `0x01`/`0x18`/`0x0c`; use checked counts for `0x0a` (`12 + 12*count`) and `0x18` (`12 + 0x100*count`).
- No panics, no silent `unwrap()`/`expect()` on wire data. Prefer tolerant decoding (ignore unknown/trailing bytes where the reference does).
- `0x0b` never sends codec `0`; host sends `0x11 {12, 17}` before the first `0x0b`; `0x17` reply is `challenge ^ fnv1a64(passcode)` within Android's 10 s window.
- Passcode gate is plaintext-compatible, not encryption (FNV-1a is recoverable); do not redesign the wire format unofficially.
- Never send codec 0, never repurpose fields, never invent message types without updating both specs.

## Verify

- `cargo test -p phone-as-webcam-proto` — round-trip, malformed-input, bounds and negative-value tests.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check` on touched code.
- For hardware behavior, run `tools/wire-probe` or a real session and report the device/Android version; never claim an unobserved device result.
