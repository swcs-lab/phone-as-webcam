# AGENTS.md — onboarding for contributors and coding agents

> **New here? Read this file top to bottom before changing anything.** It is the map, the rules and the fast path into the codebase, so you don't have to reverse-engineer the project from zero.
>
> Deeper reference lives in [`README.md`](../README.md), [`CONTRIBUTING.md`](../CONTRIBUTING.md) and [`docs/`](../docs/). Where this file and a spec disagree, the spec wins — and please open a PR to fix this file.

---

## 1. What this project is (60 seconds)

**phone-as-webcam** is a clean-room, local-first alternative to the reference Android webcam sender and its PC receiver. It turns an Android phone into a camera and microphone for a Windows desktop, with no account, cloud or vendor in the middle.

- **Android sender** (`android/`): Kotlin app + small C++20 libopus JNI module. Camera2 → EGL → `MediaCodec` H.264/HEVC; `AudioRecord` → Opus 48 kHz mono; advertises over DNS-SD and UDP multicast; listens for the host on TCP.
- **Desktop host** (`crates/phone-as-webcam-host`): Rust CLI + session engine. Connects to the phone, negotiates format/codec/audio, decodes video/audio, publishes NV12 frames to shared memory and plays audio through `cpal`. The GUI (`crates/phone-as-webcam-ui`, nsh) embeds the same host.
- **Virtual cameras** (`sinks/win-vcam-mf`, `sinks/win-vcam`): C++ components that read the host's shared-memory frames and expose them to Windows apps as a camera. Media Foundation is the Windows 11 22H2+ path; DirectShow is the no-admin fallback.
- **Virtual microphone**: the primary path is FR-002 Option A — route `cpal` audio into a Windows-signed virtual audio cable (VB-Cable/VoiceMeeter/Virtual Audio Cable) and choose its capture endpoint in the meeting app; works with Secure Boot on. The experimental clean-room driver (`sinks/win-vmic`, Option B) reads `AudioShmPublisher`'s cross-session PCM ring; compiles with the NuGet WDK, INF passes `inf2cat`, test-signed package built, but **not installed/hardware-verified** and cannot load with Secure Boot on without Microsoft attestation/WHQL signing.
- **Protocol**: wire-compatible with Android v2.9.7 (see the two specs in `docs/`). The phone is the TCP **server** on 4699; the PC connects to it. There is a separate device-info server on 4697 and UDP discovery on 4698.
- **Brand**: **Outpaw** — a viewfinder with three corners in place and the fourth set free as a cat paw (P.A.W. = Phone As Webcam). Tagline: *Nothing in between.* Assets in `brand/`.

### Status snapshot (December 2026)

- Core stack is implemented and verified on a real device: H.264/HEVC encode and decode, Opus audio, ADB and DNS-SD discovery, passcode gate (`0x17`), mid-stream format change (`0x0b`), controls, desktop GUI, the Signal/Ink/Paper Outpaw brand kit, and both Media Foundation and DirectShow virtual cameras.
- **Feature requests (FR-001, FR-002 Option A and FR-003 implemented):** `docs/FEATURE_REQUESTS.md` - battery percentage readout (FR-001), microphone routing (FR-002 Option A primary via a signed virtual audio cable; Option B native driver experimental/unsigned for retail Secure Boot), and landscape/portrait detection from sensors (FR-003). Check the FR status before starting new work.
- **Known limitations:** UDP multicast is best-effort on some APs; the phone-as-microphone path requires a Windows-signed virtual audio cable (e.g. VB-Cable) installed by the user — Secure Boot stays on, and the experimental `sinks/win-vmic` driver is not installable on retail Secure Boot machines until Microsoft attestation/WHQL signed; HEVC requires an installed HEVC decoder MFT; the MF virtual camera needs Windows 11 22000+ and a one-time admin registration. Full lists live in `README.md`, `android/README.md` and the sinks' READMEs.
- **No CI pipeline (yet).** Verification is the author's commands plus a reviewer's checks. There is no checked-in Gradle wrapper either; `CONTRIBUTING.md` explains the drill.

---

## 2. Hard rules (do not break these)

> Each rule has a focused detail file in [`rules/`](rules/) (clean-room, wire compatibility, memory safety, privacy/local-first, brand, auto-commit); [`SECURITY.md`](../SECURITY.md) covers the security policy and private reporting. This section is the quick list.

1. **Clean-room only.** Code and assets come from the behavioral specs in `docs/` and public OS/API documentation. Never copy from decompiled binaries, leaked sources or the reference app's assets. Do not paste vendor captures, disassembly or extracted resources into code, tests, issues or fixtures.
2. **Keep the wire compatible.** Framing, message IDs, offsets, button semantics, ports and discovery records are a contract with Android v2.9.7 / desktop peers. Any wire change needs both specs updated, tests in `phone-as-webcam-proto`, and a compatibility story. Prefer tolerant decoding (ignore unknown/trailing bytes where the reference does) over tightening the wire.
3. **No panics on untrusted input.** Treat every length/count/string from the socket as hostile: checked arithmetic, explicit bounds, validation before indexing or slicing. `proto` is pure and zero-I/O for this reason.
4. **Bounded queues, never-block RX.** The TCP receive loop must keep draining or the phone's pacing/backpressure stalls audio and controls. The compressed video queue is byte-bounded (~7 MB); on true overflow drop and wait for the next IDR (or force a new `0x0b`), never block RX. Audio and decoded-frame queues are small and bounded.
5. **Unsafe stays fenced.** `proto`, `media`, `transport`, `host`, `ui` and `wire-probe` are `#![forbid(unsafe_code)]`. `sinks` and `winmedia` are crate-level `#![deny(unsafe_code)]` with narrowly scoped, documented `#[allow(unsafe_code)]` helpers (shared-memory mapping; COM/D3D11 Media Foundation). Do not widen those boundaries without reviewer sign-off.
6. **Privacy and secrets.** Never commit or attach passcodes, real device UIDs/names, LAN IPs, raw camera/audio dumps, `.pcap` or `.bin` captures. `tools/fixtures/raw/` and `tools/fixtures/personal/` are gitignored. Use dummy names/passcodes and test-card video/silent audio when probing.
7. **Local-first.** No accounts, telemetry, cloud relay or "phone home" calls in product code. No new dependency without a reason and a licence compatible with `MIT OR Apache-2.0`.
8. **Brand discipline.** Use `brand/` assets and `brand/guidelines.md`; never recolour the paw separately, stretch lockups, replace the owner-supplied paw with stock art, or use vendor names/marks as branding. Third-party wire identifiers (e.g. `_iriunwebcam._tcp.`) exist only for compatibility and are not marketing.
9. **Focused changes, honest reporting.** One concern per PR, Conventional Commits with scopes, docs updated with behavior. Say exactly what you ran and on which device/OS; never claim a hardware test you did not perform.
10. **Release changes start on `main`.** Anything intended to ship in a release — including workflow, packaging, versioning and release docs — must be committed and pushed on `main` first. If the working tree is on another branch (`feature`, `release` or `stable`), check out `main` before committing or pushing. Promote only through pull requests: `main → release` (release) and `release → stable` (stable); never push release changes directly to `release` or `stable`.
11. **Auto-commit at the end of every agent chat.** When an agent session finishes, stage and commit the session's work locally with Conventional Commits before ending the chat — do not leave dirty files or wait for a manual commit request. Never commit secrets, personal captures or build artefacts, and do not push unless the user asks. Detail: [`rules/auto-commit.md`](rules/auto-commit.md); procedure and diagram: [`workflows/finish-session.md`](workflows/finish-session.md).

---

## 3. Repository map

```text
phone-as-webcam/
├─ Cargo.toml                  Rust workspace, edition 2021, rust-version 1.90, lints (unsafe deny, pedantic)
├─ crates/
│  ├─ phone-as-webcam-proto/   Pure wire codecs, framing, FNV-1a, session state machine, button scaling (no I/O)
│  ├─ phone-as-webcam-transport/ UDP multicast, DNS-SD, ADB watcher, peer table, framed TCP
│  ├─ phone-as-webcam-media/   OpenH264 software H.264 fallback, Opus decode, PCM ring, resampler, drift control
│  ├─ phone-as-webcam-winmedia/ Windows Media Foundation hardware H.264/HEVC decode (D3D11 NV12), stub elsewhere
│  ├─ phone-as-webcam-sinks/   cpal audio output, triple-buffered NV12 named SHM, cross-session file-backed mirror
│  ├─ phone-as-webcam-host/    Session/CLI engine, queues, decode wiring, discovery CLI, UI snapshot + commands
│  └─ phone-as-webcam-ui/      nsh desktop GUI: controller, model, panels, preview renderer, widgets
├─ sinks/
│  ├─ win-vcam-mf/             C++20 Media Foundation virtual camera (MFCreateVirtualCamera, Windows 11 22000+)
│  ├─ win-vcam/                C++20 DirectShow capture filter (per-user HKCU, no admin)
│  └─ win-vmic/                WDM PortCls/WaveRT virtual audio capture driver + INF/scripts (compiled/test-signed; install/runtime unverified)
├─ android/                    Kotlin + C++20 JNI Android sender app (package dev.phoneaswebcam.sender)
├─ tools/
│  ├─ wire-probe/              Capture/probe CLI (block, session, handshake, media summaries)
│  ├─ fixtures/                Sanitized fixtures; raw/ and personal/ are gitignored
│  └─ ask-antigravity.ps1      External verifier helper, not part of the product
├─ docs/                       Protocol specs, implementation plans, feature requests
├─ brand/                      Outpaw identity kit: logo masters, icons, web, social, guidelines, generators (work/)
├─ .agents/
│  ├─ AGENTS.md                This onboarding guide (master map)
│  ├─ README.md                Index of the agent kit
│  ├─ rules/                   Hard rules in detail (clean-room, wire, memory safety, privacy, brand, auto-commit)
│  ├─ workflows/               Step-by-step change, verification and finish-session workflows
│  ├─ skills/                  Task-oriented SKILL.md files per area
│  └─ scripts/                 Verification scripts (verify.ps1, verify.sh)
├─ SECURITY.md                 Security policy, threat model and private vulnerability reporting
├─ CONTRIBUTING.md             Rules, setup, verification and PR process in full
└─ README.md                   User-facing overview, build commands, quick usage
```

### Key files inside the moving parts

| Area | Start here |
|---|---|
| Wire format / message types | `crates/phone-as-webcam-proto/src/{frame,message,device,formats,cameras,session,host,media,button,focus,challenge,telemetry}.rs` |
| Security policy / threat model | [`SECURITY.md`](../SECURITY.md), `.agents/rules/{memory-safety,privacy-local-first}.md` |
| Host session loop / state / sinks wiring | `crates/phone-as-webcam-host/src/session.rs` (largest file; RX/TX, queues, `UiSnapshot`), `args.rs` (CLI), `media.rs`, `decode.rs`, `ui.rs` |
| Desktop GUI | `crates/phone-as-webcam-ui/src/{controller,model,app,panels,renderer}.rs`; tests in `tests/model_tests.rs` |
| Audio sink / SHM | `crates/phone-as-webcam-sinks/src/{audio,audio_shm,shm}.rs` and its README; virtual mic driver scaffold in `sinks/win-vmic/` |
| Hardware decode | `crates/phone-as-webcam-winmedia/src/` (`mf/` COM/D3D11, `annexb.rs`, `stub.rs` for non-Windows) |
| Android sender | `android/app/src/main/java/dev/phoneaswebcam/sender/{Protocol,Discovery,Session,SenderService,VideoPipeline,AudioPipeline,OpusEncoder,MainActivity}.kt`; native code in `android/app/src/main/cpp/` |
| Virtual cameras | `sinks/win-vcam-mf/` and `sinks/win-vcam/` — read their READMEs and `VERIFICATION.md` before touching COM/FrameServer code |
| Brand | `brand/README.md`, `brand/guidelines.md`; generators in `brand/work/` (internal, safe to ignore for code work) |

---

## 4. How the system fits together

```text
PHONE (android/)                                      WINDOWS HOST (crates/)
┌─────────────────────────────┐                     ┌────────────────────────────────────────────┐
│ Camera2 → EGL (rotation,    │   TCP 4699          │ Session (host)                              │
│ mirror, cover-scale)        │ ◄──────────────────►│  RX: 0x01/0x0a/0x18 burst, 0x17 challenge,  │
│  → MediaCodec H.264/HEVC    │   0x08/0x07/0x10    │      0x08 → byte-bounded video queue        │
│  → 0x08 video (Annex B)     │   0x0b/0x09/0x10 …  │      0x07 → small audio queue                │
│ AudioRecord → libopus JNI   │                     │  TX: 0x11 → 0x0b, 0x09 acks, controls       │
│  → 0x07 Opus 48k mono       │                     │                                             │
│ TcpServer4697 (0x118 block) │                     │ Video: Media Foundation HW → OpenH264 SW    │
│ UDP 4698 multicast + DNS-SD │                     │        → NV12 decoded queue                 │
│ FGS camera|microphone       │                     │ Audio: audiopus → ring → resample → cpal    │
└─────────────────────────────┘                     │                                             │
                                                    │ NV12 SHM publisher (phone_as_webcam_nv12_v1)│
                                                    │   ├─ GUI preview (nsh/wgpu)                │
                                                    │   ├─ named mapping → legacy DirectShow cam  │
                                                    │   └─ file mirror → MF virtual camera        │
                                                    └────────────────────────────────────────────┘
```

**Discovery paths**

- **DNS-SD**: phone advertises `_iriunwebcam._tcp.` (instance = 32-hex UID, port 4699).
- **UDP multicast**: phone sends the `0x118` device block to `239.255.188.58:4698` and `[ff02::2:d644]:4698` every 2 s while no host is connected. Some APs drop multicast.
- **ADB (recommended over USB)**: host runs `adb devices`, forwards two local ports to phone `4697`/`4699`, reads the device block from 4697 and opens the session on 4699. The host removes only its own forwards and **never** runs `adb kill-server`.

**Frame flow and ownership**

- `phone-as-webcam-proto` owns byte-level encoding/decoding and button value conversions. It has no I/O and no `unsafe`.
- `phone-as-webcam-host` owns the session threads, bounded queues and sink wiring. `UiSnapshot`/`ControlCommand` in `host/src/ui.rs` are the only GUI bridge contract.
- The video decoder must tolerate mid-stream `0x0b`: stale frames from the old encoder can arrive after the host sends `0x0b`, timestamps restart near 0, and parameter sets can change. `session.rs`/`decode.rs`/`media.rs` already implement resync heuristics — preserve and test them.
- Audio must be resampled from 48 kHz mono to the output device rate with watermark-based drift control. Mono→stereo mapping belongs in the sink, not the decoder.
- The SHM contract (header magic `0x49524E46`, version 1, three NV12 slots, `state = (middle << 2) | reader_slot`, single-reader lock) is shared by the Rust publisher/reader and both C++ virtual cameras. Read `crates/phone-as-webcam-sinks/README.md` and the sink READMEs before changing it.

---

## 5. Protocol crib sheet

> This is a memory aid, **not** the byte-level source of truth. Layouts, flags and edge cases are specified in [`docs/ANDROID_PROTOCOL_SPEC.md`](../docs/ANDROID_PROTOCOL_SPEC.md) and [`docs/DESKTOP_PROTOCOL_SPEC.md`](../docs/DESKTOP_PROTOCOL_SPEC.md). Read the relevant section before editing a codec.

**Framing:** 4-byte little-endian header = `(type << 24) | total_len` (total includes header). Valid range `4..=0x4c4b40` (`5,000,000` bytes; `0x4c4b41` is rejected). No checksum, sequence, encryption or compression.

| Type | Direction | Meaning (short) |
|---|---|---|
| `0x01` | phone → host | Device block, 0x118 bytes: UID[16], category u16, constant u16, NUL-padded name[0x100] |
| `0x17` | phone → host | Passcode challenge `{reserved=0, u64 challenge}`; host replies `challenge ^ fnv1a64(passcode)` |
| `0x0a` | phone → host | Format list `{flags, count, {w,h,fps}×count}`; bit0 audio available, bit16 HEVC advertised (reference v2.9.7 may leave bit16 clear; clean-room sender sets it when a HEVC encoder exists) |
| `0x18` | phone → host | Camera list `{count, currentIdx, name[0x100]×count}`; also emitted on camera-list changes |
| `0x0b` | host → phone | Select format `{audio_enable, codec 1=H.264 / 2=HEVC, width, height, fps}`; **never send codec 0**; mid-stream re-select resets stream base |
| `0x11` | host → phone | Informational `{12, 17}`, send before the first `0x0b` |
| `0x0c` | host → phone | Optional log-only info; safe to omit |
| `0x1a` | host → phone | Optional status icon for multi-camera; single host can omit |
| `0x08` | phone → host | Video `{f32 pts_seconds, Annex B access unit}`; first keyframe is a standalone config-only `0x08` (SPS/PPS or VPS/SPS/PPS) |
| `0x07` | phone → host | Audio `{u32 0, Opus packet}`, 48 kHz mono, 20 ms (960 samples) |
| `0x09` | host → phone | Timing ack `{echo_ts, interval, render_duration}` — drives the phone's pacing/backpressure |
| `0x10` | both | Button `{button, value_bits}`; host commands and phone state echoes share the frame |
| `0x12` | host → phone | Focus point `{f32 x, f32 y, u32 af}`: `af=0` tap/lock, `af=1` unlock/continuous |
| `0x19` | host → phone | Focus distance `{flags, f32 distance}`: bit0 manual; `distance -1`/flags 0 = auto |
| `0x13`–`0x16` | phone → host | ISO, exposure time, exposure bias, white-balance ranges/state |
| `0x04` | host → phone | Legacy reply to `0x03`; resets stream clock on Android |

**Buttons (`0x10`)**

| Button | Meaning | Host → phone encoding (`Button::from_host_ui`) |
|---|---|---|
| 1 | AE/AWB lock | toggle (phone supports; host helper does not emit it) |
| 2 | Flash/torch | value forced to 0 (toggle) |
| 3 | Mirror/flip | value forced to 0 |
| 4 | Zoom 0..100 | raw i32 |
| 5 | Next camera | value forced to 0 |
| 6 | ISO | raw i32, `<0` = auto |
| 7 | Exposure time | float bits of seconds (`value < 0` → `-1.0f` auto; else `value / 10000.0f`) |
| 8 | Exposure bias (EV) | float bits of `value / 10000.0f`; negative EV valid |
| 9 | White balance (Kelvin) | raw i32, `<0` = auto |
| 10 | Microphone toggle | value forced to 0 on host commands; phone echoes 0/1 |
| 11 | Close app request | raw value `2` from host helper |
| 12 | Focus-enable indicator | phone → host only |
| 13 | Battery percent | phone → host only, 0..100 |
| 14 | Select camera index | raw i32 |

**Gotchas worth remembering**

- On reference Android v2.9.7, `0x0b` with `audio_enable=0` does **not** stop an already-running audio stream; button 10 is the real start/stop toggle. The clean-room sender additionally stops audio on `audio_enable=0` (documented improvement).
- Passcode gating: the host must answer `0x17` within Android's 10 s inactivity window (or reconnect and reply to a fresh challenge); the clean-room sender gates every state-changing message after auth, not only `0x0b`.
- `auth_pending`/passcode details, `0x10` button echo quirks, `0x09` ack timing and mid-stream `0x0b` races are explained in `IMPLEMENTATION_PLAN.md` §4–§5 and the specs. When in doubt, add a test in `proto` before touching the host.
- UID: Android UID bytes are `LE64(pref_id0) || LE64(pref_id1)`; DNS-SD instance is its 32-char uppercase hex. DNS-SD-resolved ports must not be overwritten by later UDP datagrams that hardcode 4699.

---

## 6. Build, run, and verify

### Rust workspace (from repo root, PowerShell or any shell)

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check        # or format only the files you touched
cargo run -p phone-as-webcam-host -- --help
cargo run -p phone-as-webcam-ui
```

`.agents/scripts/verify.ps1` (PowerShell) and `.agents/scripts/verify.sh` (bash) run the three Rust checks from the repo root and stop on the first failure; see [`scripts/README.md`](scripts/README.md).

Prerequisites: Rust ≥ 1.90, CMake (the vendored libopus build sets `CMAKE_POLICY_VERSION_MINIMUM=3.5` in `.cargo/config.toml`), NASM on `PATH` for OpenH264 SIMD (optional). Windows GUI/HEVC/virtual cameras target Windows 10/11; `winmedia` compiles to a stub on other platforms.

**Host CLI examples**

```powershell
# Direct TCP: native decode (HW with SW fallback), audio to output device, NV12 frames to SHM
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10 `
  --audio-output default --video-sink shm --shm-name phone_as_webcam_nv12_v1 --dump out\capture

# HEVC (requires a HEVC decoder MFT such as HEVC Video Extensions)
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10 --codec 2

# Count-only diagnostics: no audio device, no shared memory
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 5 --audio-output none --video-sink none

# List audio outputs; discover peers; connect via ADB-forwarded UID
cargo run -p phone-as-webcam-host -- audio-devices
cargo run -p phone-as-webcam-host -- discover --seconds 5
cargo run -p phone-as-webcam-host -- discover --connect-uid <32-hex-UID> --discover-seconds 5 --run-seconds 10 --audio-output default

# Synthetic cross-session SHM publisher (test the MF camera without a phone)
cargo run -p phone-as-webcam-sinks --example cross_shm_writer -- C:\ProgramData\phone-as-webcam\shm phone_as_webcam_nv12_v1 15 1280 720
```

### Android sender

Prereqs: Android SDK platform 35, build-tools 35/36, NDK `27.0.12077973`, CMake `3.22.1`, JDK 17, Gradle 8.14.9 (no wrapper is checked in). `android/README.md` lists the exact cached Gradle path and JDK/SDK locations used on the current dev machine.

```powershell
# Replace $gradle with your Gradle 8.14.9 (or the cached path from android/README.md)
& $gradle -p android :app:assembleDebug
# APK: android\app\build\outputs\apk\debug\app-debug.apk
```

- MIUI / Redmi Note 9 Pro blocks normal `adb install` with `INSTALL_FAILED_USER_RESTRICTED`; `android/README.md` has the root `pm install -r` workaround, permission grants and the reference-app force-stop command (`com.jacksoftw.webcam`).
- Emulators cannot validate Camera2/MediaCodec/EGL — use a real device. The verified baseline device is a Redmi Note 9 Pro (Android 12 / API 31); your PR notes should say what you actually tested on.
- Useful host path over USB: `adb forward tcp:14699 tcp:4699`, then `--connect 127.0.0.1:14699`.

### Windows virtual cameras

```powershell
# Windows 11 22H2+ (build 22000+): Media Foundation camera, needs one-time UAC approval
cd sinks\win-vcam-mf
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Clean
powershell -ExecutionPolicy Bypass -File .\register.ps1
.\build\bin\mf-vcam-selftest.exe

# Legacy DirectShow fallback (Win10/11, per-user HKCU, no admin)
cd sinks\win-vcam
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Clean
powershell -ExecutionPolicy Bypass -File .\register.ps1
```

- Requires VS 2022 Build Tools, Windows SDK and CMake.
- On Windows 11 22H2+ the MF camera also appears to DirectShow apps; don't keep both registered unless you are explicitly testing both, or consumers see two camera entries.
- Unregister with the matching `unregister.ps1`. The MF installer creates `C:\ProgramData\phone-as-webcam\shm` for the cross-session mirror; override for tests with `PHONE_AS_WEBCAM_CROSS_SHM_DIR`.

### wire-probe and fixtures

```powershell
cargo run -p wire-probe -- block --host 192.168.1.8 --out tools/fixtures/raw/block
cargo run -p wire-probe -- session --host 192.168.1.8 --out tools/fixtures/raw/session --seconds 8
```

Raw dumps under `tools/fixtures/raw/` are gitignored; never force-add personal captures. Add only sanitized fixtures you have the right to share.

---

## 7. Where to start by task

| You want to… | Read first | Touch | Verify with |
|---|---|---|---|
| Fix or extend a wire codec | `proto/src/*`, matching spec section, `proto` tests | `phone-as-webcam-proto` (+ spec if behavior clarifies) | `cargo test -p phone-as-webcam-proto`, round-trip + malformed-input tests |
| Change host session / negotiation / queues | `host/src/session.rs`, `ui.rs`, `IMPLEMENTATION_PLAN.md` §4–5 | `phone-as-webcam-host` (+ `ui` snapshot fields) | workspace tests; real session or synthetic SHM run; count-only CLI |
| Add a CLI flag | `host/src/args.rs` (`HELP`, parser), README quick usage | `args.rs`, tests in the same file, README | `cargo test -p phone-as-webcam-host`, `--help`, example invocation |
| Change the desktop GUI | `ui/src/{controller,model,app,panels}.rs`, `ui/README.md` | `controller.rs` signals from `UiSnapshot`, `model.rs` formatting, `widgets.rs` styling | `ui` model tests + `cargo run -p phone-as-webcam-ui` on a real session |
| Decoder / resync / audio pipeline | `host/src/{session,decode,media}.rs`, `media/src/`, `winmedia/src/`, plan §5.4 | host/media/winmedia | unit tests, real H.264/HEVC + Opus run, HEVC decode only if MFT installed |
| Android camera / controls / telemetry | `android/README.md`, `ANDROID_PROTOCOL_SPEC.md`, `VideoPipeline.kt`, `SenderService.kt`, `Protocol.kt` | Android Kotlin (cross-check `proto` behavior for parity) | `:app:assembleDebug`, install on device, H.264 + HEVC, controls echo, passcode, reconnect |
| Audio sink / SHM / virtual camera data path | `crates/phone-as-webcam-sinks/README.md`, sink READMEs | `sinks/src/{audio,shm}.rs` or respective `sinks/win-vcam*` | sinks tests, `shm_reader`/`cross_shm_writer`, `mf-vcam-selftest.exe`, target app |
| Implement a proposed feature | `docs/FEATURE_REQUESTS.md` (FR-001/002/003) | depends on FR; FR-001 is host/UI only, FR-003 Android, FR-002 audio routing + GUI | acceptance criteria in that FR |
| Brand asset or doc change | `brand/README.md`, `brand/guidelines.md`, `CONTRIBUTING.md` | `brand/`, `docs/`, READMEs | link check; `svg_audit.py` / generator scripts under `brand/work/` |
| Docs-only fix | `.agents/AGENTS.md`, `CONTRIBUTING.md`, `docs/`, `SECURITY.md` | Markdown only | links resolve, commands match reality |

### Recipe: adding a new parsed control / host state value

1. Add/extend the codec or helper in `phone-as-webcam-proto` with tests (bounds, negative values, round-trip).
2. Handle the message in `host/src/session.rs`; add a dedicated field to `UiSnapshot` instead of overloading `last_button` (FR-001 is exactly this for battery).
3. Map/format it in `ui/src/model.rs` + `controller.rs` and render it in `app.rs`/`panels.rs`; add model tests.
4. Update the relevant spec paragraph if semantics were not already documented, and README/UI text if user-visible.

### Recipe: Android sender change

1. Check `docs/ANDROID_PROTOCOL_SPEC.md` and whether the desktop host already tolerates the behavior; mirror anything the clean-room sender should do better (e.g. auth gating, audio stop on `audio_enable=0`).
2. Edit the Kotlin file(s); keep native JNI changes minimal and inside `android/app/src/main/cpp/`.
3. Build, install, and run a real session. Record codec, resolution, frames decoded/errors, audio packets, and which device/Android version you used in `android/README.md` if it is a verified behavior change.

---

## 8. Known traps and current limitations

- **UDP multicast is not reliable on every AP.** DNS-SD and ADB USB forwarding are the dependable discovery paths; don't assume multicast delivery in tests.
- **Orientation today** follows Android's display rotation (see `VideoPipeline.displayRotationDegrees()`/`updateUvMatrix()`). With auto-rotate off and the screen off, rotation can go stale; portrait is upright and center-cropped to fill the landscape-coded frame. FR-003 covers sensor-based detection; recent commits fixed the GL rotation/cover geometry and recorded on-device verification in `android/README.md` and commit history.
- **Battery % is already sent** by the Android sender (`0x10` button 13 every second) but the host only keeps it as transient `last_button`. FR-001 covers a real readout.
- **Virtual microphone relies on a third-party signed cable.** Option A routes through `cpal` to an existing Windows-signed virtual audio cable and works with Secure Boot on; the experimental driver in `sinks/win-vmic/` compiles, passes `inf2cat`, and is test-signed but has not been installed/loaded/hardware-verified and needs Microsoft attestation/WHQL signing to load on retail Secure Boot machines. The host mirrors decoded PCM to `C:\ProgramData\phone-as-webcam\audio` only when that directory exists (`AudioShmPublisher`). Do not claim "microphone works in Zoom" without an installed cable and real-app verification.
- **HEVC is not the default.** H.264 is the default (reference v2.9.7 advertises no HEVC flag; clean-room sender advertises it only when a HEVC encoder exists). HEVC decode needs a registered decoder MFT; without one the host reports/falls back; don't test HEVC as if it were guaranteed.
- **MF virtual camera** requires Windows 11 build 22000+ and a one-time elevated registration (Program Files DLL + HKLM COM class + `C:\ProgramData\phone-as-webcam\shm`). The legacy DirectShow filter is per-user/HKCU and admin-free but needs a consumer that enumerates DirectShow sources. Cross-session mirroring only activates when the IPC directory exists.
- **Reference app conflicts** on TCP 4697/4699 with the clean-room sender. Force-stop/uninstall it, or stop one of them, before testing discovery/connection.
- **MIUI screen-off behaviour** may need battery-optimisation exemption for the sender; partial wake lock + foreground service are already used. If a device still throttles while the screen is off, record that device/OEM behavior instead of assuming it is a code bug.
- **Passcode is plaintext-compatible, not encrypted.** The FNV-1a hash is recoverable from one challenge/reply; prefer USB/trusted LAN. Don't redesign the wire format unofficially.
- **No in-app Android preview, no USB-only host without ADB forwarding, single-host streaming.** These are documented v1 limits, not mysteries to debug.
- **No Gradle wrapper, no CI.** Build Android with Gradle 8.14.9; verification evidence belongs in the PR.
- **Brand `brand/work/`** is internal exploration/generator material with local-path assumptions (Python + fontTools/potracer + headless Chrome). Deliverable assets are the files outside `work/`; don't rename masters without updating `brand/README.md`, guidelines and the generator script that emits them.

---

## 9. Docs index (reading order)

1. [`README.md`](../README.md) — what it does, layout, build/test, quick usage, brand summary, contributing.
2. **This file** — mental model, invariants, traps, task routing.
3. [`CONTRIBUTING.md`](../CONTRIBUTING.md) — rules, setup, verification, commits/PRs, reporting, licensing.
4. [`SECURITY.md`](../SECURITY.md) — supported versions, threat model, private vulnerability reporting, safe harbor.
5. [`.agents/`](README.md) — the agent kit index; [`rules/`](rules/), [`workflows/`](workflows/), [`skills/`](skills/), [`scripts/`](scripts/).
6. [`docs/FEATURE_REQUESTS.md`](../docs/FEATURE_REQUESTS.md) — what's proposed next and the FR template.
7. [`docs/WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md`](../docs/WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md) — Windows virtual microphone research: signed cable vs. native kernel driver, signing/certification policy, findings and recommendation.
8. [`docs/ANDROID_PROTOCOL_SPEC.md`](../docs/ANDROID_PROTOCOL_SPEC.md) and [`docs/DESKTOP_PROTOCOL_SPEC.md`](../docs/DESKTOP_PROTOCOL_SPEC.md) — wire/behavior truth (large; jump to the message/phase you need).
9. [`docs/IMPLEMENTATION_PLAN.md`](../docs/IMPLEMENTATION_PLAN.md) and [`docs/ANDROID_IMPLEMENTATION_PLAN.md`](../docs/ANDROID_IMPLEMENTATION_PLAN.md) — design rationale, phase history, thread/queue rules, safety list, open items.
10. Component READMEs: [`android/README.md`](../android/README.md), [`crates/phone-as-webcam-sinks/README.md`](../crates/phone-as-webcam-sinks/README.md), [`crates/phone-as-webcam-ui/README.md`](../crates/phone-as-webcam-ui/README.md), [`sinks/win-vcam-mf/README.md`](../sinks/win-vcam-mf/README.md), [`sinks/win-vcam/README.md`](../sinks/win-vcam/README.md).
11. Brand: [`brand/README.md`](../brand/README.md), [`brand/guidelines.md`](../brand/guidelines.md), [`brand/board/phone-as-webcam-guidelines.pdf`](../brand/board/phone-as-webcam-guidelines.pdf).

---

## 10. Definition of done (for a contributor or an agent)

- [ ] The change matches the relevant spec/FR; docs (README/spec/plan/component README) are updated for any behavior, CLI, UI or limitation change.
- [ ] New behavior has tests where the logic is pure; hardware-dependent changes include a manual verification recipe and what you observed.
- [ ] `cargo fmt` on touched code; `cargo test --workspace`; `cargo clippy --workspace --all-targets -- -D warnings` pass (or the PR explains precisely what could not run and why).
- [ ] Android changes: `:app:assembleDebug` succeeds and a real-device run is described (device, Android version, codec/resolution, result).
- [ ] Virtual camera changes: build + registration/selftest or target-app check described; first-time UAC/admin steps called out.
- [ ] Diff is focused; no unrelated formatting, no committed build artefacts/dumps/secrets, no widened `unsafe` or protocol drift.
- [ ] PR description says what changed, why, how it was tested, known gaps/risks, and references the issue/FR ID.
- [ ] Release changes (workflow, packaging, versioning, release docs) were committed and pushed on `main` first, not directly on `release`/`stable`.
- [ ] Commit messages use Conventional Commits with scopes (`feat(android):`, `fix(host):`, `docs(agent):`, etc.).
- [ ] Agent chat sessions: session work is committed automatically before the chat ends (see [`workflows/finish-session.md`](workflows/finish-session.md)); the working tree is clean and the commit hash(es) are reported.
- [ ] For brand work: assets match `brand/guidelines.md`, masters remain outlined/filter-free, and the kit's generator scripts/docs stay in sync.

If you are unsure where something lives or whether a change is wire-safe, stop and ask in an issue/draft PR before making a large edit. The project would rather review a small, well-tested patch than untangle a surprise.
