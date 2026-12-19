# Verification evidence — `sinks/win-vcam`

Date: 2026-12-19. Machine: Windows x64, Visual Studio 2022 Build Tools (MSVC
14.44.35207), Windows SDK 10.0.26100.0, CMake, ffmpeg 9.0.2-full_build,
OBS Studio 33.0.1 (installed with its own OBS Virtual Camera registration,
untouched).

All commands below were run from `D:\Documents\Projects\phone-as-webcam\sinks\win-vcam`.
Generated artifacts (build outputs, raw frames, logs, screenshots, recording,
temporary test harness copies) are under `build\` and `out\` and are
git-ignored.

## 1. Build

```powershell
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Clean
```

Result: clean build, no compiler or linker warnings, outputs:

```
build\bin\phone_as_webcam_vcam.dll   224768 bytes   (x64, static CRT)
build\bin\vcam-shm-pub.exe           221696 bytes   (test-only publisher)
```

Manual toolchain: `VsDevCmd.bat -arch=x64 -host_arch=x64` + CMake
`-G "Visual Studio 17 2022" -A x64`, `cmake --build build --config Release`.
Sources compile with `/std:c++20 /W4 /permissive- /EHsc /utf-8`; links
`strmiids ole32 oleaut32 uuid advapi32`.

## 2. Per-user registration (HKCU only)

```powershell
powershell -ExecutionPolicy Bypass -File .\register.ps1
```

```
Registered per-user (HKCU): phone-as-webcam Virtual Camera
  CLSID:        {0F241BBE-9594-467C-8A75-FC7EB34C4E83}
  InprocServer: D:\Documents\Projects\phone-as-webcam\sinks\win-vcam\build\bin\phone_as_webcam_vcam.dll
  Category:     VideoInputDeviceCategory {860BB310-5D01-11d0-BD3B-00A0C911CE86}
```

`register.ps1` verifies `InprocServer32.(default)`, `ThreadingModel = Both`,
the category instance `FriendlyName` and `CLSID`. `reg query` confirms:

```
HKEY_CURRENT_USER\Software\Classes\CLSID\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}\InprocServer32
    (Default)    REG_SZ    D:\Documents\Projects\phone-as-webcam\sinks\win-vcam\build\bin\phone_as_webcam_vcam.dll
    ThreadingModel    REG_SZ    Both

HKEY_CURRENT_USER\Software\Classes\CLSID\{860BB310-5D01-11d0-BD3B-00A0C911CE86}\Instance\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}
    (Default)    REG_SZ    phone-as-webcam Virtual Camera
    FriendlyName    REG_SZ    phone-as-webcam Virtual Camera
    CLSID    REG_SZ    {0F241BBE-9594-467C-8A75-FC7EB34C4E83}
```

No HKLM values are written by the DLL or scripts.

## 3. ffmpeg dshow enumeration and capabilities

```powershell
ffmpeg -hide_banner -list_devices true -f dshow -i dummy
```

```
... (other cameras already registered on this machine, left untouched)
"phone-as-webcam Virtual Camera" (video)
  Alternative name "@device_sw_{860BB310-5D01-11D0-BD3B-00A0C911CE86}\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}"
...
```

`ffmpeg -hide_banner -f dshow -list_options true -i "video=phone-as-webcam Virtual Camera"`
reports `Pin "Output"` with all 20 capabilities (`nv12`, `yuyv422`, `bgr0`,
`bgr24` at `1280x720`, `640x480`, `1920x1080`, `640x360`, `320x240`, all
`fps=30`); output saved in `out\ffmpeg_list_options.txt`.

Default capture (`ffmpeg -f dshow -i "video=phone-as-webcam Virtual Camera" -frames:v 90 ...`)
selects the first cap: rawvideo NV12, 1280x720, 30 fps; `ffprobe` reports 90
frames and `r_frame_rate=10000000/333333` (~30.0003 fps).

## 4. Automated end-to-end suite (final run after all review fixes)

```powershell
powershell -ExecutionPolicy Bypass -File .\tests\run-e2e.ps1 -SkipBuild
```

Result: `ALL TESTS PASSED (11 test groups)`. Full transcript: `out\e2e.log`.
Each capture is ffmpeg dshow → raw RGB24 → `tests/check_frames.py`.

| Group | Scenario | Observed result |
|---|---|---|
| T1 | ffmpeg enumeration | device and its alternative name listed |
| T2 | Host absent, 150 frames 640×360 bgr24 | elapsed 5.25 s (5.00 s stream + startup/shutdown ≈ 30 fps); all 150 frames black, `max_channel=0` |
| T3 | Host present, 1280×720 quad, 24 frames RGB24 | all frames TL=(255,1,0) TR=(0,254,0) BL=(0,0,255) BR=(255,255,255) |
| T4 | Host appears mid-stream, 1280×720 scaled to 640×360, 105 frames | `black×32` then `quad×73`; quad is held after the publisher exits at ~2.6 s of the 3.5 s capture |
| T5 | Lock held by another reader for 2500 ms while green frames publish, 120 frames | `black×64` then `green×56` |
| T6 | Host restart/new geometry: 640×480 yellow → 1920×1080 cyan into 640×360, 165 frames | `black×24`, `yellow×54`, `cyan×87` |
| T7 | Lock lifecycle + reopen | probe exits 0 (free) before, 3 (busy) while ffmpeg captures 60 magenta frames (max channel diff 1), 0 after; second session captures 12 magenta frames at 320×240 (max diff 1) |
| T8 | All 20 caps (5 sizes × 4 formats) from 1280×720 quad source; 3 frames captured per cap, all 3 converted and checked | all 20 OK with `frames=3`; NV12/YUYV422 quadrants (253,0,0)/(0,253,0)/(0,0,253)/(253,253,253), RGB exact (255,1,0)/(0,254,0)/(0,0,255)/(255,255,255); matrix time 25.8 s |
| T8b | Non-64-aligned host geometry: 322×182 source (`slot_size=87906`, `slot_stride=87936`) solid (40,80,200) → 320×240, 15 frames | solid (40,80,200), `max_diff=2` |
| T8c | Corrupt magic mapping (`--bad-magic`, 15 frames) followed by a valid quad publisher (12 frames) | bad magic: all 15 frames black (`max_channel=0`), no crash; valid mapping afterwards: all 12 frames quad, live data recovered |
| T9 | Unregister / re-register | unregister: device absent from ffmpeg list, both HKCU keys removed; register: device enumerated again; 6 black frames captured |

Selected output lines:

```
T2: ffmpeg 150 frames 640x360 bgr24: elapsed=5.25s ... OK black frames=150 size=640x360 max_channel=0
T3: OK quad frames=24 size=1280x720 first(TL=(255, 1, 0) TR=(0, 254, 0) BL=(0, 0, 255) BR=(255, 255, 255))
T4: OK appear frames=105 black=32 quad=73 first_quad_frame=32
T5: OK lock-conflict frames=120 black=64 green=56 first_green_frame=64
T6: OK geometry-restart frames=165 black=24 yellow=54 cyan=87
T7: lock probe before camera: exit=0 ... while camera captures: exit=3 ... after camera stopped: exit=0
    OK solid frames=60 size=640x360 target=(255, 0, 255) max_diff=1
T8: all 20 rows "OK quad frames=3 ..."; matrix capture time: 25.8s
T8b: OK solid frames=15 size=320x240 target=(40, 80, 200) max_diff=2
T8c: OK black frames=15 size=640x360 max_channel=0
     OK quad frames=12 size=640x360 ... (recovery after bad magic)
T9: after unregister: device absent from ffmpeg dshow enumeration and both HKCU keys removed
ALL TESTS PASSED (11 test groups)
```

Hold-last-frame and fresh-session checks (`out\hold_last_frame.log`): with a
publisher that publishes solid green for only 2 s, a 150-frame (5 s) capture at
640×360 returned `green×150` — the last live frame kept flowing after the host
stopped; a fresh capture immediately afterwards without a host returned 15
black frames (`max_channel=0`).

Sustained 1080p output check (after fixes): live 1920×1080 gradient publisher,
`ffmpeg -video_size 1920x1080 -framerate 30 -pixel_format bgr24 -frames:v 120`
completed in 4.24 s (4.0 s of stream + startup/shutdown), ~30 fps sustained
through the RGB24 conversion path (`out\perf_1080p.log`).

A scaled-path bilinear tap bug (horizontal source coordinate halved) was found
early by the host-appears test (a 1280×720 quad appeared all-red at 640×360),
fixed in `src/vcam_convert.cpp` (`MakeTap`: divide by `centers`, not
`2*centers`), and is covered by T4, T6 and T8.

### Environment override checks

- Valid override: publisher on `phone_as_webcam_alt_test` with solid
  (0,128,255); ffmpeg launched with
  `PHONE_AS_WEBCAM_SHM_NAME=phone_as_webcam_alt_test` captured 15 frames
  320×240, solid (0,128,255), `max_diff=1` (`out\env_altname.log`).
- Invalid override with a live default mapping: publisher on the default
  `phone_as_webcam_nv12_v1` with solid (50,170,230); ffmpeg launched with
  `PHONE_AS_WEBCAM_SHM_NAME='..\bad name'` captured 15 frames solid
  (50,170,230), `max_diff=0` — proving the invalid name falls back to the
  default mapping and reads live frames (`out\env_fallback.log`).

## 5. DirectShow lifecycle harness (temporary, outside repo)

A self-contained DirectShow harness (`out\harness\vcam_harness.cpp`, compiled
to `%TEMP%\opencode\vcam_harness`, not part of the project) connects a minimal
in-process sink pin (using `CLSID_MemoryAllocator`) to the registered camera
and drives the filter directly. All checks passed
(`out\harness\harness_output.txt`):

- `IAMFilterMiscFlags` returns `AM_FILTER_MISC_FLAGS_IS_SOURCE`; one output
  pin; `IAMStreamConfig` reports 20 caps; `GetStreamCaps(20)` returns `S_FALSE`
  and `GetStreamCaps(-1)` returns `E_INVALIDARG`.
- `QueryAccept` rejects negative-`biHeight` RGB32, mismatched `biBitCount` and
  mismatched `biCompression`; accepts the canonical cap.
- Wildcard `Connect` rejects `MEDIATYPE_Audio` and honors a subtype-only YUY2
  wildcard (`ConnectionMediaType` subtype = YUY2).
- `Pause` prerolls one frame and `GetState(Paused)` completes; `Run` delivers
  ~30 fps; `Stop` stops frame delivery; a **second `Pause`/`Run` on the same
  filter instance** prerolls and streams again (allocator re-commit after
  decommit).
- **Stop while `GetBuffer` is blocked**: the sink holds both allocator buffers
  and the streaming thread blocks in `GetBuffer()`; `filter->Stop()` takes
  **0 ms** (allocator `Decommit` unblocks `GetBuffer`), no frame is accepted
  after Stop began, and a following `Run` streams normally once the sink
  releases the held samples. A standalone probe against
  `CLSID_MemoryAllocator` confirmed `Decommit()` returns immediately and wakes
  a blocked `GetBuffer()` with failure `0x80040211`.
- `outPin->Disconnect()` returns `S_OK`, and the peer pin is left connected for
  the graph manager to disconnect (our pin does not call peer `Disconnect`).

## 6. Interop with the real Rust SHM implementation

A temporary Cargo crate outside the repository
(`%TEMP%\opencode\vcam_rust_pub`, target dir in `%TEMP%`, not part of the
project; copied lockfile and `CMAKE_POLICY_VERSION_MINIMUM=3.5` to build the
path dependency `phone-as-webcam-sinks`) validates against the real crate
rather than only the C++ helper. Re-run after the review fixes:

1. **Real `ShmFramePublisher` → our reader** (`out\rust1_*.log`): Rust
   publisher created `phone_as_webcam_nv12_v1` at 1280×720 and published 180
   quad frames in 6 s (`last_seq=180`). ffmpeg captured 60 frames through the
   virtual camera (bgr24 → RGB24): all frames TL=(255,1,0), TR=(0,254,0),
   BL=(0,0,255), BR=(255,255,255).
2. **Real `ShmFrameReader` lock holder → camera lock conflict**
   (`out\rust2_*.log`): Rust `ShmFrameReader::open` acquired the `fs2`
   exclusive lock and held it for 2.5 s while the Rust publisher kept
   publishing. ffmpeg captured 120 frames at 640×360: frames 0–63 black (64
   frames), frames 64–119 quad (56 frames) — live immediately after the Rust
   reader released the lock.
3. **Camera lock release** (earlier run, same behavior): after an ffmpeg
   session stopped while a Rust publisher kept running, the Rust
   `ShmFrameReader` helper acquired the lock, read 16 frames in 0.5 s and
   exited 0; a second ffmpeg session then reattached and received live frames.
4. **Hard-killed consumer recovery** (`out\hardkill.log`): a live ffmpeg
   capture was force-terminated with `Stop-Process -Force` after ~1.2 s. A new
   ffmpeg capture 0.5 s later attached and received 15 live quad frames,
   confirming the OS released the killed reader's lock/handles and the SHM
   state word remained valid.

## 7. OBS Studio 33.0.1 (re-run after review fixes)

OBS was tested with a temporary profile and scene collection named `vcam_test`
(created under `%APPDATA%\obs-studio\basic\` only for the test, then deleted),
launched with `--profile vcam_test --collection vcam_test --disable-updater`.
OBS's `win-dshow` enumerates DirectShow software filters without a
`DevicePath` (empty path) and builds device IDs as `<name>:<path>` with
`#`→`#22`, `:`→`#3A`; the preconfigured `dshow_input` source therefore used
`"video_device_id": "phone-as-webcam Virtual Camera:"`. OBS loaded
`phone_as_webcam_vcam.dll` into its process and connected with (excerpt from
`out\obs_log_excerpt.txt`):

```
17:49:53.410: [DShow Device: 'phone-as-webcam Virtual Camera'] settings updated:
17:49:53.410: 	video device: phone-as-webcam Virtual Camera
17:49:53.410: 	video path:
17:49:53.410: 	resolution: 1280x720
17:49:53.410: 	flip: 0
17:49:53.410: 	fps: 30.00 (interval: 333333)
17:49:53.410: 	format: NV12
17:49:53.410: 	buffering: disabled
17:49:53.410: 	hardware decode: disabled
17:49:53.410: DShow: Loaded filters:
17:49:53.410: 	Capture Filter
17:49:53.410: 	Video Filter
```

- **Preview**: with the quad publisher running, an accessibility/screenshot
  capture of the OBS window (`out\obs_preview.png`) showed the full red (top
  left), green (top right), blue (bottom left), white (bottom right) pattern,
  correctly oriented, status bar `30.00 / 30.00 FPS`.
- **Recording**: OBS simple output (x264) recorded ~8.1 s to
  `out\obs_recording.mkv`; log: `Total frames output: 216`, `Total drawn
  frames: 242`. `ffprobe`: h264, 1280×720, 30/1 fps, yuv420p. Frame extracted
  at 1 s: TL≈(254,36,11), TR≈(0,200,6), BL≈(11,27,247), BR≈(235,235,235)
  (H.264/color-range shifts; orientation and quadrant colors correct).
- **Clean exit / cleanup**: OBS exited normally with `Number of memory leaks: 0`.
  The `vcam_test` profile, scene collection (`vcam_test.json`, `.bak`) and the
  test logs were deleted; the user's original `Untitled` profile/collection
  and OBS's own registrations were not modified. No OBS process was left
  running.

Not tested in this pass: Zoom, Google Meet/Chrome and Windows Camera app. Those
apps may use Media Foundation enumeration; see README limitations.

Later lead verification: Zoom Workplace was exercised on 2026-12-19. Zoom
Settings > Video lists `phone-as-webcam Virtual Camera` and selecting it shows
the live phone camera preview while the host publishes to the SHM mapping
(`opencode\zoom_camera_list.png`, `opencode\zoom_vcam_live.png`). Google
Meet/Chrome and the Windows Camera app remain unverified.

## 8. Antigravity (Gemini Helium xhigh) review

Prompt file: `C:\Users\Rizki Aprita\AppData\Local\Temp\opencode\vcam_review.md`
(run via `tools\ask-antigravity.ps1 -PromptFile`). First review verdict:
**APPROVE WITH FIXES** (read-only review, no blocking SHM/registration/branding
defects; 2 High, 5 Medium, several Low/doc findings).

### Findings and disposition

| # | Severity | Finding | Disposition |
|---|---|---|---|
| 1 | High | `Stop()` joins without `Decommit` (blocked `GetBuffer` deadlock); missing re-`Commit` on restart on same graph | **Fixed**: `StopStreamingLocked` decommits while thread is inside/entering `GetBuffer` under `bufferMutex_` handshake, joins, then decommits with no thread running; `BeginFromStoppedLocked` commits before spawning. Verified by `out\harness` (Stop with blocked GetBuffer: 0 ms; restart on same filter works) and allocator probe. |
| 2 | High | `DisconnectLocked()` calls peer `pin->Disconnect()` while holding `apiMutex_` | **Fixed**: peer `Disconnect()` removed (graph manager owns it); `Connect()` rollback still calls `pReceivePin->Disconnect()`. Harness confirms peer stays connected after `outPin->Disconnect()`. |
| 3 | Medium | `VcamEnumMediaTypes` not counted in `g_cObjects` | **Fixed**: constructor increments / destructor decrements `g_cObjects`. |
| 4 | Medium | `GetState(INFINITE)` can hang if streaming thread exits on error before preroll | **Fixed**: all streaming-thread exits go through a `finish(failed)` path that sets `streamFailed_`, marks preroll delivered, sets `state_ = State_Stopped` and notifies `stateCv_`; next Run/Pause joins the dead thread and restarts. |
| 5 | Medium | `ValidateMediaType` accepts negative `biHeight` (top-down RGB) | **Fixed**: requires `biHeight > 0` for all formats, validates `biPlanes` (0/1), `biBitCount` (0 or exact) and `biCompression` (`BI_RGB` / NV12 / YUY2 FourCC). Harness + ffmpeg/OBS confirm compatibility. |
| 6 | Medium | `Connect()` ignores `majortype`/`subtype` for partial wildcard (`formattype == GUID_NULL`) | **Fixed**: rejects non-video major types, filters by known subtype when supplied; harness tests both. |
| 7 | Medium | Signed-to-unsigned wrap in `sample->GetSize()` check | **Fixed**: `sampleSize <= 0` rejected in `DeliverOneSample`. |
| 8 | Low | `GetStreamCaps` high index should return `S_FALSE`; `IKsPropertySet` should return `E_PROP_*_UNSUPPORTED`; add `IAMFilterMiscFlags`; `g_cObjects` increment order/ctor exception safety; `CoInitializeEx` in streaming thread | **Fixed**: `S_FALSE` for high index (`E_INVALIDARG` for negative); `E_PROP_SET_UNSUPPORTED`/`E_PROP_ID_UNSUPPORTED`; `VcamFilter` implements `IAMFilterMiscFlags` (verified in harness); `g_cObjects` incremented only after pin creation and factory catches constructor exceptions; streaming thread calls `CoInitializeEx(COINIT_MULTITHREADED)`/`CoUninitialize`. `NotifyAllocator` stays lenient (compatibility) and Pause still returns `S_OK` with preroll (verified by OBS/ffmpeg); noted as intentional. |
| 9 | Low | `backingFile_` handle kept after identity read; defensive bounds check; unused `<shellapi.h>`; `register.ps1` extra verification | **Fixed**: backing file handle closed immediately after `GetFileInformationByHandle`; bounds check uses `offset > viewSize_ || slotSize_ > viewSize_ - offset`; removed unused include; `register.ps1` verifies `ThreadingModel` and instance `CLSID`. |
| 10 | Low | Docs/tests: nonexistent `src/vcam_pin.h` in README; VERIFICATION typo and T8 "3 frames" wording; OBS quote not fully in excerpt; e2e log omitted alternative-name line; T9 only checked CLSID; missing edge-case tests; unused `near()` | **Fixed**: README file table corrected; VERIFICATION updated (this file); `out\obs_log_excerpt.txt` regenerated with all quoted lines; e2e T1 logs alternative name; T8 now converts/checks all 3 frames per cap; T9 checks both HKCU keys; added T8b (322×182 non-64-aligned stride) and T8c (bad magic); unused helper removed. Background-process cleanup on test failure remains best-effort (not changed). |

All fixes were rebuilt and re-verified with the full e2e suite (11 groups),
the DirectShow harness, the Rust interop runs, and OBS (above). Clean build
still has zero warnings.

### Round 2 re-review (after fixes 1–10)

Prompt file: `vcam_review_round2.md`; result saved in
`out\review\vcam_review_round2_result.txt` (round 1 files also in
`out\review\`). Verdict: **APPROVE WITH FIXES** — "No blocking defects remain.
High 1, High 2, and all Medium/Low fixes are properly implemented and
corroborated by the post-fix evidence... No regression was found in
media-type negotiation, COM identity, object lifetime counting, SHM protocol
handling, or registration." Remaining non-blocking findings and dispositions:

| Round 2 finding | Severity | Disposition |
|---|---|---|
| `Run()`/`Pause()` read `state_` under one lock and transitioned under a second lock; a concurrent error-exit `finish(true)` could set `State_Stopped` in between and leave the filter stopped while returning `S_OK` | Medium | **Fixed**: state check and non-stopped transition now happen under a single `stateMutex_` critical section, with `restart` recorded and `BeginFromStoppedLocked()` called afterwards only when it was `State_Stopped`. |
| `StopStreamingLocked` called `allocator_->Decommit()` while holding `bufferMutex_` + `connectionMutex_` (custom allocator callbacks could deadlock) | Low | **Fixed**: snapshot/AddRef happens under the locks; `Decommit()`/`Release()` run outside both locks. `stopForBuffer_` stays set until after `join()`, so a racing thread still sees `abortSample == true` and releases the sample without touching its memory. |
| T8c claimed "camera recovers afterwards" but did not capture live frames after the bad magic | Low | **Fixed**: T8c now runs a valid quad publisher afterwards and verifies 12 live quad frames (see T8c row above); README/VERIFICATION wording aligned. |
| Nits: write-only `streamFailed_`; unused `ValidateResult::OutOfMemory`; negative `AvgTimePerFrame` could overflow the diff; `ReadLatest` `out->resize` could throw out of the streaming thread | Trivial | **Fixed**: removed the dead flag/enumerator; reject `AvgTimePerFrame < 0`; `ReadLatest` catches allocation failure and returns `ShmReadResult::Error`; `BeginFromStoppedLocked` catches capture-buffer allocation failure; a `StreamingThread` wrapper catches any remaining exception at the thread boundary and marks the filter stopped. |

After these fixes the project was rebuilt clean (no warnings), the harness was
re-run (`HARNESS: ALL CHECKS PASSED`), and the full 11-group e2e suite passed
(numbers above).

### Round 3 confirmation review

Prompt file: `vcam_review_round3.md`; result saved in
`out\review\vcam_review_round3_result.txt`. Final verdict: **APPROVE** —
"All round 2 findings are cleanly resolved with no regressions found in the
streaming state machine, lock hierarchy, SHM protocol handling, media-type
validation, COM lifetime/identity, or test/documentation accuracy. The
implementation is acceptable as-is." Round 2 items 1–4 verified: single-lock
`Run()`/`Pause()` transition, `Decommit()` outside `bufferMutex_`/
`connectionMutex_` with `abortSample` protection, T8c black×15 then quad×12
recovery, and all trivial nits. Evidence numbers were cross-checked against
`out\e2e.log`, the harness output and the saved interop/OBS logs. Two optional
non-blocking observations under extreme OOM (unwinding past raw COM pointers in
the `StreamingThread` backstop; `BeginFromStoppedLocked` leaving the allocator
committed after a failed capture-buffer allocation) require no action.
