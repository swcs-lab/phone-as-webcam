# Iriun Open — clean-room webcam receiver

Clean-room implementation compatible with Iriun Webcam Android v2.9.7 and the
documented desktop wire protocol.

The clean-room behavioral specifications live in `docs/`:

- `docs/IRIUN_CLEANROOM_SPEC.md` — desktop host protocol and behavior
- `docs/IRIUN_ANDROID_CLEANROOM_SPEC.md` — Android v2.9.7 sender behavior (incl. Phase 0 real-device observations)
- `docs/IMPLEMENTATION_PLAN.md` — phased implementation plan

Implementation code in this repository is derived from those behavioral
documents only. Do not copy code or data from decompiled binaries or the
original application.

## Layout

- `crates/iriun-proto` — pure, zero-I/O wire codecs, framing, FNV-1a, state machine (zero deps)
- `crates/iriun-media` — OpenH264 H.264 → NV12 + `audiopus`/libopus 48 kHz mono PCM decoders; PCM ring queue, 48 kHz → device-rate resampler, watermark/clock-drift control
- `crates/iriun-sinks` — OS-facing output sinks: `cpal` audio playback (mono→device channels) and triple-buffered NV12 shared-memory frame publisher/reader (`shared_memory`)
- `crates/iriun-transport` — UDP multicast / DNS-SD / ADB discovery + peer table + framed TCP transport
- `crates/iriun-host` — direct-TCP session host, discovery CLI, bounded video/audio queues, decoded-frame queue to SHM sink, audio output wiring, `0x09` timing feedback, raw dumps, native decoders
- `tools/wire-probe` — Phase 0 capture/probe CLI
- `tools/ask-antigravity.ps1` — Antigravity Gemini Helium xhigh verifier helper

Core crates (`iriun-proto`, `iriun-media`, `iriun-transport`, `iriun-host`, `wire-probe`)
are `#![forbid(unsafe_code)]`. `iriun-sinks` keeps `unsafe_code = "deny"` at the
crate level and confines audited `allow(unsafe_code)` blocks to the shared-memory
mapping/atomic helpers in `src/shm.rs`.

## Build and test

Prerequisites: Rust >= 1.90, CMake (the vendored libopus build needs
`CMAKE_POLICY_VERSION_MINIMUM=3.5`, already set in `.cargo/config.toml`).
OpenH264 builds bundled C++ source; install NASM on `PATH` for SIMD speedups.

```powershell
cargo test --workspace
cargo run -p iriun-host -- --help
```

## Quick usage

```powershell
# List available audio output devices (name/default format)
cargo run -p iriun-host -- audio-devices

# Direct TCP: native H.264/Opus decode, play audio to an output device and
# publish decoded NV12 frames to triple-buffered shared memory
cargo run -p iriun-host -- --connect 192.168.1.8:4699 --seconds 10 --audio-output default --video-sink shm --shm-name iriun_open_nv12_v1 --dump out\capture

# Count-only diagnostics (no audio device / shared memory)
cargo run -p iriun-host -- --connect 192.168.1.8:4699 --seconds 5 --audio-output none --video-sink none

# Read frames from the SHM publisher from another process
cargo run -p iriun-sinks --example shm_reader -- iriun_open_nv12_v1 5

# Discover on Wi-Fi/DNS-SD/ADB, then connect by UID (prefers USB ADB forward)
cargo run -p iriun-host -- discover --seconds 5
cargo run -p iriun-host -- discover --connect-uid <32-hex-UID> --discover-seconds 5 --run-seconds 10 --audio-output default
```

Phase 0 capture probe:

```powershell
cargo run -p wire-probe -- block --host 192.168.1.8 --out tools/fixtures/raw/block
cargo run -p wire-probe -- session --host 192.168.1.8 --out tools/fixtures/raw/session --seconds 8
```

See crate READMEs for details. Phase 4 provides the headless audio output sink
(`cpal`, resampling + drift control) and the canonical NV12 triple-buffered
shared-memory frame publisher with a reader example; a virtual-camera consumer
shim (OBS plugin / Windows Media Foundation virtual camera / DirectShow filter)
and a GUI are still future work.
