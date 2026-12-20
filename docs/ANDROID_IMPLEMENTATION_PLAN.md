# phone-as-webcam — Android Sender Implementation Plan

**Status (2026-12-19): implemented in `android/` and verified on the Redmi Note
9 Pro (Android 12 / API 31) against the desktop host** — direct TCP + ADB
forward, DNS-SD discovery, passcode `0x17` (accept + reject), H.264 and HEVC
1280x720 decode with 0 errors, 48 kHz Opus audio decode (306/306 packets, 0
errors), controls (zoom/mirror/camera switch/focus/AE) and mid-stream `0x0b`
1280x720 -> 640x480 resize with fresh SPS config frame. UDP multicast sends
best-effort on Wi-Fi (not observed through the test AP; DNS-SD and ADB
discovery work). See `android/README.md` for build/install/usage and the
final Antigravity review notes.

Goal: a clean-room Android app (`phone-as-webcam`) that replaces the reference
Android sender for use with the desktop receiver. It is wire-compatible with
the protocol documented in `ANDROID_PROTOCOL_SPEC.md` and the desktop host in
`DESKTOP_PROTOCOL_SPEC.md`, and is implemented only from those behavioral
documents and the clean-room Rust `phone-as-webcam-proto` crate.

Branding: app label **`phone-as-webcam`**, application ID
`id.web.studyworkchillsleep.phoneaswebcam` (Kotlin namespace
`dev.phoneaswebcam.sender`). The only old-vendor wire identifier kept is the
DNS-SD service type `_iriunwebcam._tcp.` required for discovery compatibility.
No code, resources or assets from the reference app are used.

## Scope

- Direct TCP session on port 4699, device-info server on 4697, UDP multicast
  discovery on 4698 (IPv4 + IPv6), DNS-SD advertisement `_iriunwebcam._tcp.`.
- H.264 (default) and HEVC encoding through Camera2 → EGL → `MediaCodec`
  surface input; media formats derived from the camera's capabilities.
- 48 kHz mono Opus audio (20 ms frames = 960 samples) captured with
  `AudioRecord` and encoded by a small C++20 JNI module wrapping libopus.
- Passcode challenge `0x17` with FNV-1a64 hash; all state-changing messages
  gated after a challenge (fixing the reference app's auth weakness).
- Controls: AE/AWB lock, flash/torch, mirror, zoom, camera switch, mic toggle,
  tap-to-focus/unlock, manual focus distance, camera list and basic telemetry.
- Foreground service (`camera|microphone`) with notification Stop action;
  simple native Android UI (start/stop, passcode, live status, connected host).
- Out of scope for v1: iOS, audio routing into other phone apps, cloud relay,
  MJPEG/portrait-only formats, background streaming without a foreground
  notification.

## Architecture

```text
MainActivity (native views: Start/Stop, passcode, status, logs)
   │ startForegroundService(ACTION_START, passcode)
   ▼
SenderService (foreground, partial WakeLock, Wifi MulticastLock)
   ├─ Discovery: NsdManager advertise _iriunwebcam._tcp.<UID> :4699
   │             UDP 0x118 blocks -> 239.255.188.58:4698 / [FF02::2:D644]:4698
   │             paused while a host session is active
   ├─ TcpServer4697: one-shot 0x118 device block, close
   ├─ TcpServer4699: accepts one host session (replaces stale client)
   │     └─ Session: framing, 0x17 challenge/auth, 0x01/0x0a/0x18 burst,
   │                reader loop (0x11/0x0b/0x09/0x10/0x12/0x19/unknown),
   │                synchronized outbound writer (0x08/0x07/0x10/telemetry)
   ├─ VideoPipeline: Camera2 + EGL14 rotation/mirror + MediaCodec
   │     H264/HEVC → Annex B access units → 0x08 frames
   │     └─ OrientationMath/OrientationTracker (FR-003): gravity sensor
   │        → 0/90/180/270 with hysteresis/dwell; live matrix update,
   │        display-rotation fallback; listener owned by SenderService
   └─ AudioPipeline: AudioRecord 48k/16-bit/mono → libopus JNI → 0x07 frames
```

## Wire compatibility notes (from clean-room protocol spec + Rust proto crate)

- Frame header: 4-byte little-endian `(type << 24) | total_len`; max
  `0x4c4b40`; no checksum/sequence/encryption.
- `0x01` block (also UDP datagram and 4697 reply): total 0x118 bytes; header
  `0x01000118`, UID 16 bytes at +4, category `2` u16 at +0x14, constant `2` u16
  at +0x16, NUL-padded UTF-8 name[0x100] at +0x18.
- `0x0a`: `{flags u32, count u32, {u32 w, u32 h, f32 fps} * count}`; bit0 audio
  available, bit16 HEVC advertised (set when a HEVC encoder exists).
- `0x0b`: `{u32 audio_enable, u32 codec, u32 width, u32 height, f32 fps}`;
  codec 1 = H.264, 2 = HEVC.
- `0x17`: payload 12 bytes `{u32 reserved=0, u64 challenge}`; phone sends a
  random challenge when a passcode is configured; host replies with
  `challenge ^ fnv1a64(passcode)`; mismatch => reject start / close session.
- `0x08`: `{f32 pts_seconds, Annex B access unit}`; parameter sets (H.264
  SPS/PPS, HEVC VPS/SPS/PPS) are emitted as a standalone config-only `0x08`
  first (host caches them); IDs/keyframes follow.
- `0x07`: `{u32 0, opus packet}` 48 kHz mono 20 ms.
- `0x09`: `{f32 echo_ts, f32 interval, f32 render_duration}` from host;
  echoed timestamp is used for pacing/backpressure (wait up to ~100 ms, then
  reuse the current frame if the host is behind).
- `0x10`: `{u32 button, u32 value_bits}`; buttons 1 AE/AWB lock, 2 flash, 3
  mirror, 4 zoom 0..100, 5 next camera, 10 mic, 14 select camera; phone emits
  10/12/13/14 etc. state events.
- `0x12`: `{f32 x, f32 y, u32 af}` `af=0` tap/lock, `1` unlock/continuous.
- `0x19`: `{u32 flags, f32 distance}` bit0 manual; `-1.0`/flags0 = auto.
- `0x18`: `{u32 count, u32 currentIdx, name[0x100] * count}`.
- `0x11` `{12,17}`, `0x0c` log-only, `0x1a` status indicator: accepted/ignored
  safely; `0x04` resets stream base; EOF/timeout ends session and resumes
  discovery.

## Phases and acceptance criteria

### Phase A — Scaffold & protocol core
- `android/` Gradle project (Kotlin, AGP, compileSdk 35, minSdk 26, target 35,
  NDK 27, CMake 3.22.1), application ID
  `id.web.studyworkchillsleep.phoneaswebcam` (Kotlin namespace
  `dev.phoneaswebcam.sender`), app label `phone-as-webcam`.
- `Protocol.kt`: pure Kotlin framing + all message codecs + FNV-1a64 + UID
  persistence (SharedPreferences, 16 random bytes, uppercase hex for DNS-SD);
  malformed frame handling never crashes; unit-testable without Android.
- Acceptance: unit tests for round-trip encoding/decoding, passcode verify,
  device block 0x118 layout, format/camera list, button conversions.

### Phase B — Discovery & session servers
- `Discovery.kt`: UDP multicast broadcaster (v4 239.255.188.58:4698 / v6
  `[FF02::2:D644]:4698`, 2 s period, per active interface, skips RNDIS/USB
  tether interfaces, stops while stream active) and NsdManager registration
  `_iriunwebcam._tcp.` port 4699, instance name uppercase 32-hex UID.
- `TcpServers.kt`: 4697 one-shot device block; 4699 session accept loop.
- `Session.kt`: challenge/auth gating, immediate 0x01/0x0a/0x18 burst, reader
  loop, synchronized outbound writes, disconnect cleanup/resume discovery.
- Acceptance: desktop host discovers phone via UDP/DNS-SD and ADB
  (`discover --connect-uid`), connects direct TCP, receives device block,
  format list and camera list; host sees format/camera selection; passcode
  challenge succeeds with matching passcode and rejects wrong/missing ones.

### Phase C — Video pipeline
- `VideoPipeline.kt`: Camera2 device selection + `StreamConfigurationMap`
  format list (intersection with encoder-supported even sizes, e.g. 1280x720,
  1920x1080, 1280x960, 640x480, 640x360 @ 30 fps); EGL14 shared context with
  camera `SurfaceTexture` input and encoder input `Surface` output; shader
  handles sensor rotation + front mirror + manual mirror; per-frame
  `eglPresentationTimeANDROID` timestamps in nanoseconds; MediaCodec
  `video/avc` / `video/hevc` surface-input encoder; output thread extracts
  csd parameter sets as standalone config-only `0x08`, then emits access
  units with relative `pts_seconds`.
- Mid-stream `0x0b` stops/restarts pipeline at the new codec/size/fps and
  resets stream base/timestamps so host epoch resync triggers.
- Pacing: use `0x09` echo for backpressure; keep frames flowing ~30 fps.
- Acceptance: real Redmi Note 9 Pro → desktop host decodes H.264 1280x720
  frames (0 decode errors, ~25–30 fps, correct orientation/mirror), and HEVC
  when requested; mid-stream 0x0b format change works.

### Phase D — Audio pipeline
- `cpp/opus_jni.cpp` + CMake: compile libopus (from xiph source fetched/vendored
  as a third-party dependency with its BSD license) for `arm64-v8a`, expose
  `nativeCreate/nativeEncode/nativeDestroy` (48 kHz, mono, 20 ms/960 samples,
  ~48–64 kbps); `AudioRecord` VOICE_RECOGNITION/UNPROCESSED 48k PCM16 capture
  on a dedicated thread; emit `0x07` packets.
- Audio starts when `0x0b audio_enable != 0` and RECORD_AUDIO is granted;
  button 10 toggles capture; permission denied advertises bit0=0 and omits
  audio.
- Acceptance: host decodes Opus (`audio: decoded > 0 samples > 0`, 0 decode
  errors, `audio_output` receives non-silent PCM); no crash on disconnect.

### Phase E — Controls, telemetry, lifecycle & UI
- Apply buttons/focus via Camera2 capture requests: button 1 AE/AWB lock,
  button 2 torch/flash (back camera), button 3 mirror toggle, button 4 zoom
  via `SCALER_CROP_REGION` (1x..maxDigitalZoom), button 5 next camera, button
  10 mic toggle, button 14 select camera; `0x12` AF regions + tap/lock or
  unlock continuous; `0x19` manual focus lens distance when bit0 else auto.
- Emit camera list `0x18`, initial button states (`0x10` buttons 2/3/5/10/13
  etc.), periodic 1 s telemetry (battery %, zoom/focus/AF state), optional
  ISO/exposure/WB telemetry when supported.
- `SenderService`: foreground notification with Stop action, partial wake
  lock, multicast lock, audio focus not required, clean stop releases camera,
  sockets, NsdManager, locks and stops discovery.
- `MainActivity`: native views — status, connected host/phase, camera/format
  summary, passcode field (stored in SharedPreferences, masked), Start/Stop,
  runtime permission requests (CAMERA, RECORD_AUDIO, POST_NOTIFICATIONS);
  activity restart safe while service runs.
- FR-003 orientation: pure `Orientation.kt` mapping/tracker with JVM unit
  tests; `SenderService` registers a low-rate gravity/accelerometer listener
  only while streaming and unregisters on stop; `VideoPipeline` applies the
  stable rotation to the existing GL/tap matrix live without restarting the
  camera/encoder, falls back to display rotation until the first stable sensor
  fix (or when no sensor exists), holds last stable when flat, logs each
  commit once and shows the current orientation in status/notification text.
  Manual on-device four-pose/screen-off matrix pass still pending.
- Acceptance: controls verified through GUI/CLI (zoom, camera switch, focus,
  mirror, mic, AE lock); passcode flow; reconnect after host disconnect;
  notification Stop works; screen-off streaming works on Redmi Note 9 Pro.

### Phase F — Hardening, verification, docs
- Fuzz/malformed-frame tests for Kotlin protocol parser; bounded queues and
  timeouts on socket I/O; strict auth gating of every state-changing message.
- Real-device matrix: Redmi Note 9 Pro (Android 12 / API 31) ↔ desktop host:
  direct Wi-Fi TCP, UDP + DNS-SD discovery, ADB discovery/forward; H.264 +
  HEVC; Opus audio; passcode; mid-stream 0x0b; vcam/OBS/GUI can all consume
  as before.
- Antigravity Gemini Helium xhigh reviews (plan/design, protocol core, video/
  audio/service, final integration); fix blocking findings.
- Update root `README.md`, `docs/IMPLEMENTATION_PLAN.md`, `android/README.md`
  with build/install/usage/limitations.

## Known risks / decisions
- EGL rotation/mirror correctness across back/front cameras requires checking
  on the device; fallback is sensor-orientation output via direct
  Camera2→MediaCodec surface.
- HEVC encoder availability varies by device: query `MediaCodecList`; only set
  `0x0a` bit16 when `video/hevc` encoder exists; fall back to H.264 otherwise.
- libopus is a third-party BSD dependency; keep its license notice; no
  reference-app code.
- Android 13+ notification permission and foreground-service type permissions
  are declared for modern API levels; minSdk 26.
- Phone installs use the existing `miui-smartphone` adb-install workaround
  when MIUI blocks `adb install`.
