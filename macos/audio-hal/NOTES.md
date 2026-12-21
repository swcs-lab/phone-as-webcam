# P.A.W. Microphone — macOS CoreAudio HAL plug-in

Clean-room Audio Server Plug-in (`PhoneAsWebcamMic.driver`) that publishes a virtual,
input-only microphone named **P.A.W. Microphone**. It reads 48 kHz mono float32
PCM from the POSIX shared-memory ring `/pawaudio0` (written by the P.A.W. host)
and presents it to macOS apps as a 48 kHz, 2-channel, interleaved float32 LPCM
input stream (mono sample duplicated to left and right).

No vendor code, names or identifiers are used. The implementation is written
from the public `<CoreAudio/AudioServerPlugIn.h>` API contract and Apple's
publicly documented property model.

## Files

| File | Purpose |
|---|---|
| `PhoneAsWebcamMic.cpp` | Entire plug-in: shared-memory reader, HAL driver interface, property model, CFPlugIn factory. |
| `Info.plist` | CFPlugIn bundle metadata (`CFPlugInFactories` / `CFPlugInTypes`). |
| `build.sh` | Compiles `PhoneAsWebcamMic.driver/Contents/MacOS/PhoneAsWebcamMic`, copies `Info.plist`, ad-hoc signs. |
| `NOTES.md` | This document. |

Build output (not checked in): `macos/audio-hal/PhoneAsWebcamMic.driver/`.

## Bundle identity

| Item | Value |
|---|---|
| Bundle | `PhoneAsWebcamMic.driver` |
| Bundle ID | `dev.phoneaswebcam.mic` |
| Executable | `Contents/MacOS/PhoneAsWebcamMic` |
| Version | `1.0` (`CFBundleShortVersionString` and `CFBundleVersion`) |
| Minimum macOS | `12.3` (`LSMinimumSystemVersion`, `-mmacosx-version-min=12.3`) |
| CFPlugIn factory UUID | `4F555450-4157-4D49-4300-000000000001` |
| Factory function | `PhoneAsWebcamMic_Create` |
| Plug-in type UUID | `443ABAB8-E7B3-491A-B985-BEB9187030DB` (`kAudioServerPlugInTypeUUID`) |
| Manufacturer | `P.A.W.` |
| Device name / model name | `P.A.W. Microphone` |
| Device UID / model UID | `dev.phoneaswebcam.mic.device0` |
| Transport type | `kAudioDeviceTransportTypeVirtual` (`'virt'`) |
| Streams | One input stream only (direction `1`), terminal type microphone |

## Shared-memory contract (implemented by the reader)

POSIX shm name: `/pawaudio0` (index suffix `0`; `1..3` are reserved for future
multicam and are not created by this build).

- Created with `shm_open("/pawaudio0", O_CREAT | O_RDWR, 0666)`.
- Size: `64 + 48000 * 4 = 192064` bytes (`ftruncate` to that size when it differs).
- Mapped `PROT_READ | PROT_WRITE`, `MAP_SHARED`. The plug-in is the creator; if a
  valid segment already exists it is reused (including `write_pos` and `flags`).
  If `magic`/`version`/`sample_rate`/`channels`/`capacity_frames` do not match,
  the whole segment is zeroed and re-initialized (magic published last with a
  release store).

Header (64 bytes, native little-endian `u32`):

| Offset | Field | Value / meaning |
|---:|---|---|
| 0 | `magic` | `0x50415741` (little-endian memory bytes `41 57 41 50`) |
| 4 | `version` | `2` |
| 8 | `sample_rate` | `48000` |
| 12 | `channels` | `1` |
| 16 | `capacity_frames` | `48000` |
| 20 | `flags` | bit 0 = host streaming enabled (writer sets `1` during a session; `0` = output silence) |
| 24 | `write_pos` | `u32` count of mono frames ever written; writer stores samples first, then release-stores this |
| 28..63 | reserved | zero |
| 64.. | samples | `float32[capacity_frames]` mono; frame at position `p` lives at `ring[p % 48000]` |

Writer side (for the Rust host, not part of this directory): open the existing
`/pawaudio0` (the plug-in creates it when `coreaudiod` loads the driver),
`ftruncate`/`mmap` if needed, set header fields, write each mono float at
`ring[write_pos % 48000]`, then `__atomic_store_n(&write_pos, write_pos + 1,
__ATOMIC_RELEASE)` (or store a batch after writing the batch's samples). Toggle
`flags` bit 0 with the session. `write_pos` must be advanced as a **wrapping
`u32`**, and the ring index must be computed from that wrapped `u32`
(`write_pos % 48000`); do not derive the index from a wider counter, otherwise the
two sides disagree when `write_pos` wraps (≈24.8 h at 48 kHz, since 48000 does
not divide 2³²).

### Reader behaviour (`DoIOOperation` → `kAudioServerPlugInIOOperationReadInput`)

Executed on the HAL IO thread; it performs no allocation, no locking and no
syscalls.

1. If the segment could not be mapped or `flags & 1 == 0`: zero-fill the
   `N * 2` float stereo buffer and set `read_pos = write_pos`.
2. Load `write_pos` with `__atomic_load_n(..., __ATOMIC_ACQUIRE)`. `read_pos` is
   kept in plug-in state and reset to `write_pos` on start/enable/after silence
   (via an atomic reset flag consumed on the IO thread).
3. `available = write_pos - read_pos` (wrapping `u32`). If
   `available > 12000` frames (250 ms = `capacity_frames / 4`), drop the oldest
   audio: `read_pos = write_pos - 12000`. This covers both a writer that lapped
   the reader and general latency drift, keeping queued latency ≤ 250 ms.
4. A backwards jump in `write_pos` (signed comparison, so a normal `u32` wrap
   looks like a small positive step) is treated as a writer restart and resets
   `read_pos = write_pos`.
5. For each output frame: if `read_pos != write_pos`, load the mono sample with
   `__atomic_load_n(..., __ATOMIC_RELAXED)` as a 32-bit word, bit-cast to float,
   multiply by the software volume (default `1.0`), write it to left and right,
   and advance `read_pos`. Otherwise write `0.0f` stereo silence without
   advancing (`read_pos` stays at `write_pos`, so fresh audio plays with minimal
   delay when the writer resumes).
6. `frames > 0x100000` is rejected as an illegal operation; a null buffer is
   rejected with `kAudioHardwareIllegalOperationError`. Header capacity/format is
   validated once at attach; the constant `48000` is used in the IO path after
   validation, so a malformed mapping falls back to silence.

Note: the task description offered `read_pos = write_pos - capacity +
min(frames_to_read, capacity/4)` as a catch-up. This implementation instead
bounds latency to 250 ms in all overflow cases (`write_pos - capacity/4`), which
is the "sane catch-up" variant also allowed by the contract.

## HAL properties implemented

Object IDs: plug-in `1` (`kAudioObjectPlugInObject`), device `2`, input stream `3`.

**AudioPlugIn**: base class, class, owner, name, manufacturer, owned objects
(with class qualifier), bundle ID, device list (`[2]`), translate UID to device,
empty box list, translate UID to box (`kAudioObjectUnknown`), resource bundle
(`CFSTR("")`).

**AudioDevice** (scopes: global/input; output scope returns empty stream lists;
the device has no output stream):

- Base/class/owner, name (`P.A.W. Microphone`), model name, manufacturer
  (`P.A.W.`), owned objects, control list (empty).
- Device UID, model UID, transport type (`'virt'`), related devices (`[2]`),
  clock domain `0`, device is alive `1`, device is running / running somewhere,
  can be default device `1` (input/global), can be default system device `0`,
  latency `0`, safety offset `0`, streams, is hidden `0`.
- Nominal sample rate `48000.0` (settable; only `48000.0` accepted, other rates
  return `kAudioHardwareUnsupportedOperationError`), available nominal sample
  rates `{[48000, 48000]}`.
- Preferred channels for stereo `{1, 2}`, preferred channel layout (stereo
  Left/Right channel descriptions).
- `kAudioDevicePropertyZeroTimeStampPeriod = 16384` frames (≥ 10923 required by
  macOS 12+).
- Extra non-standard device property `'pvol'` (`0x70766F6C`, global scope,
  `Float32`, settable, clamped to `0.0..1.0`, NaN rejected): the software volume
  scalar applied to every sample in the IO callback. Default `1.0`. Not shown in
  System Settings/Audio MIDI Setup.

**AudioStream** (the single input stream): base/class/owner, owned objects
(empty), `IsActive` (settable, default `1`; change notifies the host via
`PropertiesChanged`), `Direction = 1`, `TerminalType = 'micr'`, `StartingChannel
= 1`, `Latency = 0`, `VirtualFormat`/`PhysicalFormat` and
`AvailableVirtualFormats`/`AvailablePhysicalFormats` =
`AudioStreamBasicDescription{ mSampleRate = 48000, mFormatID =
kAudioFormatLinearPCM, mFormatFlags = IsFloat | IsPacked | NativeEndian,
mBytesPerPacket = 8, mFramesPerPacket = 1, mBytesPerFrame = 8,
mChannelsPerFrame = 2, mBitsPerChannel = 32 }`. Format setters accept this exact
format as a no-op and reject anything else with `kAudioDeviceUnsupportedFormatError`.

**IO**: `WillDoIOOperation` says yes only to `kAudioServerPlugInIOOperationReadInput`
(in place). `StartIO`/`StopIO` reference-count clients, anchor the clock and
re-attempt shared-memory attach if it failed earlier. `GetZeroTimeStamp` returns
an anchor + `n * 16384` sample timeline derived from `mach_absolute_time()` and
`mach_timebase_info` (same model as Apple's public sample). Unsupported property
selectors return `kAudioHardwareUnknownPropertyError`; unknown object IDs return
`kAudioHardwareBadObjectError`; unsupported writes to known read-only properties
return `kAudioHardwareUnsupportedOperationError`.

## API assumptions (verified against public SDK headers)

Checked against public `AudioServerPlugIn.h`, `AudioHardwareBase.h` and
`AudioHardware.h` (macOS 10.11 / 11.3 / 14.5 SDK mirrors):

- `AudioServerPlugInDriverInterface` vtable order used (and required) is:
  `_reserved`, `QueryInterface`, `AddRef`, `Release`, `Initialize`,
  `CreateDevice`, `DestroyDevice`, `AddDeviceClient`, `RemoveDeviceClient`,
  `PerformDeviceConfigurationChange`, `AbortDeviceConfigurationChange`,
  `HasProperty`, `IsPropertySettable`, `GetPropertyDataSize`, `GetPropertyData`,
  `SetPropertyData`, `StartIO`, `StopIO`, `GetZeroTimeStamp`,
  `WillDoIOOperation`, `BeginIOOperation`, `DoIOOperation`, `EndIOOperation`.
  The plug-in returns its single `AudioServerPlugInDriverRef` from the
  `CFPlugInFactories` function when asked for `kAudioServerPlugInTypeUUID`, and
  `QueryInterface` accepts `IUnknownUUID` and
  `kAudioServerPlugInDriverInterfaceUUID`.
- **`GetPropertyDataWithQualifier` / `SetPropertyDataWithQualifier`**: these
  names were mentioned in the task, but they are **not** members of
  `AudioServerPlugInDriverInterface` in the public SDK headers checked
  (10.11 through 14.5) nor in the current Apple documentation. Qualified
  property access is delivered through the normal
  `GetPropertyDataSize`/`GetPropertyData`/`SetPropertyData` entry points, where
  `inQualifierDataSize`/`inQualifierData` are non-zero (used here for
  `kAudioObjectPropertyOwnedObjects` class qualifiers and
  `kAudioPlugInPropertyTranslateUIDToDevice`'s `CFStringRef` qualifier). No
  extra trailing function pointers were added because that would be an ABI
  guess. If a future SDK extends the vtable, re-check `AudioServerPlugIn.h` and
  update the initializer.
- Property selector values were taken from the fetched headers (for example
  `kAudioObjectPropertyOwner = 'stdv'`, `kAudioObjectPropertyOwnedObjects =
  'ownd'`, `kAudioDevicePropertyRelatedDevices = 'akin'`,
  `kAudioDevicePropertyDeviceIsRunning = 'goin'`,
  `kAudioDevicePropertyStreams = 'stm#'`, `kAudioStreamPropertyPhysicalFormat =
  'pft '`).
- `shm_open`/`ftruncate`/`mmap`/`fstat` declarations are assumed from
  `<sys/mman.h>`, `<unistd.h>`, `<sys/stat.h>` (POSIX shm on macOS lives in
  `libSystem`; no `-lrt`).
- Link flags: `-bundle` (MH_BUNDLE, what CFPlugIn bundles use) with
  `-framework CoreAudio -framework AudioToolbox -framework CoreFoundation`;
  `CoreAudio` supplies the framework headers, `CoreFoundation` supplies
  CFPlugIn/CFString/CFUUID symbols, and `mach_absolute_time`/`pthread` are in
  `libSystem`. `-fno-exceptions -fno-rtti -fvisibility=hidden` are used, with
  only `PhoneAsWebcamMic_Create` marked default visibility.

## Build (on macOS)

Requirements: macOS 12.3+ with Xcode Command Line Tools (`clang++`, `xcrun`,
`codesign`).

```sh
cd macos/audio-hal
./build.sh

# Single-architecture or custom deployment target:
ARCHS="-arch arm64" ./build.sh
MACOSX_DEPLOYMENT_TARGET=13.0 ./build.sh
```

The script produces `macos/audio-hal/PhoneAsWebcamMic.driver` with
`Contents/Info.plist` and `Contents/MacOS/PhoneAsWebcamMic`, then ad-hoc signs the
bundle (`codesign --force --sign -`). For distribution, sign with a Developer ID
Application certificate and notarize the enclosing package; replace the ad-hoc
sign step accordingly.

Inspect the result:

```sh
plutil -lint PhoneAsWebcamMic.driver/Contents/Info.plist
file PhoneAsWebcamMic.driver/Contents/MacOS/PhoneAsWebcamMic
codesign -dv PhoneAsWebcamMic.driver
nm -gU PhoneAsWebcamMic.driver/Contents/MacOS/PhoneAsWebcamMic | grep PhoneAsWebcamMic_Create
```

## Install / uninstall

HAL plug-ins are loaded by `coreaudiod` from `/Library/Audio/Plug-Ins/HAL/`
(admin rights required):

```sh
sudo rm -rf "/Library/Audio/Plug-Ins/HAL/PhoneAsWebcamMic.driver"
sudo cp -R macos/audio-hal/PhoneAsWebcamMic.driver "/Library/Audio/Plug-Ins/HAL/"
sudo chown -R root:wheel "/Library/Audio/Plug-Ins/HAL/PhoneAsWebcamMic.driver"
sudo killall coreaudiod
```

Uninstall:

```sh
sudo rm -rf "/Library/Audio/Plug-Ins/HAL/PhoneAsWebcamMic.driver"
sudo killall coreaudiod
```

## Manual verification recipe (not yet performed)

1. Build and install as above; watch `log stream --predicate 'process ==
   "coreaudiod"'` for plug-in load errors / sandbox denials.
2. `system_profiler SPAudioDataType` (or Audio MIDI Setup → Audio Devices)
   should list **P.A.W. Microphone** with one input stream, 2 channels, 48 kHz.
3. Start the host writer (to be implemented on the Rust side): open
   `/pawaudio0`, verify the 64-byte header (`magic`, `version = 2`, etc.), set
   `flags = 1`, and append known mono float samples (for example a 440 Hz sine
   at 48 kHz) while release-storing `write_pos`.
4. Record or monitor the device (QuickTime Player → New Audio Recording, or an
   app such as Audacity with the input set to P.A.W. Microphone) and confirm the
   tone is audible on both channels, silence when `flags = 0`, and no crash when
   the host stops/restarts or resets `write_pos`.
5. Optionally write `'pvol'` = `0.5` on device object `2` (global scope) and
   confirm the level halves.

There is no automated test in this directory; the shared-memory reader is
embedded in the HAL plug-in because a macOS SDK build was not available in the
authoring environment.

## Untested / known gaps and risks

- **Not compiled or run on macOS.** This change was authored on Windows. It was
  syntax-checked only with `g++ -std=c++17 -fsyntax-only -Wall -Wextra` against
  hand-written stub headers that mirror the public CoreAudio/CFPlugIn
  declarations; that catches C++ errors but is **not** an Apple SDK build and
  does not validate linking, CFPlugIn loading or `coreaudiod` behaviour. Run
  `./build.sh` on a Mac before relying on it.
- **`coreaudiod` sandbox vs. `shm_open`.** Audio Server Plug-ins may be
  sandboxed by the host. If `shm_open("/pawaudio0", ...)` or `mmap` is denied at
  load/start time, the plug-in still registers and outputs silence (and retries
  attach on `StartIO`). Whether the sandbox permits POSIX shared memory in
  `/var/run/shm`-style backing has not been verified on a real Mac; if it does
  not, the transport needs to move to a host-approved channel (for example a
  Mach service declared in `AudioServerPlugIn_MachServices`, or a file under a
  location the sandbox allows).
- **Host writer not implemented here.** The Rust host must adopt the
  `/pawaudio0` contract above; end-to-end audio has not been exercised.
- **Signing / Gatekeeper.** Only ad-hoc signing is scripted. A distributed
  installer needs Developer ID signing, notarization and probably a
  package/installer that copies the driver to `/Library/Audio/Plug-Ins/HAL/`.
- **48 kHz only, no output stream.** The device cannot be a default output or a
  system-output device and does not resample internally; 44.1 kHz requests are
  rejected and apps must let CoreAudio convert. The preferred-channel-layout
  property and stereo duplication assume two channels.
- **Clock/timestamp model.** `GetZeroTimeStamp` uses a fixed 16384-frame period
  and a constant seed of 1, reset on each first `StartIO` (same shape as Apple's
  public sample). If the HAL rejects or drifts on the timestamp model on a
  specific macOS version, this is the first area to revisit.
- **No `kAudioDevicePropertyIcon`, no controls, no custom property info list.**
  The `'pvol'` selector is a plain device property handled directly by the
  plug-in; clients discover/use it only if they know the selector. It is not
  advertised through `kAudioObjectPropertyCustomPropertyInfoList`.
- **`'pvol'` scope/element leniency.** `HasProperty` accepts any scope for
  device properties; values are returned regardless of scope, with empty stream
  lists for output scope. No real HAL behaviour has been observed to confirm
  this is sufficient.
- **Ring index at `u32` wrap.** As noted above, writer and reader must both
  compute `position % 48000` from the wrapped `u32` position. If the host prefers
  a wider monotonic counter, change the shared-memory contract (version bump)
  or pick a capacity that divides 2³².
- **`ftruncate` on size mismatch.** An existing `/pawaudio0` with a different
  size is resized to exactly 192064 bytes (and header-validated); only
  `/pawaudio0` (index 0) is supported.
