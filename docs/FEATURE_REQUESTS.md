# Feature requests — battery %, microphone, orientation detection

| | |
|---|---|
| **Status** | Implemented (FR-001, FR-003, FR-002 Option A) — manual device/app verification still open |
| **Requested** | 2026-12-20 |
| **Requested by** | Project owner |
| **Surfaces** | Windows host / desktop GUI and, for FR-003, the Android sender |
| **Protocol impact** | None — all three requests use the existing Android v2.9.7 / desktop wire behavior |
| **Related docs** | [`README.md`](../README.md), [`DESKTOP_PROTOCOL_SPEC.md`](DESKTOP_PROTOCOL_SPEC.md), [`ANDROID_PROTOCOL_SPEC.md`](ANDROID_PROTOCOL_SPEC.md), [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md), [`ANDROID_IMPLEMENTATION_PLAN.md`](ANDROID_IMPLEMENTATION_PLAN.md), [`android/README.md`](../android/README.md) |

## Summary

| ID | Feature | Primary surface | Priority | Rough size |
|---|---|---|---|---|
| **FR-001** | Battery percentage readout | Desktop host GUI + host session state | P1 | S |
| **FR-002** | Microphone: phone audio as a selectable system microphone | Host audio output + GUI + Windows device routing | P1 | L |
| **FR-003** | Landscape / portrait detection | Android sender camera pipeline | P1 | M |

**Suggested order:** FR-001 → FR-003 → FR-002. Battery is a small, self-contained win on data the phone already sends; orientation fixes a known sender limitation; virtual-microphone routing is the largest and needs an implementation decision first.

Sizes are rough t-shirt estimates for planning, not commitments. "P1" means "next user-facing polish", not a guarantee for a specific release.

**Implementation status (2026-12-20):**
- **FR-001** implemented on the host/UI: dedicated `PhoneBattery` state with `0..=100` validation, 5 s staleness, persistent status-card readout with glyph/non-colour low & critical labels, transition-only headless logging and `phone_battery_last` in the session summary; unit + loopback UI tests added.
- **FR-002 (Option A)** implemented: virtual-cable classification/pairing and `[microphone]` CLI tags, live peak level + stream-error status, persistent audio route with safe fallback, Audio & microphone panel with honest sender-echo-driven status/disabled unavailable toggle/level bar/guided setup + Rescan. Option B (bundled signed virtual audio driver) remains a separate follow-up; real Windows 11 conferencing/OBS/browser verification still needs a machine with a virtual cable installed.
- **FR-003** implemented on the Android sender: pure gravity/accelerometer orientation math + hysteresis/dwell tracker with JVM unit tests, live GL/tap matrix updates without pipeline restart, display-rotation fallback, status/notification orientation text; Gradle unit tests and `assembleDebug` pass. Physical four-pose front/back/auto-rotate-off/screen-off matrix still needs a manual on-device pass.

---

## FR-001 — Battery percentage readout

### Summary

Show the phone's battery percentage as a first-class, persistent indicator in the desktop host (status card and/or stats area) for as long as a phone is connected, instead of letting it flash by as the "last button" event.

### Current behavior

- The Android sender already sends battery percentage over the existing protocol: `SenderService.startTelemetry()` polls `ACTION_BATTERY_CHANGED` once per second and sends `0x10` **button 13** with the percentage, immediately followed by **button 4** (zoom).
- The host (`crates/phone-as-webcam-host/src/session.rs`) logs every `0x10` frame and stores it only in `UiSnapshot.last_button = Some((button, value_bits))`.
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

- Protocol pieces already exist: `BUTTON_BATTERY = 13` in `crates/phone-as-webcam-proto/src/button.rs`; the sender's `0x10` battery event is specified in `docs/ANDROID_PROTOCOL_SPEC.md` and `docs/DESKTOP_PROTOCOL_SPEC.md`.
- Main touch points: `crates/phone-as-webcam-host/src/session.rs` (`Message::Button` handling), `crates/phone-as-webcam-host/src/ui.rs` (`UiSnapshot`), `crates/phone-as-webcam-ui/src/controller.rs`, `model.rs`, and the status card in `app.rs`.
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

- **FR-002.1 — Microphone-capable targets.** When listing audio output devices, identify endpoints that correspond to a virtual microphone/cable (a render endpoint paired with a capture endpoint usable by other apps). Show these first or in a dedicated "Microphone output" group with a clear label, e.g. `Virtual cable → phone-as-webcam Microphone (CABLE Input)`.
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

- **Option A — Virtual-cable-aware routing (recommended first step).** Keep using `cpal` output, add Windows endpoint discovery (e.g. `windows` crate / WASAPI `IMMDeviceEnumerator`) to find render endpoints that pair with a capture endpoint, classify known virtual cables, group/label them in the GUI, and guide setup. No driver to ship, sign or get past enterprise security. The endpoint's OS-level name stays the driver's name; "phone-as-webcam Microphone" can be the host UI alias and documentation phrase.
- **Option B — Shipped clean-room virtual audio device (end-state).** A signed virtual audio driver exposing a dedicated recording endpoint would remove the third-party dependency and could carry the brand name at OS level. This is a separate project: driver model choice, signing/WHQL, installer/UAC, enterprise/AV friction, uninstall and driver-update story. Do not start here without an explicit design decision.
- Candidate touch points: `crates/phone-as-webcam-sinks/src/audio.rs` (device enumeration/selection/level or error monitor), `crates/phone-as-webcam-host/src/session.rs` (audio summary/error reporting), `crates/phone-as-webcam-host/src/args.rs` (`audio-devices` / `--audio-output`), and `crates/phone-as-webcam-ui/src/{controller,model,panels}.rs`.

### Risks / open questions

- **Which cable(s) to recognise?** VB-Cable's endpoint names vary by locale and driver version; VoiceMeeter, Virtual Audio Cable and others exist. Discovery should be overrideable by the user and tested on real installs.
- **Driver dependency vs. shipping our own.** Deciding between Option A and Option B is the main scope question. This FR can ship with Option A and leave Option B as a follow-up.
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

## Cross-cutting notes

- **Compatibility:** all three requests keep the existing wire protocol. FR-001 consumes an existing button event; FR-002 changes only host routing/UI plus Windows endpoint discovery; FR-003 changes sender-side rotation selection.
- **Quality bar:** each feature should land with unit tests where the logic is pure (battery state/staleness, microphone target classification, orientation→rotation mapping), plus the manual/integration checks listed above. Existing workspace tests and `cargo clippy --workspace --all-targets -- -D warnings` must stay green.
- **Docs to update when implemented:** `README.md` (features/limitations/quick usage), `android/README.md` for FR-003, and any changed CLI/UI text. `docs/IMPLEMENTATION_PLAN.md` / `docs/ANDROID_IMPLEMENTATION_PLAN.md` status lines should be refreshed.
- **Out of scope for all three:** new protocol messages, cloud/account features, non-Windows virtual audio or camera endpoints, and UI redesign beyond the small additions described here.
