# phone-as-webcam — Android sender

Clean-room Android app that replaces the reference Android webcam sender for
use with the `phone-as-webcam` desktop receiver. Wire-compatible with
`docs/ANDROID_PROTOCOL_SPEC.md` and the desktop host.

- **App label:** `phone-as-webcam`
- **Application ID (APK package):** `id.web.studyworkchillsleep.phoneaswebcam` (Kotlin namespace: `dev.phoneaswebcam.sender`)
- **Language:** Kotlin + small C++20 JNI module (libopus, BSD; see
  `app/src/main/cpp/third_party/opus/COPYING`). Third-party wire identifier
  `_iriunwebcam._tcp.` is kept only for DNS-SD discovery compatibility; no
  reference-app code/assets are used.

## Brand (Outpaw)

The sender uses the `phone-as-webcam` identity from `brand/guidelines.md`:

- **Launcher / splash icon:** adaptive Signal-orange tile with the Ink Outpaw symbol and a monochrome layer (`res/mipmap-anydpi-v26/ic_launcher*.xml`, `res/drawable/ic_launcher_foreground.xml`, `ic_launcher_monochrome.xml`), legacy PNGs in `res/mipmap-*dpi/`, and an Android 12+ splash on Signal via `values-v31/themes.xml`.
- **In-app UI:** `MainActivity` is styled with the brand palette (Paper `#F7F7F4`, Ink `#111111`, Signal `#FF4F1F`, Graphite/Mist), bundled Space Grotesk (Medium/Bold) and JetBrains Mono (Medium/SemiBold) fonts in `res/font/`, the launcher badge, “Nothing in between.” tagline, P.A.W. eyebrow, card layout, Signal primary button and status card.
- **Notification:** foreground-service notification uses the paw vector `res/drawable/ic_stat_paw.xml` with Signal accent colour; channel description carries the tagline.
- Resources are generated/updated by `brand/work/build_app_assets.py` and `brand/work/build_android_brand.py`. Screenshot: [`brand/applications/android-ui.png`](../brand/applications/android-ui.png).

## Features

- **Session (TCP 4699):** `0x17` passcode challenge (FNV-1a64, SecureRandom;
  a wrong reply closes the session and every other message is gated until auth
  succeeds), `0x01` device block, `0x0a` format list, `0x18` camera list,
  `0x0b` format select (H.264 / HEVC, width/height/fps, audio enable).
- **Discovery:** DNS-SD advertisement `_iriunwebcam._tcp.` (instance = 32-hex
  UID, port 4699), TCP 4697 one-shot `0x118` device block, UDP multicast
  `0x118` to `239.255.188.58:4698` and `[ff02::2:d644]:4698` every 2 s while no
  host is connected (best-effort; some APs filter multicast — DNS-SD and ADB
  USB/forwarding discovery still work).
- **Video:** Camera2 -> single EGL14 context (camera `SurfaceTexture` to
  `MediaCodec` input surface; `EGL_RECORDABLE_ANDROID=1`; mirror toggle in the
  vertex shader) -> `MediaCodec` `video/avc` (default) or `video/hevc`
  (`0x0b codec=2`). Formats are derived from the camera's output sizes and
  encoder capabilities (observed: 1920x1080, 1280x720, 1280x960, 640x480,
  640x360 @30). First keyframe emits a standalone Annex B config-only `0x08`
  (SPS/PPS or VPS/SPS/PPS), then `0x08` frames with relative `pts_seconds`;
  mid-stream `0x0b` restarts the pipeline at the new format with fresh config
  and timestamps. `SCALER_CROP_REGION` is a centered crop of the sensor active
  array matching the requested stream aspect ratio (for example 1280x720 on
  the 4640x3472 back sensor uses `Rect(0, 431, 4640, 3041)`, i.e. 4640x2610,
  reported by `dumpsys media.camera` as `[0 431 4640 2610]`); zoom scales
  inside that crop and is capped so the crop stays at or above Camera2's
  `ceil(activeArray / maxDigitalZoom)` minimum. The GL pass combines the
  `SurfaceTexture` transform matrix with the current orientation rotation
  and scales uniformly to cover the output frame, keeping square pixels:
  landscape fills the frame; portrait is upright and center-cropped to fill
  the frame (narrower field of view). The manual mirror flips the upright
  image horizontally; tap-to-focus is mapped through the same transform.
- **Orientation (FR-003):** physical orientation comes from a low-rate
  gravity/accelerometer listener registered with the foreground service only
  while streaming (unregistered on stop), so it follows the device even with
  auto-rotate off/locked or (where the OEM allows sensor delivery) the screen
  off (the partial wake lock keeps the process running). Rotation is computed
  relative to natural orientation
  (landscape-natural tablets work too), with 12 deg hysteresis and a 400 ms
  dwell (including 180 deg turns), flat/unknown readings hold the last stable
  orientation, and display rotation is used only as fallback until the first
  stable sensor fix or when no sensor is available. Committed changes update
  the running GL/tap matrix live without restarting Camera2/EGL/MediaCodec,
  log once as `old -> new (source=sensor, settled=<deg> deg)` (plus one
  fallback/start log and a sensor-failure reason log), and the current
  orientation is appended to the sender status/notification text.
- **Audio:** `AudioRecord` 48 kHz mono PCM16 (20 ms = 960-sample accumulation)
  -> libopus JNI (`OPUS_APPLICATION_AUDIO`, 64 kbps, mono) -> `0x07` frames.
  Starts when `0x0b audio_enable != 0` and RECORD_AUDIO is granted; button 10
  toggles capture; setting `audio_enable=0` stops an active capture
  (intentional clean-room improvement over the reference behavior).
- **Controls:** button 1 AE/AWB lock, button 2 torch/flash, button 3 mirror,
  button 4 zoom (via `SCALER_CROP_REGION` and `SCALER_AVAILABLE_MAX_DIGITAL_ZOOM`),
  button 5 next camera, button 10 mic toggle, button 14 camera index;
  `0x12` tap-to-focus/unlock (AF/AE regions + trigger); `0x19` manual focus
  distance/auto. Phone emits `0x10` button state echoes (2/3/4/5/10/13) and
  1 s battery/zoom telemetry, plus `0x18` camera list updates.
- **QR pairing (FR-005 slice):** **Scan QR to pair** opens a Camera2 + ZXing
  scanner (camera permission already required by the sender; scanner releases
  the camera before streaming) for the desktop's `paw-pair:1:...` QR offer. The
  scanner preview is measured to the camera's logical preview aspect for the
  current display rotation (no stretch; centered with bars) and uses a
  separately validated YUV_420_888 size for QR decoding. On
  a valid offer it starts the normal sender service if needed and sends
  `PAWPAIR/1 <token>\n` to the host's ephemeral pairing port; the desktop then
  connects to the phone's normal TCP 4699 session. Offers are validated for
  format/unicast IPv4 and tokens are never logged; stale/used QRs are rejected
  by the host. The normal `0x17` passcode gate is unchanged (the QR does not
  contain the passcode). ZXing core `3.5.3` is an Apache-2.0 Gradle dependency.
  The **Device name** field is persisted and sent in the normal `0x01` device
  block (control characters removed, trimmed, fallback model/`Android`,
  UTF-8-truncated to 255 bytes; host shows it as the peer name).
- **Service/UI:** foreground service (`camera|microphone`) with notification
  Stop action, partial WakeLock and MulticastLock; native Android UI with
  Start/Stop, device name, passcode field (stored in SharedPreferences), Scan
  QR to pair, live status line, runtime permission requests (CAMERA,
  RECORD_AUDIO, POST_NOTIFICATIONS).

## Build & install

Prerequisites: Android SDK (`C:\android\sdk`), build-tools 35/36, platform 35,
NDK 27.0.12077973, CMake 3.22.1, JDK 17, Gradle 8.14.9 (cached distribution).
`android/local.properties` points at `C:\android\sdk` (gitignored).

```powershell
$gradle = "$env:USERPROFILE\.gradle\wrapper\dists\gradle-8.14.9-bin\1y8513qqmsefhff9grb7vmfh3\gradle-8.14.9\bin\gradle.bat"
$env:JAVA_HOME = "C:\Program Files\Microsoft\jdk-17.0.15.6-hotspot"
& $gradle -p android :app:assembleDebug
# APK: android\app\build\outputs\apk\debug\app-debug.apk
```

MIUI (Redmi Note 9 Pro) blocks `adb install` with
`INSTALL_FAILED_USER_RESTRICTED`; install headlessly as root:

```powershell
adb -s d99ec650 push android\app\build\outputs\apk\debug\app-debug.apk /data/local/tmp/pw.apk
adb -s d99ec650 shell "su -c 'pm install -r /data/local/tmp/pw.apk'"
adb -s d99ec650 shell "rm -f /data/local/tmp/pw.apk"
# Optional permission grants for automated tests (UI also requests them):
adb -s d99ec650 shell pm grant id.web.studyworkchillsleep.phoneaswebcam android.permission.CAMERA
adb -s d99ec650 shell pm grant id.web.studyworkchillsleep.phoneaswebcam android.permission.RECORD_AUDIO
adb -s d99ec650 shell pm grant id.web.studyworkchillsleep.phoneaswebcam android.permission.POST_NOTIFICATIONS
```

The reference app (if installed) listens on 4697/4699 too; force-stop it before
starting this app: `adb shell am force-stop com.jacksoftw.webcam` (or uninstall
it once you no longer need it).

## Use

1. Open **phone-as-webcam** on the phone, optionally enter a passcode, tap
   **Start** (grant Camera/Microphone/Notifications when prompted; the phone
   shows a foreground notification with Stop).
2. Start the desktop receiver:
   ```powershell
   # TCP via ADB (recommended when USB connected)
   adb forward tcp:14699 tcp:4699
   phone-as-webcam --connect 127.0.0.1:14699 [--passcode <code>]

   # Or direct Wi-Fi / discovery (DNS-SD or ADB-USB forwarded session)
   phone-as-webcam --connect <phone-wifi-ip>:4699 [--passcode <code>]
   phone-as-webcam discover --connect-uid <UID> --passcode <code>
   ```
   The GUI (`phone-as-webcam-ui`) can also connect to the endpoint. Decoded
   frames flow to the virtual camera (`phone-as-webcam (Windows Virtual
   Camera)`) and audio to the selected output device.
3. The app stops advertising while a host is connected and resumes after the
   host disconnects/reconnects. Tap **Stop** or the notification Stop action to
   end.

## Verification (Redmi Note 9 Pro, Android 12/API 31; 2026-12-19 and 2026-12-20)

- H.264 1280x720@30 over ADB TCP: host decoded 164 frames, 0 errors; audio
  decoded 306/306 packets, 293760 samples, 0 errors; ~25–30 fps.
- HEVC (`--codec 2`) 1280x720: config-only VPS/SPS/PPS recognized by host,
  113 frames decoded, 0 errors; audio 217/217 packets decoded.
- Passcode: host without `--passcode` receives `0x17` challenge and reports
  `passcode required`; `--passcode 1234` gets reply accepted and streams.
- Mid-stream `0x0b` 1280x720 -> 640x480: host logs `Streaming 640x480@30`,
  fresh SPS config frame (len 30) observed; camera switch via button 5 also
  produced a fresh config frame and `0x18` list update.
- Controls echo verified: button 4 zoom=50, button 3 mirror, button 2 torch,
  button 10 mic, button 13 battery; `0x12`/`0x19` focus applied.
- Discovery: `phone-as-webcam discover` lists the phone via DNS-SD
  (`sources=[DNS_SD]`) and via ADB (`sources=[DNS_SD, ADB]`, `usb=true`,
  `session_target=adb 127.0.0.1:<port>`). UDP multicast send is implemented
  but no UDP peer was observed through the test Wi-Fi AP.
- Frame extraction from the 2026-12-19 host dump (`video.h264` -> PNG) showed
  an upright image, but that build stretched everything horizontally (see the
  2026-12-20 geometry fix below).
- Geometry fix (2026-12-20): the `SurfaceTexture` transform matrix logged on
  the device (back camera affine `(s,t) = (1-v, 1-u)`, front `(v, 1-u)` for
  the 1280x720 stream) presents a 720x1280 portrait logical image. The
  original shader sampled that portrait image over the full 1280x720 frame,
  swapping axes and stretching it by `(16/9)^2` (~3.16x horizontally). The GL
  pass now rotates the logical image by the remaining display rotation and
  scales uniformly to cover the output frame (landscape fills the frame,
  portrait center-crops to fill it); tap-to-focus uses the same matrix.
  On device, `dumpsys media.camera` during 1280x720 streaming confirmed stream
  1280x720 and `cropRegion [0 431 4640 2610]`; host dumps decoded H.264
  1280x720 (140 frames), HEVC 1280x720 (85 frames) and 1280x960 4:3 (40 frames)
  with 0 errors. Those device checks ran on the stream-aspect crop build before
  the final GL rotation/cover transform was added. The final transform was
  checked against synthetic scenes using the exact logged SurfaceTexture
  matrices for all four display rotations (portrait, ROTATION_180 and both
  landscape rotations), back and front. After the phone reconnected over Wi-Fi
  ADB, the final APK was reinstalled and a 1280x720 H.264 + Opus portrait
  stream ran on device (111 video frames and 204 Opus packets decoded, 0
  errors); an extracted front-camera portrait frame is upright with natural
  proportions (no stretch). The back camera was aimed at a dark featureless
  surface in the phone's current position, so its visual portrait/landscape
  checks remain covered by the synthetic matrix tests.
- Build: `:app:assembleDebug` succeeds (Kotlin + NDK CMake libopus JNI);
  `android/` is gitignored for `build/`, `.gradle/`, `.cxx/`.
- Orientation (FR-003, 2026-12-20): added pure `Orientation.kt`
  (`OrientationMath`/`OrientationTracker`) and 18 JVM unit tests in
  `OrientationTrackerTest` covering all four gravity quadrants, natural
  orientation offset, front/back invariance, flat/invalid vectors and
  threshold edge, 12 deg hysteresis (exact/wraparound boundaries), 400 ms
  dwell (including 180 deg turns, candidate changes, flat/NaN/deadband reset),
  flapping rejection, `shortestAngleDelta` wraparound, reset, and GL
  extra-rotation mapping: `:app:testDebugUnitTest` passed 18/18 (0
  failures/errors) and `:app:assembleDebug` succeeded. Sensor lifecycle was
  wired into `SenderService` (register on stream start, unregister on
  stop/disconnect) and live rotation override into `VideoPipeline`.
  On-device matrix/rotation verification with this build was not performed in
  this change (physical rotation with the Redmi Note 9 Pro held in all four
  poses, screen off and auto-rotate locked still needs a manual pass); see
  Limitations.
- QR scanner preview geometry (2026-12-20): `QrScannerGeometry.kt` adds pure
  logical-size/aspect (`logicalSize`, `previewAspect`, using sensor orientation
  plus display rotation for portrait- and landscape-natural devices) and
  aspect-fit (`fitSize`) helpers with 12 JVM tests in `QrScannerGeometryTest`.
  `QrScannerActivity` uses an aspect-fitting `TextureView` centered in the
  scanner layout, applies the display-rotation transform after layout settles
  (including 180-degree changes via `DisplayManager.DisplayListener`) and uses
  the actual SurfaceTexture transform to avoid double-rotating previews whose
  matrix already carries the rotation hint. It picks a preview/decode size from
  the SurfaceTexture + YUV_420_888 intersection (or aspect-matched fallback
  within the 1080p preview ceiling), and guards camera generations/reader
  shutdown on pause/finish. Verified on the Redmi Note 9 Pro (Android 12/API
  31): `:app:testDebugUnitTest` passed 33/33 tests, `:app:assembleDebug`
  succeeded, and device screenshots of the scanner in portrait showed the live
  preview upright with natural proportions and centered letterboxing instead of
  the previous full-screen stretch. Landscape/180-degree behavior is covered by
  the pure aspect tests and runtime transform-matrix detection; a physical
  four-pose device pass remains open. The Antigravity xhigh first-round review
  findings were addressed; the quota-limited follow-up re-review could not run.

## Limitations

- Orientation follows gravity/accelerometer sensors while streaming, with
  hysteresis/dwell and last-stable holding when the phone is flat. If no
  gravity/accelerometer sensor exists or no stable sensor orientation has ever
  been committed, it falls back to Android display rotation (`ROTATION_0/90/180/270`),
  which is still subject to rotation lock/screen-off staleness. Native portrait
  output dimensions are not negotiated: portrait remains upright and
  center-cropped to fill the landscape-coded frame, so hold the phone in
  landscape for the widest view. Mirror toggle and tap-to-focus use the same
  live transform after rotation changes.
- Android 12 (API 31) device tested; minSdk 26, targetSdk 35. HEVC depends on
  the device's `video/hevc` encoder; advertised only if a HEVC encoder is
  found. Audio requires RECORD_AUDIO; without it the app advertises video only.
- UDP multicast is best-effort (AP multicast filtering); DNS-SD + ADB discovery
  are the reliable paths.
- Controls are applied per Camera2 support; manual focus/zoom depend on camera
  capabilities; front/back camera switching restarts the pipeline (~1 s).
- Screen-off sensor delivery and streaming on MIUI may require disabling
  battery restrictions for the app (foreground service + partial wake lock are
  used; wake-up gravity/accelerometer sensors are preferred when available).
  If an OEM still throttles sensors while the screen is off, orientation will
  hold its last stable value rather than following the device.
- Not implemented: preview inside the app UI, USB-only host without ADB
  forwarding (DIAGNOSTIC etc. are log/ignored), and multi-host streaming.
