# phone-as-webcam — Android sender

Clean-room Android app that replaces the reference Android webcam sender for
use with the `phone-as-webcam` desktop receiver. Wire-compatible with
`docs/ANDROID_PROTOCOL_SPEC.md` and the desktop host.

- **App label:** `phone-as-webcam`
- **Package / applicationId:** `dev.phoneaswebcam.sender`
- **Language:** Kotlin + small C++20 JNI module (libopus, BSD; see
  `app/src/main/cpp/third_party/opus/COPYING`). Third-party wire identifier
  `_iriunwebcam._tcp.` is kept only for DNS-SD discovery compatibility; no
  reference-app code/assets are used.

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
  and timestamps. Hold the phone in landscape for an upright image (the
  pipeline passes the camera's native orientation and applies the manual
  horizontal mirror only).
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
- **Service/UI:** foreground service (`camera|microphone`) with notification
  Stop action, partial WakeLock and MulticastLock; native Android UI with
  Start/Stop, passcode field (stored in SharedPreferences), live status line,
  runtime permission requests (CAMERA, RECORD_AUDIO, POST_NOTIFICATIONS).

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
adb -s d99ec650 shell pm grant dev.phoneaswebcam.sender android.permission.CAMERA
adb -s d99ec650 shell pm grant dev.phoneaswebcam.sender android.permission.RECORD_AUDIO
adb -s d99ec650 shell pm grant dev.phoneaswebcam.sender android.permission.POST_NOTIFICATIONS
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

## Verification (2026-12-19, Redmi Note 9 Pro, Android 12/API 31)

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
- Frame extraction from host dump (`video.h264` -> PNG) shows a clear upright
  camera image.
- Build: `:app:assembleDebug` succeeds (Kotlin + NDK CMake libopus JNI);
  `android/` is gitignored for `build/`, `.gradle/`, `.cxx/`.

## Limitations

- Orientation is passed through from the camera sensor; hold the phone in
  landscape for an upright image. Mirror toggle works; rotation is not
  auto-applied.
- Android 12 (API 31) device tested; minSdk 26, targetSdk 35. HEVC depends on
  the device's `video/hevc` encoder; advertised only if a HEVC encoder is
  found. Audio requires RECORD_AUDIO; without it the app advertises video only.
- UDP multicast is best-effort (AP multicast filtering); DNS-SD + ADB discovery
  are the reliable paths.
- Controls are applied per Camera2 support; manual focus/zoom depend on camera
  capabilities; front/back camera switching restarts the pipeline (~1 s).
- Screen-off behavior on MIUI may require disabling battery restrictions for
  the app (foreground service + partial wake lock are used).
- Not implemented: preview inside the app UI, USB-only host without ADB
  forwarding (DIAGNOSTIC etc. are log/ignored), and multi-host streaming.
