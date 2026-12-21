# paw-camera-feed (macOS host-side camera feeder)

Small command-line Swift binary that reads the Rust host's triple-buffered NV12
POSIX shared memory and pushes BGRA frames into the P.A.W. Camera Extension's
sink stream through the legacy CoreMediaIO client API. The extension relays
those frames to its source stream, so camera apps see the phone's video.

> **Status:** authored and reviewed on Windows against Apple's public
> documentation and public CMIO examples. It has **not** been compiled or run
> on a Mac in this change. See [Unverified assumptions](#unverified-assumptions--risks).

It is the clean-room counterpart of the "main app pushes sample buffers into the
extension sink stream" half of the macOS design; it does not use any of the
vendor's binaries, IDs or code.

## Files

```text
macos/camera-feed/
├─ Sources/
│  ├─ main.swift               entry point: CLI, signal handling, poll/pace loop
│  ├─ Options.swift            argument parsing, POSIX shm name normalization, stderr log
│  ├─ SharedFrameReader.swift  POSIX shm reader + triple-buffer atomic protocol
│  ├─ paw_atomic.h             Clang __atomic helpers for header state / slot_seq
│  ├─ CMIOClient.swift         CMIO device/stream discovery, queue, start/stop, enqueue
│  ├─ BgraConverter.swift      NV12 -> packed BGRA (BT.601 limited range)
│  └─ FrameFactory.swift       pooled IOSurface BGRA CVPixelBuffers + CMSampleBuffers
├─ build.sh                    swiftc + lipo (optional universal binary)
└─ NOTES.md
```

## Building

On a Mac with the Xcode Command Line Tools (macOS 12.3+ deployment target):

```bash
cd macos/camera-feed
bash build.sh                                   # -> build/paw-camera-feed
PAW_ARCHS="arm64 x86_64" bash build.sh          # universal binary
```

Environment: `PAW_ARCHS` (default `uname -m`), `PAW_BUILD_DIR` (default
`./build`), `PAW_DEBUG=1`, `PAW_SWIFTC`.

Exact compile command per architecture:

```bash
xcrun --sdk macosx swiftc \
  -target arm64-apple-macos12.3 -O \
  -import-objc-header Sources/paw_atomic.h \
  -framework CoreMediaIO -framework CoreMedia -framework CoreVideo \
  -framework CoreFoundation -framework Foundation -framework Accelerate \
  -o paw-camera-feed Sources/*.swift
```

## Usage

```text
paw-camera-feed [options]

  --shm-name <name>      POSIX shared-memory name without the leading '/'
                         (default: phone_as_webcam_nv12_v1)
  --device-uid <uuid>    P.A.W. camera device UUID, matched case-insensitively
                         (default: 7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E50)
  --sink-stream <name>   Stream name to prefer as the sink
                         (default: PhoneAsWebcamVideoSink)
  --fps <n>              Output frame rate, 1...120 (default: 30)
  -h, --help             Show help and exit
```

Typical session (the Rust host publishes to the default shm name):

```bash
cargo run -p phone-as-webcam-host -- --connect <phone>:4699 --video-sink shm
./build/paw-camera-feed                       # feeds "P.A.W. Camera" (UUID ...5E50)
./build/paw-camera-feed --device-uid 7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E51   # "#2"
```

The helper opens the shm name as `"/" + name` (a single leading slash),
retries every 500 ms while either the shared memory or the camera device is
missing, logs concise status changes to stderr, and exits cleanly on
SIGINT/SIGTERM (calling `CMIODeviceStopStream` and unmapping).

## Shared-memory contract (reader side)

Matches `crates/sinks/src/shm.rs` on Unix, where the POSIX mapping name is
`"/" + shm-name` (default `/phone_as_webcam_nv12_v1`). The helper does not
create or truncate the object: it calls `shm_open(posixName, O_RDWR)`, takes
the size from `fstat`, maps it `MAP_SHARED`, and validates everything against
the mapped length:

| Offset | Field | Check |
|---|---|---|
| 0 | magic `0x49524E46` ("IRNF") | equal |
| 4 | version | `1` |
| 8, 12 | width, height | both > 0, even, ≤ 8192 |
| 16 | pixel_format | `0` (NV12) |
| 20 | slot_count | `3` |
| 24 | slot_size | `width * height * 3 / 2` |
| 28 | slot_stride | `(slot_size + 63) & ~63` |
| 32 | slots_offset | `64` |
| 36 | owner PID (Unix stale-mapping probe in `shm.rs`) | ignored by the feeder |
| 40 | state `(middle << 2) \| reader_slot` | only low 4 bits; middle, reader < 3; middle ≠ reader |
| 48..60 | slot_seq[0..3] | read with acquire ordering |
| 64 + slot * slot_stride | tightly packed NV12 slot | `slot_size` bytes, range checked against mapping length |

Slot layout: `width * height` Y bytes followed by `width * height / 2`
interleaved U/V bytes (chroma row stride = `width`).

Reader protocol (single reader; the helper adopts `read_slot = state & 3` at
open, exactly like `ShmFrameReader::open` in Rust):

1. CAS-loop on `state` (offset 40) swapping middle and our read slot:
   `desired = (read_slot << 2) | middle`; on success `read_slot = old middle`
   and that slot is ours to read. Any invalid state or a reader field that no
   longer matches our local `read_slot` poisons the reader (logged, reopened).
2. Load `slot_seq[read_slot]` with acquire ordering. If it is not newer than the
   previously returned sequence (wrapping `u32` comparison; `0` never counts as
   newer), return "no new frame".
3. Copy `slot_size` bytes from `slots_offset + slot * slot_stride` after
   checking the range against the mmap length.

All `state` and `slot_seq` accesses go through Clang `__atomic` builtins in
`Sources/paw_atomic.h` (`__ATOMIC_SEQ_CST` load/CAS and `__ATOMIC_ACQUIRE` for
slot sequences) via `-import-objc-header`; there are no plain reads/writes of
the atomic header words. Every open also re-checks that the POSIX name still
refers to the same `st_dev`/`st_ino` (once per second while running), so a
restarted host that unlinks and recreates the shm object is detected and the
mapping is reopened.

## CMIO client side

- Enumerates devices from `kCMIOObjectSystemObject` via
  `kCMIOHardwarePropertyDevices`, reads `kCMIODevicePropertyDeviceUID`
  (`CFString`, `takeRetainedValue`), and matches `--device-uid`
  case-insensitively.
- Enumerates `kCMIODevicePropertyStreams`; for each stream logs name
  (`kCMIOObjectPropertyName`), `kCMIOStreamPropertyDirection` and whether
  `kCMIOStreamPropertyFormatDescription` has media type `'vide'`.
- Selects the sink stream by **name** (`PhoneAsWebcamVideoSink`, then any name
  containing "sink"), then by direction 0 on video streams, then any output
  stream, then any video stream. See the direction note below.
- Calls `CMIOStreamCopyBufferQueue(stream, alteredProc, nil, &queue)` with a
  non-nil no-op `CMIODeviceStreamQueueAlteredProc` (with a nil proc the API
  returns `noErr` but yields no queue), takes the retained `CMSimpleQueue`, then
  calls `CMIODeviceStartStream(device, stream)`.
- On every enqueue: drops without blocking when
  `CMSimpleQueueGetCount(queue) >= CMSimpleQueueGetCapacity(queue)`; otherwise
  wraps the sample buffer with `Unmanaged.passRetained(...).toOpaque()` and
  calls `CMSimpleQueueEnqueue(queue, element:)`. If the enqueue fails, the extra
  reference is released and `-12773` (`kCMSimpleQueueError_QueueIsFull`) is
  reported as a full queue.
- On exit / failure: `CMIODeviceStopStream(device, stream)`, then release the
  queue. If the device disappears or its CMIO object id changes (checked once
  per second), the helper stops, logs, and re-attaches.

### Why not select by `kCMIOStreamPropertyDirection == 1`?

The task brief suggested `kCMIOStreamPropertyDirection == 1` for the sink.
Apple's `CMIOHardwareStream.h` defines the stream property as "0 means that this
CMIOStream is an output stream and a value of 1 means that it is an input
stream", and several independent public CMIO extension projects report that a
CMIOExtension **source** stream surfaces as `direction == 1` while its **sink**
stream surfaces as `direction == 0` (the inverse of the
`CMIOExtensionStream.Direction` raw values 0 = source, 1 = sink). Starting the
wrong stream makes `CMIODeviceStartStream` succeed while the extension's sink
handler never fires. Selecting by the registered stream name first is
unambiguous regardless of the OS's direction convention; the direction 0
fallback matches the measured header semantics.

## Frame path and pacing

1. Main loop polls at roughly 250 Hz (sleep 4 ms with no pending frame, 2 ms
   while a frame is waiting, 25 ms while waiting for shm/device). SMEM is only
   read (`readLatest()`) when no frame is pending, so the newest published frame
   is always picked up and older frames are skipped naturally. (SMEM above means
   shared memory.)
2. Output is paced to `--fps` (default 30 fps) using
   `DispatchTime::uptimeNanoseconds`; a pending frame is converted and enqueued
   once the next slot is due. Queue-full frames are simply dropped.
3. `FrameFactory` keeps one `CMFormatDescription` and one `CVPixelBufferPool`
   per frame size. Buffers are `kCVPixelFormatType_32BGRA` with
   `kCVPixelBufferIOSurfacePropertiesKey: [:]` (IOSurface-backed, as required
   for CMIO sample buffers) and `kCVPixelBufferCGImageCompatibilityKey: true`.
4. `Nv12ToBgra.convert` converts tightly packed BT.601 limited-range NV12 into
   packed BGRA using integer arithmetic, honoring the pixel buffer's
   `bytesPerRow`, then `CMSampleBufferCreateForImageBuffer` wraps it with
   `presentationTimeStamp = CMClockGetTime(CMClockGetHostTimeClock())`, duration
   1/fps, `decodeTimeStamp = .invalid`.

## Verified API choices (public sources)

- `CMIOObjectGetPropertyDataSize`, `CMIOObjectGetPropertyData`,
  `CMIOObjectHasProperty`/`CMIOObjectIsPropertySettable` usage patterns,
  `CMIOObjectPropertyAddress` with `kCMIOObjectPropertyScopeGlobal` /
  `kCMIOObjectPropertyElementMain`.
- Constants: `kCMIOObjectSystemObject`, `kCMIOHardwarePropertyDevices`,
  `kCMIODevicePropertyDeviceUID`, `kCMIODevicePropertyStreams`,
  `kCMIOObjectPropertyName`, `kCMIOStreamPropertyDirection`,
  `kCMIOStreamPropertyFormatDescription`, `kCMMediaType_Video` (`'vide'`),
  `CMIODeviceStreamQueueAlteredProc`.
- `CMIOStreamCopyBufferQueue`, `CMIODeviceStartStream`, `CMIODeviceStopStream`.
- `CMSimpleQueueGetCount`, `CMSimpleQueueGetCapacity`, `CMSimpleQueueEnqueue`
  (queue takes ownership of a retained sample buffer).
- `CMVideoFormatDescriptionCreate`, `CVPixelBufferPoolCreate`,
  `CVPixelBufferPoolCreatePixelBuffer`, `CVPixelBufferLockBaseAddress` /
  `UnlockBaseAddress`, `CVPixelBufferGetBaseAddress` / `Width` / `Height` /
  `BytesPerRow`, `CMSampleBufferCreateForImageBuffer`, `CMSampleTimingInfo`,
  `CMClockGetTime(CMClockGetHostTimeClock())`.
- POSIX: `shm_open`, `fstat`, `mmap`, `munmap`, `close`, `shutdown`-free process
  exit; `DispatchSource.makeSignalSource`.
- SHM layout/protocol: `crates/sinks/src/shm.rs` (`ShmFrameReader::open`,
  `read_into`, `ShmLayout::nv12`, `seq_is_newer`, `valid_state`).

## Unverified assumptions / risks

1. **Not compiled or run on macOS.** First macOS build may surface Swift
   diagnostics: `shm_open` String bridging (Foundation/Darwin), `MAP_FAILED`
   comparison, `CMSimpleQueueEnqueue` element pointer conversion, and
   `withUnsafeMutablePointer` to `UnsafeMutableRawPointer` in the CMIO property
   helpers. All mirror patterns from compiling public projects, but expect a
   small fixup pass.
2. **POSIX shm naming on Unix.** The helper expects the host to publish under
   `/phone_as_webcam_nv12_v1` (POSIX `shm_open` name = `"/" + shm-name`). The
   Rust `crates/sinks/src/shm.rs` `os_shm_id()` now adds that leading slash;
   the pair still needs a real macOS run to confirm that the `shared_memory`
   crate's `os_id` handling creates the object under exactly that name.
3. **Direction inversion** described above is based on public field reports and
   the CMIOHardwareStream header, not a measurement on this code. Name-first
   selection mitigates it; if the stream name is ever changed, re-check.
4. **NV12 color matrix**: BT.601 limited range is assumed for the decoded
   VideoToolbox NV12 frames. If the decoded frames use a different YCbCr matrix
   or full range, colors will be slightly off (brightness/contrast), not
   broken. Pitch/rows beyond `bytesPerRow` are respected.
5. **No sink active-format update.** The helper does not write
   `kCMIOStreamPropertyActiveFormatIndex` on the sink; it relies on the
   extension accepting arbitrary BGRA sizes in the sink queue and scaling them
   to the source active format. If CoreMediaIO enforces the sink's advertised
   active format, the feeder will need to set the matching index first.
6. **Queue-altered callback** is a no-op: a stalled extension is detected only
   by the queue staying full (logged as `queue-full drops`), not by a reset. The
   device-presence check (1 s) handles extension restarts.
7. **Pacing** is wall-clock 30 fps, not synchronized to the host's frame
   timestamps; late frames are dropped and the next frame is sent on schedule.
8. **No signing/entitlements** are needed for the feeder (it is an unsandboxed
   CLI using the public CoreMediaIO C API), but a hardened-runtime distribution
   may still want signing/notarization alongside the app. Test with SIP and
   under the actual user session first.
