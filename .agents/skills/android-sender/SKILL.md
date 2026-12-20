---
name: android-sender
description: Work on the clean-room Android sender app in android/ (Kotlin + C++ JNI libopus): Camera2/EGL/MediaCodec pipeline, Opus audio, discovery, session, passcode gating, controls and telemetry. Use for Android-only changes and protocol parity with the desktop host.
---

# Skill: Android sender

## Use when

- You are changing the Kotlin sender or its small C++20 libopus JNI module.
- You need to mirror or improve on reference Android v2.9.7 behavior while staying wire compatible.

## Read first

- [`android/README.md`](../../../android/README.md) — build toolchain paths, MIUI install/root workaround, verified baseline device (Redmi Note 9 Pro, Android 12 / API 31).
- [`docs/ANDROID_PROTOCOL_SPEC.md`](../../../docs/ANDROID_PROTOCOL_SPEC.md) and [`docs/ANDROID_IMPLEMENTATION_PLAN.md`](../../../docs/ANDROID_IMPLEMENTATION_PLAN.md).
- Code: `android/app/src/main/java/dev/phoneaswebcam/sender/{Protocol,Discovery,Session,SenderService,VideoPipeline,AudioPipeline,OpusEncoder,MainActivity}.kt`; native code in `android/app/src/main/cpp/`.
- [`rules/wire-compatibility.md`](../../rules/wire-compatibility.md), [`rules/privacy-local-first.md`](../../rules/privacy-local-first.md).

## Key rules

- Application ID stays `id.web.studyworkchillsleep.phoneaswebcam` (Kotlin namespace `dev.phoneaswebcam.sender`); keep the existing JNI boundary; do not add native libraries without a licence and size review.
- Phone is the TCP **server** on 4699; device-info server 4697; UDP multicast discovery 4698; DNS-SD `_iriunwebcam._tcp.` (instance = 32-hex UID).
- Gate every state-changing message after `0x17` auth (do not replicate the reference app's auth weakness); `0x0b` never sends codec 0; stop audio on `audio_enable=0` as the documented clean-room improvement, while button 10 remains the real toggle.
- Respect runtime permissions (`camera`, microphone, notifications) and foreground service types `camera|microphone`; degrade honestly (advertise video-only when audio cannot be captured).
- Keep protocol/session/telemetry aligned with the Android spec; endpoint/port/discovery changes are wire changes (see [`workflows/protocol-change.md`](../../workflows/protocol-change.md)).
- UI text lowercase-brand-consistent (`phone-as-webcam`); no vendor/competitor names or logos.

## Build and verify

- Prereqs: SDK platform 35, build-tools 35/36, NDK `27.0.12077973`, CMake `3.22.1`, JDK 17, Gradle 8.14.9 (no checked-in wrapper). See `android/README.md` for cached paths.
- `& $gradle -p android :app:assembleDebug`; APK at `android/app/build/outputs/apk/debug/app-debug.apk`.
- Emulators cannot validate Camera2/MediaCodec/EGL — use a real phone. Test H.264 + HEVC (if available), upright/mirrored orientation, Opus packets, controls echo, passcode gate and reconnect. Force-stop the reference app (`com.jacksoftw.webcam`) if it conflicts on 4697/4699.
- Record verified behavior changes in `android/README.md`; PR notes state device model, Android version, codec/resolution and host command. Never claim a hardware result you did not observe.

## Known limits

Orientation follows display rotation (stale screen-off/locked; FR-003), battery % already sent every second (FR-001 host readout), MIUI screen-off may need a battery-optimization exemption, UDP multicast is best-effort on some APs.
