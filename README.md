# phone-as-webcam — clean-room webcam receiver

![phone-as-webcam — Nothing in between.](brand/applications/readme-banner.png)

Clean-room implementation compatible with the Android v2.9.7 webcam sender wire
protocol documented in `docs/ANDROID_PROTOCOL_SPEC.md` and the desktop host
protocol documented in `docs/DESKTOP_PROTOCOL_SPEC.md`.

phone-as-webcam is an independent clean-room project, not affiliated with or
endorsed by the vendor of the reference app; third-party names/identifiers are
used only to describe compatibility/interoperability.

The clean-room behavioral specifications live in `docs/`:

- `docs/DESKTOP_PROTOCOL_SPEC.md` — desktop host protocol and behavior
- `docs/ANDROID_PROTOCOL_SPEC.md` — Android v2.9.7 sender behavior (incl. Phase 0 real-device observations)
- `docs/IMPLEMENTATION_PLAN.md` — phased implementation plan (desktop)
- `docs/ANDROID_IMPLEMENTATION_PLAN.md` — phased plan/status for the clean-room Android sender
- `docs/FEATURE_REQUESTS.md` - feature requests and implementation status: battery percentage, microphone routing, orientation detection
- `docs/WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md` - research on Windows virtual microphone options: signed virtual cable vs. native kernel driver, signing/certification policy, findings and recommendation

Implementation code in this repository is derived from those behavioral
documents only. Do not copy code or data from decompiled binaries or the
original application.

**Contributing:** new to the codebase — or an AI coding agent? Start with [`.agents/AGENTS.md`](.agents/AGENTS.md) for the architecture map, protocol crib sheet, commands, invariants and known traps; then read the [contributing guidelines](#contributing-guidelines) and [`CONTRIBUTING.md`](CONTRIBUTING.md) before opening a PR.

## Layout

- `crates/proto` - pure, zero-I/O wire codecs, framing, FNV-1a, state machine (zero deps)
- `crates/media` - OpenH264 H.264 software fallback → NV12 + `audiopus`/libopus 48 kHz mono PCM decoders; PCM ring queue, 48 kHz → device-rate resampler, watermark/clock-drift control
- `crates/winmedia` - Windows Media Foundation hardware-accelerated H.264/HEVC decoder backend (D3D11 NV12 output, automatic software fallback; HEVC needs a registered HEVC decoder MFT such as HEVC Video Extensions)
- `crates/macmedia` - macOS VideoToolbox hardware-accelerated H.264/HEVC decoder backend (NV12 output, OpenH264 software fallback for H.264; H.264 handshake fallback when HEVC is unavailable); compiles as a stub on other hosts
- `macos/` - clean-room macOS host bundle: native AppKit app (`phone-as-webcam.app`), CoreMediaIO camera system extension (`P.A.W. Camera`) + `paw-camera-feed` helper, CoreAudio HAL plug-in (`PhoneAsWebcamMic.driver`), build/install scripts and documentation (see [`macos/README.md`](macos/README.md))
- `crates/sinks` - OS-facing output sinks: `cpal` audio playback (mono→device channels) with virtual-cable/microphone-target classification and live peak level, cross-session PCM ring publisher (`AudioShmPublisher`) for the experimental virtual-microphone driver, triple-buffered NV12 named shared-memory publisher/reader (`shared_memory`), and a cross-session file-backed SHM mirror (`CrossSessionShmPublisher`/`CrossSessionShmReader`) for the Media Foundation virtual camera plus a synthetic `cross_shm_writer` example
- `crates/transport` - UDP multicast / DNS-SD / ADB discovery + peer table + framed TCP transport
- `crates/host` - direct-TCP session host, discovery CLI, bounded video/audio queues, decoded-frame queue to SHM sink, audio output wiring, mid-stream format/epoch resync, `0x09` timing feedback, raw dumps, native decoders, embeddable UI bridge
- `crates/ui` - desktop GUI built with **nsh 0.10** (connection/format/audio selection with microphone-route guidance, live NV12 GPU preview, persistent phone battery readout, honest mic status + level bar, passcode modal, camera/format/zoom/focus/mirror/flash controls, stats/activity log)
- `sinks/win-vcam-mf` — Windows 11 **Media Foundation virtual camera** (`MFCreateVirtualCamera` software camera source, shown as `phone-as-webcam (Windows Virtual Camera)`) consuming the host's cross-session file-backed NV12 mirror; visible to MF/WinRT apps (Windows Camera, Chromium/Chrome/Discord/Teams) and DirectShow apps via the FrameServer proxy. One-time elevated setup (Program Files DLL + HKLM COM class + `C:\ProgramData\phone-as-webcam\shm` IPC dir) plus a per-user camera registration; see its README
- `sinks/win-vcam` - legacy Windows **DirectShow** virtual camera `phone-as-webcam Virtual Camera` consuming the per-user NV12 SHM mapping (per-user HKCU registration, no admin/driver required; Windows 10/older fallback)
- `sinks/win-vmic` - experimental FR-002 Option B clean-room Windows virtual audio capture driver (`phone-as-webcam Microphone`) reading the host's cross-session PCM ring: compiled with the NuGet WDK, INF passes `inf2cat`, and a test-signed package is built; **not installed or hardware-verified** and **not needed** for the primary virtual-cable microphone path. Loading on retail Windows with Secure Boot on requires Microsoft attestation/WHQL signing (EV certificate + Partner Center). See its README/VERIFICATION
- `android/` — clean-room **Android sender** app (`phone-as-webcam`, application ID `id.web.studyworkchillsleep.phoneaswebcam`): DNS-SD/UDP/ADB discovery, TCP 4697/4699 session with `0x17` passcode gating, Camera2 + EGL + `MediaCodec` H.264/HEVC, 48 kHz Opus via `AudioRecord` + libopus JNI, controls/telemetry, foreground service + native UI. See `android/README.md` and `docs/ANDROID_IMPLEMENTATION_PLAN.md`.
- `tools/wire-probe` — Phase 0 capture/probe CLI
- `tools/ask-antigravity.ps1` — Antigravity Gemini Helium xhigh verifier helper

Core safe crates (`phone-as-webcam-proto`, `phone-as-webcam-media`, `phone-as-webcam-transport`, `phone-as-webcam-host`, `phone-as-webcam-ui`, `wire-probe`)
are `#![forbid(unsafe_code)]`. `phone-as-webcam-sinks`, `phone-as-webcam-winmedia` and
`phone-as-webcam-macmedia` keep `#![deny(unsafe_code)]` at crate level with scoped audited
`#[allow(unsafe_code)]` helpers (shared-memory mapping in `sinks/src/shm.rs`; macOS audio
ring mapping in `sinks/src/mac_audio.rs`; COM/D3D11 Media Foundation in `winmedia/src/mf/`;
VideoToolbox/CoreMedia FFI in `macmedia/src/vt.rs`).
The C++ virtual cameras in `sinks/win-vcam` (DirectShow filter) and `sinks/win-vcam-mf`
(Media Foundation FrameServer custom media source) have their own scoped COM/DirectShow/
Media Foundation interface code.

## Build and test

Prerequisites: Rust >= 1.90, CMake (the vendored libopus build needs
`CMAKE_POLICY_VERSION_MINIMUM=3.5`, already set in `.cargo/config.toml`).
OpenH264 builds bundled C++ source; install NASM on `PATH` for SIMD speedups.
Windows GUI/HEVC/virtual-camera pieces target Windows 10/11 (Media Foundation, DirectShow,
nsh Windows backend); the virtual cameras need VS 2022 Build Tools + Windows SDK + CMake.
macOS host pieces (VideoToolbox decode, native AppKit app, CoreMediaIO camera extension and
CoreAudio HAL microphone plug-in) build on macOS 12.3+ with Xcode Command Line Tools; see
[`macos/README.md`](macos/README.md) for the build/install/signing path and IPC contracts.
macOS users can install the release with the free `curl` installer or Homebrew:
`brew tap swcs-lab/phone-as-webcam https://github.com/swcs-lab/phone-as-webcam.git`
then `brew install --cask phone-as-webcam` (Cask at [`Casks/phone-as-webcam.rb`](Casks/phone-as-webcam.rb)).
The Media Foundation virtual camera (`sinks/win-vcam-mf`) requires Windows 11 build 22000+
(`MFCreateVirtualCamera`) and a one-time administrator approval for registration; the
legacy DirectShow filter (`sinks/win-vcam`) stays per-user with no admin rights.

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p phone-as-webcam-host -- --help
cargo run -p phone-as-webcam-ui
```

The `phone-as-webcam-host` package builds the `phone-as-webcam` binary; the
`cargo run -p phone-as-webcam-host -- ...` invocations below are equivalent to
running `phone-as-webcam ...` (or `target\debug\phone-as-webcam ...`) directly.

## Quick usage

```powershell
# Desktop GUI (nsh 0.10): endpoint/passcode/codec/audio selection, live preview, controls
cargo run -p phone-as-webcam-ui

# List available audio output devices (name/default format; virtual-cable
# outputs are tagged [microphone] with their matching capture endpoint)
cargo run -p phone-as-webcam-host -- audio-devices

# Diagnose the Windows virtual-camera stack (Flutter-style checks: OS build,
# installed DLLs, COM registration, IPC dir, per-user MF camera visibility,
# legacy DirectShow state). --fix re-registers the per-user MF camera.
cargo run -p phone-as-webcam-host -- doctor
cargo run -p phone-as-webcam-host -- doctor --fix
cargo run -p phone-as-webcam-host -- doctor --json

# Direct TCP: native H.264/Opus decode (Media Foundation hardware with software fallback),
# play audio to an output device and publish NV12 frames to triple-buffered shared memory
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10 --audio-output default --video-sink shm --shm-name phone_as_webcam_nv12_v1 --dump out\capture

# Native HEVC capture + decode (requires HEVC decoder MFT, e.g. HEVC Video Extensions)
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10 --codec 2
# Choose acceleration preference: auto (default), hardware, or software
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10 --video-decoder hardware

# Count-only diagnostics (no audio device / shared memory)
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 5 --audio-output none --video-sink none

# Read frames from the SHM publisher from another process (single reader at a time)
cargo run -p phone-as-webcam-sinks --example shm_reader -- phone_as_webcam_nv12_v1 5

# Recommended on Windows 11 22H2+ (build 22000+): build + register the Media Foundation
# virtual camera. register.ps1 prompts for UAC once to install the DLL under Program Files,
# register the HKLM COM class, and create the C:\ProgramData\phone-as-webcam\shm IPC dir
# (the host automatically mirrors decoded frames there); it then registers the per-user
# virtual camera, shown in apps as "phone-as-webcam (Windows Virtual Camera)".
# The GUI Settings drawer also has Camera doctor (Run doctor / Repair camera).
cd sinks\win-vcam-mf
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Clean
powershell -ExecutionPolicy Bypass -File .\register.ps1
.\build\bin\mf-vcam-selftest.exe
cd ..\..

# If Discord/apps show no phone-as-webcam camera, run the doctor; --fix is an
# unelevated per-user camera re-registration (no UAC required).
cargo run -p phone-as-webcam-host -- doctor
cargo run -p phone-as-webcam-host -- doctor --fix

# Legacy/fallback Windows 10+ per-user DirectShow virtual camera ("phone-as-webcam Virtual
# Camera", HKCU + HKCU video-input category, no admin). On Windows 11 22H2+ the MF camera
# also appears to DirectShow apps, so keep only one registered to avoid duplicate entries.
cd sinks\win-vcam
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Clean
powershell -ExecutionPolicy Bypass -File .\register.ps1
cd ..\..

# Synthetic cross-session SHM publisher (for testing the MF camera without a phone)
cargo run -p phone-as-webcam-sinks --example cross_shm_writer -- C:\ProgramData\phone-as-webcam\shm phone_as_webcam_nv12_v1 15 1280 720

# GUI: pair a clean-room Android phone by QR — open "Pair phone (QR)", scan the
# QR with the app's "Scan QR to pair" button; the host fills the endpoint and connects.
cargo run -p phone-as-webcam-ui

# Route phone audio into a virtual audio cable so meeting apps can use it as a
# microphone (install VB-Cable/VoiceMeeter first; see "Use the phone as a microphone")
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 30 --audio-output "CABLE Input"

# Discover on Wi-Fi/DNS-SD/ADB, then connect by UID (prefers USB ADB forward)
cargo run -p phone-as-webcam-host -- discover --seconds 5
cargo run -p phone-as-webcam-host -- discover --connect-uid <32-hex-UID> --discover-seconds 5 --run-seconds 10 --audio-output default
```

### Pair by QR (clean-room sender + desktop GUI)

1. Open the desktop GUI and press **Pair phone (QR)** in the Connection panel. A modal shows a
   single-use QR code with a 120 s countdown plus **Regenerate** and **Cancel**; closing the modal
   invalidates the offer.
2. In the clean-room Android sender, press **Scan QR to pair**, allow the camera permission if
   asked, and point the phone at the desktop QR. The phone starts its normal 4699 sender service
   if needed, sends a one-time pairing token to the desktop's ephemeral local pairing listener,
   and the desktop automatically fills the phone's endpoint and connects with the current codec,
   audio output and passcode field.
3. A configured phone passcode is **not** included in the QR (the normal `0x17` gate still
   applies); type it in the Passcode field before scanning. QR pairing needs both devices on the
   same trusted LAN and replaces manual IP/port entry; reference v2.9.7 phones/desktop peers keep
   using DNS-SD/UDP/ADB/direct `--connect`. The pairing token/QR is never logged.
4. The Android sender also has a persistent **Device name** field sent in the normal `0x01`
   device block (shown by the desktop as the peer name).

QR pairing is an additive clean-room protocol (`paw-pair:1` / `PAWPAIR/1`, separate from TCP 4699
framing) documented in both protocol specs. This slice pairs and connects the single UI session;
the full FR-005 device list, simultaneous multi-device sessions and per-device virtual endpoints
remain open.

### Use the phone as a microphone

This is the primary microphone path and works with **Secure Boot left on** — no new kernel driver
or Microsoft driver signing is needed. The host routes decoded phone audio to an existing
Windows-signed virtual audio cable's **render** endpoint, and your meeting/recording app selects
that cable's **capture** endpoint as its microphone. The host itself never downloads or installs a
driver. The optional Windows setup (`packaging/windows/`) can bundle the official, unmodified
**VB-CABLE** package with explicit user consent, attribution and donation notice, then rename its
standard endpoints to `phone as webcam playback` (playback) and `phone as webcam microphone`
(recording, selected in meeting apps). Existing `CABLE Input` / `CABLE Output` names remain fully
supported. (The experimental clean-room native driver in [`sinks/win-vmic`](sinks/win-vmic/README.md)
is not needed for this path: it compiles and test-signs locally, but is not installed or
hardware-verified and would need Microsoft attestation/WHQL signing to load on retail Windows with
Secure Boot on.)

1. Install a Windows-signed virtual audio cable: use the P.A.W. Windows setup's optional VB-CABLE
   component, or install **VB-Cable**, **VoiceMeeter**, or **Virtual Audio Cable** yourself. Their
   signed drivers work with Secure Boot enabled; nothing is installed silently.
2. Run `cargo run -p phone-as-webcam-host -- audio-devices` and look for a line tagged
   `[microphone]`, such as `phone as webcam playback (...) [microphone]` or
   `CABLE Input (VB-Audio Virtual Cable) [microphone]`, with the suggested
   `meeting-app microphone: phone as webcam microphone` (or `CABLE Output (...)`) underneath.
3. Select that device. In the GUI, the **Audio & microphone** panel detects a cable and offers a
   one-click **Use as microphone** button; the **Audio output** dropdown lists microphone routes
   first, refreshes when opened, and remembers the choice between sessions using stable endpoint
   IDs (so a rename keeps the saved route). For the CLI pass a unique substring, for example
   `--audio-output "phone as webcam playback"` or `--audio-output "CABLE Input"`. At session start
   the host logs the route and the capture endpoint to pick in the meeting app. If the saved device
   disappears the GUI shows **Not routed** instead of falling back to speakers. If automatic
   detection misses a renamed/custom cable, select its playback device and use **Pair capture
   manually** in the Audio & microphone panel.
4. In Zoom, Teams, Discord, Google Meet, OBS or Audacity, choose the cable's **capture**
   endpoint (for example `phone as webcam microphone` or `CABLE Output (VB-Audio Virtual Cable)`)
   as the microphone. If the playback route is also your Windows default playback device, the GUI
   warns you; set speakers/headphones as the default so other apps do not play into your mic.
5. Connect the phone, turn **Phone microphone** on, and check the status line (`Mic live →
   <route>`) and the **Test level** bar while speaking. `Mic muted`, `Microphone unavailable`
   (with the reason) and `Not routed` are shown instead of a misleading ON state.

No cable installed? Speakers/headphones still work unchanged; the GUI shows a setup checklist
(supported signed cable options, Secure Boot can stay on, the render/capture endpoints to pick)
and a **Rescan** button without pretending the phone is a system microphone. Audio route changes
require reconnecting (the selector is locked while streaming). See
[`packaging/windows/README.md`](packaging/windows/README.md) for the installer, VB-Audio licensing
gate, rename helper backup/restore behavior and limitations.

### Tray, background mode and global hotkeys

The desktop GUI keeps a P.A.W. tray icon whose tooltip and menu follow live state: status line
(phase, phone name/endpoint, active format and error), **Show/Hide window**, **Start/Stop
streaming**, **Mute/Unmute microphone**, a **Devices** submenu of saved phones when idle, and
**Quit**. Primary-clicking the tray icon toggles the window. Actions take the same controller path
as the window controls, so state stays in sync.

- **Settings drawer** (header **Settings** button): holds the close-button preference and global hotkey
  bindings, with a backdrop/Close button; Esc cancels an active hotkey capture.
- **Close button preference**: *Hide to tray* (default) keeps the session, audio and
  virtual-camera/SHM path running while hiding the window (preview redraws pause); *Quit
  application* exits cleanly, stopping the session and releasing hotkeys/tray. Explicit **Quit**
  from the tray always exits.
- **Global hotkeys** (Settings drawer): defaults **Ctrl+Alt+W** show/hide window, **Ctrl+Alt+S**
  toggle streaming (connect using the current remembered connection when idle, stop when active),
  **Ctrl+Alt+M** mute/unmute microphone. Press **Capture** to record a new shortcut (hotkeys are
  unregistered while capturing, so the keys do not trigger their own action; Esc cancels) or
  **Clear** to disable one. Global hotkeys require Ctrl, Alt, Win or F1–F24. Registration failures
  (in use by another app / reserved by Windows) are shown in the drawer and log; conflicting
  bindings between actions are rejected. Hotkeys unregister on change and quit. Elevated apps/UAC
  may still capture keys before the hotkey.
- **Single instance**: launching the app again forwards to the running instance and shows/focuses
  its window. Preferences and bindings persist per user in
  `%APPDATA%\phone-as-webcam\shell-settings.txt`; invalid/corrupt values fall back to defaults.
- **Passcode prompts** bring a hidden window forward so the dialog is not lost. Hotkeys/tray
  actions share the same connecting/stopping guards and do not double-dispatch.
Phase 0 capture probe:

```powershell
cargo run -p wire-probe -- block --host 192.168.1.8 --out tools/fixtures/raw/block
cargo run -p wire-probe -- session --host 192.168.1.8 --out tools/fixtures/raw/session --seconds 8
```

See crate READMEs, `sinks/win-vcam-mf/README.md`, and `sinks/win-vcam/README.md` for details.
Implemented: native H.264/HEVC decoding with Media Foundation hardware acceleration + software
fallback, mid-stream resolution/parameter-set/timestamp epoch resync, 48 kHz/device-rate audio
playback with drift control, triple-buffered NV12 SHM publisher + cross-session mirror, the
Windows 11 Media Foundation virtual camera (`phone-as-webcam (Windows Virtual Camera)`), the
legacy DirectShow virtual camera (`phone-as-webcam Virtual Camera`), and the nsh desktop GUI.
Microphone routing into meeting apps is built around virtual-cable detection and guidance
(FR-002 Option A, the primary path — Secure Boot stays on): the host identifies virtual audio
cable render endpoints, labels them as microphone routes with their paired capture endpoint,
offers one-click routing when a cable is detected, guides setup when none is installed, persists
the chosen route, shows honest mic status with a live level bar, and degrades to `Not routed` on
output errors. A Windows-signed third-party virtual audio cable (e.g. VB-Cable) is still required
for a working input endpoint today; the experimental native virtual audio device (FR-002 Option B)
in `sinks/win-vmic` compiles, passes `inf2cat` and is test-signed, but has not been installed or
hardware-verified and would need Microsoft attestation/WHQL signing to run with Secure Boot on.
The built-in audio output also plays to any `cpal` output device (selectable in the GUI or
`--audio-output`).
The desktop host shows the phone battery percentage persistently while connected (`0x10`
button 13, low/critical labels and a stale indicator after 5 s) without any sender change, and
Android orientation detection follows device gravity sensors even when auto-rotate is off or
the screen is off, with display rotation as fallback. The desktop GUI also supports a live tray
menu/tooltip, hide-to-tray background mode, configurable global hotkeys with key capture,
single-instance launch and the cascading Resolution/FPS format dropdowns (FR-004, FR-008).

## Brand

The project's visual identity is **P.A.W.** — a viewfinder with its fourth corner set free as a cat paw (P.A.W. = **P**hone **A**s **W**ebcam). Tagline: *Nothing in between.* The Windows GUI and Android sender both wear the identity: branded headers, Signal/Ink/Paper palettes, Space Grotesk + JetBrains Mono type, P.A.W. launcher/app/tray icons and a paw notification icon.

- Applied in the apps: [`brand/applications/windows-ui.png`](brand/applications/windows-ui.png) · [`brand/applications/android-ui.png`](brand/applications/android-ui.png)

- [`brand/README.md`](brand/README.md) — kit index and quick-start table
- [`brand/guidelines.md`](brand/guidelines.md) — rules in two minutes; designed PDF at [`brand/board/phone-as-webcam-guidelines.pdf`](brand/board/phone-as-webcam-guidelines.pdf)
- [`brand/logo/`](brand/logo/), [`brand/icon/`](brand/icon/), [`brand/web/`](brand/web/), [`brand/social/`](brand/social/), [`brand/applications/`](brand/applications/), [`brand/system/`](brand/system/)
- Brand colours: Signal `#FF4F1F` · Ink `#111111` · Paper `#F7F7F4` ([`brand/colors.json`](brand/colors.json), [`brand/colors.css`](brand/colors.css))
- Type: Space Grotesk + JetBrains Mono (SIL OFL 1.1, files in [`brand/fonts/`](brand/fonts/))

## Contributing guidelines

Contributions are welcome. **First time here? Read [`.agents/AGENTS.md`](.agents/AGENTS.md)** — it is the onboarding map (what the system does, where everything lives, protocol crib sheet, commands, traps and definition of done) written for new contributors and coding agents. Then read the full process guide in [`CONTRIBUTING.md`](CONTRIBUTING.md) before opening a PR. The essentials:

- **Start from the map.** [`.agents/AGENTS.md`](.agents/AGENTS.md) gets you oriented; a root [`AGENTS.md`](AGENTS.md) points coding agents there automatically. The `.agents/` kit adds focused [`rules/`](.agents/rules/), [`workflows/`](.agents/workflows/) and [`skills/`](.agents/skills/).
- **Clean-room only.** Derive code and assets from the behavioral specs in `docs/` and public platform APIs — never from decompiled binaries, leaked sources or reference-app assets. Do not paste vendor captures or disassembly into issues, tests or fixtures.
- **Keep the wire compatible.** Protocol work must reference and update `docs/ANDROID_PROTOCOL_SPEC.md` / `docs/DESKTOP_PROTOCOL_SPEC.md`, add tests in `phone-as-webcam-proto`, and explain compatibility with Android v2.9.7 / desktop peers. Don't invent messages or repurpose fields without a spec change.
- **Verify before review.** Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`; build the Android sender with Gradle 8.14.9; run `mf-vcam-selftest.exe` or target-app checks when touching virtual cameras. State exactly what you tested and on which device/OS.
- **Respect the unsafe boundary.** Core crates stay `#![forbid(unsafe_code)]`; `sinks` and `winmedia` allow scoped, audited `unsafe` helpers only as documented in the guide.
- **Keep changes focused.** One concern per PR, match the surrounding style, update READMEs/specs with behavior changes, and use Conventional Commits with scopes (`feat(android): ...`, `fix(host): ...`, `docs: ...`). PR notes should say what changed, why, how it was tested and what is not covered.
- **Protect privacy.** Never commit or attach passcodes, device UIDs, LAN IPs, raw camera/audio dumps, `.pcap` or `.bin` captures. `tools/fixtures/raw/` and `tools/fixtures/personal/` are gitignored for this reason.
- **Security reports are private.** Use a GitHub security advisory or contact the maintainers directly; do not open a public issue for a vulnerability. See [`SECURITY.md`](SECURITY.md) for scope, threat model and safe harbor.
- **Brand and docs.** Follow [`brand/guidelines.md`](brand/guidelines.md) for logo, icon and banner work; third-party names/marks are not used as branding.

New features: check [`docs/FEATURE_REQUESTS.md`](docs/FEATURE_REQUESTS.md) first (battery percentage, microphone routing, landscape/portrait detection are already proposed) and follow its FR format. Bugs and questions: open an issue at <https://github.com/swcs-lab/phone-as-webcam/issues> with steps, environment and redacted logs. Maintainers review PRs on a best-effort basis; GitHub Actions runs `fmt`, `clippy`, and `test` checks via [`.github/workflows/checks.yml`](.github/workflows/checks.yml).
