# Feature requests — battery %, microphone, orientation, format pickers and multi-device

| | |
|---|---|
| **Status** | Proposed — open for triage |
| **Requested** | 2026-12-20 |
| **Requested by** | Project owner |
| **Surfaces** | Windows host / desktop GUI; Android sender for FR-003 and for FR-005 (QR scanner and device-name setting) |
| **Protocol impact** | None for FR-001–FR-004 (FR-004 consumes the existing `0x0a` format list); FR-005 needs a new local QR pairing/multi-device flow — both specs, `phone-as-webcam-proto` tests and a compatibility note — plus an Android QR scanner; FR-006 is host/UI only |
| **Related docs** | [`README.md`](../README.md), [`DESKTOP_PROTOCOL_SPEC.md`](DESKTOP_PROTOCOL_SPEC.md), [`ANDROID_PROTOCOL_SPEC.md`](ANDROID_PROTOCOL_SPEC.md), [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md), [`ANDROID_IMPLEMENTATION_PLAN.md`](ANDROID_IMPLEMENTATION_PLAN.md), [`android/README.md`](../android/README.md), [`SECURITY.md`](../SECURITY.md), [`brand/guidelines.md`](../brand/guidelines.md), [`sinks/win-vcam-mf/README.md`](../sinks/win-vcam-mf/README.md), [`sinks/win-vcam/README.md`](../sinks/win-vcam/README.md) |

## Summary

| ID | Feature | Primary surface | Priority | Rough size |
|---|---|---|---|---|
| **FR-001** | Battery percentage readout | Desktop host GUI + host session state | P1 | S |
| **FR-002** | Microphone: phone audio as a selectable system microphone | Host audio output + GUI + Windows device routing | P1 | L |
| **FR-003** | Landscape / portrait detection | Android sender camera pipeline | P1 | M |
| **FR-004** | Resolution + FPS dropdown pickers with advertised-FPS detection | Desktop host GUI + host format state | P1 | M |
| **FR-005** | Multi-device connection: device list, QR pairing, automatic virtual camera/mic per device | Host session manager + desktop GUI + transport + Windows virtual endpoints + Android sender | P1 | XL |
| **FR-006** | Per-device settings accordions and multi-device preview | Desktop GUI + host/UI bridge | P1 | L |

**Suggested order:** FR-001 → FR-004 → FR-003 → FR-002 → FR-005 → FR-006. Battery is a small, self-contained win on data the phone already sends; format dropdowns are a contained host/UI improvement using data already advertised in `0x0a`; orientation fixes a known sender limitation; virtual-microphone routing is the prerequisite decision for per-device virtual microphones; multi-device (FR-005) and its per-device settings/preview (FR-006) are the largest architectural changes and should land last.

Sizes are rough t-shirt estimates for planning, not commitments. "P1" means "next user-facing polish", not a guarantee for a specific release.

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
- Touch points: `crates/phone-as-webcam-ui/src/panels.rs` (`build_formats_panel`/`build_format_rows`), `ui/src/controller.rs` (`select_format`, `formats`/`selected` signals), `ui/src/model.rs` (add pure helpers such as `resolutions(formats)` and `fps_for(formats, w, h)` plus fallback selection; reuse `format_fps`/`format_label`/`SelectedInfo::matches`).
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

- **Single session everywhere.** `crates/phone-as-webcam-host/src/session.rs` runs one connection/session; `UiSnapshot`/`ControlCommand` in `host/src/ui.rs` describe one phone (one format list, one video/audio path, one `UiSnapshot`); discovery/CLI connects to one phone.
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
- Choosing or shipping a Windows virtual audio driver here — the virtual microphone endpoint mechanism depends on FR-002's Option A/B decision (see Technical notes/risks).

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
- **FR-005.8 — Naming convention.** Both endpoints display as `P.A.W: <device name>` (prefix exactly `P.A.W: `, then the device name). `<device name>` comes from a name setting in the Android app (the same name shown in the device list and sent in the `0x01` device block). Examples: camera `P.A.W: Pixel 7`, microphone `P.A.W: Pixel 7`.
- **FR-005.9 — Name sanitization and uniqueness.** Handle missing/empty names with a fallback (e.g. `Android device`), strip/control-character sanitization, UTF-8-safe truncation to the wire field limit (`0x100` bytes including terminator) and Windows endpoint name limits. If two connected devices share a name, disambiguate deterministically (e.g. derived suffix) so both endpoints are distinguishable and stable; the list/accordion shows the same effective name. Reconnecting the same device reuses its endpoints without creating duplicates.
- **FR-005.10 — Virtual camera isolation.** Each device's camera feeds only its own virtual camera endpoint, with its own per-device SHM slot/name or equivalent isolation (the current single `phone_as_webcam_nv12_v1`/single MF camera CLSID and single cross-session mirror are not sufficient). Update the Rust publisher/reader, both C++ virtual cameras and the SHM contract docs in sync; keep the single-reader lock, header magic/version and triple-buffer semantics per device. Media Foundation virtual camera constraints (Windows 11 22000+, one-time elevated install; legacy DirectShow per-user HKCU) must be respected: automatic per-device creation must not require interactive admin per device; if the OS/privilege state prevents it, show an actionable error/limited mode instead of failing silently.
- **FR-005.11 — Virtual microphone isolation.** Each device's audio (48 kHz mono Opus decoded/resampled with existing drift control) routes to its own virtual microphone endpoint named `P.A.W: <device name>`, independent of other devices. Users can enable/disable the microphone per device (button 10) with per-device status; one device's mic mute/disconnect does not affect the others. This requires a Windows virtual audio endpoint mechanism that supports multiple named capture endpoints — i.e. the FR-002 Option B virtual audio device (or an explicitly defined equivalent). A single third-party virtual cable (FR-002 Option A) cannot provide automatically created per-device endpoints; document this dependency/limitation honestly.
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
- **Windows virtual microphones:** audio capture endpoints are provided by drivers/services; user-mode `cpal`/WASAPI cannot create OS microphone endpoints. This requires a virtual audio driver/endpoint design (FR-002 Option B) capable of multiple named endpoints, or an explicit, documented limitation if FR-005 ships camera endpoints first. Coordinate the decision with FR-002 before implementation.
- **Protocol/QR:** current roles (phone TCP server 4699, host client) do not match "phone scans desktop QR"; define the pairing flow (new host listener/pairing handshake or reversed direction). This is a wire/behavior change: update both specs, add `proto` tests, and document compatibility with old hosts/phones. Keep pairing local (no UPnP/internet). The QR scanner on Android needs camera permission handling and a licence review for any QR library; no new dependency without a reason and an `MIT OR Apache-2.0`-compatible licence.
- **Device name:** the Android app adds a device-name setting, persists it, and uses it in the `0x01` name field (bounded byte array, NUL-padded, no relying on NUL in parsers). The host validates and applies the `P.A.W: ` prefix; check Windows camera/mic friendly-name constraints and branding against `brand/guidelines.md`.
- **Resource bounds:** cap concurrent devices/configurable; each device adds a decoder, queues, an audio path and SHM; preview/decoding must stay responsive. Clean up stale SHM/registry entries for crashed/disconnected devices on startup/disconnect.

### Risks / open questions

- **Very large scope.** FR-005 spans protocol/discovery, Android scanner, multi-session host, multi-instance Windows virtual cameras and a Windows virtual audio endpoint mechanism. Consider a phased implementation (multi-session + device list → QR pairing → per-device camera endpoints → per-device mic endpoints) or sub-FRs while keeping this as the umbrella request.
- **Virtual microphone dependency.** Without FR-002 Option B (a shipped multi-endpoint virtual audio device), automatic per-device virtual microphones are not feasible; a single VB-Cable cannot represent multiple named microphones. Decide the FR-002 direction early.
- **MF virtual camera registration/admin.** MFCreateVirtualCamera registration and the elevated COM/DLL install may limit runtime creation of arbitrary named cameras; choose a design that avoids per-device UAC and verify on Windows 11 22H2+ and Windows 10 fallback.
- **QR direction & security.** Changing connection direction/adding a pairing handshake must not break existing discovery; the QR contains pairing information that must expire and not leak the passcode; the passcode gate remains plaintext-compatible (documented).
- **Naming and brand.** The requested literal prefix `P.A.W: ` should be checked against `brand/guidelines.md` (Outpaw identity); Windows friendly-name length/duplicate behaviour and localization need testing.
- **Device/session limits.** The number of connected devices, CPU/GPU decoding load and audio endpoint proliferation need practical caps and UI feedback.

---

## FR-006 — Per-device settings accordions and multi-device preview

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

## Cross-cutting notes

- **Compatibility:** FR-001–FR-004 keep the existing wire protocol and existing behavior with Android v2.9.7 / desktop peers. FR-001 consumes an existing button event; FR-002 changes only host routing/UI plus Windows endpoint discovery; FR-003 changes sender-side rotation selection; FR-004 consumes the existing `0x0a` format list (if a sender does not advertise every supported rate, expanding FPS detection needs sender/spec work). FR-005 is the exception: QR pairing and multi-device host endpoints are a wire/behavior change — both specs updated, `phone-as-webcam-proto` tests and a compatibility note — and the clean-room sender must add QR scanning; the reference v2.9.7 sender continues to work as a single device through the existing discovery paths. FR-006 is host/UI only and depends on FR-005; per-device virtual microphones also depend on the FR-002 routing/device decision (Option B).
- **Dependencies / sequencing:** FR-004 feeds FR-006 (resolution/FPS dropdowns become per-device settings). FR-005 must land (or at least the per-device host state) before FR-006. Per-device virtual microphones in FR-005 depend on FR-002's choice between virtual-cable-aware routing and a shipped virtual audio device; third-party VB-Cable alone cannot provide automatically created, per-device named endpoints.
- **Quality bar:** each feature should land with unit tests where the logic is pure (battery state/staleness, microphone target classification, orientation→rotation mapping, format resolution/FPS grouping and fallback, pairing payload and device-name formatting/uniqueness, per-device state isolation and preview layout), plus the manual/integration checks listed above. Existing workspace tests and `cargo clippy --workspace --all-targets -- -D warnings` must stay green.
- **Docs to update when implemented:** `README.md` (features/limitations/quick usage), `android/README.md` for FR-003/FR-005 (orientation, QR scanner, device-name setting), both protocol specs for FR-005 pairing/device names, the GUI and sinks READMEs for per-device endpoints/SHM, `SECURITY.md` if the pairing model changes the threat model, and any changed CLI/UI text. `docs/IMPLEMENTATION_PLAN.md` / `docs/ANDROID_IMPLEMENTATION_PLAN.md` status lines should be refreshed.
- **Out of scope for all six:** cloud/accounts/internet pairing, mixing multiple phones into one camera or one microphone endpoint, synchronized multi-view compositing, non-Windows virtual audio or camera endpoints, and UI redesign beyond the additions described here.
