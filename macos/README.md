# phone-as-webcam for macOS

Clean-room macOS host for **phone-as-webcam**. It speaks the same wire protocol
as the Windows/Linux host and the Android sender (see
[`docs/ANDROID_PROTOCOL_SPEC.md`](../docs/ANDROID_PROTOCOL_SPEC.md),
[`docs/DESKTOP_PROTOCOL_SPEC.md`](../docs/DESKTOP_PROTOCOL_SPEC.md) and the
reference notes in [`docs/IRIUN_MACOS_CLEANROOM_SPEC.md`](../docs/IRIUN_MACOS_CLEANROOM_SPEC.md)).

Everything is clean-room P.A.W.: our own bundle IDs, HAL plug-in, CoreMediaIO
extension, device UUIDs and shared-memory IPC. The only vendor-compatible
identifiers are the wire/network ones required to talk to existing phones and
peers (`_iriunwebcam._tcp.`, UDP `239.255.188.58:4698` / `[ff02::2:d644]:4698`,
TCP 4697/4698/4699, 4-byte frame header).

## Components

| Path | What it is |
|---|---|
| `crates/host` | Shared Rust host CLI (`phone-as-webcam`): discovery, ADB, TCP session, handshake, passcode, controls, media queues, preview/status bridge. |
| `crates/macmedia` | VideoToolbox H.264/HEVC decoder (hardware) with OpenH264 software fallback for H.264. Non-macOS hosts compile a stub. |
| `crates/sinks/src/mac_audio.rs` | Lock-free POSIX shared-memory ring writer for the virtual microphone. |
| `crates/sinks/src/shm.rs` | Triple-buffered NV12 POSIX shared memory (`/phone_as_webcam_nv12_v1`) for the camera feeder and a second preview mapping (`/phone_as_webcam_preview_v1`). |
| `macos/camera-extension` | CoreMediaIO system extension: `P.A.W. Camera` device with source + sink streams (BGRA, 7 formats). Relays and scales sink frames to the source stream; shows a placeholder when idle. |
| `macos/camera-feed` | `paw-camera-feed` helper: reads the NV12 shared memory and pushes BGRA `CMSampleBuffer`s into the extension's sink stream through CoreMediaIO. |
| `macos/audio-hal` | `PhoneAsWebcamMic.driver` Audio Server Plug-in (HAL): exposes `P.A.W. Microphone`, 48 kHz stereo float32, reading the `/pawaudio0` ring. |
| `macos/app` | Native AppKit front-end `phone-as-webcam.app`: launches the bundled host, shows the live preview from `/phone_as_webcam_preview_v1`, sends controls over stdin, shows status and requests activation of the bundled camera system extension (`OSSystemExtensionRequest`). |
| `macos/build.sh` | Builds all components and assembles `macos/build/phone-as-webcam.app`. |
| `macos/install.sh` | Installs the app to `/Applications` and the HAL plug-in to `/Library/Audio/Plug-Ins/HAL`, then restarts `coreaudiod`. |
| `macos/package-dmg.sh` | Packages the assembled app and HAL plug-in into a release DMG. |
| `macos/install-from-dmg.command` | Installer script included inside the release DMG. |

## Prerequisites (Mac test machine)

- macOS 12.3+ (CoreMediaIO extensions require 12.3; the host targets 12.3+).
- Xcode Command Line Tools (`swiftc`, `clang++`, `codesign`) and Rust ≥ 1.95
  with the `aarch64-apple-darwin`/`x86_64-apple-darwin` target matching the Mac.
- CMake (the vendored libopus build uses it) and the usual `cargo` network
  access for the first build.
- Optional: `adb` for USB discovery. Put an `adb` binary next to the host
  binary in the app bundle (`Contents/MacOS/adb`) or install Android platform
  tools on `PATH`.
- For loading the **system extension**, a Developer ID / Apple Development
  signing identity and a provisioning profile carrying the
  `com.apple.developer.system-extension.install` entitlement (the app) and the
  extension entitlement for the camera extension. Ad-hoc signing is enough to
  build/run the CLI and the HAL plug-in locally, but macOS will not activate an
  ad-hoc-signed system extension. See `camera-extension/NOTES.md`.

## Build

```bash
cd /path/to/phone-as-webcam
bash macos/build.sh
```

Optional environment variables:

- `CODESIGN_IDENTITY="Apple Development: Your Name (TEAMID)"` - sign the app,
  extension and HAL plug-in. When unset, every component and the final app are
  ad-hoc signed (`codesign --force --deep --sign -`); users still need the
  standard Open Anyway / `xattr -cr` workaround or the install scripts above.
- `PAW_TEAM_ID=TEAMID` — used to prefix the extension Mach service name
  (`TEAMID.dev.phoneaswebcam.camera`) and to align the `cameraCount` suite if
  needed.
- `PAW_APP_ENTITLEMENTS` - optional entitlements plist for signing the app
  (e.g. a copy of `macos/app/PhoneAsWebcam.entitlements` with `TEAMID` replaced
  by your team ID and paired with a provisioning profile).
- `CARGO_TARGET_DIR` - reuse an existing Cargo target directory.
- `PAW_ARCHS="arm64 x86_64"` - build a universal binary for Apple Silicon and Intel Macs (requires both Rust targets; the app, camera extension, feeder and HAL plug-in are each `lipo`'d).
- `PAW_MARKETING_VERSION` / `PAW_BUILD_NUMBER` - set the version fields in the app, extension and HAL plug-in Info.plists.

The script builds:

- the Rust host binary `phone-as-webcam` (release),
- `paw-camera-feed`,
- `dev.phoneaswebcam.camera-extension.systemextension`,
- `PhoneAsWebcamMic.driver`,
- `macos/build/phone-as-webcam.app` containing the host binary, `paw-camera-feed`,
  the Swift app and the system extension under
  `Contents/Library/SystemExtensions/`.

## Release DMG

GitHub releases publish a universal DMG (`phone-as-webcam-<version>-macos-universal.dmg`, arm64 + x86_64) containing:

- `phone-as-webcam.app` (GUI, bundled host CLI, camera feeder, camera system extension)
- `PhoneAsWebcamMic.driver` (HAL microphone plug-in)
- `Install phone-as-webcam.command` (copies both to `/Applications` and `/Library/Audio/Plug-Ins/HAL`)
- an `Applications` shortcut and `LICENSE`/`README.md`

Build and package locally with:

```bash
PAW_ARCHS="arm64 x86_64" PAW_MARKETING_VERSION=0.5.1 bash macos/build.sh
PAW_MARKETING_VERSION=0.5.1 PAW_REQUIRE_UNIVERSAL=1 bash macos/package-dmg.sh
```

### Free install without Gatekeeper warnings

Apple notarization requires a paid Apple Developer Program membership (US$99/year;
fee waivers exist for eligible nonprofits, accredited educational institutions
and government entities). Without notarization, browsers stamp the DMG/app with
the `com.apple.quarantine` flag and Gatekeeper blocks first launch.

The free workaround is to fetch/install with `curl` (which does not add the
quarantine flag) and strip quarantine from the installed copies:

```bash
curl -fsSL https://raw.githubusercontent.com/swcs-lab/phone-as-webcam/main/macos/install-release.sh | bash
```

`macos/install-release.sh` downloads the latest GitHub Release DMG with
`curl`, mounts it, runs `Install phone-as-webcam.command`, and clears
`com.apple.quarantine` recursively on `phone-as-webcam.app`,
`PhoneAsWebcamMic.driver`, and their installed copies (in `/Applications` and
`/Library/Audio/Plug-Ins/HAL`). Gatekeeper only evaluates quarantined items, so
the app launches normally afterwards without disabling Gatekeeper globally.
Use `PAW_VERSION=0.5.1` to pin a release or `PAW_DMG=/path/to.dmg` for a local
file.

### Manual install workaround (standard FOSS path)

If someone already downloaded the DMG in a browser and prefers the usual
open-source manual flow:

1. Drag `phone-as-webcam.app` to `/Applications`.
2. Either:
   - **Right-click → Open** on the app (older macOS versions; click **Open** in
     the confirmation dialog), or
   - **macOS 15+**: after the first blocked launch attempt, open **System
     Settings → Privacy & Security → Open Anyway**, or
   - clear the quarantine flag from Terminal (recommended for scripts/remote
     users):
     ```bash
     xattr -dr com.apple.quarantine /Applications/phone-as-webcam.app
     # common shorthand (clears all extended attributes):
     # xattr -cr /Applications/phone-as-webcam.app
     ```

   If you also copy the microphone plug-in manually, clear its quarantine too:
   ```bash
   sudo xattr -dr com.apple.quarantine /Library/Audio/Plug-Ins/HAL/PhoneAsWebcamMic.driver
   ```

   Better: run `Install phone-as-webcam.command` from the mounted DMG; it copies
   both artifacts and clears quarantine on the installed copies for you.
3. **Do not disable Gatekeeper system-wide** (`spctl --master-disable`): it is
   unsafe and unnecessary. Download only from the official repository/releases.

Release builds without `CODESIGN_IDENTITY` are **ad-hoc signed**
(`codesign --force --deep --sign - phone-as-webcam.app`, plus the helper,
extension and HAL plug-in) so the bundle seal and arm64 slices are valid. That is
not Apple notarization and does not bypass Gatekeeper; the standard
`Open Anyway` / `xattr -cr` steps above remain the FOSS workaround for
quarantined downloads.

The camera system extension still requires a signed/provisioned Developer ID
build to activate; the app UI, preview, host CLI and HAL microphone work
without it.

### Homebrew cask

A Cask is checked in at [`Casks/phone-as-webcam.rb`](../Casks/phone-as-webcam.rb)
(linked to the current GitHub release asset and SHA-256). Homebrew normally
quarantines cask downloads, but this cask's installer runs the DMG install with
`sudo` and clears `com.apple.quarantine` from the installed app and HAL
plug-in, so Gatekeeper does not block it afterwards:

```bash
brew tap swcs-lab/phone-as-webcam https://github.com/swcs-lab/phone-as-webcam.git
brew install --cask phone-as-webcam
```

Homebrew will ask for your sudo password because the HAL plug-in installs to
`/Library/Audio/Plug-Ins/HAL`. Upgrade with `brew upgrade --cask phone-as-webcam`
after the Cask's `version`/`sha256` are bumped for a release; uninstall with
`brew uninstall --cask phone-as-webcam`.

## Install

```bash
bash macos/install.sh
```

This copies the app to `/Applications/phone-as-webcam.app`, copies
`PhoneAsWebcamMic.driver` to `/Library/Audio/Plug-Ins/HAL/`, and runs
`sudo killall coreaudiod` so CoreAudio picks up `P.A.W. Microphone`. Open the app
from `/Applications`.

System extension activation (first run / after rebuild):

1. Launch `phone-as-webcam.app`; the app submits an
   `OSSystemExtensionRequest` for the bundled extension. Approve it in
   **System Settings → Privacy & Security** when prompted.
2. Alternatively enable developer mode and install from Terminal:
   `systemextensionsctl developer on` then activate via the app's request
   (`OSSystemExtensionRequest`); `systemextensionsctl list` should show
   `dev.phoneaswebcam.camera-extension [activated enabled]`.
3. Grant **Local Network** permission when macOS asks (needed for discovery and
   connecting to the phone on the LAN). If denied, enable it in
   **System Settings → Privacy & Security → Local Network** for phone-as-webcam
   (and for the bundled host if launched from Terminal).

Note: Apple requires the `com.apple.developer.system-extension.install`
entitlement and a provisioning profile for automatic activation. Without that,
the CLI/host, preview and HAL microphone still work; only the camera extension
needs the signed/approved path. Document this honestly when reporting results.

## Run the CLI directly

```bash
# Wi-Fi: discover phones, then connect to a UID
macos/build/phone-as-webcam.app/Contents/MacOS/phone-as-webcam discover --seconds 5
macos/build/phone-as-webcam.app/Contents/MacOS/phone-as-webcam \
  discover --connect-uid <32-hex-uid> --discover-seconds 5 --run-seconds 0 \
  --audio-output default --video-sink shm

# Direct TCP (e.g. after adb forward tcp:4699 tcp:4699)
macos/build/phone-as-webcam.app/Contents/MacOS/phone-as-webcam \
  --connect 192.168.1.8:4699 --seconds 0 \
  --audio-output default --video-sink shm
```

Useful flags on macOS:

- `--codec 2` requests HEVC; if VideoToolbox HEVC is unavailable the host
  automatically falls back to H.264 and sends a `0x0b` with codec 1.
- `--passcode <pass>` answers a `0x17` challenge.
- `--idle-timeout-ms 10000` is the default on macOS (0 disables): without a
  complete frame for 10 s the session closes cleanly.
- `--stdin-control` is used by the app: reads `button <id> <value>`,
  `focus_point <x> <y> <0|1>`, `focus_distance <flags> <distance>`,
  `format <w> <h> <fps>` and `stop` from stdin, and emits `[status] {...}` JSON
  lines to stdout. It enables the secondary preview shared memory mapping.
- The host auto-launches `paw-camera-feed` when the `shm` video sink starts
  (sibling of the host binary, `/Applications/phone-as-webcam.app/Contents/MacOS/`,
  or `PAW_CAMERA_FEED`). If the helper is not present, the virtual camera stays
  idle/placeholder while the CLI still works.

## IPC contracts (clean-room)

### Video (`/phone_as_webcam_nv12_v1`, `/phone_as_webcam_preview_v1`)

Reuses the existing triple-buffered NV12 layout from `crates/sinks/src/shm.rs`
(64-byte header, magic `0x49524E46`, 3 slots, atomic `state = (middle<<2)|reader_slot`,
per-slot `slot_seq`, tightly packed NV12). The camera mapping has exactly one
reader (`paw-camera-feed`); the preview mapping has exactly one reader (the
AppKit app). On Unix, POSIX shm objects are `"/" + name`; the host removes a
stale mapping whose owner PID is gone on create.

### Audio (`/pawaudio<0..3>`)

- 64-byte header: magic `0x50415741` ("PAWA"), version 2, rate 48000, channels 1,
  capacity 48000 frames, flags (bit 0 = streaming enabled), write_pos (monotonic
  mono frame count), reserved to 64; then `float32` ring of 48000 samples.
- Writer (host): stores samples into `ring[write_pos % capacity]`, release-stores
  `write_pos`; attaches lazily to the segment created by the HAL plug-in.
- Reader (`PhoneAsWebcamMic.driver`): acquire-loads `write_pos`, outputs the mono sample
  to both stereo channels, skips ahead if the writer lapped it, outputs silence
  while the flag is off or the ring is empty.
- 48 kHz mono float32 normalized to -1..1 in the ring; HAL output is 48 kHz
  stereo interleaved float32.

### Device identifiers

- App: `dev.phoneaswebcam.app` (`phone-as-webcam.app`).
- Camera extension: `dev.phoneaswebcam.camera-extension`, Mach service
  `dev.phoneaswebcam.camera` (team-prefixed when `PAW_TEAM_ID` is set).
- Camera devices: `P.A.W. Camera`, `P.A.W. Camera #2..#4`, UUIDs
  `7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E50` .. `...5E53`.
- HAL plug-in: `dev.phoneaswebcam.mic` (`PhoneAsWebcamMic.driver`), device
  `P.A.W. Microphone`, UID `dev.phoneaswebcam.mic.device0`.

## Verification checklist on the MacBook

Record the macOS version, Mac model/arch, Xcode/CLT version and what was
actually exercised:

1. `bash macos/build.sh` completes; `cargo test -p phone-as-webcam-macmedia`,
   `cargo test -p phone-as-webcam-sinks` and host tests pass on macOS.
2. `P.A.W. Microphone` appears in **Audio MIDI Setup** / System Settings after
   installing the HAL plug-in and restarting `coreaudiod`.
3. `paw-camera-feed --help` / camera permission test: extension device appears
   in `systemextensionsctl list` and camera apps (FaceTime/Photo Booth/OBS), or
   record the exact signing/permission blocker.
4. Discover a phone over Wi-Fi (DNS-SD and/or UDP) and over ADB USB
   (`adb devices` shows `device`; host adds `[USB]` peer and uses local port
   pair starting at 4600).
5. Connect with H.264 and then HEVC: preview in app, frames in
   `/phone_as_webcam_nv12_v1`/`preview`, audio in `P.A.W. Microphone`, controls
   (mic/flash/flip/next camera/shutdown/focus/zoom), passcode challenge/reply
   (wrong passcode → phone "Access denied", right → video), disconnect (10 s
   idle timeout with no frames closes session), and Phone battery readout.
6. Check audio/video in a real consumer app (Zoom/Teams/OBS/FaceTime) and write
   the observed result in the PR/notes — do not claim a consumer test that was
   not run.

## Limitations / risks (known before Mac testing)

- The Swift extension/feeder/app and C++ HAL plug-in were written on Windows
  against public Apple API documentation and could not be compiled or run
  there; expect API/signing fixes on first Mac build. See `NOTES.md` in each
  component directory for verified signatures and assumptions.
- System extension activation requires Apple signing/entitlements and user
  approval; ad-hoc builds cannot activate it. The fallback path is CLI +
  preview + HAL microphone without the virtual camera.
- macOS Local Network privacy must be granted for discovery/connection.
- Multi-camera (4 devices) is supported by the identifiers/layout but the host
  currently runs one session/device (`/pawaudio0`, camera UUID `...5E50`).
- Passcode hashes are not persisted to NSUserDefaults by the CLI; the app passes
  `--passcode` for the current session.
