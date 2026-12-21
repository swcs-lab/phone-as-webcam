# P.A.W. Camera Extension (macOS CoreMediaIO system extension)

Clean-room P.A.W. virtual camera for macOS 12.3+. It is a CoreMediaIO camera
system extension (`SYSX`) built with plain `swiftc` (no Xcode project). It
exposes up to four `P.A.W. Camera` devices; each device pairs a **source**
stream (extension to camera apps) with a **sink** stream (the
`paw-camera-feed` helper writes frames into it). The extension relays sink
frames to the source stream, scaling aspect-fill if the active source format
differs from the incoming frame, and draws a placeholder frame while no sink
frames are flowing.

> **Status:** authored and reviewed on Windows against Apple's public
> documentation and public open-source CMIO extension examples. It has **not**
> been compiled or run on a Mac in this change. See
> [Unverified assumptions](#unverified-assumptions--risks) before shipping.

## Files

```text
macos/camera-extension/
├─ Sources/
│  ├─ main.swift                    entry point: startService, signals, run loop
│  ├─ PhoneAsWebcamCameraConstants.swift   identifiers, formats, custom property keys
│  ├─ ProviderSource.swift          CMIOExtensionProviderSource; cameraCount -> devices
│  ├─ DeviceSource.swift            CMIOExtensionDeviceSource; relay, vImage scaling, timer
│  ├─ StreamSources.swift           source/sink CMIOExtensionStreamSource wrappers
│  └─ PlaceholderRenderer.swift     CoreGraphics/CoreText placeholder drawing
├─ Info.plist                       SYSX bundle with CMIOExtension Mach service name
├─ dev.phoneaswebcam.camera-extension.entitlements   app-group entitlements template
├─ build.sh                         swiftc + lipo + plutil, optional codesign
└─ NOTES.md
```

Companion host-side feeder: [`../camera-feed/`](../camera-feed/NOTES.md).

## Product contract

| Item | Value |
|---|---|
| App bundle id | `dev.phoneaswebcam.app` |
| Extension bundle id | `dev.phoneaswebcam.camera-extension` |
| Built bundle directory | `build/dev.phoneaswebcam.camera-extension.systemextension` |
| Executable | `Contents/MacOS/PhoneAsWebcamCameraExtension` |
| `CFBundlePackageType` | `SYSX` (system extension; **no** `NSExtension` key) |
| `CMIOExtensionMachServiceName` | `dev.phoneaswebcam.camera`, or `$PAW_TEAM_ID.dev.phoneaswebcam.camera` when built with `PAW_TEAM_ID` |
| App-group entitlement | `$(TeamIdentifierPrefix)dev.phoneaswebcam.camera` (expanded by `build.sh`; must be byte-identical to the Mach service name) |
| Preferences suite | `dev.phoneaswebcam.shared`, key `cameraCount` (1...4, default 1; falls back to standard defaults) |
| Provider manufacturer / name | `P.A.W.` / `P.A.W. Camera` |
| Device names | `P.A.W. Camera`, `P.A.W. Camera #2`, `P.A.W. Camera #3`, `P.A.W. Camera #4` |
| Device UUIDs | `7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E50` … `…5E51`, `…5E52`, `…5E53` |
| Source stream | `PhoneAsWebcamVideoSource`, `CMIOExtensionStream.Direction.source` (0), UUID `7E57A101-0A7B-4C5D-9E8F-1A2B3C4D5E50` … `5E53` |
| Sink stream | `PhoneAsWebcamVideoSink`, `CMIOExtensionStream.Direction.sink` (1), UUID `7E57A201-0A7B-4C5D-9E8F-1A2B3C4D5E50` … `5E53` |
| Stream name args | The feeder prefers `PhoneAsWebcamVideoSink` by name; the device UUID is the primary lookup key |

The exact device UUIDs are shared with the Rust host / helper defaults and must
not change. The source/sink **stream** UUIDs were chosen for this clean-room
implementation (prefix `7E57A101` / `7E57A201`, same last bytes per device);
they only need to be unique and stable.

### Advertised formats (identical on source and sink, index order matters)

| Index | Width | Height |
|---|---|---|
| 0 | 1280 | 720 |
| 1 | 640 | 360 |
| 2 | 640 | 480 |
| 3 | 1920 | 1080 |
| 4 | 3840 | 2160 |
| 5 | 720 | 1280 |
| 6 | 1080 | 1920 |

- Pixel format: `kCVPixelFormatType_32BGRA` (`'BGRA'`).
- `CMIOExtensionStreamFormat`: `maxFrameDuration` = 1/30 s, `minFrameDuration`
  = 1/60 s, `validFrameDurations` = `[1/30, 1/60]`.
- One IOSurface-backed `CVPixelBufferPool` per format (width, height, BGRA,
  `kCVPixelBufferIOSurfacePropertiesKey: [:]`) with aux attributes
  `kCVPixelBufferPoolAllocationThresholdKey = 5`.
- Defaults: active format index 0, frame duration 1/30 s.

### Properties

| Object | Property | Kind |
|---|---|---|
| Provider | `.providerName`, `.providerManufacturer` | read-only strings (`P.A.W. Camera`, `P.A.W.`) |
| Device | `.deviceTransportType` = `kIOAudioDeviceTransportTypeVirtual` | read-only |
| Device | `.deviceModel` = device display name | read-only |
| Device | `4cc_coun_glob_0000` | NSNumber camera count (1...4); stored on write |
| Source stream | `.streamActiveFormatIndex` (default 0) | read/write |
| Source stream | `.streamFrameDuration` (default 1/30) | read/write, accepts 1/60...1/30 |
| Sink stream | `.streamActiveFormatIndex`, `.streamFrameDuration` | read/write |
| Sink stream | `.streamSinkBufferQueueSize` = 4, `.streamSinkBuffersRequiredForStartup` = 1, `.streamSinkBufferUnderrunCount`, `.streamSinkEndOfData` | sink queue properties |
| Sink stream | `4cc_rate_glob_0000` | float NSNumber, `1 / frameDuration` (read-only) |
| Sink stream | `4cc_runn_glob_0000` | bool NSNumber, sink running state (read-only) |

Custom properties use the `4cc_<fourcc>_glob_0000` spelling that
CMIOExtension maps onto the legacy CoreMediaIO property selector (`coun`,
`rate`, `runn` with global scope and main element).

### Relay and placeholder behavior

- **Sink consumption**: `startStream()` on the sink stores the authorized client
  and calls `stream.consumeSampleBuffer(from:completionHandler:)`. Every
  completion is handled on the device's serial queue:
  - non-nil sample buffer → relay it, then re-arm immediately;
  - nil/empty → re-arm after 10 ms (1 ms when `hasMoreSampleBuffers` is true),
    guarded by a consume generation so stop/start races cannot revive an old
    loop.
- **Relay**: on each sink frame, `now = host time in nanoseconds` (from
  `CMClockGetTime(CMClockGetHostTimeClock())`). If at least one source-stream
  client is active:
  - same BGRA geometry as the source active format → send the **same**
    `CMSampleBuffer` via `sourceStream.send(_:discontinuity:hostTimeInNanoseconds:)`;
  - otherwise (size or pixel format differs) → allocate a pooled BGRA buffer at
    the active source format and aspect-fill scale with
    `vImageScale_ARGB8888` (centered crop, `nil` temp buffer), wrap it with
    `CMSampleBufferCreateForImageBuffer` using the target format description
    and host-clock PTS, then send it;
  - non-BGRA inputs or pool failures are dropped and logged (rate-limited).
  The sink's `notifyScheduledOutputChanged(CMIOExtensionScheduledOutput(sequenceNumber:hostTimeInNanoseconds:))`
  is called for **every** consumed buffer so the producer's queue always drains,
  even when no camera app is reading the source.
- **Placeholder**: while at least one source client is active, a 30 Hz
  `DispatchSourceTimer` on the device queue sends placeholder frames in the
  source active format whenever the sink is not running or its last frame is
  older than 500 ms. The placeholder is a dark `#0E1116`-ish background with
  centered `Courier-Bold` 20 pt text `Please start phone-as-webcam` drawn with
  CoreText/CoreGraphics and a faint vertically mirrored copy beneath it. When
  sink frames are flowing the timer only emits nothing extra; forwarding on
  arrival is the primary path.
- **Termination**: `CMIOExtensionProvider.ignoreSIGTERM()` is called before
  `startService`, so SIGTERM/SIGINT are delivered to `DispatchSourceSignal`
  handlers that stop timers/invalidate consume loops and `exit(0)`.

## Building

On a Mac with the Xcode Command Line Tools (macOS 12.3+ deployment target):

```bash
cd macos/camera-extension
bash build.sh                                   # unsigned, host arch, -O
PAW_TEAM_ID=ABCDE12345 PAW_BUILD_NUMBER=2 \
  PAW_CODESIGN_IDENTITY="Developer ID Application: Example Corp (ABCDE12345)" \
  bash build.sh                                 # team-prefixed plist + signed bundle
```

Environment variables (see the header of `build.sh`):

- `PAW_TEAM_ID` — rewrites `CMIOExtension.CMIOExtensionMachServiceName` to
  `<TeamID>.dev.phoneaswebcam.camera` and expands `$(TeamIdentifierPrefix)` in
  the entitlements to `<TeamID>.`.
- `PAW_ARCHS` — default `uname -m`; set `PAW_ARCHS="arm64 x86_64"` for a
  universal binary (per-arch compile + `lipo`).
- `PAW_MARKETING_VERSION` (default `0.1.0`), `PAW_BUILD_NUMBER` (default `1`),
  `PAW_BUILD_DIR` (default `./build`), `PAW_DEBUG=1` (`-Onone -g`),
  `PAW_CODESIGN_IDENTITY`, `PAW_CODESIGN_TIMESTAMP=0`, `PAW_SWIFTC`.

Exact compile command per architecture:

```bash
xcrun --sdk macosx swiftc \
  -target arm64-apple-macos12.3 -O \
  -framework CoreMediaIO -framework CoreMedia -framework CoreVideo \
  -framework CoreFoundation -framework Foundation -framework Accelerate \
  -framework CoreGraphics -framework CoreText -framework IOKit \
  -o PhoneAsWebcamCameraExtension Sources/*.swift
```

Bundle assembly: create
`<out>/dev.phoneaswebcam.camera-extension.systemextension/Contents/{Info.plist,MacOS/PhoneAsWebcamCameraExtension}`,
then `plutil -replace` the version keys and Mach service name and `plutil -lint`
the plist.

## Installing and enabling on macOS

The extension is installed by the P.A.W. app (`dev.phoneaswebcam.app`), which
embeds the built bundle at:

```text
phone-as-webcam.app/Contents/Library/SystemExtensions/dev.phoneaswebcam.camera-extension.systemextension
```

The bundle directory **must** be named `<CFBundleIdentifier>.systemextension`.
The app activates it with the SystemExtensions framework (needs
`com.apple.developer.system-extension.install` on the app, a Developer ID
signature, and notarization when SIP is on):

```swift
import SystemExtensions

final class ExtensionInstaller: NSObject, OSSystemExtensionRequestDelegate {
    func activate() {
        let request = OSSystemExtensionRequest.activationRequest(
            forExtensionWithIdentifier: "dev.phoneaswebcam.camera-extension",
            queue: .main)
        request.delegate = self
        OSSystemExtensionRequest.submitRequest(request)
    }

    func request(_ request: OSSystemExtensionRequest,
                 actionForReplacingExtension existing: OSSystemExtensionProperties,
                 withExtension ext: OSSystemExtensionProperties) -> OSSystemExtensionRequest.ReplacementAction {
        // Bump CFBundleVersion on every build; macOS refuses same-version swaps.
        return .replace
    }

    func requestNeedsUserApproval(_ request: OSSystemExtensionRequest) {
        // Direct the user to System Settings > Privacy & Security and Allow.
    }

    func request(_ request: OSSystemExtensionRequest,
                 didFinishWithResult result: OSSystemExtensionRequest.Result) { /* .completed */ }

    func request(_ request: OSSystemExtensionRequest,
                 didFailWithError error: Error) { /* log */ }
}
```

Practical checklist (from Apple's docs and public field reports; all
silent-failure modes except the bundle name/platform ones are easy to hit):

1. **Team prefix and app group must match.** Apple's template uses
   `$(TeamIdentifierPrefix)$(PRODUCT_BUNDLE_IDENTIFIER)` for
   `CMIOExtensionMachServiceName`; `sysextd` requires the Mach service name to be
   prefixed by one of the teams' app groups on the extension. With
   `PAW_TEAM_ID` set, both become `<TEAMID>.dev.phoneaswebcam.camera`. Register
   the App Group `dev.phoneaswebcam.camera` (portal stores it team-prefixed) and
   assign it to the app and extension App IDs. Without a team prefix the
   extension builds but is not expected to activate.
2. **Bundle filename = bundle id** and `CFBundleSupportedPlatforms =
   ["MacOSX"]` (both present in the generated bundle).
3. **Install from `/Applications`**, not from `~/Applications` or a mounted DMG.
4. **Developer ID + notarization** for distribution with SIP enabled.
5. During development, `systemextensionsctl developer on` relaxes the version
   check for rebuilds (may need a reboot to take effect). Verify state with
   `systemextensionsctl list`.
6. macOS will not replace a running extension with the same `CFBundleVersion`;
   bump `PAW_BUILD_NUMBER`. Replacing/in-use camera extensions often needs a
   reboot before the new build serves both source and sink consistently.
7. First activation needs user approval in **System Settings → Privacy &
   Security** ("System software from … was blocked" → Allow), then re-run
   activation if needed.

### Extension environment

The extension runs as the `_cmiodalassistants` role user, not as you. Its
`os_log` output (subsystem `dev.phoneaswebcam.camera-extension`) is only visible
with `sudo`:

```bash
sudo log stream --info --debug --predicate 'subsystem == "dev.phoneaswebcam.camera-extension"'
sudo log show --last 5m --info --debug --predicate 'subsystem == "dev.phoneaswebcam.camera-extension"' --style compact
systemextensionsctl list
```

`cameraCount` is read at provider startup from `UserDefaults` suite
`dev.phoneaswebcam.shared` (then standard defaults), clamped to 1...4. The
extension is sandboxed, so writing that suite from the main app only shares the
same preferences domain if the app uses the matching suite/container; otherwise
set `cameraCount` in the extension's own defaults (e.g. `defaults write
dev.phoneaswebcam.camera-extension cameraCount -int 4`, domain depends on the
sandbox container) or change the default in `ProviderSource.readCameraCount()`.
Restart the extension (or reboot) after changing it.

## Verified API choices (public sources)

Confirmed against Apple Developer Documentation pages and the WWDC22 session
"Create camera extensions with Core Media IO" (10022), plus public open-source
CMIO extension projects used only as API-usage references:

- `CMIOExtensionProvider(source:clientQueue:)`, `addDevice(_:)`,
  `startService(provider:)`, `ignoreSIGTERM()`, `stopService(provider:)`.
- `CMIOExtensionProviderSource`: `connect(to:)`, `disconnect(from:)`,
  `availableProperties`, `providerProperties(forProperties:)`,
  `setProviderProperties(_:)`; `CMIOExtensionProviderProperties.name` /
  `.manufacturer`.
- `CMIOExtensionDevice(localizedName:deviceID:legacyDeviceID:source:)`,
  `addStream(_:)`; `CMIOExtensionDeviceSource`: `availableProperties`,
  `deviceProperties(forProperties:)`, `setDeviceProperties(_:)`;
  `CMIOExtensionDeviceProperties.model`, `.transportType`,
  `setPropertyState(_:forProperty:)`, `propertiesDictionary`.
- `CMIOExtensionStream(localizedName:streamID:direction:clockType:source:)`,
  `Direction.source/.sink`, `ClockType.hostTime`;
  `CMIOExtensionStreamSource`: `formats`, `availableProperties`,
  `streamProperties(forProperties:)`, `setStreamProperties(_:)`,
  `authorizedToStartStream(for:)`, `startStream()`, `stopStream()`.
- `CMIOExtensionStreamFormat(formatDescription:maxFrameDuration:minFrameDuration:validFrameDurations:)`.
- `CMIOExtensionStreamProperties`: `activeFormatIndex`, `frameDuration`,
  `sinkBufferQueueSize`, `sinkBuffersRequiredForStartup`,
  `sinkBufferUnderrunCount`, `sinkEndOfData`, `setPropertyState(_:forProperty:)`,
  `propertiesDictionary`; `CMIOExtensionPropertyState(value:)` taking
  `NSString`/`NSNumber`.
- `CMIOExtensionStream.consumeSampleBuffer(from:completionHandler:)` with
  handler `(CMSampleBuffer?, UInt64, DiscontinuityFlags, Bool, Error?) -> Void`;
  `send(_:discontinuity:hostTimeInNanoseconds:)`;
  `notifyScheduledOutputChanged(_:)` with
  `CMIOExtensionScheduledOutput(sequenceNumber:hostTimeInNanoseconds:)`.
- `CMIOExtensionClient.pid` / `.signingID`.
- `CMIOExtensionProperty(rawValue: "4cc_xxxx_glob_0000")` custom property bridge
  (WWDC22 10022, ~26:70–27:00).
- Info.plist shape from Apple's "Creating a camera extension with Core Media
  I/O" and the Xcode Camera Extension template: `CFBundlePackageType = SYSX`,
  `CFBundleSupportedPlatforms = [MacOSX]`, `NSSystemExtensionUsageDescription`,
  `CMIOExtension -> CMIOExtensionMachServiceName`; no `NSExtension` key.
- CoreMedia/CoreVideo/Accelerate: `CMVideoFormatDescriptionCreate`,
  `CVPixelBufferPoolCreate`, `CVPixelBufferPoolCreatePixelBufferWithAuxAttributes`,
  `CMSampleBufferCreateForImageBuffer`, `CMClockGetTime(CMClockGetHostTimeClock())`,
  `vImageScale_ARGB8888` (`nil` temp buffer documented by Apple).
- CoreText placeholder: `CTFontCreateWithName`, `CTLineCreateWithAttributedString`,
  `CTLineGetTypographicBounds`, `CTLineDraw`.

## Unverified assumptions / risks

1. **Not compiled or run on macOS.** There may be Swift-level type or
   concurrency diagnostics to fix on first build (most likely candidates:
   `CMIOExtensionPropertyState` generic inference for `NSNumber`/`NSString`,
   `CMIOExtensionDeviceProperties.transportType` assignment from
   `kIOAudioDeviceTransportTypeVirtual`, and Swift 6 Sendable warnings around
   the `consumeSampleBuffer` completion closure; `build.sh` uses the default
   Swift language mode).
2. **`kCMIOStreamPropertyDirection` semantics.** The task brief said to pick
   the sink on the client side with `kCMIOStreamPropertyDirection == 1`.
   Apple's CMIOHardwareStream header defines `0 = output stream`, `1 = input
   stream`, and several independent 2026 CMIO extension projects report
   measuring source = 1 and sink = 0 on the client side (inverse of
   `CMIOExtensionStream.Direction.source = 0 / .sink = 1`). The feeder therefore
   selects the sink **by stream name first** (`PhoneAsWebcamVideoSink`), then
   direction 0 on video streams, and only then falls back. If a future macOS
   reverses this again, the name match still wins.
3. **`cameraCount` defaults suite in a sandbox.** `UserDefaults(suiteName:
   "dev.phoneaswebcam.shared")` inside the sandboxed extension reads the
   extension's own preferences for that suite; the main app can only share it if
   it writes the same suite inside the shared app-group container (or the
   suite name matches an app group). Not runtime-verified.
4. **Custom property value bridging.** `4cc_coun_glob_0000`,
   `4cc_rate_glob_0000` and `4cc_runn_glob_0000` are provided as `NSNumber`
   property states. How the legacy C `CMIOObjectGetPropertyData` client sees
   NSNumber-backed custom properties (numeric width/type) is not runtime
   verified; treat these three optional properties as best-effort until tested
   on a Mac.
5. **Sink queue depth** is advertised as 4 (with
   `sinkBuffersRequiredForStartup = 1`). The spec did not fix a queue depth; 4
   gives ~130 ms of slack at 30 fps. If a producer ignores the queue count it
   may see full-queue drops.
6. **Scaling**: `vImageScale_ARGB8888` with a centered crop sized by rounded
   `dst / max(dst/src)`; sub-pixel rounding differences of ±1 px are possible
   for odd aspect combinations. Buffer pools are per format with allocation
   threshold 5, so a slow consumer causes dropped frames rather than
   allocations growing without bound.
7. **Sink sample buffers are not validated against the sink's active format**
   (only against the source active format when relaying). The feeder always
   sends BGRA at the host's decoded size; the extension scales to the source
   active format. If CoreMediaIO ever rejects non-matching sink buffers in
   `consumeSampleBuffer`, the feeder or extension will need to set the sink
   active format index to match.
8. **Placeholder timer semantics**: 30 Hz fixed timer regardless of the
   configured `frameDuration`; it emits when no source frames flow from the
   sink for 500 ms. The mirrored text copy is cosmetic and unverified visually.
9. **SIGTERM handling** uses `ignoreSIGTERM()` + `DispatchSourceSignal` +
   `exit(0)`. If `ignoreSIGTERM()` behaves differently on a given macOS version,
   the fallback is the system's default termination, which is still clean for a
   stateless relay.
10. **No caller authentication** on the sink stream (`authorizedToStartStream`
    returns `true`): public reports note `CMIOExtensionClient.signingID` is
    often `"unknown"` and there is no trustworthy identity check available to a
    sandboxed extension. Any local process that finds the sink stream and starts
    it can feed frames; this is documented rather than enforced.
