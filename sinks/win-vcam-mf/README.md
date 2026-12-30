# phone-as-webcam - Windows 11 Media Foundation virtual camera (`sinks/win-vcam-mf`)

A clean-room **Windows 11 Media Foundation virtual camera** built on the
`MFCreateVirtualCamera` / `IMFVirtualCamera` software camera source API. It
registers as a native system camera under the friendly name
**`phone-as-webcam`**; Windows displays it as **`phone-as-webcam (Windows Virtual
Camera)`**.

It consumes decoded NV12 frames from the host's cross-session file-backed
shared-memory mirror and exposes them as a single live NV12 video capture stream
(1280x720, 640x480, 1920x1080, 640x360, 320x240; all 30 fps). Because it is a
real FrameServer camera device, it is visible to:

- Media Foundation / WinRT consumers (Windows Camera app, Chromium/Chrome,
  Discord/Electron MF capture, Teams, `MFEnumDeviceSources`), and
- legacy DirectShow consumers through the system's FrameServer proxy
  (`ffmpeg -f dshow`, OBS `win-dshow`, Zoom desktop).

The legacy per-user DirectShow filter in [`../win-vcam`](../win-vcam) still
exists as a fallback for Windows 10 / builds without `MFCreateVirtualCamera`.
On Windows 11 22H2+ the MF virtual camera is the recommended camera; keeping
the old DirectShow filter registered as well adds a second camera entry
(`phone-as-webcam Virtual Camera`). Unregister the old filter with
`sinks\win-vcam\unregister.ps1` if you only want the MF camera.

## Architecture

```text
phone-as-webcam-host --video-sink shm
  primary triple-buffered named SHM (%TEMP%\shared_memory-rs\phone_as_webcam_nv12_v1)
  + cross-session file-backed mirror when C:\ProgramData\phone-as-webcam\shm exists:
        C:\ProgramData\phone-as-webcam\shm\<name>.current
            -> <name>.<pid>.<time>.<n>.shm   (unnamed file mapping, same layout)
        C:\ProgramData\phone-as-webcam\shm\<name>.lock  (single-reader LockFileEx)

FrameServer service (LocalService, session 0) -> phone_as_webcam_mf_vcam.dll
  MfVcamActivate (IMFActivate, IMFAttributes forwarding, cached media source)
      -> MfVcamMediaSource (IMFMediaSourceEx, IMFGetService, IKsControl,
                            IMFSampleAllocatorControl; Legacy sensor profile)
          -> MfVcamMediaStream (IMFMediaStream2, 5 NV12 30 fps media types)
              -> FrameSource
                    CrossShmReader  (pointer refresh, validation, CAS triple buffer)
                    ConvertNv12     (reused from ../win-vcam/src/vcam_convert.cpp)
```

### Cross-session transport

The FrameServer service runs as `LOCAL SERVICE` in session 0, so it cannot see
the host's per-user named mapping or the user's `%TEMP%` files. When the
elevated installer has created `C:\ProgramData\phone-as-webcam\shm`
(overridable for tests via `PHONE_AS_WEBCAM_CROSS_SHM_DIR`), the host mirrors
every decoded NV12 frame there using the same 64-byte header and triple-buffer
protocol as the primary SHM:

- `<name>.current` is an ASCII pointer file naming the current backing file.
- Each host instance creates a fresh unique backing file
  `<name>.<pid>.<hex-nanos>.<n>.shm` and atomically republishes the pointer, so
  a restarted host never races with a mapped old view or reset sequence
  numbers. Stale backing files matching the exact
  `<name>.<digits>.<hex>.<digits>.shm` pattern and pointer temp files from
  crashed hosts are cleaned up on the next publish (dotted sibling camera names
  are never touched); the backing file is never resized while mapped.
- `CrossShmReader::Open` takes `<name>.lock` exclusively with `LockFileEx`
  (full range, fail immediately) and keeps that lock across host restarts,
  following the pointer to a new backing file when it changes (pointer poll
  every 400 ms). Missing host -> black frames; corrupt header/state -> reader
  closed and re-acquired after 250 ms; last valid frame is held while retrying.
- Frame-source behavior: 1280x720 limited-range black (`Y=16`, `UV=128`) before
  the first live frame; bilinear scaling to the negotiated output size via the
  shared `ConvertNv12` helper; system-memory NV12 output buffers (no D3D11
  manager: `IMFMediaSourceEx::SetD3DManager` returns `E_NOTIMPL`).

### Media source details

- **Interfaces**: source implements `IMFMediaSourceEx` (incl.
  `IMFMediaSource`/`IMFMediaEventGenerator`), `IMFGetService` (returns
  `MF_E_UNSUPPORTED_SERVICE`), `IKsControl` (returns
  `HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND)` with `*BytesReturned = 0`), and
  `IMFSampleAllocatorControl` (`MFSampleAllocatorUsage_UsesProvidedAllocator`,
  input stream id = output stream id = 0). Stream implements
  `IMFMediaStream2` (incl. `IMFMediaStream`/`IMFMediaEventGenerator`).
- **Attributes**: stream + stream descriptor carry
  `MF_DEVICESTREAM_STREAM_CATEGORY = PINNAME_VIDEO_CAPTURE`,
  `MF_DEVICESTREAM_STREAM_ID = 0`, `MF_DEVICESTREAM_FRAMESERVER_SHARED = 1`,
  `MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES = MFFrameSourceTypes_Color`.
  Source attributes include `MF_DEVICEMFT_SENSORPROFILE_COLLECTION` with the
  `KSCAMERAPROFILE_Legacy` profile. Media types are NV12, progressive,
  all-samples-independent, 30/1 fps with frame-size/rate-range/default-stride/
  fixed-size/sample-size attributes.
- **Allocator**: when FrameServer calls `SetDefaultAllocator(0, allocator)` the
  stream uses that `IMFVideoSampleAllocator`; a built-in
  `MFCreateVideoSampleAllocatorEx` fallback is used when none was provided
  (e.g., in-process tests). Each `RequestSample` allocates a sample, writes NV12
  through `IMF2DBuffer2::Lock2DSize` (falling back to `IMF2DBuffer::Lock2D` /
  `IMFMediaBuffer::Lock`), sets `MFGetSystemTime()` timestamps, 333333 (100 ns)
  duration, `MFSampleExtension_CleanPoint`, optional `MFSampleExtension_Token`,
  and queues `MEMediaSample`.
- **Lifecycle**: `Start` accepts Stopped, and also tolerates FrameServer
  reusing the same source instance for a new client while Started/Paused: it
  silently stops/deselects the previous stream and restarts cleanly with fresh
  `MEStreamStarted`, `MENewStream`, and `MESourceStarted` events instead of
  failing with `MF_E_INVALID_STATE_TRANSITION`. `Pause` pauses the stream
  (queues `MESourcePaused`); a following `Start` resumes it. `Stop` accepts
  Started/Paused, stops/deselects the stream, closes the cross-session reader
  lock, and queues `MEStreamStopped` then `MESourceStopped`.
  `RequestSample` while not running returns `MF_E_MEDIA_SOURCE_WRONGSTATE`.
  `Shutdown` releases resources and unblocks pending `GetEvent` calls with
  `MF_E_SHUTDOWN`. Event-generator methods snapshot the queue pointer under
  the object mutex and call into the queue without holding the lock.
- **Activation object**: `DllGetClassObject` returns a class factory for CLSID
  `{6D8E2A4C-1F5B-4A7E-9C3D-2B8F1E7A5C90}`. `CreateInstance` creates
  `MfVcamActivate` (`IMFActivate` + `IMFAttributes` forwarding to an internal
  attribute store). `ActivateObject` lazily creates and caches one
  `MfVcamMediaSource`; `ShutdownObject` calls `Shutdown()` on it and releases
  it; `DetachObject` releases it without shutdown. `DllCanUnloadNow` tracks all
  live objects and server locks.

## Security model

- **Elevated step (one-time)**: `register.ps1` (via UAC when run unelevated):
  1. refuses pre-existing reparse points (junctions/symlinks) and directories
     not owned by `SYSTEM`/`Administrators`/`TrustedInstaller` for
     `%ProgramFiles%\phone-as-webcam`, `C:\ProgramData\phone-as-webcam` and
     `C:\ProgramData\phone-as-webcam\shm`, then replaces each directory's DACL
     with an explicit protected ACL (inherited and pre-existing explicit ACEs
     dropped);
  2. copies `phone_as_webcam_mf_vcam.dll`, `phone-as-webcam-vcam-mf.exe` and
     `mf-vcam-reader.exe` to `%ProgramFiles%\phone-as-webcam\`; the install
     directory ACL is `SYSTEM`/`Administrators` full control, `Users`,
     `LOCAL SERVICE` and the interactive user read/execute only, so the
     service-loaded DLL cannot be replaced by a standard user. If FrameServer
     currently has an old DLL loaded, the old file is renamed to
     `<name>.old.<ticks>` (a loaded DLL can be renamed but not overwritten)
     and the new file is copied; the new DLL takes effect on the next
     FrameServer start/reboot;
  3. registers the COM in-proc server under
     `HKLM\Software\Classes\CLSID\{6D8E2A4C-1F5B-4A7E-9C3D-2B8F1E7A5C90}`
     pointing to the installed DLL;
  4. creates `C:\ProgramData\phone-as-webcam` (read/execute for `LOCAL SERVICE`
     and the interactive user, full for `SYSTEM`/`Administrators`) and
     `C:\ProgramData\phone-as-webcam\shm` with modify rights for `LOCAL SERVICE`
     and the interactive user (needed for backing/pointer files and the reader
     lock file).
  When started by a standard user, the unelevated parent passes the
  interactive user's SID (validated `S-1-...` form) to the elevated child so
  the ACLs target that user even when a different administrator account is
  entered in the UAC prompt (over-the-shoulder UAC).
- **Per-user step (unelevated)**: runs
  `phone-as-webcam-vcam-mf.exe register-camera` as the interactive user:
  `MFCreateVirtualCamera(MFVirtualCameraType_SoftwareCameraSource,
  MFVirtualCameraLifetime_System, MFVirtualCameraAccess_CurrentUser,
  L"phone-as-webcam", L"{6D8E2A4C-...}", nullptr, 0, &vcam)` then
  `IMFVirtualCamera::Start(nullptr)`. Keeping this separate avoids registering
  the camera for a different administrator account under over-the-shoulder UAC.
- The media source DLL never accesses the user's profile or the reference
  app's data; it only opens the files above. It runs as `LOCAL SERVICE` in
  session 0 with no UI.

## Build, test, register

```powershell
# From sinks\win-vcam-mf
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Clean

# In-process self-test: loads the DLL directly (no admin/registration needed),
# drives IMFActivate -> IMFMediaSourceEx -> IMFMediaStream2, validates black
# fallback, live quadrant frames, scaling 1280x720 -> 640x480, token
# propagation, stop/restart, host restart pointer switch, lock release, and
# Shutdown unblocking GetEvent.
.\build\bin\mf-vcam-selftest.exe

# Register (prompts for UAC once; installs DLL, COM class, IPC dir ACLs and
# creates the per-user virtual camera). Re-run after rebuilding the DLL.
powershell -ExecutionPolicy Bypass -File .\register.ps1

# Inspect COM registration, IPC dir, and MF device enumeration
& "$env:ProgramFiles\phone-as-webcam\phone-as-webcam-vcam-mf.exe" status

# Read live frames through FrameServer + MF Source Reader
# (run phone-as-webcam --video-sink shm, the GUI, or the synthetic writer)
cargo run -p phone-as-webcam-sinks --example cross_shm_writer -- C:\ProgramData\phone-as-webcam\shm phone_as_webcam_nv12_v1 15 1280 720
& "$env:ProgramFiles\phone-as-webcam\mf-vcam-reader.exe" --seconds 5 --min-frames 10

# Remove the per-user virtual camera + COM class + installed files (UAC once)
powershell -ExecutionPolicy Bypass -File .\unregister.ps1
```

`register.ps1` copies the DLL to `%ProgramFiles%\phone-as-webcam`. When
FrameServer currently has the old DLL loaded, `register.ps1` renames the loaded
file to `<name>.old.<ticks>` and copies the new DLL into place, so re-running
it works without stopping the service; the new DLL takes effect the next time
the FrameServer service starts (restart FrameServer or Windows, or it loads on
the next boot). `unregister.ps1` removes the per-user virtual camera entry
(`IMFVirtualCamera::Remove()`), the HKLM COM registration, the installed files
and the IPC directory. It does not touch the legacy DirectShow filter in
`sinks\win-vcam` (use its own `unregister.ps1`).

## Verification (2026-12-19, Windows 11 26120, AMD RX 6400)

- In-process `mf-vcam-selftest.exe`: PASS (black 640x480 `meanY=16.00`,
  `meanUV=128.00`; live quadrants TL=50/TR=100/BL=150/BR=200 and UV=120 exact
  after scaling from 1280x720; token propagated; stop released the lock;
  restart and host restart delivered new frames; 2026-12-30: Pause + Start
  resume and a second Start while already running without Stop restarts the
  stream cleanly; `Shutdown` unblocked a thread waiting in `GetEvent` with
  `MF_E_SHUTDOWN`).
- Registered camera enumerates as `phone-as-webcam (Windows Virtual Camera)`
  in `MFEnumDeviceSources` and in DirectShow (`ffmpeg -f dshow -list_devices`).
- `mf-vcam-reader.exe` (FrameServer + `MFCreateSourceReaderFromMediaSource`):
  opened the camera, negotiated 1280x720 NV12, and while the synthetic
  `cross_shm_writer` example was publishing read 3048 frames in 5 s
  (3048 live, 99 distinct luma hashes); sequential reader runs succeeded. With
  no host it delivered limited-range black frames (meanY 16.00) at 1280x720.
- Chromium 159 headless (CDP): enumerated `phone-as-webcam (Windows Virtual
  Camera)` and opened it with `getUserMedia` at 640x480 @30 (the legacy
  DirectShow filter was also openable before being unregistered).
- Legacy DirectShow coexistence: MF camera appears in `ffmpeg -f dshow` as
  YUY2 1280x720 30 fps through the FrameServer proxy and captured frames.
- Host Rust tests: `CrossSessionShmPublisher`/`CrossSessionShmReader` tests and
  `video_sink_loop_mirrors_to_cross_session_file_shm` pass (mirror + resize).

## Limitations / notes

- Requires Windows 11 build 22000+ (`MFCreateVirtualCamera`) and x64; one-time
  Administrator install (program files + HKLM COM class + ProgramData IPC dir)
  and a per-user camera registration.
- The friendly name passed to the API is `phone-as-webcam`; Windows appends
  `" (Windows Virtual Camera)"`. Changing the friendly name or CLSID without
  removing the old virtual camera first leaves an orphan entry.
- `MFVirtualCameraLifetime_System` persists across sessions/reboots; the host
  must be publishing (CLI, GUI, or other SHM producer) for live frames.
- Frames are CPU system-memory NV12; the converter does bilinear scaling (same
  helper as the DirectShow filter), not letterboxing. No camera controls
  (`IKsControl` returns `ERROR_SET_NOT_FOUND`) and no D3D11 sample allocator.
- `RequestSample` returns a sample immediately on each call (live-source
  semantics); consumers that call it in a tight loop can outrun the 30 fps
  source and receive duplicate frames. Normal callers (Chromium, Windows
  Camera, OBS, SourceReader at app cadence) pace their reads.
- The cross-session transport supports one active reader at a time (the host
  publishes to both the primary named SHM and the cross-session mirror).
- Tested files/resources: `register.ps1` requires UAC approval; the installed
  camera remains registered per-user until `unregister.ps1` is run.
