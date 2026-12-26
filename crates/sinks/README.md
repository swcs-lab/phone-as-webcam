# phone-as-webcam-sinks

OS-facing output sinks for the clean-room phone-as-webcam host. All media
pipeline logic (Opus decode, PCM queue, resampling, drift control) lives in
`phone-as-webcam-media`;
this crate owns device/mapping I/O.

## SAR host client (`sar`, FR-005A)

Windows virtual-microphone host client implemented from the MIT
`driver/docs/behavior.md` contract of Synchronous Audio Router v0.14.0 (no
GPLv3 `SarAsio` code). Each `SarEndpoint` owns one control handle, one shared
section and one recording endpoint (`P.A.W: <device name>`), feeds decoded
48 kHz mono PCM16 from a bounded `PcmQueue` on the host clock, handles
notification events, and withdraws only its own endpoint when the handle
closes. Pure helpers in `sar` cover naming/disambiguation, register validation
and wrap/notification planning, event generation matching and PCM period
popping; Win32 FFI is confined to the scoped `win` submodule and non-Windows
targets keep a stub that returns `SinkError::Sar`.

- `SarEndpointConfig::for_device(name, identity, slot)` builds the sanitized
  63-UTF-16-unit-limited display name/stable id; `SarEndpoint::start(config,
  queue)` waits for endpoint creation and spawns the per-device scheduler;
  `SarEndpoint::status()` / `status_handle()` expose live counters; drop or
  `shutdown()` stops the thread and closes the control handle.
- `cargo run -p phone-as-webcam-sinks --example sar_tone -- 15 2` creates
  `P.A.W: SAR Test A/B` endpoints and pushes 440/880 Hz tones (optional third
  argument mutes all except A after N seconds).
- `python tools/sar-host-smoke.py --endpoints 2 --capture-seconds 3` builds the
  example, captures both endpoints concurrently with ffmpeg DirectShow, checks
  frequency/peak/RMS continuity and verifies endpoint cleanup. Requires the
  signed SAR driver installed on Windows and ffmpeg on PATH.

## Audio output (`audio`)

- `list_output_devices()` enumerates `cpal` output devices (WASAPI on Windows)
  with index, stable backend ID, name, default marker, default sample
  format/channels/rate, and virtual-cable pairing metadata (`microphone_capable`,
  `microphone_capture`, `microphone_capture_id`). Pairing matches normalised
  names, `Input`/`Output` swaps, the P.A.W. renamed endpoints
  (`phone as webcam playback` ↔ `phone as webcam microphone`), newer
  Voicemeeter `Out B1`/`Out B2` names, and the `VB-Audio`/virtual-cable markers.
  `list_capture_devices()` lists capture endpoint names for manual pairing.
- `AudioOutput::start(&AudioSelection, capacity_samples, DriftConfig)` selects
  the system default device or the first device whose name contains a
  case-insensitive substring (ASCII), opens its default output config, creates a
  `PcmQueue` + `AudioPipeline`, starts the `cpal` stream, and returns:
  - `output.queue()` — producer handle for decoded 48 kHz mono i16 PCM;
  - `output.monitor()` — live `AudioPipelineMonitor` counters;
  - device metadata (`device_name`, `sample_format`, `sample_rate`, `channels`).
- The data callback pulls one resampled mono sample per output frame and copies
  it to all device channels (mono → stereo/duplicate mapping) without locks,
  allocations, or logging. All cpal sample formats except DSD are supported via
  `FromSample<f32>`.
- Stream error callbacks only update a small mutex-guarded
  `AudioStreamErrors { count, last }` snapshot (both updated together under one
  lock). Use `output.error_monitor()` (`AudioStreamErrorMonitor::snapshot()`)
  for a consistent post-drop snapshot; `stream_error_count()` /
  `last_stream_error()` are convenience wrappers. The host reports
  `stream_errors` (and optional `stream_error`) in the session summary.
- `output.pause()` is best-effort/asynchronous (on WASAPI it enqueues a pause
  command). Dropping `AudioOutput` stops the stream and joins the backend
  thread; that drop is the synchronization barrier used before final pipeline
  and error snapshots.
- Host integration is non-fatal: if the device cannot be opened a warning is
  printed and the session continues without playback.

## Video frame shared memory (`shm`)

Triple-buffered canonical NV12 frame publisher/reader over named shared memory
(`shared_memory` crate). Header layout (64 bytes, native little-endian atomics):

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | magic `0x4952_4E46` ("IRNF") |
| 4 | 4 | version = 1 |
| 8 | 4 | width (even) |
| 12 | 4 | height (even) |
| 16 | 4 | pixel_format (0 = tightly packed NV12) |
| 20 | 4 | slot_count = 3 |
| 24 | 4 | slot_size = `width*height*3/2` |
| 28 | 4 | slot_stride (slot_size rounded up to 64) |
| 32 | 4 | slots_offset = 64 |
| 36 | 4 | reserved |
| 40 | 4 | `state` = `(middle << 2) \| reader_slot` (2 bits each; initial `(1<<2)\|2 = 6`) |
| 44 | 4 | reserved |
| 48 | 4 | `slot_seq[0]` (0 = never published) |
| 52 | 4 | `slot_seq[1]` |
| 56 | 4 | `slot_seq[2]` |
| 60 | 4 | reserved |
| 64 | … | slot 0, slot 1, slot 2 (each `slot_stride` bytes, 64-byte aligned) |

Lock-free triple-buffer protocol (single writer, single reader) using one shared
atomic `state` word packing `middle` (`m`) and the reader's slot (`r`):

- Writer owns local `write_slot` (`w`), reader owns local `read_slot` (`r`);
  initially `(w, m, r) = (0, 1, 2)` and `state = 6`.
- Writer copies frame bytes into `w`, stores `slot_seq[w] = seq` (Release),
  then CAS-loops on `state` replacing `m` with `w` while preserving `r`
  (`desired = (w << 2) | r`, `SeqCst`). On success the old `m` becomes the next
  `w`; the frame is published into `m`. If the reader swapped concurrently, the
  CAS fails and the writer retries with the new `(m, r)`.
- Reader CAS-loops on `state` swapping `m` and `r` atomically
  (`desired = (r << 2) | m`, `SeqCst`); on success the old `m` becomes the
  reader's local `r` and the old `r` becomes the new shared `m`. It loads
  `slot_seq[r]` (Acquire) and returns the frame only if the sequence is newer
  than the last returned frame (wrapping-safe, sequence 0 never newer);
  otherwise `Ok(None)` (an older/stale slot).
- Successful CAS operations preserve the permutation `{w, m, r}` of `{0, 1, 2}`:
  writer and reader never touch the same slot. `SeqCst` CAS plus
  Release/Acquire slot sequence operations make data copies visible before the
  reader accepts a frame and order slot reuse.
- Reader reconnect/crash safety: `state` always stores `m` and `r` together, so
  a new reader adopts `reader_slot` from `state` at open. Dropping or hard
  killing a reader and reconnecting another therefore preserves the invariant.
- If the writer publishes several frames before the reader swaps, older frames
  are overwritten and the reader receives the latest one.
- Single concurrent reader is enforced: `ShmFrameReader::open` opens the mapping
  first, then takes an exclusive OS file lock via `fs2`
  (`<lock-dir>/<name>.lock`; `reader_lock_dir()` uses
  `/dev/shm/phone-as-webcam-sinks-locks` on Unix when available, otherwise
  `<temp>/phone-as-webcam-sinks-locks`). Opening a second concurrent reader in the same or
  another process fails until the first is dropped. The OS releases the lock on
  reader process exit/crash; the lock file itself is left in place to avoid
  unlink races.

API:

- `ShmFramePublisher::create(name, width, height)` — creates a named mapping
  (fails if it already exists), writes the header, publishes tightly packed
  NV12 frames via `publish_nv12(&[u8]) -> seq`. Dimensions must be non-zero
  even, ≤ 8192. Names are 1–128 ASCII characters from letters, digits, `_`,
  `-`, `.`, must not end with `.` (rejects `.`, `..`, `foo.`), and must not be
  Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`,
  `LPT1`–`LPT9`, with or without extension); the shared validator is exported
  as `validate_shm_name`.
- `ShmFrameReader::open(name)` — opens the mapping, takes the reader lock,
  validates magic/version/layout/state, adopts the shared reader slot, then
  `read_into(&mut Vec<u8>)` copies the latest newer frame (reusing the buffer)
  or returns `Ok(None)`; `read_latest()` allocates a fresh buffer. A reader that
  observes corrupt state is poisoned and refuses further reads. `ShmFrameInfo`
  carries `seq`, `width`, `height`, `format = NV12`.
- Cleanup caveat: on Windows, `shared_memory 0.12` backs a mapping with
  `%TEMP%\shared_memory-rs\<name>`, and cleanup runs in `Drop` (delete-on-close +
  rename). If a host crashes hard without unwinding, that backing file can
  remain and the next `create` with the same name fails until the leftover file
  is deleted or a different `--shm-name` is chosen. Different users/temp
  directories also get different backing files.

Example consumer:

```powershell
cargo run -p phone-as-webcam-sinks --example shm_reader -- phone_as_webcam_nv12_v1 5
```

### Cross-session file-backed mirror (`CrossSessionShmPublisher` / `CrossSessionShmReader`)

Windows Media Foundation virtual camera media sources run in the FrameServer
service (`LOCAL SERVICE`, session 0), which cannot see a user's named mapping
or `%TEMP%` files. For those readers the host mirrors every decoded frame into
a machine-wide IPC directory (default `C:\ProgramData\phone-as-webcam\shm`,
created by `sinks/win-vcam-mf/register.ps1` with an ACL granting the
interactive user and `LOCAL SERVICE` modify access; override for tests with
`PHONE_AS_WEBCAM_CROSS_SHM_DIR`; `cross_session_shm_dir()` returns `Some` only
when configured/existing):

- `<name>.current` - ASCII pointer file naming the current backing file.
- `<name>.<pid>.<hex-nanos>.<n>.shm` - unique NTFS file per publisher instance,
  mapped unnamed (`CreateFileMappingW(hFile, ..., nullptr)`) with the exact
  same 64-byte header and triple-buffer layout/protocol as the named mapping.
  The file is never resized while mapped; each host restart creates a new file
  and atomically replaces the pointer (temp file + rename), so active readers
  never race a reset sequence number. Stale backing/temp files from crashed
  hosts are removed best-effort on the next `create`.
- `<name>.lock` - single-reader lock (`fs2` exclusive lock) that readers keep
  open across host restarts; a reader polls the pointer every 400 ms and
  switches to the new backing file when it changes. A reader opened while no
  host is publishing stays locked, reports `is_attached() == false`, and
  returns `Ok(None)` from `read_into` until a host attaches.
- `CrossSessionShmPublisher::create(dir, name, width, height)` requires `dir`
  to exist and publishes `publish_nv12(&[u8])`; `Drop` unmaps, removes the
  pointer only if it still points at this instance, and removes the backing
  file. `CrossSessionShmReader::open(dir, name)` + `read_into`/`read_latest`
  mirror the named reader API and validate header/layout/state strictly.
- The host spawns this mirror automatically when `cross_session_shm_dir()`
  returns `Some` (see the host README); it publishes to both the named mapping
  and the cross-session file. `cross_shm_writer` example publishes synthetic
  moving-stripes NV12 frames for testing without a phone.

### Virtual-microphone PCM ring (`AudioShmPublisher`)

For the native Windows virtual microphone driver scaffold in `sinks/win-vmic`
(FR-002 Option B), `AudioShmPublisher::create(dir, capacity_frames)` publishes
decoded 48 kHz mono i16 PCM using the same cross-session file-backed pattern as
the NV12 mirror:

- `<dir>\phone_as_webcam_pcm_v1.current` names the active backing file.
- `phone_as_webcam_pcm_v1.<pid>.<hex-nanos>.<n>.shm` contains the 64-byte
  little-endian header (`magic = 0x41574150`, version 1, 48000 Hz, mono,
  capacity `1024..=1440000`, state at offset 28, monotonic `write_frame` u64 at
  offset 32) followed by the i16 LE ring (`frame k` at `64 + (k % capacity) * 2`).
- `write_pcm(&[i16])` writes samples first and then advances `write_frame`;
  blocks larger than the ring keep only the newest frames (drop-oldest).
- `Drop` marks the header inactive, removes the pointer only if it still points
  at this instance, and removes the backing file.
- Default directory is `C:\ProgramData\phone-as-webcam\audio`, used by the host
  only when it exists (created by `sinks/win-vmic/install.ps1`); override for
  tools/tests with `PHONE_AS_WEBCAM_AUDIO_SHM_DIR`. The host creates the
  publisher automatically when audio is negotiated and the directory is present.
  This module uses ordinary file I/O (no new `unsafe` code).

## Safety / lints

The workspace defaults `unsafe_code` to `deny`. This crate uses
`#![deny(unsafe_code)]`; only the audited raw-mapping helpers in `src/shm.rs`
carry scoped `#[allow(unsafe_code)]` with safety comments: shared-memory
atomic/copy/Send helpers for the named mapping (`Mapping`) and the Windows
file-mapping FFI module (`os_file_mapping`: `CreateFileMappingW`,
`MapViewOfFile`, `UnmapViewOfFile`, `CloseHandle`) plus `FileMapping` atomic/
copy helpers used by the cross-session mirror. `phone-as-webcam-winmedia`
similarly confines its Media Foundation COM/D3D11 `unsafe` to `src/mf/`; all
other code in the workspace's core crates (`proto`, `media`, `transport`,
`host`, `ui`, `wire-probe`) is `#![forbid(unsafe_code)]`.

## Tests

`cargo test -p phone-as-webcam-sinks` covers SHM layout/name validation (including
reserved names), sequence wrap helpers, publish/read/skip-stale, exclusive
reader lock plus sequential reader reconnect slot recovery, corrupt/truncated
header rejection and reader poisoning, concurrent publish/read tearing checks
(300 frames with final-frame drain), cross-session publisher/reader publish +
read + single-reader lock + host restart pointer switch + stale-file cleanup
and invalid-pointer rejection, audio PCM ring header/pointer creation, ring
wrap/drop-oldest publication, stale-file cleanup and inactive drop, audio
device error paths, and a silent `cpal` callback smoke test when an output
device is available (skipped on headless/unavailable audio setups).
