# Feature requests — battery %, microphone, orientation, pickers, multi-device, manual transport selection, tray, transforms, cross-platform and dual cameras

| | |
|---|---|
| **Status** | Implemented (FR-001, FR-003, FR-004, FR-008, FR-002 Option A, FR-005 QR pairing slice); FR-005 multi-device list/endpoints open; **FR-005A SAR host client proposed** (spike passed 2026-12-26; owner manual Discord test + implementation pending); FR-002 Option B driver compiled + INF-validated + test-signed (not installed/hardware-verified) - manual device/app verification still open |
| **Requested** | 2026-12-20 |
| **Requested by** | Project owner |
| **Surfaces** | Desktop host + GUI on Windows, Linux and macOS for FR-007–FR-010 (FR-010 is the cross-platform umbrella); Windows virtual camera/mic endpoints for FR-005/FR-011 and per-platform backends in FR-010; Android sender for FR-003, FR-005, FR-007 and FR-011, plus cross-platform builds in FR-010; new iOS sender in FR-010 |
| **Protocol impact** | None for FR-001–FR-004, FR-008 and FR-009 (FR-004 consumes the existing `0x0a` list; FR-008/FR-009 are local GUI/pipeline changes). FR-005 needs a new local QR pairing/multi-device flow; FR-007 builds on the existing `0x01` UID (identity contract clarified, no new wire message unless transport selection needs one); FR-006 is host/UI only; FR-010 keeps Android v2.9.7 compatibility and adds an iOS implementation of the same specs; FR-011 needs a negotiated dual-stream and per-stream control extension. Any wire/behavior change updates both specs, adds `phone-as-webcam-proto` tests and a compatibility note. |
| **Related docs** | [`README.md`](../README.md), [`DESKTOP_PROTOCOL_SPEC.md`](DESKTOP_PROTOCOL_SPEC.md), [`ANDROID_PROTOCOL_SPEC.md`](ANDROID_PROTOCOL_SPEC.md), [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md), [`ANDROID_IMPLEMENTATION_PLAN.md`](ANDROID_IMPLEMENTATION_PLAN.md), [`android/README.md`](../android/README.md), [`crates/ui/README.md`](../crates/ui/README.md), [`crates/sinks/README.md`](../crates/sinks/README.md), [`SECURITY.md`](../SECURITY.md), [`brand/guidelines.md`](../brand/guidelines.md), [`sinks/win-vcam-mf/README.md`](../sinks/win-vcam-mf/README.md), [`sinks/win-vcam/README.md`](../sinks/win-vcam/README.md) |

## Summary

| ID | Feature | Primary surface | Priority | Rough size |
|---|---|---|---|---|
| **FR-001** | Battery percentage readout | Desktop host GUI + host session state | P1 | S |
| **FR-002** | Microphone: phone audio as a selectable system microphone | Host audio output + GUI + Windows device routing | P1 | L |
| **FR-003** | Landscape / portrait detection | Android sender camera pipeline | P1 | M |
| **FR-004** | Resolution + FPS dropdown pickers with advertised-FPS detection | Desktop host GUI + host format state | P1 | M |
| **FR-005** | Multi-device connection: device list, QR pairing, automatic virtual camera/mic per device | Host session manager + desktop GUI + transport + Windows virtual endpoints + Android sender | P1 | XL |
| **FR-005A** | Synchronous Audio Router host client for automatic Windows virtual microphones (sole path after sign-off, no Option A fallback) | Windows host/sink module + single installer wizard + test harness | P1 | L |
| **FR-006** | Per-device settings accordions and multi-device preview | Desktop GUI + host/UI bridge | P1 | L |
| **FR-007** | Auto-reconnect and manual Wi-Fi ↔ USB/ADB transport selection with stable device identity | Host transport + session supervisor + Android identity + GUI | P1 | L |
| **FR-008** | System tray, global hotkeys and background mode | Desktop GUI + platform integration | P1 | S–M |
| **FR-009** | Host-side video transform controls | Host decode/video sink + desktop GUI | P1 | M |
| **FR-010** | Cross-platform host (Windows/Linux/macOS) and sender (Android/iOS) | Host/UI/platform backends + virtual sinks + Android/iOS apps + build/docs | P1 | XL |
| **FR-011** | Simultaneous front + back cameras from one phone | Android camera pipeline + proto/host + virtual-camera endpoints + GUI | P1 | XL |

**Suggested order:** FR-001 → FR-004 → FR-003 → FR-008 → FR-009 → FR-002 → FR-005 → FR-006 → FR-007 → FR-011 → FR-010. Battery and format dropdowns are contained wins on data the phone already sends; orientation and host transforms fix common framing problems; tray/hotkeys/background mode improve daily use before multi-device; virtual-microphone routing is the prerequisite decision for per-device virtual microphones; multi-device (FR-005) and its per-device settings/preview (FR-006) make reconnect/manual transport selection (FR-007) and dual-camera endpoints (FR-011) much cleaner; cross-platform host and sender support (FR-010) is the largest architectural change and should be phased, while FR-008/FR-009 should keep their platform boundaries clean so the port does not have to unwind Windows-only assumptions.

Sizes are rough t-shirt estimates for planning, not commitments. "P1" means "next user-facing polish", not a guarantee for a specific release.

**Implementation status (2026-12-26):**
- **FR-001** implemented on the host/UI: dedicated `PhoneBattery` state with `0..=100` validation, 5 s staleness, persistent status-card readout with glyph/non-colour low & critical labels, transition-only headless logging and `phone_battery_last` in the session summary; unit + loopback UI tests added.
- **FR-002 (Option A — primary path, works with Secure Boot on)** implemented: virtual-cable classification/pairing (baseline `CABLE Input`/`CABLE Output`, renamed `phone as webcam playback`/`phone as webcam microphone`, Voicemeeter `Out B1`/`Out B2`) and `[microphone]` CLI tags, live peak level + stream-error status, persistent audio route with stable endpoint IDs and migration, **Not routed** instead of silent speaker fallback when a saved route disappears, default-playback-device warning, manual capture pairing fallback, device list refresh on open, one-click **Use as microphone** when a cable is detected, honest sender-echo-driven status/disabled unavailable toggle/level bar, guided checklist + Rescan, and CLI session hints naming the meeting-app capture endpoint. Optional Windows setup (`packaging/windows/`) bundles the official unmodified VB-CABLE package behind explicit consent + attribution and includes an elevated, reversible registry helper to rename VB-CABLE endpoints to the P.A.W. names; VB-Audio written distribution confirmation is still a release gate. Registry renaming remains an unsupported automation detail that can reset on driver update/reinstall (helper can be rerun/restored). **Option B (experimental, not required):** `sinks/win-vmic/` contains a clean-room WDM PortCls/WaveRT + Topology virtual capture driver, INF, build/sign/install scripts, and manual verification checklist; the host mirrors decoded PCM to `C:\ProgramData\phone-as-webcam\audio` when that directory exists (`AudioShmPublisher`). The driver compiles with `/W4 /WX` against the NuGet WDK, the INF passes `inf2cat` with 0 errors/warnings, and a test-signed package is produced (`build.ps1`/`sign.ps1`). It has **not** been installed, loaded or hardware-verified and cannot load with Secure Boot on without Microsoft attestation/WHQL signing + an EV certificate; real Windows 11 conferencing/OBS/browser verification remains open.
- **FR-005A (proposed, 2026-12-26):** Synchronous Audio Router `v0.14.0` Microsoft-signed spike passed on the owner's Windows 11 Secure Boot/VBS/HVCI machine (offline signature + install checks; throwaway clean-room host prototype created/fed/destroyed named recording endpoints captured by `ffmpeg -f dshow`). The single-installer bundling/licensing decision is recorded in [`packaging/windows/README.md`](../packaging/windows/README.md); FR-005A defines the host client, endpoint naming/lifecycle, installer wizard/license flow, no Option A fallback after sign-off, and automated latency/glitch + Windows 10/11 install/uninstall test plan. Remaining: implement host client, automated harness/VM matrix, owner manual Discord test, then integrate. **Not yet implemented.**
- **FR-004** implemented on the desktop host GUI: pure `resolutions`/`fps_for`/`resolve_format`/`current_resolution`/`current_fps` helpers with deterministic grouping, tolerance dedupe (0.05), nearest-fps fallback (ties higher) and invalid-entry skipping; cascading **Resolution** and **FPS** nsh Select dropdowns driven only by the phone's advertised `0x0a` formats (including the maximum rate), single `0x0b` per change with no-op on a matching selection; mid-stream refresh/reconnect follow `snapshot.selected`. Unit/model tests added; real-device multi-format verification (e.g. 30/60 fps) still needs a manual pass. **FR-005 QR pairing slice implemented** (single-device): additive `paw-pair:1` / `PAWPAIR/1` local pairing protocol in `proto` (bounds/round-trip tests) and both specs; host `PairingListener` binds an ephemeral TCP port on the LAN IPv4 with a 128-bit single-use 120 s token (constant-time compare, no token logging) and GUI **Pair phone (QR)** modal (QR generated with `qrcode`, expiry countdown/Regenerate/Cancel) auto-fills and connects; clean-room Android sender adds **Scan QR to pair** (Camera2 + ZXing 3.5.3, camera released before streaming), auto-starts the sender and sends the token, plus persistent **Device name**. **Not yet performed:** live GUI QR rendering, real-device QR scan/pairing (single- or two-device), and the rest of FR-005 (device list, simultaneous multi-device sessions, per-device virtual endpoints).
- **FR-008** implemented on the Windows desktop GUI: live tray tooltip/menu (phase/device/format/error status, Show/Hide window, Start/Stop streaming, Mute/Unmute microphone with honest enabled state, saved-Devices submenu when idle, Quit) plus tray click toggle; persisted close-button preference (Hide to tray default pauses preview redraw while session/audio/SHM keep running; Quit application optional) and explicit-Quit lifecycle; Settings drawer (header button, backdrop/Close) for close preference and hotkeys; configurable global hotkeys (defaults Ctrl+Alt+W/S/M) with key-capture overlay, validation (Ctrl/Alt/Win or F1–F24), conflict rejection, OS registration-failure reporting, unregister on change/quit and per-user persistence in `shell-settings.txt` with corrupt-config fallback; single-instance launch forwarding + reopen shows/focuses the running window; hidden passcode prompts show the window; all tray/hotkey actions share the controller path and connecting/stopping guard. Pure `shell` module helpers + UI model tests added; manual Windows checklist (hide-to-tray streaming/virtual camera, tray actions, hotkeys over another app, conflict error, second launch, Quit cleanup) still needs a real-desktop pass.
- **FR-003** implemented on the Android sender: pure gravity/accelerometer orientation math + hysteresis/dwell tracker with JVM unit tests, live GL/tap matrix updates without pipeline restart, display-rotation fallback, status/notification orientation text; Gradle unit tests and `assembleDebug` pass. Physical four-pose front/back/auto-rotate-off/screen-off matrix still needs a manual on-device pass.

---

## FR-001 — Battery percentage readout

### Summary

Show the phone's battery percentage as a first-class, persistent indicator in the desktop host (status card and/or stats area) for as long as a phone is connected, instead of letting it flash by as the "last button" event.

### Current behavior

- The Android sender already sends battery percentage over the existing protocol: `SenderService.startTelemetry()` polls `ACTION_BATTERY_CHANGED` once per second and sends `0x10` **button 13** with the percentage, immediately followed by **button 4** (zoom).
- The host (`crates/host/src/session.rs`) logs every `0x10` frame and stores it only in `UiSnapshot.last_button = Some((button, value_bits))`.
- The desktop GUI maps button 13 to the label "Battery" in `last_button_description()` and renders it through `last_button_line()` as `Last phone button: Battery: 87`.
- Because button 4 (zoom) arrives a moment later, the battery text is overwritten almost immediately; any other button event also replaces it. There is no dedicated battery state, range check, low-battery treatment, or stale handling.

### Problem

A user streaming from a phone cannot see how much battery the phone has left without glancing at the phone itself. The data is already on the wire every second; the host just does not keep or present it.

### Goals

1. Keep the most recent valid phone battery percentage for the session and display it continuously while connected.
2. Make low battery obvious, including for users who cannot rely on colour alone.
3. Stay wire-compatible with the Android sender and the reference v2.9.7 sender; no sender changes are required for the core feature.

### Non-goals

- Charging state, battery health, temperature, current draw, or history graphs. The wire only carries a percentage; adding charging state would need a protocol extension and is out of scope.
- Drawing battery or any other overlay into the video / virtual-camera frame.
- Estimating remaining time.

### Requirements

- **FR-001.1 — Dedicated state.** When a `0x10` frame with button 13 arrives, parse it into dedicated battery state separate from `last_button` (for example `phone_battery: Option<PhoneBattery>` in `UiSnapshot` and the UI controller state). Other buttons, including zoom, must not overwrite it.
- **FR-001.2 — Validation and lifecycle.** Accept values `0..=100` only. Ignore out-of-range values (negative, `> 100`, or absurd raw values), and log the first rejected value per session at most once. Keep the last valid value across button events. Clear the value when a session starts or ends/disconnects.
- **FR-001.3 — Freshness.** The sender emits telemetry every second. If no battery update has arrived for more than **5 s** while a session is active, mark the readout stale (for example dim it and show `—` or "last seen 12 s ago" in a tooltip/description) rather than presenting an old number as current. A fresh valid value immediately restores the normal state.
- **FR-001.4 — Persistent display.** Show the readout in the desktop GUI status card (and optionally as a stats tile) as a compact label such as `Phone battery 87%` with a small battery glyph. It must remain visible alongside the phase/endpoint line and device/format info; it must not live only in the transient "Last phone button" text.
- **FR-001.5 — Low-battery states.** Add non-colour-only labels/tones:
  - `≤ 20%` → "Low battery" label (warning treatment);
  - `≤ 10%` → "Critical battery" label (stronger warning treatment).
  Normal state uses the standard muted/secondary text colour. Do not blink or animate; do not use Signal orange as the only signal. Use Ink/Paper plus text, with the existing theme's warning/destructive roles where available.
- **FR-001.6 — Event log text (SHOULD).** Keep "Last phone button" useful for other controls; button 13 may still show "Battery: 87" there, but it must no longer be the only place the value is surfaced.
- **FR-001.7 — Headless logging (SHOULD).** In headless/CLI sessions, log battery only when the value crosses an interesting state (first value, low, critical, charger-level recovery) or include the last value in the run summary, instead of printing every per-second value with no context.

### UX sketch

```
Connected · 192.168.1.8:4699 · Peer Pixel 7
Selected: 1280x720 @ 30 · H.264 · audio default · output Speakers
Phone battery 87%          Last phone button: Zoom: 50
```

Low state: `Phone battery 12% · Low battery` (label + warning tone, not colour alone).

### Acceptance criteria

- [ ] While streaming from the Android sender, the host shows a persistent battery percentage that follows the phone within ~2 s (one telemetry interval plus UI polling).
- [ ] Receiving `0x10` button 4 (zoom), button 2 (torch), button 3 (mirror) or any other button never changes or hides the battery readout.
- [ ] Values `0`, `1`, `50`, `100` display correctly; `-1`, `101`, and arbitrary invalid values are ignored without replacing the last valid value.
- [ ] At `20%` and `10%` the appropriate "Low battery" / "Critical battery" state appears; it is still understandable in greyscale and for colour-blind users.
- [ ] After 5 s without a battery update the value is shown as stale, and updates again as soon as a valid frame arrives.
- [ ] Starting a new session or disconnecting clears the old phone's value; no battery is shown before the first update.
- [ ] Existing `last_button` behaviour for other controls is unchanged.

### Technical notes

- Protocol pieces already exist: `BUTTON_BATTERY = 13` in `crates/proto/src/button.rs`; the sender's `0x10` battery event is specified in `docs/ANDROID_PROTOCOL_SPEC.md` and `docs/DESKTOP_PROTOCOL_SPEC.md`.
- Main touch points: `crates/host/src/session.rs` (`Message::Button` handling), `crates/host/src/ui.rs` (`UiSnapshot`), `crates/ui/src/controller.rs`, `model.rs`, and the status card in `app.rs`.
- Prefer storing a small struct (`percent`, `updated_at`/sequence or tick) so staleness is computed in one place and testable.
- No wire change and no sender change required. Reference senders that never emit button 13 simply show no battery readout.

### Risks / open questions

- **Staleness threshold:** 5 s is three missed telemetry ticks; confirm this is the right balance on slow Wi-Fi/ADB.
- **How prominent?** Status line is the minimum; a stats tile or compact header pill can be decided during design without changing the data model.
- **Sender-side battery UI:** showing the same percentage on the phone notification is optional and not required by this request.

---

## FR-002 — Microphone: phone audio as a selectable system microphone

### Summary

Make the phone's microphone a turnkey input for meeting and recording apps on Windows: the host should route decoded phone audio to a microphone endpoint that conferencing apps can select as their microphone, guide the user if a virtual audio device is missing, and show the real microphone state (live / muted / unavailable) clearly.

### Current behavior

- **Android sender:** `AudioRecord` captures 48 kHz mono PCM16 in 20 ms blocks, encodes Opus at 64 kbps via the libopus JNI module, and sends `0x07` frames when audio is enabled and `RECORD_AUDIO` is granted. Button 10 toggles microphone capture; the sender echoes button 10 state (`0`/`1`).
- **Host:** decodes Opus, buffers PCM in a ring queue, resamples 48 kHz to the output device rate, applies watermark-based drift control, and plays through `cpal` to a chosen output device. The GUI already lets the user choose an output device and toggle the microphone (button 10).
- **Limitation:** `cpal` opens a playback/output endpoint. Meeting apps need a recording/input endpoint. Today that means the user must install and configure a third-party virtual audio cable (for example VB-Cable), select its render side as the host output, and select its capture side inside every meeting app. This is documented as remaining work in `README.md` and `docs/IMPLEMENTATION_PLAN.md`.

### Problem

"Use your phone as a microphone" is only half true if the user must discover, install and route a third-party virtual cable themselves. Without that, audio only comes out of the PC speakers and meeting apps cannot hear the phone. The microphone status in the GUI is also a request toggle rather than a clear end-to-end confirmation that audio is actually flowing to a microphone endpoint.

### Goals

1. A user can get phone audio into a meeting/recording app as a microphone with minimal, explicit setup.
2. The host knows which output endpoints are microphone-capable (paired with a virtual capture endpoint) and presents them clearly.
3. The GUI tells the truth about microphone state: capture on/off, sender echo, audio flowing or unavailable, and why.
4. Existing audio outputs — speakers, headphones, `none`, or any device substring — keep working unchanged.

### Non-goals

- Noise suppression, echo cancellation, gain control, EQ, compression or stereo/multi-channel audio.
- Mixing phone audio into the same output as system audio, or routing PC audio back to the phone.
- A cloud or network microphone; audio stays local.
- Changes to the Android capture/Opus pipeline (48 kHz mono remains the format).
- macOS/Linux virtual microphone support in this request; the same design should not block it later.

### Requirements

#### Routing and setup

- **FR-002.1 — Microphone-capable targets.** When listing audio output devices, identify endpoints that correspond to a virtual microphone/cable (a render endpoint paired with a capture endpoint usable by other apps). Show these first or in a dedicated "Microphone output" group with a clear label, e.g. `Microphone: CABLE Input (...) → CABLE Output (...)`, plus a one-click **Use as microphone** action when a cable is detected but not yet selected.
- **FR-002.2 — Guided setup when none is found.** If no microphone-capable endpoint exists, the Audio panel must explain the missing piece and offer a checklist: supported virtual cable options, a **Rescan** action, and what to select inside the meeting app. Do not silently download or install third-party software, and do not pretend the phone is a system microphone when it is not.
- **FR-002.3 — Persist the chosen route.** Remember the chosen microphone output between sessions; if it disappears, fall back safely and surface an actionable message.
- **FR-002.4 — No hijacking.** Selecting a microphone route must not silently change the normal speaker output for users who did not opt in. Changing the route while streaming should either apply live or clearly require reconnect, never hang.
- **FR-002.5 — CLI parity.** `phone-as-webcam audio-devices` should mark microphone-capable endpoints (e.g. a `[microphone]` tag or section). Document an example that routes audio to the virtual cable via `--audio-output "<device substring>"`.

#### State and feedback

- **FR-002.6 — Honest microphone toggle.** The GUI microphone toggle sends button 10 and then follows the sender's echoed button-10 state as the source of truth. If audio is unavailable (no `RECORD_AUDIO` permission, audio disabled in the negotiated format, encoder failure), show **"Microphone unavailable"** with the reason and disable the toggle instead of offering a dead control.
- **FR-002.7 — Live status.** Show one of `Mic live · <route>`, `Mic muted`, `Mic unavailable`, or `Not routed` in the Audio panel. When audio is flowing, a simple level indicator (decoded RMS/peak bar) is strongly preferred so the user can verify signal before joining a call.
- **FR-002.8 — Error and recovery.** Device removal, cable driver restart, `cpal` stream errors, or zero audio frames while the sender says mic is on must produce a visible status/error and recover (or degrade to "not routed") without panicking, blocking the UI or killing the video stream.

#### Test and documentation

- **FR-002.9 — Real-app verification.** Acceptance testing must cover at least one conferencing client (Teams, Zoom, Discord or Google Meet), one recorder/streaming tool (OBS or Audacity), and one browser WebRTC input check, on a clean Windows 11 test machine.
- **FR-002.10 — Docs.** Update `README.md` (quick usage and current-limitations paragraph), the GUI help/labels, and `docs/IMPLEMENTATION_PLAN.md` to describe what is built-in versus what still needs a virtual cable.

### UX sketch

```
Audio & microphone
  Phone microphone   [● ON ]   Mic live · 48 kHz mono
  Microphone output  [ CABLE Input (VB-Audio Virtual Cable)  ▾ ]   [ Test level ▮▮▮▮▯▯ ]
  Tip: in Zoom/Teams/Discord choose “CABLE Output (VB-Audio Virtual Cable)” as the microphone.
```

If no cable is installed:

```
  No microphone output found.
  To use your phone as a system microphone, install a virtual audio cable (for example VB-Cable),
  then press Rescan. Speakers/headphones still work without one.        [ Rescan ]  [ How it works ]
```

### Acceptance criteria

- [ ] With a supported virtual cable installed on Windows 11, a user can choose the microphone output, join a meeting (or record in OBS/Audacity), select the cable's capture endpoint as the microphone, and hear phone audio with no manual host-side workaround beyond choosing the route.
- [ ] The level indicator responds to speech and drops when button 10 mutes the microphone; sender echo and host UI agree within ~1 s.
- [ ] With no virtual cable installed, the guided setup is shown, playback to speakers still works, and nothing crashes or installs silently.
- [ ] If the phone has no microphone permission / audio is disabled, the UI shows "Microphone unavailable" with a reason and the toggle is disabled.
- [ ] Unplugging the cable or stopping its driver during a session produces a clear error and returns to a usable state; video keeps running.
- [ ] `audio-devices` output marks microphone-capable endpoints; existing `--audio-output` modes (`default`, `none`, device substring) and the speaker path are regression-tested.
- [ ] A README reader can go from zero to a working microphone in one short section without external guesswork.

### Technical notes / implementation options

- **Option A - Virtual-cable-aware routing (primary path, shipped).** Keep using `cpal` output, add Windows endpoint discovery (e.g. `windows` crate / WASAPI `IMMDeviceEnumerator`) to find render endpoints that pair with a capture endpoint, classify known virtual cables, group/label them in the GUI, offer one-click routing and guided setup, and log the meeting-app capture endpoint in the CLI. No new driver to ship or sign, and Secure Boot stays on. The endpoint's OS-level name stays the signed cable driver's name; the host label says `Microphone: <render> → <capture>`.
- **Option B - Shipped clean-room virtual audio device (experimental, not the default).** A signed virtual audio driver exposing a dedicated recording endpoint would remove the third-party dependency and could carry the brand name at OS level. This is a separate project: driver model choice, Microsoft attestation/WHQL signing (EV certificate + Partner Center), installer/UAC, enterprise/AV friction, uninstall and driver-update story. It cannot be installed on retail Windows with Secure Boot on while only test-signed. **Implementation started:** `sinks/win-vmic/` (WDM PortCls/WaveRT + Topology capture driver, INF, scripts, verification checklist, compiled/INF-validated/test-signed) plus `AudioShmPublisher` in `crates/sinks`; see its README/VERIFICATION for remaining signing, install, hardware and real-app verification.
- Candidate touch points: `crates/sinks/src/audio.rs` (device enumeration/selection/level or error monitor), `crates/host/src/session.rs` (audio summary/error reporting), `crates/host/src/args.rs` (`audio-devices` / `--audio-output`), and `crates/ui/src/{controller,model,panels}.rs`.
- Further research: [`WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md`](WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md) (signing/certification policy, bundling terms, findings and recommendation).

### Risks / open questions

- **Which cable(s) to recognise?** VB-Cable's endpoint names vary by locale and driver version; VoiceMeeter, Virtual Audio Cable and others exist. Discovery should be overrideable by the user and tested on real installs.
- **Driver dependency vs. shipping our own.** Resolved for now: Option A (signed virtual audio cable, Secure Boot stays on) is the primary path and ships; Option B (native driver) is experimental and needs EV certificate + Microsoft attestation/WHQL signing before it can load on retail Secure Boot machines.
- **Monitor speakers?** Sending the phone mic only to the cable prevents feedback; an optional "also play on speakers" toggle may be useful but must be off by default and is not required.
- **Conferencing apps pick their own input.** The host cannot force an app's microphone choice; the guided setup must be explicit about the one step that happens inside the meeting app.
- **Latency.** The existing Opus → ring → resample → `cpal` path adds device latency; do not regress it. A target (e.g. same or better than current speaker path) should be confirmed during testing.

---

## FR-003 — Landscape / portrait detection

### Summary

Detect the phone's physical orientation from device sensors in the Android sender and keep the stream upright in landscape and portrait — including when auto-rotate is off, rotation is locked, or the screen is off — without restarting the camera pipeline.

### Current behavior

- `VideoPipeline.displayRotationDegrees()` reads `DisplayManager.getDisplay(DEFAULT_DISPLAY).rotation` and maps `ROTATION_0/90/180/270` to degrees. `updateUvMatrix()` rotates the logical camera image by `(360 - displayRotation) % 360` and scales uniformly to cover the encoder frame.
- In landscape the image fills the negotiated landscape frame; in portrait the image is upright and center-cropped to fill that same frame. Tap-to-focus uses the same matrix. Mirror is independent.
- `android/README.md` documents the limitation: *"Orientation follows the display rotation reported by Android (`ROTATION_0/90/180/270`). If the display rotation is locked/stale (for example while the screen is off and auto-rotate is disabled), the orientation will not update."* Streaming with the screen off is a normal operating mode for this app.
- Frames in this project are typically 1280×720 (landscape) regardless of how the phone is held.

### Problem

When the display rotation is stale, rotating the phone does not rotate the video: portrait recordings come out sideways, or landscape sessions stay upside-down/cropped for the wrong orientation. Users expect the video to follow the physical device, independent of Android's auto-rotate setting.

### Goals

1. Detect physical orientation from sensors, independent of display rotation lock and screen state.
2. Keep video upright for all four orientations (portrait 0°, landscape 90°, portrait 180°, landscape 270°) for front and back cameras.
3. Apply orientation changes live, with hysteresis, without tearing down the camera/encoder session.
4. Fall back to the existing display-rotation behavior if sensors are unavailable.

### Non-goals

- Changing the negotiated encoder format or introducing true portrait output dimensions (e.g. 720×1280) in this request. Portrait remains upright and center-cropped to fill the current frame; native portrait output is a separate follow-up (see open questions).
- A host-side rotate/flip control, face tracking, horizon levelling, or video stabilization.
- New wire messages. Orientation is baked into the encoded video by the sender, so existing hosts and the virtual camera see upright frames with no protocol change.

### Requirements

#### Detection and mapping

- **FR-003.1 — Physical sensing.** Determine orientation from device motion/gravity sensors (for example `OrientationEventListener`, or gravity/rotation-vector sensors via `SensorManager`) rather than relying solely on `Display.getRotation()`. It must work while the streaming service runs with the screen off and while auto-rotate is disabled or the activity is not in the foreground.
- **FR-003.2 — Natural orientation.** Compute rotation relative to the device's natural orientation (which may be landscape on tablets), not hard-coded to a portrait-natural phone.
- **FR-003.3 — Rotation mapping.** Map the settled physical orientation to the same 0/90/180/270 rotation domain the GL matrix already uses. The mapping must be a pure function that can be unit-tested with synthetic angles, including front/back camera combinations.
- **FR-003.4 — Fallback.** If sensor registration fails or no sensor data is available, keep the existing display-rotation behavior exactly.
- **FR-003.5 — Flat/unknown handling.** When the device is nearly flat or the orientation reading is unknown, hold the last stable orientation rather than guessing from noise. Only use display rotation if no stable orientation has ever been established.

#### Stability and live update

- **FR-003.6 — Hysteresis and dwell.** Do not switch near the 45° boundary on sensor noise. Require the device to remain in the new quadrant beyond a small angular hysteresis (suggested 10–15°) for a short dwell (suggested 300–500 ms) before committing. Commit 180° turns as portrait-180 only after the same dwell.
- **FR-003.7 — Live matrix update.** An orientation commit must update the render/tap matrix used by the running `VideoPipeline` without restarting Camera2, EGL or `MediaCodec`. Target: new orientation visible within ≤ 1 s of the device settling, with no visible stall beyond a frame or two and no encoder restart.
- **FR-003.8 — Controls stay correct.** After an orientation change, tap-to-focus maps taps to the intended subject in all four orientations, camera switching still works, and mirror behaviour is unchanged.
- **FR-003.9 — Low overhead.** Use a low-power sensor rate appropriate for orientation (not per-frame sampling), keep the listener scoped to the streaming session, and unregister it on stop so idle battery is unaffected.
- **FR-003.10 — Observability.** Log each committed orientation change at most once per change (old → new, source = sensor/fallback, settled angle) and expose the current orientation through the sender's status/notification text if practical. No per-frame logging.

### Acceptance criteria

Test matrix, run for **front camera** and **back camera**, with **auto-rotate on**, **auto-rotate off / rotation locked**, and **screen off** (where the OEM permits sensor delivery to a foreground service):

- [ ] Phone held upright in portrait (0°) → video is upright in portrait framing.
- [ ] Phone rotated to landscape-left and landscape-right (90° / 270°) → video is upright landscape and fills the frame.
- [ ] Phone rotated 180° portrait → video is upright (not upside-down).
- [ ] Orientation follows within ~1 s of settling; the camera/encoder session is not restarted and video keeps flowing.
- [ ] Slowly tilting back and forth across 45° does not cause repeated flapping; one stable orientation per dwell is the worst case.
- [ ] Lying flat on a desk → the last stable orientation is held; no random flipping.
- [ ] With sensors unavailable/disabled, behaviour matches today's display-rotation behaviour.
- [ ] Tap-to-focus after a rotation hits the correct region in all four orientations.
- [ ] `android/README.md` limitation is updated or removed, and the new behaviour is verified on the Redmi Note 9 Pro test device plus at least one other Android 12+ device if available.

### Technical notes

- Primary touch points: `android/app/src/main/java/dev/phoneaswebcam/sender/VideoPipeline.kt` (`displayRotationDegrees()`, `updateUvMatrix()`, `uvMatrix`/`tapMap`, `onFrameAvailable`/draw loop) and `SenderService.kt` (sensor lifecycle, streaming start/stop, current orientation for status).
- The existing GL transform already handles all four rotations once given the right degrees; this request is mainly about replacing the *source* of that number and updating it safely while frames are in flight.
- `OrientationEventListener` reports degrees relative to natural orientation and abstracts some OEM coordinate differences; if its screen-off delivery is unreliable on the target device, register `Sensor.TYPE_GRAVITY`/`TYPE_ACCELEROMETER` or `TYPE_ROTATION_VECTOR` directly with the service's wake lock and test the same matrix.
- Keep the pure "sensor reading + natural orientation → rotation degrees" logic separate from Android callbacks so it can be unit-tested; instrumented/manual tests cover the real Camera2/GL path.

### Risks / open questions

- **OEM sensor restrictions with the screen off.** MIUI and some other skins restrict background sensor delivery. The partial wake lock and foreground service are already present; verify on-device early. If a device still blocks sensors when the screen is off, document the fallback rather than claiming universal coverage.
- **Portrait output framing.** Current portrait is upright but center-cropped to 16:9. If users expect a full-height portrait webcam feed, native portrait encoding (e.g. `720x1280`) and host/virtual-camera handling should be a separate FR; it depends on format negotiation/restart behavior and camera format availability.
- **180° portrait.** Some users may find upside-down portrait useful, others unexpected. The request treats all four orientations as upright; if product feedback prefers only two, the dwell/threshold rules can be tuned without changing the architecture.
- **Host orientation indicator.** Not required in v1: the host cannot reliably infer physical orientation from landscape-coded, center-cropped frames without a wire message. Keep the host unchanged; revisit only if an optional metadata extension is agreed.

---

## FR-004 — Resolution and FPS dropdowns with advertised-FPS detection

### Summary

Replace the desktop GUI's current flat list of format buttons with two cascading dropdowns: **Resolution** and **FPS**. The Resolution dropdown lists distinct advertised frame sizes; the FPS dropdown lists every frame rate the phone advertises for the selected resolution, including the highest supported rate — the host must detect and expose that maximum from the phone's capability list instead of hard-coding or capping at 30 fps.

### Current behavior

- The phone advertises supported formats in `0x0a`: `flags`, `count`, and `{u32 width, u32 height, f32 fps} × count`. On Android v2.9.7 the Java side tests candidate entries with MediaCodec `areSizeAndRateSupported` and keeps the supported ones (hardware-dependent); the clean-room sender does the equivalent and can advertise HEVC via flag bit 16.
- The host parses `0x0a` into `UiSnapshot.formats: Vec<FormatEntry>` (`phone-as-webcam-proto/src/formats.rs`), and the GUI (`ui/src/panels.rs` `build_formats_panel`/`build_format_rows`) renders one button per advertised entry in a wrapped row, labelled e.g. `1280x720 @ 30 fps`.
- Pressing a button calls `controller.select_format(entry)` → `ControlCommand::ChangeFormat` → `0x0b {audio_enable, codec, width, height, fps}`; the selected state is tracked by `SelectedInfo` (`ui/src/model.rs`).
- Entries are not grouped: all resolution/fps combinations appear together, so a phone offering many sizes and 30/60 fps produces a long, crowded list and the user cannot choose resolution and frame rate independently.

### Problem

The flat list makes format selection slow and hides the phone's real capability (especially the maximum FPS for a given resolution). Users think in two steps — "resolution, then fps" — and a phone may offer different frame rates at different resolutions.

### Goals

1. Two dropdown controls: **Resolution** and **FPS**, with FPS options depending on the chosen resolution.
2. Derive both lists from the phone's advertised `0x0a` formats, exposing every advertised rate up to the phone's maximum supported FPS for that resolution.
3. Keep the existing `0x0b` negotiation, mid-stream format-change semantics, active selection display and single-device behavior working.
4. Handle incomplete, duplicate or malformed format entries safely without panics.

### Non-goals

- New protocol messages or capability probes beyond `0x0a`; changing the phone's format advertisement or encoder behavior.
- Arbitrary custom resolution/FPS input, or offering values the phone did not advertise.
- Runtime benchmarking of sustained FPS separate from advertised capability (actual frame rate remains visible in stats; capability detection is from `0x0a`).
- Native portrait output dimensions (that belongs to FR-003's open question).

### Requirements

- **FR-004.1 — Resolution dropdown.** Show each distinct `(width, height)` advertised in `UiSnapshot.formats` exactly once (collapsing entries that differ only in fps). Order deterministically (for example descending pixel count, with width as tie-break) and keep the selection stable when the format list refreshes. Label entries as `1280x720`.
- **FR-004.2 — FPS dropdown.** For the selected resolution, show every distinct advertised fps for that `(width, height)` — including the maximum (e.g. 60, 90 or 120 if advertised) — sorted deterministically, formatted with `format_fps` (integers as `30`, fractional rates as `29.97`). Do not cap at 30 or drop the highest rate. Treat rates within the existing tolerance (`0.05`, as in `SelectedInfo::matches`) as the same option.
- **FR-004.3 — Detection.** Populate both dropdowns only from the phone's advertised `0x0a` list for the active session, including refreshed lists sent mid-session. Do not hard-code a capability table. If the phone advertises only one resolution or one fps, show the dropdowns with that single option. If the list is empty or the session is not connected/streaming, show the existing waiting/disabled state.
- **FR-004.4 — Cascading selection.** When the resolution changes, recompute the FPS options immediately. If the previously selected fps is available for the new resolution, keep it; otherwise choose the nearest advertised fps (ties toward the higher rate) so the chosen pair is always advertised. Changing either dropdown commits one format selection using the resolved `(width, height, fps)` — never send an unadvertised pair and never send two `0x0b` frames for one user change.
- **FR-004.5 — Applying selection.** Keep the current enabling rules (`active && !stopping` and `Connected`/`Streaming` phase). Selecting a new resolution/fps sends `ControlCommand::ChangeFormat` / `0x0b` with the current codec and audio-enable flags; if the resolved combination already matches the active selection, do nothing. Preserve existing mid-stream re-select behavior (stream base reset) and avoid blocking the UI while it happens.
- **FR-004.6 — State sync and persistence.** Reflect the host's actual active selection (including changes initiated elsewhere or after reconnect) back in both dropdowns via `SelectedInfo`/`UiSnapshot`. On reconnect, restore the prior resolution/fps if still advertised; otherwise fall back deterministically (FR-004.4 rules) and show the fallback in the UI. Status line keeps showing e.g. `Selected: 1280x720 @ 60 · H.264 · audio on`.
- **FR-004.7 — Validation and edge cases.** Ignore/skip invalid entries defensively in the UI layer (non-finite or `≤ 0` fps, zero width/height, duplicates); never panic or render an empty/NaN option. Proto validation stays in `phone-as-webcam-proto`; the UI only receives valid entries.
- **FR-004.8 — Labels and accessibility.** Distinct `Resolution` and `FPS` labels with an fps suffix such as `60 fps`; readable in greyscale (no colour-only selection cues); keyboard/focus navigation works for both dropdowns; disabled styling matches existing controls.
- **FR-004.9 — Tests and docs.** Add pure model/helper tests for grouping, ordering, deduping/tolerance, cascading fallback and formatting, plus `ui/tests/model_tests.rs` coverage and a manual real-device verification (a phone advertising multiple resolutions and both 30/60 fps). Update README/UI docs where format selection is described.

### UX sketch

```
Format
  Resolution  [ 1280x720    ▾ ]   options from 0x0a, e.g. 1920x1080, 1280x720, 640x480
  FPS         [ 60 fps      ▾ ]   options for the chosen resolution, e.g. 60 fps, 30 fps
```

Changing Resolution to `1920x1080` immediately updates FPS to that resolution's advertised rates; if the previous 60 fps is not advertised there, FPS falls back to the nearest advertised rate.

### Acceptance criteria

- [ ] With `0x0a` advertising `640x480@30`, `1280x720@30`, `1280x720@60`, `1920x1080@30`: Resolution shows three unique options; selecting `1280x720` shows `30 fps` and `60 fps`; selecting `1920x1080` shows `30 fps`; the maximum advertised fps (e.g. 60) appears and can be selected wherever advertised.
- [ ] Selecting a resolution then an fps sends exactly one `0x0b` with that width/height/fps and current codec/audio flags; a matching selection is a no-op.
- [ ] Changing resolution updates FPS options immediately; the prior fps is preserved when advertised and otherwise falls back deterministically; no unadvertised combination can be selected or sent.
- [ ] Fractional fps (e.g. `29.97`), duplicate entries, single-option lists, empty format lists and a missing `0x0a` are handled without panic and with correct disabled/empty messaging.
- [ ] Mid-stream format changes and reconnect keep both dropdowns in sync with the host's actual selection; status line and selection cues remain correct.
- [ ] Pure grouping/fallback tests and a real-device check are included in the PR; limitations (advertised capability vs sustained fps) are documented.

### Technical notes

- `0x0a` already carries `{w, h, fps}` entries (`phone-as-webcam-proto/src/formats.rs`, `FormatList`/`FormatEntry`, `UiSnapshot.formats`), so FR-004 needs no wire change. The Android sender must advertise all formats/rates it supports — the clean-room sender should not silently cap at 30 if its encoder supports higher rates.
- Touch points: `crates/ui/src/panels.rs` (`build_formats_panel`/`build_format_rows`), `ui/src/controller.rs` (`select_format`, `formats`/`selected` signals), `ui/src/model.rs` (add pure helpers such as `resolutions(formats)` and `fps_for(formats, w, h)` plus fallback selection; reuse `format_fps`/`format_label`/`SelectedInfo::matches`).
- Keep one `0x0b` per committed user change; cascading resolution → fps resolution must happen before sending.
- Follow existing panel/widget styling in nsh; if nsh has no native dropdown, use the closest existing select widget and keep it keyboard accessible.
- `UiSnapshot.formats` refreshes when the phone sends a new `0x0a` (e.g. after `nativeSetSizes`); UI must recompute groups without losing current selection.

### Risks / open questions

- **Advertised vs sustained FPS.** `0x0a` reflects encoder capability checks; a phone may advertise 60 fps but actually deliver less under load. The dropdown shows what the phone claims to support; stats show the real rate. Document this so users are not misled.
- **Reference sender advertisement.** Observed Android v2.9.7 on one device advertised only 30 fps entries; on other devices/encoders 60 fps may appear. If a sender does not advertise a supported rate, the host cannot show it without sender changes (out of scope) — do not hard-code 60/90.
- **Tolerance consistency.** FPS dedupe/fallback tolerance must match `SelectedInfo::matches` (`0.05`) and `format_fps` rounding so the selected option is never considered "not matching" after formatting.
- **Long format lists.** Very large `0x0a` counts are bounded by proto frame limits, but UI grouping should remain responsive and scrollable.

---

## FR-005 — Multi-device connection: device list, QR pairing and automatic virtual camera/mic per device

### Summary

Allow several phones to be connected at once. The desktop GUI shows a device list; an **Add** button opens a QR popup that a phone scans with the Android app to pair/connect. Each connected device automatically gets its own Windows virtual camera and virtual microphone, named `P.A.W: <device name>`, where the device name is configurable in the Android app. Existing single-device discovery and reference-sender compatibility stay intact.

### Current behavior

- **Single session everywhere.** `crates/host/src/session.rs` runs one connection/session; `UiSnapshot`/`ControlCommand` in `host/src/ui.rs` describe one phone (one format list, one video/audio path, one `UiSnapshot`); discovery/CLI connects to one phone.
- **Connection roles.** The phone is the TCP server on 4699; the desktop host connects to it (ADB forward, DNS-SD or UDP multicast discovery, or direct `--connect`). The clean-room sender advertises `_iriunwebcam._tcp.`, UDP multicast 4698 and TCP 4697/4699; there is no QR pairing in either app.
- **Single virtual camera.** Media Foundation (`sinks/win-vcam-mf`, Windows 11 22000+, one-time elevated registration) exposes one fixed camera (`phone-as-webcam (Windows Virtual Camera)`) reading the single cross-session SHM directory/name; DirectShow (`sinks/win-vcam`) is one per-user filter reading the per-user NV12 SHM mapping. The SHM contract uses one name (`phone_as_webcam_nv12_v1`) and three NV12 slots.
- **No built-in virtual microphone.** Audio is decoded and played through `cpal` to an output device; a virtual microphone needs FR-002 (currently a third-party virtual audio cable such as VB-Cable for meeting apps).
- **Device name.** The phone sends the `0x01` device block with a NUL-padded `name[0x100]`; the GUI displays it; there is no explicit device-name setting focused on endpoint naming and no `P.A.W:` prefix convention.

### Problem

A desktop can only use one phone at a time, and the only camera/microphone endpoints are fixed single-device ones. Users with two phones (e.g. two camera angles, separate rooms, or a spare device) cannot connect both, cannot tell which video/audio belongs to which phone in Windows apps, and cannot get automatic per-device endpoints with recognizable names.

### Goals

1. A device list in the desktop GUI; **Add** opens a QR popup; scanning the QR with a phone pairs and connects it.
2. Several devices connected simultaneously with independent sessions/streams.
3. Each connected device automatically creates/manages its own virtual camera and virtual microphone, named `P.A.W: <device name>` for both.
4. The device name is set in the Android app and carried to the host; names are safe, unique and user-recognizable in Windows apps.
5. Existing single-device discovery (DNS-SD, UDP, ADB, direct connect) and Android v2.9.7 wire compatibility remain working; the reference sender keeps old behavior (single device, no QR).

### Non-goals

- Streaming one phone to multiple PCs, or pairing over the internet/cloud/accounts.
- Mixing several phones into a single camera or one microphone endpoint (each device keeps its own endpoints).
- Synchronized multi-view compositing/recording.
- Replacing the existing discovery/ADB/TCP wire behavior with QR-only pairing.
- Choosing or shipping a Windows virtual audio driver here - FR-005A defines the Windows virtual-microphone path using the signed SAR host client; FR-002 Option B stays experimental.

### Requirements

#### Device list and QR pairing

- **FR-005.1 — Device list.** The desktop GUI shows a list of connected/known devices with compact per-device status: device name (e.g. `P.A.W: Pixel 7`), connection phase (connecting/active/streaming/error/idle), active format/resolution/fps, and battery if available (FR-001). A phone connected through the existing single-device flow appears in the list automatically.
- **FR-005.2 — Add button and QR popup.** Clicking **Add** opens a modal/popup showing a QR code and minimal instructions, plus waiting/success/error state and **Refresh/Regenerate** and **Cancel/Close** actions. The QR is generated from the pairing offer on the local host; it is not written to logs or crash reports. The popup does not block existing streams.
- **FR-005.3 — Phone scans QR.** The clean-room Android sender gets a QR scanner (using the camera permission already required for streaming; release the camera pipeline while scanning and restore it for streaming). The phone scans the desktop QR and completes pairing/connection without manual IP/port entry. Reference Android v2.9.7 cannot scan QR and continues via old discovery; the clean-room sender keeps both paths.
- **FR-005.4 — Pairing/connection mechanic.** Because the current protocol makes the phone the TCP server on 4699 and the host the client, QR-initiated connection requires a defined pairing/connection flow (for example the QR encodes a local pairing offer and token; the phone connects to a host pairing endpoint or tells the host how to connect). Define it in both `docs/ANDROID_PROTOCOL_SPEC.md` and `docs/DESKTOP_PROTOCOL_SPEC.md`, add tests in `phone-as-webcam-proto`, and include a compatibility story for existing Android v2.9.7 / desktop peers. Do not break the existing TCP 4699 session behavior.
- **FR-005.5 — Pairing security and lifecycle.** The QR offer is local-only, short-lived with a visible expiry, single-use (or canceled/regenerated by the user), and bound to the desktop's local interfaces; a stale, used or unknown offer is rejected/ignored. Pairing must not weaken the `0x17` passcode gate or expose the passcode in logs; prefer a random one-time pairing token. Follow [`SECURITY.md`](../SECURITY.md) and the passcode plaintext caveat.
- **FR-005.6 — Multiple concurrent devices.** Support at least two simultaneous connected devices (and a documented/configurable practical cap, e.g. 4, with a clear UI message when reached). Each device has independent transport/session/decode/audio state and bounded queues; one device connecting, disconnecting, hanging or erroring must not stop or starve the others (RX never blocks per device).

#### Virtual camera and microphone per device

- **FR-005.7 — Automatic endpoints.** When a device connects/becomes active, the host automatically creates/enables a virtual camera endpoint and a virtual microphone endpoint for that device — without a per-device manual registration wizard or UAC prompt each time. Endpoints become selectable in Windows apps while the device is connected, and are removed/disabled/cleaned up when the device disconnects or is removed, without disturbing other devices.
- **FR-005.8 — Naming convention.** Both endpoints display as `P.A.W: <device name>` (prefix exactly `P.A.W: `, then the device name). `<device name>` comes from a name setting in the Android app (the same name shown in the device list and sent in the `0x01` device block). Examples: camera `P.A.W: Pixel 7`, microphone `P.A.W: Pixel 7`. When the phone is in FR-011 simultaneous front + back mode, its two virtual camera endpoints are the exception: the base name stays the same and the suffix ` (front)` or ` (back)` is appended at the very end, e.g. `P.A.W: Pixel 7 (front)` and `P.A.W: Pixel 7 (back)`; the virtual microphone keeps the unsuffixed base name.
- **FR-005.9 — Name sanitization and uniqueness.** Handle missing/empty names with a fallback (e.g. `Android device`), strip/control-character sanitization, UTF-8-safe truncation to the wire field limit (`0x100` bytes including terminator) and Windows endpoint name limits. If two connected devices share a name, disambiguate deterministically (e.g. derived suffix) so both endpoints are distinguishable and stable; the list/accordion shows the same effective name. Reconnecting the same device reuses its endpoints without creating duplicates.
- **FR-005.10 — Virtual camera isolation.** Each device's camera feeds only its own virtual camera endpoint, with its own per-device SHM slot/name or equivalent isolation (the current single `phone_as_webcam_nv12_v1`/single MF camera CLSID and single cross-session mirror are not sufficient). Update the Rust publisher/reader, both C++ virtual cameras and the SHM contract docs in sync; keep the single-reader lock, header magic/version and triple-buffer semantics per device. Media Foundation virtual camera constraints (Windows 11 22000+, one-time elevated install; legacy DirectShow per-user HKCU) must be respected: automatic per-device creation must not require interactive admin per device; if the OS/privilege state prevents it, show an actionable error/limited mode instead of failing silently.
- **FR-005.11 - Virtual microphone isolation.** Each device's audio (48 kHz mono Opus decoded/resampled with existing drift control) routes to its own virtual microphone endpoint named `P.A.W: <device name>`, independent of other devices. Users can enable/disable the microphone per device (button 10) with per-device status; one device's mic mute/disconnect does not affect the others. This requires a Windows virtual audio endpoint mechanism that supports multiple named capture endpoints; FR-005A defines the Synchronous Audio Router host client as the Windows mechanism (see [`WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md`](WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md)). A single third-party virtual cable (FR-002 Option A) cannot provide automatically created per-device endpoints and is not kept as a runtime fallback once SAR is signed off; document any transitional dependency honestly.
- **FR-005.12 — Audio/video endpoint visibility.** Confirm in Windows 11 Camera/DirectShow and at least one conferencing/recording app that all connected devices' virtual cameras and microphones appear with the `P.A.W: <name>` labels, and that disconnecting one device removes only its entries. Verify what happens if both MF and DirectShow cameras are registered (avoid duplicate entries documented in the sink READMEs).

#### Compatibility, persistence and tests

- **FR-005.13 — Backward compatibility.** Existing single-device flows (DNS-SD, UDP multicast, ADB `adb forward`, `--connect`, CLI `discover`) keep working and add the connected phone to the device list. Existing wire messages/framing/ports stay compatible with Android v2.9.7; new QR pairing is additive/documented with both specs updated. A reference v2.9.7 phone remains usable as one device.
- **FR-005.14 — Persistence (SHOULD).** Remember device identities (UID) and effective names across app restarts/reconnects, so a known device reconnecting does not require renaming or duplicate endpoints; pairings may still require a fresh scan depending on the security model chosen. At minimum, reconnect within a session preserves identity/settings.
- **FR-005.15 — Tests and docs.** Unit tests for pure logic: name formatting/sanitization/uniqueness, QR payload encode/decode and expiry/single-use checks, device registry/multi-session routing, per-device SHM naming. Integration/manual verification with two real Android devices (clean-room sender) on Windows 11/10: QR add, simultaneous streams, per-device virtual cameras and mics visible in apps, disconnect/reconnect cleanup, existing discovery path; record devices/OS/version/results. Update README, both protocol specs (pairing + device name), `android/README.md`, sink READMEs, `SECURITY.md` if the threat model changes, and implementation plans.

### UX sketch

```
Devices                                  [ + Add device ]
  P.A.W: Pixel 7          ● Streaming   1280x720 @ 30   [ ▾ ]
  P.A.W: Redmi Note 9     ● Streaming   1280x720 @ 30   [ ▾ ]

Add device (modal)
  Scan this QR with the phone-as-webcam Android app
  ┌ QR ┐
  Expires in 60 s   [ Regenerate ]   [ Cancel ]
```

### Acceptance criteria

- [ ] With two Android phones (clean-room sender) connected simultaneously, both appear in the device list with name and live status; one connecting/disconnecting/erroring does not stop the other.
- [ ] Clicking **Add** opens the QR popup; scanning with the clean-room Android app pairs and starts a session without manual IP/port/passcode typing; QR expiry/regenerate/cancel behaves; stale/used QR is rejected; no QR/token appears in logs.
- [ ] Each connected device automatically exposes a virtual camera and a virtual microphone named `P.A.W: <device name>` for that device (both matching the name configured in the Android app). Disconnecting device A removes/stops only A's endpoints; B keeps streaming.
- [ ] Empty/overlong/duplicate device names are sanitized/truncated/disambiguated deterministically; reconnecting the same device does not create duplicate endpoints.
- [ ] Existing single-device discovery paths (ADB forward, DNS-SD/UDP, `--connect`) still work and add the phone to the device list; Android v2.9.7 single-device behavior is not broken.
- [ ] Per-device audio routes to its own virtual mic independently; toggling microphone on A does not affect B; audio/video remain bounded and non-blocking per device.
- [ ] Windows apps enumerate all per-device cameras/mics with matching names; disconnect cleanup is verified; any MF/DirectShow registration/admin limits and the FR-002 dependency are documented honestly.
- [ ] Pure tests + manual two-device verification evidence are included; both protocol specs updated for the QR flow/device name.

### Technical notes

- **Host:** replace the single-session assumption with a multi-session manager owning N device sessions (per-device transport/queues/decoders/audio/SHM publisher). Touch points: `host/src/session.rs`, `host/src/ui.rs` (`UiSnapshot`/`ControlCommand` need device-scoped variants/list), `phone-as-webcam-transport` (discovery/device registry), `host/src/{args,media,decode}.rs`, UI controller/model.
- **Windows virtual cameras:** MF vcam currently registers one fixed COM CLSID/friendly name and reads `C:\ProgramData\phone-as-webcam\shm`; the DirectShow filter is one HKCU filter reading the per-user named mapping. Automatic per-device endpoints likely need a service/helper that manages multiple camera instances or dynamic friendly names (`P.A.W: <name>`) and per-device SHM names, while keeping the one-time elevated install model for the MF DLL/COM class and the security model/ACLs in `sinks/win-vcam-mf/README.md`. Design and test Windows 10 (DirectShow) and Windows 11 22H2+ (MF) behavior.
- **Windows virtual microphones:** the per-device mechanism is FR-005A's clean-room Synchronous Audio Router host client using the signed `v0.14.0` driver; it bundles the unmodified signed MSI in the single Windows installer wizard (see [`packaging/windows/README.md`](../packaging/windows/README.md)). The spike passed on 2026-12-26 (install under Secure Boot/VBS/HVCI; prototype created/feed/destroyed named recording endpoints captured by `ffmpeg -f dshow`); implementation and the owner's manual Discord test remain. After sign-off SAR is the sole Windows microphone path with no Option A/VB-Cable runtime fallback; FR-002 Option B (`sinks/win-vmic`) stays experimental.
- **Protocol/QR (implemented slice):** an additive local pairing flow (`paw-pair:1` QR offer + `PAWPAIR/1` token request on an ephemeral host listener) now bridges "phone scans desktop QR" to the existing phone-as-server TCP 4699 session; both specs, `proto` tests and the clean-room scanner cover it. Multi-device QR pairing/reconnect semantics remain future work; keep pairing local-only, never log tokens/QRs, and never carry the session passcode in the QR.
- **Device name:** the Android app adds a device-name setting, persists it, and uses it in the `0x01` name field (bounded byte array, NUL-padded, no relying on NUL in parsers). The host validates and applies the `P.A.W: ` prefix; check Windows camera/mic friendly-name constraints and branding against `brand/guidelines.md`.
- **Resource bounds:** cap concurrent devices/configurable; each device adds a decoder, queues, an audio path and SHM; preview/decoding must stay responsive. Clean up stale SHM/registry entries for crashed/disconnected devices on startup/disconnect.

### Risks / open questions

- **Very large scope.** FR-005 spans protocol/discovery, Android scanner, multi-session host, multi-instance Windows virtual cameras and a Windows virtual audio endpoint mechanism. Consider a phased implementation (multi-session + device list → QR pairing → per-device camera endpoints → per-device mic endpoints) or sub-FRs while keeping this as the umbrella request.
- **Virtual microphone dependency.** Without a shipped multi-endpoint virtual audio device, automatic per-device virtual microphones are not feasible; a single VB-Cable cannot represent multiple named microphones. FR-005A selects the Microsoft-signed Synchronous Audio Router host client as the Windows path: the `v0.14.0` spike passed on 2026-12-26 and the single-installer bundling/licensing decision is recorded in [`packaging/windows/README.md`](../packaging/windows/README.md). Once the automated checks and owner's Discord test pass, SAR is the sole Windows microphone path; **no Option A/VB-Cable fallback** is kept (missing/broken SAR surfaces an actionable error). FR-002 Option B stays experimental.
- **MF virtual camera registration/admin.** MFCreateVirtualCamera registration and the elevated COM/DLL install may limit runtime creation of arbitrary named cameras; choose a design that avoids per-device UAC and verify on Windows 11 22H2+ and Windows 10 fallback.
- **QR direction & security.** Changing connection direction/adding a pairing handshake must not break existing discovery; the QR contains pairing information that must expire and not leak the passcode; the passcode gate remains plaintext-compatible (documented).
- **Naming and brand.** The requested literal prefix `P.A.W: ` should be checked against `brand/guidelines.md` (P.A.W. identity); Windows friendly-name length/duplicate behaviour and localization need testing.
- **Device/session limits.** The number of connected devices, CPU/GPU decoding load and audio endpoint proliferation need practical caps and UI feedback.

---

## FR-005A - Synchronous Audio Router host client for automatic Windows virtual microphones

### Summary

Make Synchronous Audio Router (SAR) the Windows virtual-microphone mechanism for
P.A.W.: the host implements its own clean-room **SAR host client** from the MIT
`driver/docs/behavior.md` contract, creates one named recording endpoint per
connected device (`P.A.W: <device name>`), and feeds decoded 48 kHz mono PCM
into it. The single P.A.W. Windows installer bundles the official, unmodified
Microsoft-signed SAR `v0.14.0` (or later) MSI and presents the upstream
licenses/notices in the installation wizard. Once SAR passes the remaining
reliability checks (including the owner's manual Discord test), SAR is the
**only** Windows virtual-microphone path: there is **no Option A/VB-Cable
fallback** at runtime.

### Current behavior

- FR-002 Option A routes phone audio to a user-installed signed virtual cable
  (VB-Cable/VoiceMeeter/Virtual Audio Cable) and asks the user to pick the
  cable's capture endpoint in the meeting app. FR-005 multi-device endpoints do
  not exist yet; a single VB-Cable cannot represent multiple named microphones.
- The host's existing audio path decodes Opus 48 kHz mono PCM and plays it
  through `cpal` to an output device; `AudioShmPublisher` mirrors PCM for the
  experimental native `sinks/win-vmic` driver (Option B, not installed/signed).
- No SAR host client exists in the repository. The 2026-12-26 feasibility spike
  (throwaway prototype outside the repo, not merged) verified signed SAR
  `v0.14.0` installed under Secure Boot + VBS/HVCI and created/fed/destroyed
  named recording endpoints (`P.A.W: Spike A/B`) captured by `ffmpeg -f dshow`;
  see [`WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md`](WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md).
- The Windows setup currently bundles VB-Cable behind explicit consent; there
  is no single-wizard SAR installation or license/notice flow for SAR.

### Problem

Per-device microphones need automatically named, independently created and
removable Windows capture endpoints without per-device UAC or manual routing.
SAR's signed kernel driver provides them through a host-created shared section
and register table, but P.A.W. must implement the user-mode host side, manage
it per device, feed it correctly from the session audio path, install it
without extra user downloads, and prove it is reliable enough to be the sole
microphone path.

### Goals

1. One clean-room host client implementation from the MIT behavior spec (no
   GPLv3 `SarAsio` code), owning SAR control handles/sections and endpoint
   lifecycle per connected device.
2. Each connected device with microphone enabled gets its own recording
   endpoint named `P.A.W: <device name>` (FR-005.8 naming/sanitization/uniqueness
   rules apply), appearing in Windows/WASAPI/DirectShow and selectable in
   meeting apps.
3. Decoded phone audio routes directly to the device's SAR endpoint at 48 kHz
   mono PCM; per-device mic mute/enable is independent and bounded; RX never
   blocks on the SAR client.
4. Single P.A.W. Windows installer/wizard ships the unmodified signed SAR
   package, shows the license/notices in-flow, and configures everything; no
   separate SAR download or manual setup.
5. Reliability: endpoint creation/removal, host crash cleanup, audio continuity
   (no glitches/dropouts), latency, and Windows 10/11 compatibility are proven
   by automated tests/VM matrix; Discord manual verification signs off before
   removing the old path.
6. End state is **SAR only** for Windows virtual microphones: no runtime
   fallback to Option A/VB-Cable or Option B if SAR is missing/fails — surface
   an actionable error instead (a one-time repair/install flow, not a silent
   reroute).

### Non-goals

- Reviving FR-002 Option B (`sinks/win-vmic`) as a shipping driver, or owning
  our own Microsoft attestation/HLCP submission in this sub-FR.
- Copying, linking or modifying GPLv3 `SarAsio`/`SarConfigure` code; patching
  or repackaging SAR binaries (signature would break).
- Keeping VB-Cable/Option A as a runtime fallback after SAR adoption; a
  separate transitional release may still carry Option A until this sub-FR
  passes sign-off.
- ASIO/DAW routing features, per-app routing rules, or SAR's ASIO host side.
- Android sender changes (audio stays the existing 48 kHz mono Opus stream).

### Requirements

#### Host client and driver contract

- **FR-005A.1 - Module boundary.** Implement the host client in a Windows-only
  Rust module/crate owned by the audio/sink layer (for example
  `crates/sinks/src/sar/` with a pure, testable protocol/state module plus a
  narrowly scoped `windows-sys` FFI helper using `DeviceIoControl`, `SetupDi*`
  device-interface enumeration and `CreateFile`/events). Keep `host`/`ui` free
  of `unsafe`; provide a non-Windows stub so the workspace still builds. Follow
  the repository's fenced-unsafe and lint rules.
- **FR-005A.2 - One control handle per device endpoint.** Open the SAR control
  interface (`{C16E8D6C-C4CC-4C76-B11C-79B8414EA968}` / reference
  `{0EB287D4-6C04-4926-AE19-3C066A4C3F3A}`) separately for each device.
  SAR has no request to remove one endpoint from a control handle — closing the
  handle withdraws everything created by that open — so per-device handles
  make disconnect/close remove only that device's endpoint and section. Handle
  open failure/crash of one device must not affect others. Open/access must
  work without per-endpoint UAC (single elevated install wizard only).
- **FR-005A.3 - Layout and endpoint creation.** Per handle: set buffer layout
  once (48,000 Hz, `sampleSize=2` PCM16, mono endpoint per layout; e.g. 65,536
  bytes audio area = one cell plus the 64 KiB register table, 10 ms period =
  960 bytes, `minimumFrameCount` e.g. 4), then create one recording endpoint
  (type 1) at index 0 with unique safe `id` and UTF-16 `name` <=63 characters.
  Handle asynchronous `STATUS_PENDING` creation and report failures per device
  (bounded retry/backoff, index cleanup, no panic/hang). Endpoint display name
  follows FR-005.8/FR-005.9 including `P.A.W: ` prefix, sanitization, 63 UTF-16
  limit truncation and deterministic duplicate disambiguation; id is unique,
  stable per device/reconnect, and contains no `\` or `/`.
- **FR-005A.4 - Section/register safety and clocking.** Map and own the shared
  section per device; validate every register read against section bounds
  (`bufferOffset + bufferSize <= registerBase`, `bufferSize > 0`,
  `activeChannelCount` 1..32, `positionRegister < bufferSize`, valid
  `notificationCount`), use the generation double-read consistency rule, and
  treat clients' register writes as untrusted. Drive periods from the host
  clock (one scheduler/tick per device or shared timetable, 10 ms target),
  wrapping copies at `bufferSize`, advancing `positionRegister` by
  `periodSizeBytes * activeChannelCount`, and signaling registered notification
  events at buffer end/middle per `notificationCount` while matching the
  stream generation counter (ignore the running bit for event matching; close
  and drop stale handles on generation change/close).
- **FR-005A.5 - Notification-event pump.** Issue and reissue pending "wait for
  notification events" requests per handle on a dedicated thread/IO loop,
  receive the process-local event handles (`associatedData` index/generation),
  close old handles, and wake streams correctly. Cancellation on handle close
  must not hang the worker; handle shutdown is idempotent.
- **FR-005A.6 - Per-device audio path and lifecycle.** Tap the existing
  decoded 48 kHz mono PCM per session into a small bounded per-device ring
  (RX/decoder never blocks); the SAR clock thread copies one period at a time,
  filling silence on underrun and dropping/overwriting by a documented bounded
  policy on overflow. Microphone toggle (button 10/echo state) and per-device
  enable/disable are independent: decide and document whether muting feeds
  silence while keeping the endpoint present or withdraws it, but disconnect
  and host exit must close that device's control handle and remove its
  endpoint without disturbing other devices. Host crash must leave no stuck
  endpoint in Windows (driver withdraws endpoints when the control handle
  closes). Optional local speaker monitoring via existing `cpal` may remain
  but is not required for the SAR capture path.
- **FR-005A.7 - Failure behavior (no fallback).** If the SAR device/driver is
  absent, service stopped, install broken or layout/create fails, show a clear
  per-device/UI error with repair guidance and do not silently route to
  VB-Cable/Option A/Option B or speakers as a microphone substitute. Keep the
  failure non-fatal to video/other devices.

#### Installation wizard and licensing (decision 2026-12-26)

- **FR-005A.8 - Single-download installer.** The P.A.W. Windows setup wizard
  bundles the official, **unmodified** SAR `v0.14.0` (or later signed) MSI so a
  user downloads only the single P.A.W. `.exe`/MSI, sees the license/notice
  screen in the wizard, consents/continues, and the wizard installs/verifies
  SAR and configures everything without a separate manual SAR download or
  discovery step. No silent kernel-driver installation outside the wizard.
- **FR-005A.9 - Signed artifact pinning and integrity.** Pin the exact SAR
  MSI SHA-256 (`cc3a22c972927ce7c0773118d79ef2e0369b700d12607aebc77959c552255de6`
  for `v0.14.0.433`) in the release build/installer; verify the MSI
  Authenticode publisher (`Itty Bitty Binaries, Inc.`) and the extracted
  `SynchronousAudioRouter.cat`/`.sys` kernel-policy signature
  (`signtool verify /kp /v`). Never rebuild, patch, repackage or modify the
  signed `.sys`/`.cat`/`.inf`/MSI. Show the verified publisher/version in the
  installer notice; bump through one pinned config after re-running the spike.
- **FR-005A.10 - Licenses, notices, source mirror and no extra restrictions.**
  Present in the installation wizard and install under the app's license
  directory: SAR `driver/LICENSE` (MIT), `COPYING.txt` (GPLv3+),
  `COPYING-V2.txt` (GPLv2+ where applicable), any upstream third-party notices,
  and P.A.W.'s own license; keep copyright notices intact and add no EULA or
  terms that restrict SAR's GPL rights. Attach the exact corresponding
  `v0.14.0` source archive (tag commit `2a83775`) to the release assets (source
  mirror) and document the pin/bump/source location in
  [`packaging/windows/README.md`](../packaging/windows/README.md).
- **FR-005A.11 - Install/upgrade/uninstall automation.** Automated VM tests
  install the single P.A.W. wizard on clean Windows 10 2004+ x64 and Windows 11
  Secure Boot/VBS/HVCI images, verify SAR driver signature/service/device and
  that endpoints work, test an in-place P.A.W. upgrade with the same/different
  SAR pin, and test uninstall/restore (no leftover driver endpoints/services
  or stale files; reboot requirements reported). Preserve existing user SAR
  installs/upgrades gracefully (detect version/signature; repair or reuse
  rather than downgrading blindly).

#### Verification and sign-off

- **FR-005A.12 - Automated audio/latency/glitch verification.** Provide a
  Windows test harness (WASAPI capture preferred, DirectShow/ffmpeg acceptable
  as a secondary check) that creates two named endpoints with distinct
  tones/audio, captures both simultaneously, verifies frequency/energy/name
  enumeration, checks continuity (no unintended silence/dropouts/glitches) over
  a soak run (e.g. minutes), and records latency (host tone position vs capture
  timestamp), CPU and memory. Define pass thresholds in the test docs; tune
  period/buffer/jitter-ring parameters against the measured results rather
  than guessing.
- **FR-005A.13 - Lifecycle/crash/cross-consumer tests.** Automated checks for
  disconnect/reconnect of one device leaving the other streaming, mic
  mute/enable independence, forced host kill during capture (no stuck endpoint,
  no BSOD; document client-app behavior during withdrawal), and WASAPI
  enumeration names. The owner performs the manual Discord/meeting-app test
  after implementation; record the result and treat it as a reliability
  sign-off gate before Option A is removed from the default Windows setup.
- **FR-005A.14 - Tests and docs.** Pure unit tests for name/id sanitization and
  disambiguation, layout/register bounds and wrap math, generation/event
  matching, ring underrun/overflow policy, and stub builds; integration
  evidence for the automated harness and VM matrix; update
  [`WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md`](WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md),
  [`packaging/windows/README.md`](../packaging/windows/README.md), FR-002/FR-005
  notes, `README.md`, `crates/sinks/README.md`, and GUI/audio docs when behavior
  or defaults change.

### UX sketch

```
P.A.W. Setup wizard
  Welcome / License & notices (P.A.W. + SAR MIT/GPLv3/GPLv2+; [Next] [Cancel])
  Installing P.A.W. host + verified Synchronous Audio Router v0.14.0 ...
  Finish  -> Host runs; Windows Sound / Discord show:
             P.A.W: Pixel 7 (microphone)

P.A.W. GUI, device row
  P.A.W: Pixel 7   Streaming 1280x720@30   Mic: enabled  [level]
  (if SAR unavailable: "Synchronous Audio Router is not installed/working.
   Run P.A.W. Setup again to repair." — no cable/speaker fallback)
```

### Acceptance criteria

- [ ] With two devices connected, each gets its own `P.A.W: <device name>`
      recording endpoint created/removed independently without per-device UAC;
      closing device A's handle leaves B running.
- [ ] Each endpoint captures the correct device's decoded 48 kHz mono PCM in a
      WASAPI/meeting app; mute/level/status are per-device; one device's
      failure does not stop the other or video.
- [ ] Single P.A.W. installer wizard bundles the unmodified signed SAR MSI,
      shows upstream licenses/notices, verifies hash/signatures, installs and
      configures SAR without a separate download; source archive is mirrored
      with the release; no SAR binaries/source are modified or copied into the
      app codebase.
- [ ] Automated latency/glitch soak test passes with documented thresholds and
      continuity evidence (two simultaneous endpoints); forced host kill during
      capture leaves no stuck endpoint/BSOD.
- [ ] Automated Windows 10 2004+ and Windows 11 Secure Boot/VBS/HVCI install,
      upgrade and uninstall tests pass; driver signature/service checks pass;
      `cargo fmt --all -- --check`, clippy `-D warnings` and workspace tests
      pass.
- [ ] Owner's manual Discord/meeting-app test passes, recorded in docs; after
      that, SAR is the sole Windows virtual microphone path and Option A
      runtime fallback is removed from the default flow (no silent rerouting
      on missing/broken SAR).
- [ ] Failure UI gives actionable repair guidance and never silently falls back
      to VB-Cable, Option B, or speakers as microphone.

### Risks / open questions

- **Interceptor-free reliability:** SAR endpoints live only while the host
  process runs; host crash closes the control handle and withdraws endpoints.
  Windows audio engine normally closes client streams, but third-party capture
  apps may lag/hang on withdrawal (observed with ffmpeg DirectShow in the
  spike) — validate WASAPI/meeting-app behavior and document it.
- **Per-device sections lock physical memory:** each device handle reserves a
  cell + register table (e.g. ~128 KiB locked); cap device count/config and
  test memory/locked-page limits under many devices.
- **Installer/wizard ownership:** bundling a signed MSI in Inno Setup and
  handling its async install/reboot/SmartScreen prompts is extra release
  engineering; test silent/interactive paths and keep one pinned artifact.
- **SAR upstream cadence/security:** only the latest SAR release is supported;
  bumping pins invalidates the old test evidence and must rerun automated/VM
  checks.
- **No fallback decision:** if SAR proves unreliable in real meeting apps,
  revisit the decision explicitly rather than reintroducing a silent cable
  fallback; the error path must be honest.

---

## FR-006 - Per-device settings accordions and multi-device preview

### Summary

With multi-device from FR-005, the settings that today apply to the one connected phone become per-device. Each device row in the device list hides its settings inside an accordion; clicking the accordion expands the current settings layout for that device only. Every device that is active in the list is shown in the preview simultaneously.

### Current behavior

- The desktop GUI assumes a single phone: one sidebar (connection, Formats, Cameras, Controls, Shared memory), one `UiSnapshot`, one preview surface, single format/camera/audio/control state (`ui/src/controller.rs`, `app.rs`, `panels.rs`, `renderer.rs`; host bridge `host/src/ui.rs`).
- All settings are effectively global because there is only one device; per-device collapsing/hiding of settings does not exist, and the preview shows one stream.

### Problem

Once multiple devices are connected, a single global settings panel is ambiguous and error-prone (changing a control must target the right phone), and showing every device's settings at once would clutter the GUI. Users also need to see all active streams at once to know what each phone is capturing.

### Goals

1. Each device owns an independent settings state/action scope; controls affect only that device.
2. Device settings live in a collapsed accordion per device row and expand on click to the current settings layout (including FR-004 resolution/FPS dropdowns, codec, camera, audio/mic, controls, battery, stats/log).
3. Every active device is visible in the preview area at the same time, labelled by device.
4. Single-device behavior remains functionally equivalent (expand the accordion to use the same controls).

### Non-goals

- A global settings panel for all devices, or applying one setting to multiple devices at once.
- Changing the wire/control semantics; FR-006 routes the same `0x0b`/`0x10`/`0x12`/`0x19` commands per device.
- Multi-device compositing/mixing into one virtual output (FR-005 keeps per-device endpoints).
- Redesigning individual controls beyond grouping them under accordions and supporting per-device state.

### Requirements

- **FR-006.1 — Per-device settings state.** Identify each device in the list by a stable id (UID/connection id) and keep independent settings per device: format selection (FR-004 Resolution/FPS dropdowns), codec, audio output/microphone route, camera selection, zoom/focus/exposure/white-balance controls, microphone toggle, battery readout (FR-001), stats/activity log and virtual camera/mic endpoint info (FR-005). Changing a setting sends the corresponding command only to that device's session; no shared mutable global settings.
- **FR-006.2 — Accordion per device.** Every device row has an accordion control (header/chevron button). All device settings start collapsed; clicking toggles that device's settings panel open/closed (multiple devices may be open independently). Collapsing hides only the settings UI: the stream/virtual endpoints continue, and settings are preserved. The expanded panel contains the current settings grouped as today; the collapsed header still shows compact status: effective device name (`P.A.W: <name>`), connection/active state, active format and battery if available.
- **FR-006.3 — Per-device command routing.** Every control action inside an expanded accordion carries the device id and dispatches to that device's host session/UI state; results/errors/log lines are attributed to the right device. Guarantee one device's selection never mutates another device's settings or preview.
- **FR-006.4 — Multi-device preview.** Show every active device (connected/streaming) in the preview area simultaneously, each in its own labelled tile/region (device name and status). With one active device keep the current full-size preview; with two or more use an adaptive grid/tiling (all active device tiles visible, aspect-preserving NV12 rendering, no hidden active streams). Inactive/connecting/error devices are not shown as live video; their state is clear in the list/accordion (a placeholder/status message is acceptable). If the preview area cannot fit all tiles, allow scrolling/resizing rather than dropping active devices; update per-device frames independently without blocking the UI thread.
- **FR-006.5 — Preview labels and selection.** Each tile is clearly associated with its device (name label, e.g. `P.A.W: Pixel 7`, plus status/muted indicator); clicking/expanding a device's accordion does not change the preview layout or interrupt other streams. Keep passcode/error overlays understandable in the multi-tile layout.
- **FR-006.6 — Isolation and lifecycle.** Disconnecting/removing one device removes its preview tile (or removes its live stream) and marks its list row, while other tiles/streams/accordions keep working unchanged. Errors in one device are shown in that device's row/expanded panel and tile (if active), not as a fatal global state. Reconnecting restores its tile and preserves per-device settings if known (keyed by UID; see FR-005.14), or resets cleanly with clear defaults.
- **FR-006.7 — Bounds and performance.** Decode/preview work stays bounded by FR-005's device cap; per-device video/audio queues remain bounded; GPU textures/resources are released when a device disconnects; avoid per-frame allocations or UI-freezing layout calculations. Preview scaling keeps frame aspect (no stretching).
- **FR-006.8 — Single-device regression.** With one device, expanding its accordion exposes the same controls as today (format dropdowns, codec, camera, controls, audio/mic, battery, stats/log/SHM info), preview still fills the area, and the status line/selection behavior is unchanged.
- **FR-006.9 — Accessibility.** Accordions are keyboard operable with clear expanded/collapsed state and labels; active/preview status is not conveyed by colour alone; status text is readable; tiles have accessible labels.
- **FR-006.10 — Tests and docs.** Unit/model tests for per-device settings isolation, accordion expand/collapse state, command-to-device routing, active-device preview tile set/layout decisions, and reconnect/settings behavior; update GUI README/README and manual verification with at least two connected devices using different formats and controls.

### UX sketch

```
Devices
┌ P.A.W: Pixel 7        ● Streaming   1280x720 @ 30   [ ▾ ]  (collapsed)
└─────────────────────────────────────────────────────────────┘
┌ P.A.W: Redmi Note 9   ● Streaming   1280x720 @ 30   [ ▴ ]  (expanded)
│  Format:   Resolution [1280x720 ▾]   FPS [60 fps ▾]
│            Codec [H.264 ▾]            Audio [default ▾]
│  Camera / Controls / Battery / Stats / Virtual endpoints …
└─────────────────────────────────────────────────────────────┘

Preview
┌ P.A.W: Pixel 7   ┐  ┌ P.A.W: Redmi Note 9 ┐
│   [ live video ] │  │   [ live video ]     │
└──────────────────┘  └──────────────────────┘
```

### Acceptance criteria

- [ ] With one connected device, expanding its accordion reveals the same settings as the current single-device GUI and everything works; collapsing hides settings while the stream continues.
- [ ] With two or more connected devices, every device row has an independent accordion; expanding device A shows A's settings (FR-004 dropdowns, codec, camera, audio/mic, controls, battery, stats/log) and changing resolution/fps/codec/torch/mic on A affects only A, not B.
- [ ] Every active device is visible in the preview at the same time with its device label; with one active device the preview remains full-size; with 2+ active devices an adaptive grid shows all active tiles; inactive devices are not shown as live.
- [ ] Disconnecting/removing one device removes its preview tile/status while other devices keep streaming and their accordions keep their state; an error in one device does not hide or stop others.
- [ ] Accordions are collapsed by default, toggle independently, are keyboard accessible, and preserve settings across collapse/expand; status is not conveyed by colour alone.
- [ ] Per-device settings persist across reconnect (if FR-005 persistence is implemented) or reset cleanly and visibly; preview rendering does not block the UI and releases resources on disconnect.
- [ ] Model/unit tests cover per-device isolation, accordion state, tile visibility/layout and command routing; manual two-device verification is documented.

### Technical notes

- **Bridge and state model:** `host/src/ui.rs` (`UiSnapshot`/`ControlCommand`) and `ui/src/controller.rs` (signals such as `formats`, `selected`, `phase`, `last_error` and log lines) are single-device today. Introduce a device-scoped snapshot list/map (device id + per-device snapshot fields) and device-scoped commands; keep `UiSnapshot`/`ControlCommand` as the only GUI bridge contract, updated in sync with host/UI.
- **UI structure:** current single sidebar panels in `ui/src/panels.rs`/`app.rs` become a device list where each row renders an accordion containing the existing panels bound to that device's state; reuse `widgets.rs`/`model.rs` formatting helpers (`format_fps`, `SelectedInfo`, battery label, etc.) per device. Keep layout in pure/model functions where possible for tests (`ui/tests/model_tests.rs`).
- **Renderer:** `ui/src/renderer.rs` currently renders one NV12/wgpu preview; add multi-tile composition (per-tile texture/UV/scaling and device label) or multiple preview views sharing GPU resources, releasing textures on device removal. Keep the preview's NV12 pipeline (no CPU copies if avoidable) and bounded resources.
- **Per-device host fields:** every field needed by the accordion/preview must come from that device's session snapshot: `formats` (FR-004), selected format/codec/audio, phase/error, camera list/current, control values, battery (FR-001), audio summary/mic status, stats/log tail, virtual endpoints (FR-005). Log lines/errors carry a device id so they render under the right accordion.
- **Ordering/identity:** keep a stable ordering of device rows/tiles (connection order or stable id) so accordion/tile positions do not jump when frames/status updates arrive; disambiguate duplicate names as in FR-005.9.
- **Dependencies:** FR-006 depends on FR-005's multi-session host bridge and FR-004's dropdowns; it can be developed against synthetic multi-device snapshots before the full host work lands if needed.

### Risks / open questions

- **Performance with many streams.** Decoding and previewing several 1080p/60 streams plus audio endpoints is CPU/GPU heavy; rely on FR-005's device cap, consider per-tile preview downscaling, and test on realistic Windows hardware. Measure rather than assume.
- **Accordion default/open behavior.** The request says settings are hidden in accordions and shown on click; decide whether the first active device may auto-expand for discoverability or all stay collapsed (single-device users then need one click to reach settings). Keep consistent and document.
- **Audio monitoring/mixing per device.** Each device has its own virtual mic endpoint, but what desktop speakers should play when multiple devices are connected (none/all/mix/selected device) is a product decision; per-device mute and routing must be clear and not feedback into microphones.
- **Preview layout for many devices.** Grid vs scrolling vs resize; tile label/controls; how passcode prompts, errors and battery warnings fit in a multi-tile UI.
- **Persistence and identity.** Restoring settings by UID vs name; duplicate/empty names; what happens to stored settings when a device is removed.

---

## FR-007 — Auto-reconnect and manual Wi-Fi ↔ USB/ADB transport selection with stable device identity

### Summary

Remember every phone by a stable, install-persistent 128-bit device identity, automatically reconnect when a session drops, and let the **user choose** which available transport/candidate to connect to or switch to between Wi-Fi and USB/ADB. The device's identity — not its IP address, port or USB serial — is the key used to recognize it across transports, so after a user selects USB/ADB (or Wi-Fi) for the same phone, the host resumes that phone's settings and virtual camera/mic endpoints instead of showing a new device. The host never automatically switches transports behind the user's back.

### Current behavior

- **Android identity.** The clean-room sender's `SenderService.loadOrCreateUid()` generates a random 16-byte UID on first run and persists its 32-hex form in SharedPreferences (`uid`); the reference v2.9.7 sender stores a `UUID.randomUUID()` split across `pref_id0`/`pref_id1` in SharedPreferences (see `ANDROID_PROTOCOL_SPEC.md` §2). Both expose the same 16 bytes in the `0x01` device block, as the 32-hex DNS-SD instance name, and inside the UDP 4698 / TCP 4697 device blocks. The value survives normal restarts and app updates, but uninstall, clearing app data or a factory reset generates a new one; backup/device transfer could copy it to another device if not excluded.
- **Host discovery.** `phone-as-webcam-transport` already keys discovered peers by UID and merges DNS-SD, UDP multicast and ADB peers (`adb.rs` reads the phone's device block through a forwarded 4697 port and records the UID). The ADB watcher can forward 4697/4699 and track serials, but the session layer has no persistent device record that uses this key across transports.
- **Session lifecycle.** `host/src/session.rs` makes one connection attempt chosen by the GUI or CLI (`Connect`, `--connect`, `discover --connect-uid`). On a drop, timeout or network change the session ends/errors and the GUI returns to idle; the user must reconnect manually. Disconnect/Stop is terminal. There is no retry supervisor and no transport picker showing all available candidates for one device; the GUI assumes one fixed endpoint field.
- **Endpoints.** The current single session publishes one fixed SHM name / one virtual camera and has no per-device endpoint registry; FR-005 introduces per-device endpoints and FR-006 the per-device UI. Manual transport switching must build on (or design for) that registry from the start.

### Problem

Wi-Fi is occasionally unstable or changes networks, while a USB cable may be plugged in later or removed after a session starts. Today the host treats each endpoint as a different connection attempt: the user must find and click Connect again, re-enter settings, and the phone may get new virtual endpoints or be treated as a second device. At the same time, automatically moving between Wi-Fi and USB/ADB is undesirable: the user may deliberately choose a transport for privacy, network policy, bandwidth or stability. The host needs a reliable identity so it can tell "same phone, different path" from "different phone", and a clear user selection for which path to use.

### Goals

1. Give each phone one stable, unique, documented device identity that does not change when the user renames it, switches camera/format, or changes transport.
2. Automatically reconnect an active/remembered device after an unexpected disconnect on the **selected transport**, with bounded exponential backoff and visible status.
3. Show all available transports/candidates for the same device (Wi-Fi endpoint(s), USB/ADB serial/forwarded port) and let the user explicitly choose which one to connect or switch to; switching preserves identity, endpoint names and settings.
4. Never duplicate sessions, decoders, SHM writers or virtual camera/mic endpoints during reconnect or a user-requested transport switch; keep other devices independent (FR-005).
5. Keep the existing passcode gate and local-first/security model intact: identity is a routing key, not authentication.

### Non-goals

- Automatic failover or an automatic transport preference (USB-first/Wi-Fi-first): when the selected transport fails, the host retries that selection and waits for the user to choose another candidate; it must not silently switch.
- Cloud/internet rendezvous, accounts, or connecting devices across different networks.
- Deriving identity from IMEI, serial number, Bluetooth/Wi-Fi MAC or another restricted hardware identifier; no "guaranteed unique across factory resets" claim.
- NAT traversal, tunnelling, or new transports beyond the existing Wi-Fi TCP session and ADB port forwarding (iOS USB discovery belongs to FR-010).
- Making UID a secret or auth bypass; a fresh TCP session still answers `0x17` with the passcode when one is configured.
- Zero-frame-loss switching; a short user-requested handoff gap (target ≤ 5 s after the selected candidate is reachable) is acceptable.

### Requirements

#### Stable device identity

- **FR-007.1 — Canonical identity.** The existing 16-byte UID in `0x01` remains the wire identity. The clean-room Android sender generates it once with a CSPRNG (`SecureRandom`, 128 bits) on first run and persists it in app-private storage that survives restarts and app updates. It must not be derived from hardware identifiers (`IMEI`, `MAC`, serial) or `ANDROID_ID`, and must not depend on display name, locale, camera selection, format, port or transport.
- **FR-007.2 — Lifecycle boundaries.** Document the exact reset boundaries: clearing app data, uninstall/reinstall, or factory reset creates a new identity (old device settings/endpoints become orphaned and are cleaned or offered for removal). Exclude the identity from Android Auto Backup/device-to-device transfer (for example `noBackupFilesDir` or backup-exclusion rules) so restoring a backup on another phone cannot duplicate the same ID. Provide an explicit advanced "Reset device identity" action only as an opt-in that warns about re-pairing.
- **FR-007.3 — Uniqueness and collision handling.** 128 random bits provide negligible collision probability; treat collisions as an error, not as the same device. If two live transports/devices report the same UID at once, never merge them silently into one endpoint: log/surface a duplicate-identity warning and keep separate connections or reject the ambiguous second claim deterministically. Update both protocol specs (and the clean-room sender's docs) to state the UID persistence contract; the wire layout does not change.

#### Automatic reconnect (selected transport only)

- **FR-007.4 — Retry supervisor.** After an unexpected drop, timeout, TCP error or in-band failure for a device that was connected (or is remembered/reconnecting), the host keeps a supervisor that retries the **currently selected transport/candidate** automatically without user action. Use bounded exponential backoff with jitter (suggested 0.5 s, 1 s, 2 s, 4 s, 8 s, 15 s, 30 s cap), attempt counters and timers driven off the session/transport event loop — no busy loop, blocking sleep or RX stall. Explicit Disconnect/Stop/Remove/Quit cancels retries immediately; a manual **Retry now** resets the delay. If the selected transport is unavailable (for example Wi-Fi interface gone or ADB serial offline), surface the reason and keep retrying that selection rather than choosing another candidate.
- **FR-007.5 — Re-negotiation.** Every reconnect opens a fresh TCP session and re-runs discovery/handshake: answer a fresh `0x17` challenge with the configured/remembered passcode (prompt or focus the window if it is missing rather than bypassing auth), refresh `0x0a`/`0x18`, and restore the previous format/codec/camera/settings if still advertised; otherwise fall back deterministically as FR-004/FR-006 define and show the fallback. Reconnected identity enables FR-006 per-device state restoration.
- **FR-007.6 — Scope of retries.** GUI/daemon-style sessions retry by default while the app is running, on the user-selected transport only. Preserve the bounded one-shot behavior of `phone-as-webcam --seconds` for scripts/tests; expose a `--reconnect` (or equivalent) switch for CLI users who want the supervisor there. Add a clear per-device state (`Reconnecting on Wi-Fi (attempt N, next in Xs)`, selected transport, last error, available alternatives) and let the user cancel/stop.

#### Manual Wi-Fi ↔ USB/ADB transport selection

- **FR-007.7 — Transport-independent endpoint index.** Maintain known candidate endpoints per UID: IP/host:port from DNS-SD/UDP/direct config, plus ADB serial and locally forwarded port learned from the ADB watcher's 4697 device block. Matching always uses the UID learned from `0x01`/device-info, never the IP/port/serial/name alone. A changed IP or new local ADB forward port updates candidates for the same identity and appears in the user's candidate list.
- **FR-007.8 — Explicit user choice (no automatic failover).** The GUI device row/accordion (FR-006) and CLI status must list the available transport candidates for that device (e.g. `Wi-Fi 192.168.1.8:4699`, `USB/ADB <serial> → 127.0.0.1:14699`) and let the user select which one to use. Remember the last user-selected transport per device (keyed by UID) as the reconnect target and initial choice when that candidate is still valid, but **do not** automatically select another transport when the chosen one drops or when a new transport for the same phone appears. If the active Wi-Fi path fails while USB/ADB is present, the host may keep retrying Wi-Fi and show the USB candidate; connecting or switching requires an explicit user action.
- **FR-007.9 — User-requested switch/handoff.** When the user chooses another candidate for the same device, perform a controlled switch: establish the new session before stopping the old one when practical (or stop-and-connect with a short bounded gap), preserve the device UID, settings and endpoints, and close the old transport even if the new attempt fails. During a switch only one active video/audio publisher owns the device's endpoints at a time (FR-007.10). Update the selected-transport state only on user choice (and persist it), not on transport failure; label the action clearly (Connect/Switch).
- **FR-007.10 — ADB hygiene.** Use the existing watcher/forwarder; create/remove only forwards owned by the host and never run `adb kill-server`. Handle unauthorized/offline/MIUI USB states as actionable states in the candidate list. Clean up forwards on manual switch away from ADB, disconnect and exit.
- **FR-007.11 — No duplicate state.** During a user-requested switch only one active video/audio publisher owns the device's endpoints at a time. Tear down the old decoder/queues/publisher before the new one publishes (or atomically swap under the device supervisor) so no two SHM writers or duplicate virtual camera/mic entries appear; reuse the same per-device endpoints/SHM names from FR-005 and preserve FR-006 settings. If the new selected transport fails, keep/clean up the old transport state deterministically and let the user retry or pick another candidate — never silently fall back to a different transport.

#### Security, tests and docs

- **FR-007.12 — Identity is not authentication.** A matching UID never skips `0x17`/passcode authentication or bypasses FR-005 pairing rules. Do not treat UID as a secret, do not log passcodes, and avoid logging real UIDs in committed artifacts; redact per FR-006/privacy rules. Note that an unauthenticated LAN peer can spoof a UID — passcode/pairing remains the trust gate.
- **FR-007.13 — Tests and docs.** Add pure tests for identity persistence/reload (including malformed stored values), candidate matching by UID across transports, deterministic backoff/jitter with a fake clock, explicit transport selection/persistence, user-requested switch/handoff transitions, **no-auto-failover behavior when another candidate appears or the selected one fails**, duplicate-UID detection and endpoint-reuse/no-duplicate guarantees. Manual/integration checks with a real Android phone: connect over Wi-Fi, drop Wi-Fi while USB is attached → host stays reconnecting Wi-Fi and exposes USB candidate, only user selection moves to USB and resumes the same device/endpoints; select Wi-Fi again; stop/cancel retries; passcode-protected reauth; two-device isolation if FR-005 landed. Update `README.md`, `android/README.md`, both protocol specs' identity notes, `IMPLEMENTATION_PLAN.md` and `SECURITY.md` if the threat model text needs the spoofing caveat.

### UX sketch

```
P.A.W: Pixel 7   Reconnecting on Wi-Fi… (attempt 3, next in 4 s)
  Selected: Wi-Fi 192.168.1.8:4699   Last error: connection timed out
  Available transports for this device:
    (•) Wi-Fi 192.168.1.8:4699              [ Retry now ]
    ( ) USB/ADB s/n d99ec650 (127.0.0.1:14699)  [ Switch to USB/ADB ]
  [ Disconnect ]

After the user chooses USB/ADB:
P.A.W: Pixel 7   ● Connected via USB/ADB (same device)   1280x720 @ 30
  Switched by user from Wi-Fi · virtual camera/mic unchanged
```

### Acceptance criteria

- [ ] The clean-room sender keeps the same 16-byte UID across app restarts/updates, name changes, camera changes and transport changes; the value is generated once with 128-bit randomness, is not derived from hardware identifiers, is excluded from backup, and its reset boundaries are documented in code/docs.
- [ ] With a phone connected over Wi-Fi, dropping Wi-Fi while USB/ADB is also available leaves the host retrying the selected Wi-Fi candidate and showing the USB/ADB candidate; it **does not automatically connect or switch to USB/ADB**. After the user explicitly selects USB/ADB, the host resumes the same device entry, settings and virtual endpoints (no second device, no duplicate camera/mic).
- [ ] Selecting a different candidate for the same UID performs a controlled user-requested switch; no duplicate sessions/SHM writers/endpoints; switching back to Wi-Fi works; the selected transport persists per device.
- [ ] If the selected transport is unavailable, status shows attempts/backoff, the selected transport reason and available candidates; manual Retry/Cancel works; a new candidate appearing never triggers an automatic connection/switch.
- [ ] Explicit Disconnect/Stop cancels retries; a passcode-protected phone still requires a valid `0x17` reply after reconnect; UID spoofing does not bypass auth.
- [ ] Duplicate live UID claims are surfaced deterministically and never silently merge two phones into one endpoint; candidate endpoints update when IP/ADB port changes.
- [ ] CLI one-shot `--seconds` behavior is unchanged by default; reconnect is opt-in for CLI; GUI auto-reconnect works on the selected transport with hidden/background UI.
- [ ] Pure tests (including the no-automatic-failover assertion) and real-device Wi-Fi/USB selection evidence are included; docs/spec identity notes updated; no duplicate endpoints or leaked ADB forwards on failure/exit.

### Technical notes

- **Touch points:** `android/app/src/main/java/dev/phoneaswebcam/sender/SenderService.kt` (`loadOrCreateUid`, persist/migrate UID, backup exclusion), `Discovery.kt` (UID hex advertisement), both protocol specs (UID contract), `crates/transport/src/{adb,peers}.rs` (existing UID-keyed peer merge and ADB serial/forward handling), `crates/host/src/{session,ui,args}.rs` (supervisor/retry state, candidate transport list + selected transport state, device-scoped snapshot/status), and FR-005's device manager/endpoint registry.
- Prefer pure `ReconnectPolicy` / `DeviceEndpointIndex` / `TransportSelection` state machines (clock-injected) feeding session attempts; selection is stored per device UID and only changed by user action (or initial user Connect/CLI `--connect`). Keep all retry work off RX/UI threads and bounded. Reuse the existing session function per attempt; do not leak threads on cancel. Handle ADB forward port allocation/cleanup centrally.
- On Android, if the existing SharedPreferences UID is present, keep it (wire continuity) and move/ensure a no-backup copy; invalid/empty stored value regenerates once and logs an error without leaking the value. The reference v2.9.7 persistence behavior cannot be changed; document that clearing its data changes its UID too.
- This is not a wire-layout change; if a future extension adds explicit transport-selection metadata, both specs + proto tests + compatibility note are required first.

### Risks / open questions

- **"Never changes" vs OS reset.** No privacy-respecting app-scoped ID can survive uninstall/factory reset without hardware identifiers; the request is implemented as a durable install identity with explicit reset boundaries and excluded from backup. Confirm that is acceptable or revisit if a user-visible identity-reset flow is desired.
- **ADB availability.** USB debugging must be enabled/authorized; MIUI and some OEMs restrict ADB; USB tethering without ADB is not the same path. iOS has no ADB (FR-010).
- **Manual switching UX.** Users may expect automatic fallback when Wi-Fi dies; clearly label the candidate list and keep Retry/Switch actions visible. Test consumer apps when switching transports.
- **Security expectations.** UID is spoofable on a LAN; passcode/pairing remains required and the threat model should say so.
- **Reference sender identity.** Its UID can change when app data is cleared; that is outside clean-room control.

---

## FR-008 — System tray, global hotkeys and background mode

### Summary

Turn the desktop GUI into a proper background-capable tray application: closing the window can keep streaming in the tray, the tray menu exposes the main actions and status, and configurable system-wide hotkeys toggle streaming, mute the microphone and show/hide the window even while another application has focus. Explicit Quit remains the only action that terminates the process.

### Current behavior

- `crates/ui/src/app.rs` uses nsh's `desktop::set_tray(...)` to show a minimal tray icon with a single **Quit** item; `desktop::on_app_quit` stops the session and waits briefly for cleanup. Closing the window follows the same nsh quit path, so the app exits and the session stops.
- The GUI is Windows-only (`nsh-platform-windows`), has no background/close-to-tray mode, no rich tray menu, no status reflected in the tray, and no global hotkeys. Its controls live in the single window; there is no single-instance guard. FR-005/FR-006 will add multi-device controls; FR-008 should route any tray actions through the same per-device controller.

### Problem

Users run a webcam sender during meetings and often minimize or hide the window; exiting when the window closes kills the camera feed. Opening the GUI to mute the microphone or stop streaming interrupts other work, and there is no way to use the app from the tray or a keyboard shortcut. Conversely, a background app must not leave ghost processes, duplicate instances, leaked hotkeys or a hidden session the user cannot stop.

### Goals

1. A complete tray icon/menu/tooltip that reflects real connection/stream state and exposes Show/Hide, Stop/Start streaming, Mute/Unmute mic, device selection when applicable, and explicit Quit.
2. A background mode where closing the window hides it to the tray while streaming, audio and virtual endpoints keep running.
3. User-configurable system-wide hotkeys for at least show/hide window, toggle streaming and toggle microphone mute, with conflict/failure feedback and persistence.
4. One lifecycle and command path: tray, hotkeys and window controls all go through the same controller/UI bridge commands, with no duplicate instances or silent state drift.

### Non-goals

- Auto-start at login, installer creation or scheduled tasks (can be a later follow-up).
- A background Windows service or running without a logged-in desktop session.
- Low-level keyboard hooks/keyloggers, macros, or app-specific automation beyond registered hotkeys.
- Redesigning the existing panels except for the per-device tray/action mapping required by FR-005/FR-006.
- Cross-platform tray/hotkey implementations in this FR; FR-010 defines the platform abstraction (FR-008 should use it from the start where practical).

### Requirements

- **FR-008.1 — Tray icon and menu.** Keep a persistent tray icon while the app runs, using an P.A.W. asset from `brand/` (per `brand/guidelines.md`). The context menu and tooltip show live state: app/device status (idle/connecting/streaming/reconnecting/error, and transport if FR-007 is present), connected device name(s) and active format when available, plus actions **Show/Hide window**, **Start/Stop streaming** (Connect/Stop using the last saved connection configuration when idle), **Mute/Unmute microphone** (enabled only when a session is active; sends button 10 and follows echo state), device selection for multi-device (FR-005/FR-006), and **Quit**. Disable actions that cannot run in the current state rather than failing silently; menu labels/state refresh from the controller and are not colour-only signals.
- **FR-008.2 — Background mode and close behavior.** Add a persisted preference for closing the window: **Hide to tray / keep streaming** vs **Quit application**. When hide-to-tray is active (and in background mode), the window hides while the active session, decoding, audio and virtual camera/mic keep running; the preview may pause rendering while hidden to save CPU/GPU but the video sink/SHM path must continue publishing. Tray Show/double-click restores the window. **Quit** from the tray/menu/window (or the quit preference) performs the existing clean shutdown (`Stop`, bounded wait, join/reap), releasing sessions, SHM, tray icon and hotkeys. If no session is active, hiding still leaves the app available in the tray until Quit.
- **FR-008.3 — Global hotkeys.** Let users configure OS-registered global hotkeys (persisted per user) for at least: show/hide window, toggle streaming (Connect/Stop using the remembered configuration), and mute/unmute microphone; optionally add switch-to-next-device/toggle mirror if exposed. Hotkeys must be blank/disabled by default or use clearly documented defaults that are checked for conflicts; include a key-capture UI that does not fire its own hotkey while being configured. Registration failures/conflicts with other applications must be shown explicitly (which action failed and why) and never silently swallowed; changing/clearing bindings unregisters the old hotkey; all hotkeys unregister on quit. Use documented OS hotkey APIs (for example `RegisterHotKey`/`UnregisterHotKey` on Windows), not low-level keyboard hooks.
- **FR-008.4 — Single command/lifecycle path.** Tray actions and hotkeys dispatch through the same UI controller/backend commands as window controls (device-scoped where FR-005/FR-006 apply), with current state available whether the window is visible or hidden. Tray/hotkey state updates the visible UI if shown. Guard against double actions while connecting/stopping; hotkeys pressed while the passcode dialog is needed should focus/show the window or report clearly rather than hanging. Enforce a single running app instance per user (focus/show the existing window instead of spawning a second tray icon/session) with a clear mechanism and test.
- **FR-008.5 — Feedback and errors.** Hotkey/tray actions produce subtle confirmation (tray tooltip/menu state update, and optionally an OS notification for connect/disconnect/errors when hidden), without noisy per-frame notifications. Errors (failed connect, microphone unavailable, hotkey conflict) remain visible in the UI/log and, when hidden, are surfaced via tray/notification or by showing the window.
- **FR-008.6 — Persistence and platform.** Persist the close-to-tray preference, hotkey bindings and last-used tray/device selection per user; load them safely (invalid/corrupted config falls back to defaults). Keep tray/hotkey code behind a small platform integration layer so FR-010 can supply Linux/macOS backends; if a platform lacks tray/global-hotkey support, explain the limitation and fall back to normal window close behavior instead of crashing.
- **FR-008.7 — Tests and docs.** Add pure tests for action/tray-menu state mapping, hotkey parsing/validation/conflict reporting, close-to-tray decision and single-instance/action deduplication; manual Windows checks: close window → tray keeps streaming and virtual camera works, tray menu actions match states, hotkeys work while another app is focused, conflicting binding shows an error, second launch focuses the first, Quit stops everything and removes the tray/hotkeys. Update `README.md` and `crates/ui/README.md` (and any tray/hotkey docs) with the preference, default bindings and limitations.

### UX sketch

```
Tray menu
  P.A.W · Streaming · P.A.W: Pixel 7 · 1280x720 @ 30
  Show window
  Stop streaming
  Mute microphone
  Devices ▸
  Quit

Settings · Hotkeys
  Show / hide window     [ Ctrl+Alt+W  ]  [ Clear ]
  Toggle streaming       [ Ctrl+Alt+S  ]
  Mute microphone        [ Ctrl+Alt+M  ]
  Close button           ( ) Hide to tray   (•) Quit application
```

### Acceptance criteria

- [ ] With hide-to-tray enabled, clicking the window close button hides the window while streaming/audio/virtual camera continue; the tray icon remains and Show restores the window; Quit stops the session and exits cleanly.
- [ ] Tray menu reflects live state (idle/connected/device/format) and its Start/Stop, Mute/Unmute and Show/Hide actions affect the same session as the window controls; disabled states are honest.
- [ ] Configurable global hotkeys for show/hide, toggle streaming and mute/unmute work while another application has focus, update visible/tray state, and unregister on quit/change; a conflicting registration shows a clear error and no hotkey is silently lost.
- [ ] A second launch focuses/shows the existing instance instead of creating another tray icon/session; passcode-required/background reconnect behavior does not hang.
- [ ] Preferences and bindings survive restart; corrupt config falls back safely; hiding pauses only optional preview rendering, never the SHM/virtual-camera feed.
- [ ] Pure tests and manual Windows verification evidence are included; docs updated; platforms without tray/hotkey support fail gracefully.

### Technical notes

- Current tray code is in `crates/ui/src/app.rs` (`desktop::set_tray`, `desktop::tray()`, `on_app_quit`); nsh 0.10 exposes limited tray support. Verify whether nsh's tray API can host a dynamic menu/icon or add a narrowly scoped platform integration (using the same event loop/command dispatch and brand assets). Avoid low-level keyboard hooks; use `RegisterHotKey` on Windows (or the cross-platform abstraction selected by FR-010). Any new crate must be MIT/Apache-2.0 compatible and reviewed.
- Route actions through `ui/src/controller.rs`/`backend.rs` signals so tray/hotkeys share state with panels; background/hidden preview is a renderer concern (`PreviewSlot`/`Nv12Renderer`); the host session continues independently.
- Make the close-to-tray behavior a controller decision rather than scattered window code; single-instance can use a per-user mutex/lock file or window activation handoff; persist settings in the existing per-user app config/log directory.
- FR-005/FR-006 require device-scoped actions: design the tray command enum with an optional device id now so multi-device does not require a second action path.

### Risks / open questions

- **nsh tray limitations.** The current nsh 0.10 tray may only support a quit item; a dynamic menu/tooltip may require a platform crate or a follow-up when nsh supports it. Validate early on Windows.
- **Hotkey conflicts.** Default hotkeys can clash with OS/IDE/meeting shortcuts; prefer unset defaults with an easy settings UI, or document defaults clearly. Global hotkeys can be blocked by elevated apps/UAC — report registration failure.
- **Background resource use.** Hidden preview should pause GPU work when possible, but background streaming must remain reliable; measure CPU/GPU when hidden.
- **Single-instance UX.** Focusing an existing window across virtual desktops/elevation boundaries can vary; document behavior.

---

## FR-009 — Host-side video transform controls

### Summary

Add per-device video transform controls in the host: rotate in 90° steps, mirror/flip, crop/zoom and fit/fill/letterbox framing. The host applies the transform to decoded NV12 frames before publishing to both the GUI preview and the virtual-camera shared memory, so every consumer sees the same corrected image without changing the phone's encoder or wire protocol.

### Current behavior

- The Android sender bakes rotation/mirror into the encoded video (`VideoPipeline.updateUvMatrix()`, display/sensor rotation, button 3 mirror); the host decodes frames into NV12 and forwards them to `PreviewHub` for the GUI and to `ShmFramePublisher`/`CrossSessionShmPublisher` via `video_sink_loop`. `video_sink_loop` already recreates mappings when frame geometry changes (`video_sink_resizes`), and preview/virtual-camera readers consume the NV12 header's width/height.
- The desktop GUI renderer aspect-fits NV12 frames into its viewport (letterbox/pillarbox) and maps preview clicks to tap-to-focus coordinates, but has no user controls for rotation, mirror/flip, crop or fit/fill/letterbox; there is no host transform stage between decode and publish. Single-device UI only; FR-006 adds per-device panels.

### Problem

Phone/display orientation can be wrong or stale (FR-003 addresses sensor rotation), and users often need to flip/rotate or reframe a feed without editing settings on the phone or restarting the session. If transform were applied only in the preview, apps consuming the virtual camera would see a different image. Users also need the same framing across preview and virtual camera, with predictable aspect handling and no stretching.

### Goals

1. Per-device controls for rotation (0/90/180/270), horizontal/vertical mirror/flip, crop/zoom and framing mode (fit/letterbox, fill, native/crop), with an identity default.
2. Apply the same transform to preview and virtual-camera output (before publishing decoded frames), live while streaming, without restarting the phone session or changing the wire.
3. Preserve aspect ratio and output geometry correctly (even NV12 dimensions, geometry-change path, no distortion/bars where not requested).
4. Keep tap-to-focus coordinate mapping correct under transforms and preserve bounded, low-allocation frame processing.

### Non-goals

- Video stabilization, face tracking, background blur/replacement, colour grading or 3D perspective correction.
- Changing the Android encoder's orientation/mirror behavior or adding wire messages; phone-side orientation (FR-003) remains the source input, host transform is an additional layer.
- Transcoding to a different codec or changing bitrate/audio; audio passes through unchanged.
- Per-frame GPU shader-only transforms that would not reach the virtual camera SHM; all consumers must receive the transformed NV12 frames.
- GUI preview redesign beyond adding the transform controls (FR-006 handles per-device accordions/layout).

### Requirements

- **FR-009.1 — Transform controls.** Provide a per-device transform panel with: rotation (`0°`, `90°`, `180°`, `270°`), mirror horizontal (left↔right), flip vertical (top↔bottom), framing mode (`Native/None`, `Fit (letterbox/pillarbox)`, `Fill (center-crop)`), and crop/zoom controls (clamped normalized crop rectangle or zoom value with optional draggable handles/fields). Include a **Reset** action restoring identity. Controls must be keyboard accessible and state visible without colour-only cues; labels/branding follow the existing UI.
- **FR-009.2 — Single transform stage.** Apply the chosen transform once in the host after decode and before fan-out to preview and video sinks, so preview and virtual camera always match. The transform must be available in both GUI and headless/CLI configurations (pure config/API in host) with the identity default preserving current frames byte-for-byte where practical. Per-device transforms apply only to that device's stream (FR-005/FR-006); switching devices/accordions does not affect others.
- **FR-009.3 — Geometry and aspect.** Rotation by 90°/270° swaps width and height; mirror/flip and 180° preserve dimensions; crop reduces the source rectangle; fit/fill/letterbox outputs a well-defined target geometry (default rotated/cropped source size, or configurable output frame) with black bars for fit and center-crop for fill. All output dimensions and crop offsets must be even where NV12 requires (`width`, `height` even, positive, ≤ SHM max 8192); invalid values are rejected/clamped deterministically. Use the existing geometry-resize path in `video_sink_loop` and verify both virtual cameras/preview handle resized frames; if a consumer cannot resize, keep a stable output geometry and pad/crop instead, documented.
- **FR-009.4 — Live updates and ordering.** Changing a transform while streaming applies within a couple of frames without restarting the phone session, camera/encoder or audio. Define and document the fixed operation order (for example phone frame → crop → rotation → flip/mirror → fit/fill into output size) so combined controls are deterministic; crop coordinates refer to the current input orientation before rotation/mirror, or another documented convention, and tests pin it. Reset returns to identity.
- **FR-009.5 — Coordinate mapping.** Preview tap-to-focus/click mapping must invert the host transform (including letterbox/pillarbox bars, crop and mirror/rotation) so clicks still target the intended phone region; tests cover all rotations/flips and bars. Preview renderer must display transformed frames with aspect-fit without double-applying the same crop/fit (avoid unexpected double bars).
- **FR-009.6 — Performance and safety.** Transform processing stays bounded and allocation-light (reuse scratch buffers where possible), never panics on malformed/odd/small frames, respects the decoded-frame queue budget and drops/pacing rules, and does not block RX/UI threads. Preserve frame timestamps/sequence semantics for diagnostics; document CPU cost and fall back cleanly if a frame is invalid (drop, log rate-limited, keep last valid).
- **FR-009.7 — Persistence and multi-device.** Persist the last transform per device where FR-006 persists per-device settings (optional if settings persistence is deferred; at minimum preserve it across collapse/expand and reconnect within a session, or reset visibly). FR-005/FR-006 device disconnect removes its transform state and memory. FR-011 applies transforms per camera stream.
- **FR-009.8 — Tests and docs.** Pure unit tests for NV12 transforms (Y and interleaved UV planes) across all rotations, horizontal/vertical flips, combined order, odd/even validation, crop clamping, fit/fill/letterbox geometry and black values, inverse tap mapping and serialization/defaults; host/sink tests for resizing/publishing transformed frames; manual verification in GUI preview and at least one virtual-camera consumer app (Windows Camera/Chromium/OBS) for rotation, mirror, crop, fit/fill and live change. Update README/UI docs and note interaction with FR-003 phone-side orientation.

### UX sketch

```
Transform
  Rotation   [ 0° ▾ ]   Mirror [ ]   Flip vertical [ ]   [ Reset ]
  Framing    (•) Native  ( ) Fit (letterbox)  ( ) Fill (center-crop)
  Crop       X [  0 % ] Y [  0 % ] W [100 % ] H [100 % ]   Zoom [ 1.0x ]
  Output: 1280x720 NV12 · applied to preview + virtual camera
```

### Acceptance criteria

- [ ] With identity settings, the decoded/published frame matches today's output (no unintended change).
- [ ] Rotating 90°/180°/270° and mirror/flip shows the same correct transformed image in preview and in a virtual-camera consumer app; 90°/270° geometry updates to swapped even dimensions (or documented stable fallback) and no stretching occurs.
- [ ] Fit adds letterbox/pillarbox bars while preserving aspect; Fill center-crops without distortion; Native/Crop behaves as documented; output dimensions remain even and within SHM limits.
- [ ] Changing transform while streaming applies within a short bounded time without reconnecting the session or affecting audio; invalid geometry/clamping never panics and logs safely.
- [ ] Tap-to-focus clicks map correctly after rotation, mirror, crop and fit bars; preview does not double-apply framing.
- [ ] Reset restores identity; per-device transforms are isolated in multi-device mode; disconnect cleanup releases resources; pure tests and real virtual-camera verification are included; docs updated.

### Technical notes

- Insert a pure transform module (e.g. in `phone-as-webcam-media` or a small host helper) producing NV12 frames from `DecodedFrame`/NV12 input with an explicit `VideoTransform` struct (rotation enum, mirror booleans, crop rect, framing mode, output size) and deterministic validation; UI/host share its serializable config. `session.rs` currently feeds decoded frames to `PreviewHub` and the sink queue; apply before both to keep them identical.
- NV12 layout is tightly packed Y plane + interleaved UV pairs; rotations/mirrors must remap both Y and UV correctly (2×2 chroma alignment), and crop/scale must keep UV pairs aligned. Use limited-range black (`Y=16`, `UV=128`) matching the preview shader if bars are added. Avoid assuming width fits in 16 bits; enforce the existing 8192 SHM maximum and even dimensions.
- `video_sink_loop` already recreates named/cross-session SHM on geometry change (`video_sink_resizes`); verify `sinks/win-vcam` and `sinks/win-vcam-mf` readers accept the new header geometry. `PreviewHub`/renderer supports changing dimensions; update tap mapping in `ui/src/controller.rs`/renderer accordingly. Transform is host-local — no protocol or Android change.
- Per-device transform state belongs in the FR-006 device snapshot/controller; the pure math should be testable without GPU/windowing.

### Risks / open questions

- **CPU scaling cost.** Fit/fill rescaling at high resolution/fps can be expensive; benchmark, keep bounded queues/drop rules, and consider GPU assist later without bypassing virtual camera consistency.
- **Virtual-camera resize behaviour.** Some consumer apps cache camera formats; verify both MF and DirectShow paths and document whether apps must reselect after a rotation that changes output dimensions.
- **Transform UX complexity.** Crop handles vs numeric fields and the rotation/crop coordinate convention need a clear UI decision; pin with tests and help text.
- **Interaction with phone-side mirror/orientation.** Users may see two mirror/rotation controls (phone + host); document that they compose and provide a quick reset to identity.

---

## FR-010 — Cross-platform host (Windows/Linux/macOS) and cross-platform sender (Android/iOS)

### Summary

Make the project genuinely cross-platform: desktop host CLI + GUI builds and runs on Windows, Linux and macOS, and the sender exists for both Android and iOS. Core protocol/transport/media logic stays shared, with OS-specific backends for video decode, NV12 shared memory, audio, virtual camera/microphone endpoints, tray/hotkeys and packaging. Existing Windows/Android behavior and Android v2.9.7 wire compatibility remain first-class; platform gaps are explicit and honest rather than crashes.

### Current behavior

- **Windows-first host.** The Rust workspace builds on Windows and has stubs/non-Windows paths: `phone-as-webcam-winmedia` compiles a stub outside Windows; `sinks` uses Windows named shared memory/cross-session `C:\ProgramData\phone-as-webcam\shm` and `cpal` output (documented as WASAPI on Windows); `sinks/win-vcam-mf` and `sinks/win-vcam` are Windows C++ COM/DirectShow/Media Foundation components; `phone-as-webcam-ui` explicitly depends on `nsh-platform-windows` and its README says Windows-only. ADB discovery uses the local `adb` tool (Windows/Linux/macOS availability varies). Some `sinks` lock helpers already have Unix fallback paths, but the product path is not verified there.
- **Android-only sender.** `android/` is a Kotlin Android app with a small C++ libopus JNI module; there is no iOS app. The Android build prerequisites (SDK/NDK/JDK/Gradle 8.14.9) are documented for a Windows dev machine though Gradle itself can run on other hosts.
- **No platform matrix.** Build/run/verify docs and tests assume Windows for host/GUI/virtual cameras and Android for sender; no macOS/Linux virtual endpoints, permissions, signing or real-device verification exist.

### Problem

Users outside Windows and outside Android cannot use the project even though the protocol and much of the Rust code are portable. Virtual camera/microphone endpoints, decode backends, GUI shell and packaging are deeply OS-specific, and iOS has a different app lifecycle and local-network permission model than Android. Without an explicit platform architecture, adding features on Windows would keep deepening the coupling and make later ports harder.

### Goals

1. Host CLI and desktop GUI build and run on Windows, Linux and macOS, with core sessions/streaming working and platform-specific features (virtual camera/mic, hardware decode, tray) either implemented via documented backends or explicitly unavailable with guidance.
2. Android sender keeps working and remains wire-compatible; a clean-room iOS sender implements the same documented protocol and can stream to the host on local networks.
3. Isolate OS-specific code behind small cfg/trait boundaries so shared `proto`/`transport`/`media`/host state stay portable and `unsafe` remains fenced.
4. Publish a per-OS feature matrix, prerequisites, build commands, signing/registration/permission steps and known limitations; no silent failures or fake parity.
5. Keep local-first/privacy/licensing rules: no cloud relay, no restricted hardware IDs, dependencies compatible with `MIT OR Apache-2.0`.

### Non-goals

- Removing or regressing Windows-specific capabilities (MF/DirectShow virtual cameras, HEVC MFT, ADB/Wi-Fi workflows). Windows stays first-class.
- Promising iOS background camera streaming; iOS app suspension/background camera rules make continuous background capture unsupported as a baseline (foreground streaming first; document any limited modes honestly).
- iOS USB/ADB-style transport in v1; iOS uses Wi-Fi/QR/local-network discovery first (USB/iDevice libraries can be evaluated separately with licence/privacy review).
- Shipping one package that installs kernel drivers silently on every OS, or bypassing OS signing/permission/App Store requirements.
- Emulating Windows-only APIs or third-party virtual-camera drivers on Linux/macOS; platform backends use native/system-supported mechanisms and document external dependencies (e.g. v4l2loopback).
- Changing Android v2.9.7 wire behavior or inventing vendor-specific protocol extensions.

### Requirements

#### Architecture and shared core

- **FR-010.1 — Platform boundary.** Keep `phone-as-webcam-proto` pure/portable and `transport`/`media`/host state free of OS-specific types behind traits/cfg where platform behavior differs: video decode (`winmedia` MF, VideoToolbox on macOS, software OpenH264 baseline everywhere, optional Linux hardware), NV12 sink/SHM/IPC, audio output (`cpal` backends and endpoint permission), virtual camera/mic providers, GUI shell/tray/hotkeys, discovery/ADB usage, config/log paths. Core crates keep `#![forbid(unsafe_code)]`; new OS-facing crates use the same crate-level `deny(unsafe_code)` + narrowly scoped audited helpers as `sinks`/`winmedia`.
- **FR-010.2 — Shared protocol/state.** All hosts (all desktop OSes) and Android/iOS senders implement the same specs and state machine; wire changes follow the standard rule (both specs + `phone-as-webcam-proto` tests + compatibility note). Android v2.9.7 and existing Android/Windows peers must continue to work with any new platform host/sender. Use shared pure logic rather than divergent reimplementations where possible.
- **FR-010.3 — Feature matrix and honest degradation.** Add a matrix covering Windows/Linux/macOS hosts and Android/iOS senders for CLI, GUI preview, audio output, hardware/software decode, virtual camera, virtual microphone, tray/hotkeys, ADB/USB, Wi-Fi discovery/QR, HEVC, and encryption/passcode notes. Unsupported features are visibly disabled with a reason and setup guidance; no panic or silent black camera.

#### Desktop hosts

- **FR-010.4 — Linux host.** Build/test/run the host CLI and a GUI on a mainstream Linux distribution (document distro/toolchain assumptions). Decode via software OpenH264 by default and optional system/hardware decoders where feasible; audio output through `cpal` (ALSA/PulseAudio/PipeWire) with device selection/errors; preview works. Virtual camera via `v4l2loopback` (document kernel module/package installation, `modprobe`, permissions/udev and supported NV12/YUYV format) and virtual microphone via PipeWire/PulseAudio virtual source/null sink/remap module (or an equivalent documented system mechanism). Do not install kernel modules automatically; show actionable setup steps when missing. Implement a Linux tray/hotkey backend per FR-008 or clearly mark limited support.
- **FR-010.5 — macOS host.** Build for Apple Silicon and Intel as practical (document Rust target/universal binary approach); decode via VideoToolbox hardware where available with OpenH264 software fallback, HEVC via VideoToolbox where available; audio via `cpal`/CoreAudio; GUI preview works with native window/GPU backend. Virtual camera via an Apple-supported CoreMediaIO camera extension/DAL mechanism with documented signing/notarization/user approval (or a clearly documented limited mode if unavailable); virtual microphone via CoreAudio AudioServerPlugIn/DriverKit mechanism with signing/permission constraints. Handle TCC/local-network/microphone permission prompts and OS-version minimums honestly; implement tray/hotkeys via the platform abstraction.
- **FR-010.6 — Windows parity.** Preserve all existing Windows host/CLI/GUI/virtual-camera behavior (`win-vcam-mf`, `win-vcam`, MF decode, cross-session mirror, ADB/Wi-Fi discovery, tray quit cleanup). Refactors for cross-platform must keep Windows tests/verification green and avoid changing existing paths/names. Document packaging prerequisites per platform; an installer is not required by this FR unless separately requested.
- **FR-010.7 — Android dev-host portability.** The Android sender builds on Windows, Linux and macOS developer machines with the documented Android SDK/NDK/JDK/Gradle 8.14.9 toolchain (no checked-in wrapper). Fix script/path assumptions so builds do not depend on Windows-only shell paths; keep `:app:assembleDebug` working and clean-room code unchanged in behavior. CI remains absent unless separately added; record build host/OS in PR evidence.

#### iOS sender

- **FR-010.8 — Clean-room iOS app.** Add a clean-room iOS sender implementing the documented wire protocol using public Apple APIs: AVFoundation capture (front/back cameras, permissions), VideoToolbox H.264/HEVC encode subject to device/toolchain support, AudioUnit/CoreAudio/AVAudioEngine capture + vendored libopus encode (48 kHz mono) with licence compliance, TCP session behavior compatible with the host, passcode `0x17` auth, controls/telemetry supported by the spec, device-name setting and FR-007 identity persistence. It must not copy vendor code/assets or use vendor names as branding. QR scanning (FR-005) uses AVFoundation; local network privacy prompt and Bonjour/multicast entitlement requirements are documented.
- **FR-010.9 — iOS lifecycle and transport scope.** v1 supports local-network Wi-Fi/QR foreground streaming with honest lifecycle behavior: when iOS suspends the app or the screen locks, capture/network stops as the OS dictates; show clear state and reconnect guidance rather than claiming background operation. Handle `NSLocalNetworkUsageDescription`/`NSBonjourServices` and multicast entitlement availability, camera/microphone permission denial, thermal/background restrictions, and simulator limitations (camera/encode must be verified on a real device). ADB/USB is out of scope for iOS v1; existing Android ADB/Wi-Fi paths remain unchanged.

#### Verification, packaging and docs

- **FR-010.10 — Build, packaging and licensing.** Document per-OS build/test commands and required toolchains; keep new dependencies licence-reviewed (MIT/Apache-2.0-compatible; Apple system frameworks are OS APIs; be careful with LGPL/ external USB libraries if iOS USB is ever considered). Add feature flags so missing platform backends compile cleanly and CLI reports unavailable features. Do not commit build artefacts, signed binaries or secrets; virtual driver/extension install/register scripts stay per-OS and explicit.
- **FR-010.11 — Tests and verification evidence.** Port unit tests to run on all host OSes; add platform-neutral tests for matrix/degradation decisions; verify CLI/session loop on Linux and macOS with a real Android phone (or synthetic SHM/capture harness where hardware unavailable). Manual checklist per OS: run CLI/GUI, connect phone, preview, audio output, virtual camera/mic in a consumer app (Windows Camera/Chromium/OBS/OBS on Linux/macOS as applicable), permission/setup guidance when drivers missing, Android v2.9.7 peer compatibility. For iOS: build/install on a real device, connect to at least one host OS over Wi-Fi/QR, verify video/audio/passcode/controls/reconnect and foreground/lifecycle limitations. Record exact OS versions/devices/toolchains; do not claim untested platforms. Refresh README, per-platform READMEs, protocol docs and implementation plans; this FR is an umbrella and may be split into sub-FRs for Linux, macOS, iOS and platform abstraction while keeping this index.

### UX sketch

```
Platform matrix (summary)
                  Windows        Linux              macOS              Android        iOS
Host CLI/GUI      ✓              ✓                  ✓                  n/a            n/a
Virtual camera    MF / DirectShow v4l2loopback      CoreMediaIO ext.   n/a            n/a
Virtual mic       FR-002/win     PipeWire/Pulse     CoreAudio plugin   n/a            n/a
ADB USB           ✓              ✓ (adb installed)  ✓ (adb installed)  n/a            out of scope
Wi-Fi / QR        ✓              ✓                  ✓                  ✓              ✓
Background        tray/service   tray/window        tray/window        FR-008/OS      foreground only (OS policy)
```

### Acceptance criteria

- [ ] On Linux, `cargo test --workspace`, clippy and fmt checks pass; the host CLI + GUI build, connect to a real Android phone, show preview/video/audio, and (when v4l2loopback/PipeWire or PulseAudio are installed as documented) expose a working virtual camera and virtual microphone to a consumer app; missing drivers show setup guidance and no crash.
- [ ] On macOS, the workspace builds/tests on the documented supported architecture(s), the host connects/streams preview/audio, and the documented virtual camera/mic path (with required signing/approval) works or is explicitly marked unavailable with guidance; permissions are handled.
- [ ] Windows retains existing build/tests/real-device behavior and virtual cameras without regressions; no Windows-only API leaks into core crates.
- [ ] Android sender builds on at least Windows and one non-Windows dev host with the documented toolchain; existing Android behavior and v2.9.7 compatibility are unchanged.
- [ ] Clean-room iOS sender builds for a real device, connects to a desktop host over local Wi-Fi/QR with passcode auth where configured, carries camera/audio/controls per spec, and surfaces iOS foreground/suspension limitations honestly; docs/entitlements/permissions are listed.
- [ ] Android v2.9.7 and existing desktop peer compatibility are verified in tests/notes; any protocol change has both specs updated, `proto` tests and a compatibility note.
- [ ] Feature matrix, per-OS README/build/verification notes, calibration of unsupported fallbacks, and real-device evidence are included; no untested platform claimed as supported.

### Technical notes

- **Current couplings to untangle:** `crates/ui/Cargo.toml` only pulls `nsh-platform-windows`; `ui/README.md` says Windows-only. `crates/winmedia` has `#[cfg(windows)]` MF code and a stub elsewhere. `crates/sinks/src/{audio,shm}.rs` contains Windows-specific shared memory/cross-session `C:\ProgramData` defaults and WASAPI-described audio; cross-session mirror/locking already has some Unix fallback. `sinks/win-vcam*` are Windows C++. `android/` build docs use Windows paths. `proto`, `media` (OpenH264/Opus), `transport` (discovery) are the most portable starting point — verify their dependency/platform assumptions before porting.
- **Decode/encode strategy:** OpenH264 software H.264 works as a common fallback on all hosts; Windows keeps MF (H.264/HEVC), macOS uses VideoToolbox where available, Linux can use a documented software/hardware path (do not assume a decoder MFT). HEVC capability remains honest per platform/licence; Android sender already negotiates format list. iOS VideoToolbox H.264/HEVC encode capability varies by device/OS.
- **Virtual endpoints:** define a small provider contract (name, geometry, NV12 publish/read, single-reader semantics, lifecycle) and implement per OS: Windows named/cross-session SHM + C++ cameras; Linux v4l2loopback + PipeWire/PulseAudio virtual source; macOS CoreMediaIO/CoreAudio driver/extension with signing. Keep the SHM wire contract headers stable across platforms where shared (or per-backend format conversion); keep virtual mic provider behind FR-002/FR-005 architecture so multi-endpoint naming remains possible.
- **SHM/IPC portability:** `shared_memory`/`fs2` usage must be audited on Unix; cross-session mirror path must not hard-code `C:\ProgramData`; macOS FrameServer equivalents may require file/security-group permissions; keep path/ACL logic in platform modules.
- **iOS specifics:** Swift/Objective-C app structure, AVFoundation capture session with camera permission (`NSCameraUsageDescription`), microphone (`NSMicrophoneUsageDescription`), local network (`NSLocalNetworkUsageDescription`, `NSBonjourServices`), multicast entitlement for UDP 4698 if used; TCP server on 4699 while foreground; QR via `AVCaptureMetadataOutput`; libopus vendoring/licence (BSD) consistent with Android; no vendor marks. Background modes cannot keep camera capture alive indefinitely; scope v1 to foreground and document reconnect.
- **Phasing:** split into Linux host (CLI/preview/audio → virtual endpoints), macOS host, platform abstraction/refactor, iOS sender, and docs/packaging; land independently with evidence rather than a single giant change. Keep `unsafe` fences and no-panic/queue rules.

### Risks / open questions

- **Very large scope and hardware/OS cost.** Linux/macOS virtual camera/mic drivers, Apple signing/notarization/entitlements and iOS device testing require platforms/toolchains and real hardware not currently in the repo; phase and be honest about what cannot be tested.
- **Platform fragments.** Linux kernel modules/distros (v4l2loopback, PipeWire vs Pulse), macOS versions/TCC, Windows versions, iOS device/OS variations; a feature matrix with graceful fallback is essential.
- **iOS background restrictions.** Users may expect the Android background/tray workflow on iOS; iOS cannot provide arbitrary background camera streaming, so scope/communicate clearly. App Store review/entitlements add uncertainty.
- **Codec licensing/availability.** HEVC support, hardware decoders and third-party libraries vary by OS/device; software H.264 fallback keeps the baseline working. Review dependencies' licences before adding.
- **Virtual driver security/install UX.** Each OS has different installation/signing/approval models; follow existing SECURITY brand/privacy rules and never install drivers silently. Coordinate virtual mic multi-endpoint design with FR-002/FR-005.
- **Maintenance/CI.** No CI exists; cross-platform changes multiply manual verification. Consider platform CI later, but do not claim it exists.

---

## FR-011 — Simultaneous front + back cameras from one phone

### Summary

Add a third camera selection mode beside front and back: **simultaneous front + back**. When selected on a phone that supports concurrent cameras, one phone captures and encodes both cameras at once, and the host exposes two virtual cameras for that device with the same base name plus ` (front)` or ` (back)` at the very end — `P.A.W: <device name> (front)` and `P.A.W: <device name> (back)`. Single-camera mode keeps the existing `P.A.W: <device name>` endpoint; the virtual microphone remains one per device.

### Current behavior

- **Android sender.** `SenderService` enumerates `CameraManager.cameraIdList`, keeps one `currentCameraIndex`, opens one `VideoPipeline`/`MediaCodec` encoder and sends one `0x08` video stream. `0x18` advertises the camera list + `currentIdx`; button 5 cycles next camera and button 14 selects a camera index. There is no third "both" selection and no concurrent front/back capture. Many phones expose a front and a back camera as the two list entries; current UI shows camera buttons and **Next camera**, effectively an either/or choice.
- **Host.** One session/one video decoder/one SHM publisher/one virtual camera per device (FR-005 makes this per device; FR-006 adds per-device controls/preview). No dual-stream decode, per-stream controls, or two virtual cameras for one phone. Existing naming convention (FR-005.8) is one `P.A.W: <device name>` camera and one microphone.
- **Wire limits.** `0x08` is a single video-frame message `{f32 pts_seconds, Annex B}` with no stream id; `0x0b` selects one format; `0x18` carries one `currentIdx`; `0x10` controls are not camera-stream-scoped. Reference Android v2.9.7 has no simultaneous-camera feature and must remain a single-camera peer.

### Problem

Users with one phone cannot send front and back views at the same time — meeting/recording setups that want two angles from a single device must use two phones or switch cameras manually, interrupting the feed. A one-phone dual-camera mode needs explicit capability negotiation (not all devices support concurrent cameras/encoders), independent streams and virtual-camera endpoints, and per-lens control routing so a zoom/torch/focus action targets the intended camera without breaking existing single-camera behavior.

### Goals

1. Expose a clear third camera option — front, back, or **front + back (simultaneous)** — when the phone and host support it; label/disable honestly when unsupported.
2. Capture/encode two independent video streams (front and back) from one phone concurrently and deliver them to the host without blocking RX/other devices; audio stays one stream per device.
3. Create two virtual camera endpoints per device in simultaneous mode named exactly `P.A.W: <device name> (front)` and `P.A.W: <device name> (back)` (suffix at the very end); single mode uses the unsuffixed base name; virtual microphone keeps the base name.
4. Route camera controls/format/status per stream/camera as needed, keep one device row in the device list, show both streams in preview, and integrate with FR-004/FR-005/FR-006/FR-007/FR-009.
5. Keep Android v2.9.7/reference single-camera compatibility and existing single-camera workflows; unsupported concurrent hardware falls back safely to single camera with a clear reason.

### Non-goals

- Stitching/compositing front + back into one video or one virtual camera (each is a separate feed/endpoint).
- More than two simultaneous cameras, auxiliary wide/tele lenses concurrently, or logical multi-camera switching inside one stream.
- Per-camera audio / two microphones from one phone; audio stays the existing single Opus stream and microphone endpoint.
- Making simultaneous mode work on devices/OS versions without concurrent-camera and dual-encoder support, or on Android v2.9.7 reference sender.
- Changing the device-level name (`P.A.W: <device name>`) or FR-005 microphone naming.
- A new preview layout redesign beyond showing two labelled stream tiles within FR-006's multi-device preview.

### Requirements

- **FR-011.1 — Camera selector.** The per-device camera UI presents explicit choices for single cameras plus **Front + back (simultaneous)**: at minimum `Front`, `Back`, `Front + back` when those roles are advertised (use the phone's camera list/roles; if names are not identifiable, map the primary front/back by lens facing and keep other cameras in the single-camera list). The existing single-camera select/next controls remain for single selection. Simultaneous is disabled/hidden with an explanation if the phone does not advertise it; selecting it only sends an advertised/supported combination.
- **FR-011.2 — Capability detection and advertisement.** The clean-room sender detects whether the device supports opening front and back cameras concurrently (Android 11/API 30+ `CameraManager.getConcurrentCameraIds()` and/or actual open/capability checks) and whether two concurrent encoders can handle the selected codec/resolution/fps; advertise both the mode and the supported format/FPS subset to the host through the negotiated protocol extension. If runtime open/encode fails despite advertisement (OEM quirk, resource contention), report the error, close the failed camera cleanly and fall back to the selected single camera (or leave simultaneous disabled) with visible status; never leave a half-broken session or panic.
- **FR-011.3 — Dual capture/encode.** In simultaneous mode open the front and back camera devices concurrently, each with its own capture surface/GL/`MediaCodec` encoder pipeline (or a proven concurrent equivalent), producing independent H.264/HEVC streams with per-stream timestamps and sequence identity; format/codec negotiation uses the advertised supported pair (initially the same codec/resolution/fps for both streams unless the spec explicitly allows per-stream formats). Keep audio unchanged, keep queues byte-bounded and RX non-blocking, and isolate one stream's drop/error/IDR recovery from the other as far as possible. Respect battery/thermal/concurrent-encoder limits; provide stop/revert to single camera.
- **FR-011.4 — Wire negotiation and compatibility.** Define an additive, negotiated way to request the simultaneous mode and identify two video streams (and per-stream camera controls) without breaking existing `0x08`/`0x0b`/`0x18` consumers: for example new capability/stream-id message(s) or an extension gated by mutual capability support; never send dual-stream frames/controls to a peer that did not negotiate them. Update `docs/ANDROID_PROTOCOL_SPEC.md` and `docs/DESKTOP_PROTOCOL_SPEC.md`, add `phone-as-webcam-proto` encoding/decoding/malformed-input tests, and document compatibility: Android v2.9.7 and old hosts stay single-camera; new hosts tolerate old senders without the capability; existing discovery/ports/session flow stay compatible. Do not reuse the existing `0x08` bytes for stream id in a way older peers would misparse.
- **FR-011.5 — Host dual decode/publish.** The host owns two decoders/queues and two NV12 publishers for one device in simultaneous mode (hardware/software fallback per stream, independent resync/drop rules, per-stream stats), and exposes both streams to preview and two virtual camera endpoints. One stream's stall/error must not corrupt or silently kill the other; surface which stream failed and offer fallback/reconnect. If one stream cannot start/continue, degrade explicitly to the remaining single camera and remove the unavailable endpoint rather than leaving stale data.
- **FR-011.6 — Virtual camera naming and lifecycle.** In simultaneous mode expose exactly two virtual camera endpoints for that device: `P.A.W: <device name> (front)` and `P.A.W: <device name> (back)` — literal lowercase suffix ` (front)`/` (back)` appended at the **very end** of the effective name (after sanitization, length truncation and duplicate-device disambiguation, so the suffix is always last and readable; e.g. long name truncates base before the suffix). Single-camera mode exposes only `P.A.W: <device name>` with no suffix; the virtual microphone remains one endpoint `P.A.W: <device name>` (FR-005.8 exception noted there). Mode changes/reconnects create/remove/rename endpoints deterministically without duplicates/orphans, reusing FR-005 per-device endpoint lifecycle and cleaning up on disconnect; disconnecting or switching one device must not disturb other devices' endpoints. Document that Windows consumers may need to refresh reselect after endpoints change.
- **FR-011.7 — Per-stream controls and formats.** Camera controls (zoom, torch where available, focus point/distance, exposure/WB/AE/AWB lock, mirror if supported) must target the correct camera/stream in simultaneous mode; per-stream commands/format selection follow the negotiated extension and are validated (e.g. torch on front disabled/no-op with clear UI). Existing single-camera button 5/14/10 semantics and format selection behave unchanged. The device-level format dropdown (FR-004) applies to both streams unless capability advertisement narrows it; unsupported combinations cannot be selected.
- **FR-011.8 — Device list and preview.** The device list/accordion remains one entry per phone (FR-005/FR-006), with the camera selector showing the chosen mode. Preview shows both active streams as two labelled tiles (labels using the device name plus `(front)`/`(back)`, e.g. `P.A.W: Pixel 7 (front)`), alongside other devices' tiles under FR-006's adaptive layout; stats/log/per-stream errors are attributable. Battery, audio/mic, reconnect/manual transport selection (FR-007), host transform (FR-009 applied per stream) and per-device settings stay device-scoped.
- **FR-011.9 — Tests and docs.** Add pure tests for dual-stream capability/negotiation payloads, stream-id decode/encode, malformed/duplicate/unknown stream handling, per-stream control routing, suffix naming/truncation/disambiguation (suffix always last), endpoint cleanup/mode transitions, and fallback when one stream fails. Manual verification on at least one device that advertises concurrent front/back capture (Android 11+) and one unsupported device: both live feeds in preview, two virtual cameras visible in Windows Camera/another app with exact names, front/back lenses correct, controls target correct lens, no audio doubling, unsupported option disabled with reason, disconnect cleanup, single-camera regression. Update both protocol specs, `android/README.md`, `crates/ui/README.md`, sinks/virtual-camera docs, README and FR-005 naming cross-reference; include device/OS/codec/resolution/result evidence. This FR may be phased (protocol+Android dual capture, then host two endpoints) while keeping this umbrella.

### UX sketch

```
Camera
  ( ) Front
  ( ) Back
  (•) Front + back (simultaneous)      Supported by this phone · 1280x720 @ 30
  [ Other camera lenses stay in the single-camera list ]

Virtual cameras created for P.A.W: Pixel 7
  P.A.W: Pixel 7 (front)
  P.A.W: Pixel 7 (back)
Virtual microphone (one per device): P.A.W: Pixel 7

Preview
┌ P.A.W: Pixel 7 (front) ┐  ┌ P.A.W: Pixel 7 (back) ┐
│   [ live front feed ]  │  │  [ live back feed ]    │
└─────────────────────────┘  └─────────────────────────┘
```

### Acceptance criteria

- [ ] On a supported Android 11+ phone, the camera selector offers **Front + back (simultaneous)** (with Front/Back still available); selecting it streams both cameras concurrently, preview shows two labelled feed tiles, and the host creates two virtual cameras named exactly `P.A.W: <device name> (front)` and `P.A.W: <device name> (back)` (suffix at the very end), each showing the correct front/back feed in a virtual-camera consumer app.
- [ ] Single-camera mode still exposes only `P.A.W: <device name>` and behaves as before; the virtual microphone stays one `P.A.W: <device name>` endpoint; switching simultaneous ↔ single creates/removes endpoints deterministically and leaves no stale/duplicate virtual cameras.
- [ ] Long, empty, invalid and duplicate device names truncate/sanitize/disambiguate before the ` (front)`/` (back)` suffix, which always remains at the end and within Windows endpoint limits; reconnecting the same device reuses endpoints without duplicates.
- [ ] Controls (zoom/torch/focus/exposure/WB/mirror) route to the intended stream; unsupported controls are disabled/no-op with clear UI; the format dropdown only offers combinations supported in simultaneous mode; one stream's failure degrades explicitly without silently corrupting the other.
- [ ] Unsupported devices show the simultaneous option disabled with a reason and fall back safely to single camera; runtime open/encode failure falls back without panic and cleans up both cameras/encoders.
- [ ] Android v2.9.7 reference sender stays single-camera and remains compatible; new hosts tolerate old senders; new senders never send dual-stream data to unnegotiated peers. Both specs are updated with `proto` tests for valid/malformed/unknown stream payloads and a compatibility note.
- [ ] Multi-device/FR-006/FR-007/FR-009 interactions work (device-scoped state, reconnect/manual transport selection preserves or falls back mode, transforms apply per stream, other devices unaffected); audio queues/decoders remain bounded and non-blocking.
- [ ] Android `:app:assembleDebug` and real-device verification on supported + unsupported devices are documented; docs updated; all existing single-camera tests remain green.

### Technical notes

- **Android side:** `VideoPipeline.kt`/`SenderService.kt` currently model one camera id and one encoder. Refactor to a dual-pipeline manager for front/back with separate Camera2 devices/sessions/surfaces/`MediaCodec` instances (mind GL/EGL contexts, encoder concurrency and `CameraDevice.StateCallback` error isolation). Use `CameraManager.getConcurrentCameraIds()` (API 30+), `CameraCharacteristics.LENS_FACING_FRONT/BACK`, and real open/encoder checks because advertised concurrency can still fail with a chosen resolution/fps/codec. Keep audio (`AudioPipeline`) single-instance. Ensure runtime permission and foreground-service types remain correct; Android 11+ is the baseline for the mode, older devices just don't advertise it.
- **Protocol design:** current `0x08` has no stream selector and `0x18` one `currentIdx`; choose additive capability/stream-id/control-scope messages (or negotiated extension) rather than changing existing layouts. Define stream ids (front/back), per-stream format/control/status and dual-frame framing; update both specs, `proto` codecs, error handling for unknown/duplicate stream ids, and golden/unit tests. Keep old `0x08` single-stream behavior untouched when simultaneous is off; reference v2.9.7 has no negotiation so stays single.
- **Host side:** `session.rs`/`decode.rs` currently one video queue/decoder/publisher; split per stream for a device under FR-005's device manager. Reuse hardware/software decoder selection per stream (two concurrent decoders can hit GPU/driver limits; fall back to software on one/both and report). Use FR-005 multi-endpoint/SHM isolation for the two virtual cameras plus FR-011.6 naming; extend FR-006's preview tile model to count active video streams (two tiles for one device). FR-007 manual transport selection keeps identity + mode/format if supported; FR-009 transforms per stream.
- **Virtual camera/system constraints:** MF/DirectShow registration may cache endpoints and dynamic names/removal may need helper refresh; test both existing sinks (and future FR-010 backends) with two endpoints from one device. Audio/virtual mic stays one device endpoint.
- **Scoping:** large wire+Android+multi-endpoint scope; consider sub-FRs/phases (Android concurrent capture + protocol capability → host dual decode/preview → two virtual camera endpoints) while keeping this request as the umbrella.

### Risks / open questions

- **Concurrent camera support is uneven.** Many Android 11+ devices advertise concurrent front/back pairs, but often at limited resolutions/fps and with OEM/encoder quirks; dual encoders increase heat/battery/CPU and may lower sustained fps. Capability advertisement must reflect real tested combinations, and unsupported devices need a clean disabled state.
- **Protocol/stream complexity.** Introducing stream identity/controls for dual streams touches framing/controls/acks and virtual-camera registration; keep negotiation gated and backward compatible with v2.9.7, old hosts and old clean-room senders. Could split into phases to reduce risk.
- **Endpoint naming/registration.** Two cameras from one device plus multi-device endpoints multiply Windows registration constraints; suffix-at-end + length/disambiguation ordering and consumer app caching need explicit tests. FR-005/FR-010 driver/registration decisions affect this.
- **Camera identification ambiguity.** Phones may expose multiple front/back/auxiliary cameras/logical multi-camera ids; define deterministic primary front/back selection and keep other lenses single-camera. Front/back suffix must match the actual lens feed; verify on device.
- **Default format/fps per stream.** Both streams may not support the same high resolution/fps as one; FR-004 dropdown needs capability-aware options for simultaneous mode and clear fallback if the phone reduces one stream. Document the behavior rather than silently dropping the second stream.

---

## Cross-cutting notes

- **Compatibility:** FR-001–FR-004 keep the existing wire protocol and existing behavior with Android v2.9.7 / desktop peers. FR-001 consumes an existing button event; FR-002 changes only host routing/UI plus Windows endpoint discovery; FR-003 changes sender-side rotation selection; FR-004 consumes the existing `0x0a` format list (if a sender does not advertise every supported rate, expanding FPS detection needs sender/spec work). FR-005 is a wire/behavior exception: QR pairing and multi-device host endpoints — both specs updated, `phone-as-webcam-proto` tests and a compatibility note — and the clean-room sender must add QR scanning; the reference v2.9.7 sender continues to work as a single device through the existing discovery paths. FR-006 is host/UI only and depends on FR-005; per-device virtual microphones also depend on the FR-002 routing/device decision (Option B). FR-007 reuses the existing `0x01` UID and clarifies its persistence contract; reconnect/manual transport selection is host behavior with no wire layout change (any transport signalling addition follows the wire rule). FR-008 and FR-009 are local GUI/pipeline features with no wire change. FR-010 adds Linux/macOS hosts and an iOS sender while keeping the Android v2.9.7 wire contract and existing Windows behavior; iOS implements the same specs. FR-011 needs a negotiated dual-stream/per-stream-control extension — both specs updated, `proto` tests and a compatibility note — while old hosts and Android v2.9.7 stay single-camera; the suffix naming rule is an exception to FR-005.8 noted there.
- **Dependencies / sequencing:** FR-004 feeds FR-006 (resolution/FPS dropdowns become per-device settings). FR-005 must land (or at least the per-device host state/endpoint registry) before FR-006; it also makes FR-007 manual transport selection, FR-011 dual endpoints and FR-010 per-platform endpoints much cleaner. FR-007 identity supports FR-005/FR-006 persistence and FR-011 per-stream device identity. FR-008/FR-009 should sit behind platform/pipeline interfaces that FR-010 can port. Per-device virtual microphones in FR-005 are defined by FR-005A (clean-room Synchronous Audio Router host client + bundled signed MSI in the single Windows installer); third-party VB-Cable alone cannot provide automatically created, per-device named endpoints, and SAR is the sole Windows path after sign-off with no Option A runtime fallback. FR-010 is a phased umbrella and can follow the Windows-first features or run a platform-abstraction track in parallel without narrowing Windows support.
- **Identity, privacy and local-first:** the stable device identity is an app-generated random 128-bit identifier, not hardware ID, excluded from backup, and never used as an authenticator; the plaintext-compatible FNV-1a passcode caveat remains documented. No accounts, telemetry, cloud relay or internet pairing. Never commit real UIDs, LAN IPs, passcodes, raw captures or personal media; redact logs/artifacts.
- **Quality bar:** each feature should land with unit tests where the logic is pure (battery state/staleness, microphone target classification, orientation→rotation mapping, format resolution/FPS grouping and fallback, pairing payload and device-name formatting/uniqueness, per-device state isolation and preview layout, UID persistence/candidate matching/backoff/manual transport-selection state machine, tray/hotkey action mapping, NV12 transform geometry/crop/fit/fill and inverse tap mapping, dual-stream capability/negotiation/naming suffix/control routing and platform matrix fallbacks), plus the manual/integration checks listed above. Existing workspace tests and `cargo clippy --workspace --all-targets -- -D warnings` must stay green.
- **Docs to update when implemented:** `README.md` (features/limitations/platform matrix/quick usage), `android/README.md` for FR-003/FR-005/FR-007/FR-011 (orientation, QR scanner, device-name/UID persistence, dual camera), a new iOS README when FR-010 lands, both protocol specs for FR-005 pairing/device names, FR-007 identity contract, FR-011 dual-stream/control negotiation and FR-010 compatibility notes, the GUI/sinks/platform READMEs for tray/hotkeys, per-stream transforms, per-device/dual endpoints and SHM, `SECURITY.md` if pairing/identity/platform permissions change the threat model, and any changed CLI/UI text. `docs/IMPLEMENTATION_PLAN.md` / `docs/ANDROID_IMPLEMENTATION_PLAN.md` status lines should be refreshed.
- **Out of scope for all listed FRs:** cloud/accounts/internet pairing, mixing multiple phones into one camera or one microphone endpoint, synchronized multi-view compositing, automatic silent installation of third-party drivers/kernel modules, and UI redesign beyond the additions described here. Virtual-camera/microphone endpoints on Linux/macOS are in scope for FR-010 and phased there; other FRs remain host-local except FR-010.
