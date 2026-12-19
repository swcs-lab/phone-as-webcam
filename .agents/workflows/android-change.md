# Workflow: Android sender change

## Flow

```mermaid
flowchart TD
    A["Read Android spec, android README and implementation plan"] --> B["Decide mirror versus clean-room improvement"]
    B --> C["Edit Kotlin and minimal JNI changes"]
    C --> D["Respect runtime permissions and foreground service types"]
    D --> E["Build with Gradle 8.14.9: :app:assembleDebug"]
    E --> F["Install on a real device; force-stop the reference app if ports conflict"]
    F --> G["Test H.264 and HEVC, orientation, Opus, controls, passcode and reconnect"]
    G --> H["Record device, Android version, codec and result in android README and PR"]
```

## Read first

- [`android/README.md`](../../android/README.md) (build paths, MIUI install note, verified device baseline) and [`docs/ANDROID_IMPLEMENTATION_PLAN.md`](../../docs/ANDROID_IMPLEMENTATION_PLAN.md).
- [`docs/ANDROID_PROTOCOL_SPEC.md`](../../docs/ANDROID_PROTOCOL_SPEC.md) for wire/session behavior and whether the desktop host already tolerates it.
- Key code: `android/app/src/main/java/dev/phoneaswebcam/sender/{Protocol,Discovery,Session,SenderService,VideoPipeline,AudioPipeline,OpusEncoder,MainActivity}.kt`; native code in `android/app/src/main/cpp/`.
- Rules: [`rules/wire-compatibility.md`](../rules/wire-compatibility.md), [`rules/privacy-local-first.md`](../rules/privacy-local-first.md).

## Steps

1. Check the spec and decide whether the clean-room sender should mirror or improve on the reference behavior (for example auth-gate every state-changing message after `0x17`, stop audio on `audio_enable=0`, advertise HEVC only when a HEVC encoder exists).
2. Edit the Kotlin file(s). Keep native JNI changes minimal and inside `android/app/src/main/cpp/`; do not add new native libraries without a licence and size review.
3. Respect runtime permissions (`camera`, microphone, notifications) and foreground service types `camera|microphone`; degrade honestly when a permission is missing (advertise video-only when audio cannot be captured).
4. Use the existing protocol/session/telemetry behavior and endpoint/port/discovery contracts; endpoint/port changes or new discovery records are wire changes — see [`workflows/protocol-change.md`](protocol-change.md).
5. Keep UI text lowercase-brand-consistent (`phone-as-webcam`); never add vendor/competitor names or logos.
6. Build with Gradle 8.14.9 (no checked-in wrapper), JDK 17, SDK platform 35, build-tools 35/36, NDK `27.0.12077973`, CMake `3.22.1`. See `android/README.md` for the cached Gradle/JDK/SDK paths and the MIUI `INSTALL_FAILED_USER_RESTRICTED` workaround.
7. Install and run on a real phone (emulators cannot validate Camera2/MediaCodec/EGL): test H.264 and HEVC if available, upright/mirrored video and orientation, Opus audio packets, controls echo, passcode gate and reconnect. Force-stop the reference app (`com.jacksoftw.webcam`) if it conflicts on ports 4697/4699.
8. Record the behavior change in `android/README.md` when verified, and describe device model, Android version, codec/resolution and host command in the PR.
9. Verify with `:app:assembleDebug` and, when protocol code changed, `cargo test -p phone-as-webcam-proto` and a real host session.

## Known limits to remember

- Orientation follows Android display rotation (stale when locked/screen off); FR-003 covers sensor-based detection. Portrait is upright and center-cropped to fill the landscape-coded frame.
- Battery % is already sent (`0x10` button 13 every second); FR-001 covers a host readout.
- MIUI screen-off behavior may need a battery-optimization exemption; record the device/OEM behavior instead of assuming a code bug.
- UDP multicast is best-effort on some APs; DNS-SD and ADB are the dependable paths.
