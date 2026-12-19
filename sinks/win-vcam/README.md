# phone-as-webcam — Windows virtual camera sink (`sinks/win-vcam`)

A clean-room **DirectShow video capture source filter** registered per-user as
**`phone-as-webcam Virtual Camera`**. It consumes the host's triple-buffered
NV12 shared-memory mapping (`crates/phone-as-webcam-sinks/src/shm.rs`) and
exposes it to Windows camera consumers such as `ffmpeg -f dshow` and OBS Studio
(Video Capture Device / `win-dshow`).

- No kernel driver, no admin rights, no machine-wide (HKLM) changes.
- Per-user COM registration under `HKCU\Software\Classes\...`.
- Original C++20 code written against documented OS interfaces (`dshow.h`,
  `strmif.h`, `uuids.h`); no ATL, no DirectShow BaseClasses, no third-party
  implementation code.

> **Windows 11 22H2+ note:** the companion **Media Foundation virtual camera**
> in [`../win-vcam-mf`](../win-vcam-mf) (`phone-as-webcam (Windows Virtual
> Camera)`) is now the recommended camera on Windows 11 build 22000+. It is
> backed by FrameServer and is visible to Media Foundation/WinRT consumers
> (Windows Camera, Chromium/Chrome/Discord/Teams) **and** to DirectShow apps
> through the FrameServer proxy (`ffmpeg -f dshow`, OBS, Zoom). This DirectShow
> filter remains the no-admin fallback for older Windows builds. Registering
> both exposes two separate `phone-as-webcam` camera entries; if the MF camera
> is installed, unregister this filter with `sinks\win-vcam\unregister.ps1` to
> keep a single camera list entry. The host still publishes the per-user named
> SHM mapping, so this filter keeps working if you choose to re-register it.

## Architecture

```
phone-as-webcam-host --video-sink shm --shm-name phone_as_webcam_nv12_v1
        │  publishes tightly packed NV12 frames
        ▼
%TEMP%\shared_memory-rs\phone_as_webcam_nv12_v1   (64-byte header + 3 slots)
%TEMP%\phone-as-webcam-sinks-locks\phone_as_webcam_nv12_v1.lock
        │  single reader: LockFileEx + CAS swap of (middle, reader_slot)
        ▼
phone_as_webcam_vcam.dll  (DirectShow source filter, CLSID {0F241BBE-9594-467C-8A75-FC7EB34C4E83})
  ShmReader (src/vcam_shm.*)
      → ValidateHeader / adopt reader_slot / SeqCst CAS / copy slot
  ConvertNv12 (src/vcam_convert.*)
      → black fallback, BT.601 limited-range NV12 → NV12/YUY2/RGB32/RGB24,
        bilinear scaling to the negotiated output size
  VcamPin (src/vcam_pin.*) — IPin + IAMStreamConfig + IKsPropertySet
      → 30 fps push source ("Output" pin, PIN_CATEGORY_CAPTURE)
        ▼
ffmpeg -f dshow, OBS Studio win-dshow, other DirectShow consumers
```

### Shared-memory contract consumed

The camera implements the reader half of the contract documented in
`crates/phone-as-webcam-sinks/README.md` and `src/shm.rs`:

| Item | Value / behaviour |
|---|---|
| Mapping name | `phone_as_webcam_nv12_v1` (override with `PHONE_AS_WEBCAM_SHM_NAME`, validated with the same rules as `validate_shm_name`) |
| Backing file | `%TEMP%\shared_memory-rs\<name>` (the file `shared_memory 0.12.4` creates on Windows) |
| Named mapping | opened with `OpenFileMappingW(FILE_MAP_READ \| FILE_MAP_WRITE, name)` so the reader never creates a mapping when the host is absent |
| Reader lock | `%TEMP%\phone-as-webcam-sinks-locks\<name>.lock`, `LockFileEx(LOCKFILE_EXCLUSIVE_LOCK \| LOCKFILE_FAIL_IMMEDIATELY, 0, 0xFFFFFFFF, 0xFFFFFFFF)` — same exclusive full-range lock `fs2` uses in the Rust reader |
| Header | magic `0x49524E46` (acquire), version 1, even `width`/`height` ≤ 8192, pixel format 0 (NV12), 3 slots, `slot_size = w*h*3/2`, `slot_stride = align64(slot_size)`, `slots_offset = 64`, mapping large enough for 64 + 3 × stride |
| State word | `state = (middle << 2) \| reader_slot`, only low 4 bits, `middle != reader_slot`, both < 3; adopted at open and validated on every swap |
| Read | CAS-loop `desired = (reader << 2) \| middle` with `memory_order_seq_cst`; on success the old `middle` becomes the local read slot; load `slot_seq[slot]` with acquire; copy only if `seq_is_newer(seq, last_seq)` (0 never newer, wrapping compare); copy `slot_size` bytes while owning the slot |
| Corruption | invalid magic/version/layout/state/`reader != read_slot` closes the reader and re-validates on a later retry; the last valid frame (or black) keeps flowing |
| Host restart / geometry change | every 500 ms the reader checks that the backing-file path still has the same volume serial + file index it opened. The host's `Drop` renames the backing file, so a mismatch closes the mapping (releasing the lock) and reopens immediately; a new host resolution or restarted mapping is picked up on the next frame |
| Host absent / lock busy | black NV12 frames (Y=16, UV=128; 1280×720 source scaled to the output format) at 30 fps; mapping open is retried every 250 ms and the camera switches to live frames as soon as the host mapping and lock are available |

The single-reader lock is released whenever the DirectShow streaming graph
stops (which is when consumers such as ffmpeg/OBS close or deactivate the
capture), so another reader can attach between sessions.

If the host goes away after live frames have been shown, the camera keeps
delivering the **last live frame** while it retries; a fresh streaming session
starts from black until a live frame arrives. `Stop()` is clean, and a
corrupted mapping never leaves the camera locked out of recovery.

### DirectShow filter

- **Filter**: one instance per `CoCreateInstance`, class factory through
  `DllGetClassObject`, refcounted (`DllCanUnloadNow`), `IBaseFilter` /
  `IMediaFilter` / `IPersist` plus `IAMFilterMiscFlags`
  (`AM_FILTER_MISC_FLAGS_IS_SOURCE`), with the standard stopped/paused/running
  state machine. Pause prerolls one sample; Run pushes at 30 fps; Stop wakes
  the streaming thread via a condition variable, decommits the allocator to
  unblock a pending `GetBuffer()` before joining, and the next Run/Pause
  re-commits the allocator so the same filter instance can be restarted on the
  same graph. An unexpected downstream failure marks the filter stopped and
  wakes `GetState()` waiters instead of leaving them blocked.
- **Pin**: single output pin `Output` (category `PIN_CATEGORY_CAPTURE` via
  `IKsPropertySet` / `AMPROPSETID_Pin`), implementing `IPin`, `IAMStreamConfig`
  and `IKsPropertySet`.
- **Media types** (`IAMStreamConfig` + `IEnumMediaTypes`, 20 caps, all 30 fps,
  `FORMAT_VideoInfo`):

  | Resolution | Pixel formats (subtypes) |
  |---|---|
  | 1280×720 (default) | NV12, YUY2, RGB32, RGB24 |
  | 640×480 | NV12, YUY2, RGB32, RGB24 |
  | 1920×1080 | NV12, YUY2, RGB32, RGB24 |
  | 640×360 | NV12, YUY2, RGB32, RGB24 |
  | 320×240 | NV12, YUY2, RGB32, RGB24 |

  `AvgTimePerFrame = MinFrameInterval = MaxFrameInterval = 333333` (30 fps).
  `IAMStreamConfig::SetFormat` records the preferred format before connection
  and validates against the table; after connection it accepts the active
  format and rejects a different one with `VFW_E_ALREADY_CONNECTED`.
  `IPin::Connect` uses the exact type when given. For a null or partial
  wildcard type (`formattype == GUID_NULL`) it honours the supplied
  `majortype`/`subtype` (rejecting non-video or unknown subtypes) and otherwise
  tries the preferred format first and then every cap until the downstream pin
  accepts it. Validation requires positive `biHeight`, matching
  `biCompression`/`biBitCount` and one of the advertised profiles.
  The allocator is negotiated through `IMemInputPin::GetAllocator` (falling back
  to `CLSID_MemoryAllocator`), sized for the frame and committed.
- **Pixel layout**: NV12 (Y plane, then interleaved UV) and YUY2 are top-down
  with positive `biHeight`. RGB32 (`B,G,R,0xFF`) and RGB24 (`B,G,R`) follow the
  DIB convention: positive `biHeight` with bottom-up rows; the converter writes
  RGB rows in reverse. This matches what ffmpeg dshow and OBS expect (verified
  with a red/green/blue/white quadrant pattern).
- **Color/scaling**: BT.601 limited-range NV12 → RGB; bilinear luma and chroma
  scaling with exact-copy fast path when source and output geometry match.
- **Timestamps/pacing**: 30 fps monotonic sample timestamps
  (`frameIndex * 10000000 / 30`), `SetSyncPoint(TRUE)`, preroll flag on the
  paused sample. Late frames resynchronize instead of bursting. `S_FALSE` from
  `IMemInputPin::Receive` backs off 10 ms and retries without consuming the frame.
- **Fallback without a host**: the camera still opens and delivers 30 fps black
  frames, so consumers do not fail or hang when the phone host is not running.

### Source files

| File | Role |
|---|---|
| `src/vcam_shm.h/.cpp` | SHM reader (mapping, lock, header validation, triple-buffer CAS, backing-file identity check) |
| `src/vcam_convert.h/.cpp` | NV12 black fill, scaling and color conversion to NV12/YUY2/RGB32/RGB24 |
| `src/vcam_caps.h/.cpp` | 20-profile cap table and `AM_MEDIA_TYPE` helpers |
| `src/vcam_enum.h/.cpp` | `IEnumMediaTypes`, `IEnumPins` |
| `src/vcam_pin.cpp` | output pin (declared in `src/vcam_filter.h`), streaming thread, stream config, pin category |
| `src/vcam_filter.h/.cpp` | filter object (`IBaseFilter` + `IAMFilterMiscFlags`), pin class declaration, class factory |
| `src/vcam_dll.cpp`, `src/vcam.def` | DLL exports, class object, per-user (HKCU) register/unregister |
| `src/vcam_guids.h` | CLSID, friendly name, pin id, registry strings |
| `tools/vcam_shm_pub.cpp` | test-only synthetic SHM publisher (`vcam-shm-pub.exe`), not installed or registered |
| `tests/run-e2e.ps1`, `tests/check_frames.py` | automated end-to-end tests with ffmpeg |
| `CMakeLists.txt`, `build.ps1`, `register.ps1`, `unregister.ps1` | build and registration scripts |

## Requirements

- Windows 10/11 x64
- Visual Studio 2022 Build Tools with MSVC (tested with 14.44.35207) and Windows SDK `10.0.26100.0`
- CMake (tested with the copy at `C:\Program Files\CMake\bin\cmake.exe`)
- For tests: `ffmpeg`/`ffprobe` and Python 3 on `PATH` (tests use only the Python standard library)

## Build

```powershell
cd D:\Documents\Projects\phone-as-webcam\sinks\win-vcam
powershell -ExecutionPolicy Bypass -File .\build.ps1
# optional clean rebuild:
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Clean
```

`build.ps1` loads `C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat`
(x64) and runs CMake with the Visual Studio 17 2022 generator. Equivalent manual
commands from an x64 Native Tools prompt:

```bat
cmake -S . -B build -G "Visual Studio 17 2022" -A x64
cmake --build build --config Release --parallel
```

Outputs (copied to `build\bin\` regardless of configuration):

- `build\bin\phone_as_webcam_vcam.dll` — the DirectShow filter DLL (static CRT, x64)
- `build\bin\vcam-shm-pub.exe` — synthetic SHM publisher for tests

## Register / unregister (per-user, no admin)

```powershell
powershell -ExecutionPolicy Bypass -File .\register.ps1     # register for the current user
powershell -ExecutionPolicy Bypass -File .\unregister.ps1   # remove registration
```

`register.ps1` invokes `C:\Windows\System32\regsvr32.exe /s <dll>` which calls
`DllRegisterServer`. The DLL writes only these keys under **HKCU**:

```
HKCU\Software\Classes\CLSID\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}
    (Default) = "phone-as-webcam Virtual Camera"
HKCU\Software\Classes\CLSID\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}\InprocServer32
    (Default) = <absolute path to phone_as_webcam_vcam.dll>
    ThreadingModel = "Both"
HKCU\Software\Classes\CLSID\{860BB310-5D01-11d0-BD3B-00A0C911CE86}\Instance\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}
    (Default)    = "phone-as-webcam Virtual Camera"
    FriendlyName = "phone-as-webcam Virtual Camera"
    CLSID        = "{0F241BBE-9594-467C-8A75-FC7EB34C4E83}"
```

`\{860BB310-5D01-11d0-BD3B-00A0C911CE86}` is `CLSID_VideoInputDeviceCategory`.
`DllUnregisterServer` removes only the category instance key and the filter's
CLSID tree. No HKLM keys, drivers or other apps' entries are touched.

> The registered `InprocServer32` value is the absolute DLL path. If you move
> or rebuild in a different directory, run `register.ps1` again. Registration
> is per Windows user; other users on the machine must run `register.ps1` in
> their own session.

Verify enumeration:

```powershell
ffmpeg -hide_banner -list_devices true -f dshow -i dummy
```

Expected entry:

```
"phone-as-webcam Virtual Camera" (video)
  Alternative name "@device_sw_{860BB310-5D01-11D0-BD3B-00A0C911CE86}\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}"
```

## Run and test

Start the phone host with the shared-memory video sink (default mapping name):

```powershell
cargo run -p phone-as-webcam-host -- --connect <phone-ip>:4699 --video-sink shm --shm-name phone_as_webcam_nv12_v1
```

The camera works without the host too (black frames). Capture with ffmpeg:

```powershell
# default: first cap, NV12 1280x720 @ 30 fps
ffmpeg -hide_banner -f dshow -i "video=phone-as-webcam Virtual Camera" -frames:v 90 -y out.mp4

# explicit format/size
ffmpeg -hide_banner -f dshow -video_size 1280x720 -framerate 30 -pixel_format bgr24 `
  -i "video=phone-as-webcam Virtual Camera" -frames:v 30 -y out.mkv

# list all 20 caps
ffmpeg -hide_banner -f dshow -list_options true -i "video=phone-as-webcam Virtual Camera"
```

To use a different host mapping name than the default, set
`PHONE_AS_WEBCAM_SHM_NAME` in the environment of the consuming application
before it starts (the value is validated; invalid values fall back to
`phone_as_webcam_nv12_v1`).

### OBS Studio

1. Add **Video Capture Device** (`dshow_input`) and choose
   **`phone-as-webcam Virtual Camera`** in **Device**.
2. OBS 33 enumerates DirectShow software devices with an empty `DevicePath`;
   the device is listed as `phone-as-webcam Virtual Camera` with resolution
   `1280x720` and format `NV12` by default (other caps can be chosen after
   setting Resolution/FPS Type to Custom). If you preconfigure a scene JSON,
   the `video_device_id` OBS uses for this filter is
   `phone-as-webcam Virtual Camera:` (trailing colon, because OBS encodes
   device IDs as `<name>:<path>` with `#`→`#22` and `:`→`#3A`).
3. OBS's color conversion matches the filter: YUV caps are top-down, RGB32/RGB24
   are bottom-up DIBs (`biHeight > 0`) and OBS flips them accordingly.

OBS Studio 33.0.1 was verified with a temporary profile/scene collection
(preview + recording); see `VERIFICATION.md`.

### Automated tests

```powershell
powershell -ExecutionPolicy Bypass -File .\tests\run-e2e.ps1
# faster subset without the 20-cap matrix / registration cycle:
powershell -ExecutionPolicy Bypass -File .\tests\run-e2e.ps1 -SkipBuild -SkipMatrix -SkipRegistrationCycle
```

The suite builds/registers, then uses `ffmpeg` and `build\bin\vcam-shm-pub.exe`
to exercise:

- device enumeration by ffmpeg dshow,
- host absent: 150 black frames at ~30 fps (wall-clock paced),
- host present: live quad pattern at 1280×720 (RGB24),
- host appearing mid-stream (1280×720 source scaled to 640×360),
- another reader holding the lock: black until the lock is released, then live,
- host restart with new geometry (640×480 then 1920×1080 into 640×360),
- clean stop: lock free before, held while capturing, free after; reopen works,
- all 20 caps (5 sizes × 4 pixel formats), capturing 3 frames per cap and
  checking quadrant orientation/color on all 3,
- non-64-aligned host geometry (322×182 → `slot_stride != slot_size`),
- a corrupt-magic mapping (rejected, black frames, camera recovers afterwards),
- unregister removes the device and re-register restores it.

The tests leave the camera registered. Output goes to `out\e2e\` (ignored by
`.gitignore`).

`vcam-shm-pub.exe` is a test helper only. It mirrors the host publisher half of
the contract (backing file, named mapping, header, publisher CAS, host-style
cleanup) and supports `--pattern quad|split|solid|gradient`, `--width`,
`--height`, `--seconds`, `--fps`, `--color R,G,B`, `--reader-lock MS`
(hold the reader lock for the first MS while publishing), `--try-reader-lock`
(probe whether the lock is free; exit 0 free, 3 busy) and `--bad-magic`
(publish an intentionally invalid header magic for negative tests).

## Uninstall / cleanup

```powershell
powershell -ExecutionPolicy Bypass -File .\unregister.ps1
```

This removes the HKCU keys and verifies they are gone. The DLL itself can then
be deleted (`build\` is disposable). The lock file
`%TEMP%\phone-as-webcam-sinks-locks\phone_as_webcam_nv12_v1.lock` is shared
with the Rust sink implementation and is intentionally left in place (it is
never locked once the camera stops).

## Limitations and compatibility notes

- **x64 only.** The DLL is built for 64-bit consumers (ffmpeg x64, OBS 64-bit,
  Zoom/Chrome/Teams 64-bit). A 32-bit consumer cannot load it.
- **DirectShow only, no Media Foundation virtual camera.** Applications that
  enumerate cameras exclusively through Media Foundation (the Windows Camera
  app, and depending on version/flags some browser or conferencing capture
  paths) may not list this filter. Verified consumers: ffmpeg 9.0.2 `dshow`,
  OBS Studio 33.0.1 (`win-dshow`), and Zoom Workplace (Settings > Video lists
  `phone-as-webcam Virtual Camera` and shows the live phone camera preview).
  Google Meet/Chrome were not verified; Chrome can use DirectShow on Windows in
  some configurations, but recent versions prefer Media Foundation - if Meet
  does not list the camera, use OBS Virtual Camera or a Media Foundation
  virtual camera as a bridge/wrapper. The Windows Camera app was not verified.
- **Single-reader lock.** The SHM contract allows one reader at a time. Only the
  first consumer process that starts streaming gets live frames; a second
  concurrent consumer (or the Rust `shm_reader` example) opens the camera but
  receives black frames while the lock is held. When the first consumer stops
  and releases the lock, the next consumer can attach. The camera itself
  releases the lock whenever its DirectShow graph stops.
- **Hold-last-frame.** After the host stops publishing or drops its mapping,
  the camera keeps showing the last live frame at 30 fps while it retries; it
  does not switch back to black during the same streaming session. Starting a
  new streaming session resets to black until a new live frame is read.
  If the host crashes hard without running `Drop`, `shared_memory 0.12` leaves
  `%TEMP%\shared_memory-rs\<name>` behind; delete it (or use another
  `--shm-name`) before the next host start, as documented in the Rust sink.
- **Fixed output caps and frame rate.** 30 fps only; five output resolutions
  (1280×720, 640×480, 1920×1080, 640×360, 320×240) in NV12, YUY2, RGB32, RGB24.
  Arbitrary host geometry (even dimensions ≤ 8192) is scaled into the
  negotiated output cap. No property pages, crossbar, camera controls, or
  dynamic format change while connected.
- **Color conversion** is BT.601 limited range for NV12→RGB; NV12/YUY2 outputs
  are passed through in YUV space (scaled if geometry differs). This matches
  the typical H.264-limited-range NV12 produced by the host.
- **Audio is not part of the virtual camera.** The host's audio playback sink is
  separate; OBS will show this source with audio capture disabled/no audio
  stream. Add the host's audio output as a separate audio source if needed.
- **Per-user registration.** Registration is for the current Windows user and
  stores an absolute DLL path. No admin rights are required or requested.
- **No OBS Virtual Camera interference.** OBS's own virtual camera registration
  (HKLM) is untouched; both cameras can coexist. This project never uses the
  reference app's name or code.

## Verification

See [`VERIFICATION.md`](VERIFICATION.md) for the recorded build/registration
output, ffmpeg/OBS/Rust-interop evidence, test numbers, and the independent
read-only review result. Generated test artifacts (`out/`, `build/`) are
ignored by git.
