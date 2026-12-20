---
name: audio-shm-vcam
description: Work on phone-as-webcam audio output, NV12 shared memory and the Windows virtual cameras (Media Foundation and legacy DirectShow). Use for cpal audio, SHM/header/state contract changes, cross-session mirror or COM/FrameServer virtual-camera code.
---

# Skill: audio, SHM and virtual cameras

## Use when

- You are changing `crates/phone-as-webcam-sinks` (audio playback, triple-buffered NV12 SHM, cross-session mirror) or `crates/phone-as-webcam-winmedia` (Windows Media Foundation decode).
- You are changing `sinks/win-vcam-mf` (Media Foundation virtual camera) or `sinks/win-vcam` (DirectShow capture filter).

## Read first

- [`crates/phone-as-webcam-sinks/README.md`](../../../crates/phone-as-webcam-sinks/README.md) — audio sink and SHM contract.
- [`sinks/win-vcam-mf/README.md`](../../../sinks/win-vcam-mf/README.md), its `VERIFICATION.md`, and its Security model section.
- [`sinks/win-vcam/README.md`](../../../sinks/win-vcam/README.md).
- [`rules/memory-safety.md`](../../rules/memory-safety.md), [`rules/privacy-local-first.md`](../../rules/privacy-local-first.md).
- [`workflows/virtual-camera-change.md`](../../workflows/virtual-camera-change.md).

## SHM contract

Header magic `0x49524E46`, version 1, three NV12 slots, `state = (middle << 2) | reader_slot`, single-reader lock. Shared by the Rust publisher/reader and both C++ cameras — any change must stay in sync across all of them.

## Rules

- `sinks` and `winmedia` keep crate-level `#![deny(unsafe_code)]`; `unsafe` lives only in narrow, documented, audited helpers (`sinks/src/shm.rs` shared-memory mapping, `winmedia/src/mf/` COM/D3D11). Do not widen boundaries without reviewer sign-off.
- Audio: 48 kHz mono → output device rate with watermark drift control; mono→stereo mapping in the sink, not the decoder. FR-002 Option A (primary, Secure Boot stays on) routes to an existing Windows-signed virtual audio cable: classify/pair render+capture endpoints, offer one-click "Use as microphone", refresh on dropdown open, label `Microphone: <render> → <capture>`, persist route, guide setup/Rescan, and log the meeting-app capture endpoint in CLI sessions. The experimental FR-002 Option B driver in `sinks/win-vmic/` compiles/passes inf2cat/is test-signed but is not installed/hardware-verified and needs Microsoft attestation/WHQL signing to load with Secure Boot on; `AudioShmPublisher` mirrors PCM when `C:\ProgramData\phone-as-webcam\audio` exists. Do not claim a working built-in virtual microphone without an installed signed cable and real-app verification.
- PCM ring contract (`sinks/win-vmic/src/paw_audio_shm.h` = `crates/phone-as-webcam-sinks/src/audio_shm.rs`): magic `0x41574150`, version 1, 48 kHz mono i16 LE, 64-byte header, state at offset 28, `write_frame` u64 at offset 32, ring at offset 64; keep both sides in sync.
- MF camera needs Windows 11 22H2+ (build 22000+) and one-time admin registration (`%ProgramFiles%\phone-as-webcam`, HKLM COM class, `C:\ProgramData\phone-as-webcam\shm`). DirectShow filter is per-user HKCU, no admin. On Win11 22H2+ keep only one registered during normal testing.
- Cross-session mirroring activates only when the IPC directory exists; override with `PHONE_AS_WEBCAM_CROSS_SHM_DIR` for tests.
- HEVC decode needs an installed HEVC decoder MFT; do not assume it is present.

## Verify

- `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check` on touched code.
- Synthetic paths without a phone: `cargo run -p phone-as-webcam-sinks --example cross_shm_writer -- C:\ProgramData\phone-as-webcam\shm phone_as_webcam_nv12_v1 15 1280 720`; `cargo run -p phone-as-webcam-sinks --example shm_reader -- phone_as_webcam_nv12_v1 5`.
- Virtual cameras: `build.ps1 -Clean`, `register.ps1`, `mf-vcam-selftest.exe` (MF), target-app check (Windows Camera, Chromium, OBS), matching `unregister.ps1`. Describe what you built/registered/tested and the Windows build; call out first-time UAC/admin steps.
