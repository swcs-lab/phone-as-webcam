# phone-as-webcam-host

Clean-room desktop session runner plus peer discovery/USB integration. The
session layer implements the wire session, bounded video/audio queues, `0x09`
timing feedback, raw media dumps, native decode, and pluggable decoder factories.
On Windows the native video decoder is `phone-as-webcam-winmedia`'s Media Foundation
backend: hardware-accelerated H.264/HEVC (Direct3D 11 NV12 surfaces) with software
fallback; the H.264 software fallback is `OpenH264` from `phone-as-webcam-media`.
Opus audio is decoded by `audiopus`/libopus. Decoded video frames pass through a
small bounded FIFO queue into the triple-buffered NV12 shared-memory publisher, and
decoded 48 kHz mono Opus PCM feeds the cpal audio output sink through
`phone-as-webcam-media`'s resampling/clock-drift pipeline (`phone-as-webcam-sinks`).
Discovery merges UDP multicast, DNS-SD, and ADB USB forwarding from
`phone-as-webcam-transport` into one peer table.

The host also exposes an embeddable UI bridge (`new_ui_session`, `run_session_ui`,
`run_session_ui_with_factory`, `UiHandle`, `UiRuntime`, `PreviewHub`,
`ControlCommand`) used by the `phone-as-webcam-ui` nsh GUI: the GUI polls an
in-process snapshot and latest NV12 preview frame (no SHM reader lock needed) and
sends button/focus/format-change/stop commands.

## Usage

Direct TCP mode:

```powershell
cargo run -p phone-as-webcam-host -- doctor
cargo run -p phone-as-webcam-host -- doctor --fix
cargo run -p phone-as-webcam-host -- doctor --json
cargo run -p phone-as-webcam-host -- audio-devices
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 5 --dump out\capture
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --width 1920 --height 1080 --codec 1
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10 --codec 2
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10 --video-decoder hardware
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 10 --audio-output VA2432 --video-sink shm --shm-name phone_as_webcam_nv12_v1
cargo run -p phone-as-webcam-host -- --connect 192.168.1.8:4699 --seconds 5 --audio-output none --video-sink none
```

HEVC (`--codec 2`) requires an installed Windows HEVC decoder MFT (e.g. Microsoft
HEVC Video Extensions); without one, decoder creation fails with a clear error
before the handshake is sent. Use `--decoder null` for count/dump-only HEVC capture
on machines without the extension. Desktop GUI:
`cargo run -p phone-as-webcam-ui`; virtual camera consumers:
`sinks/win-vcam-mf` (`phone-as-webcam (Windows Virtual Camera)`, Windows 11 22H2+,
Media Foundation + FrameServer proxy) and legacy `sinks/win-vcam`
(`phone-as-webcam Virtual Camera`, DirectShow HKCU fallback).

The `phone-as-webcam-host` package builds the `phone-as-webcam` binary; the
`cargo run -p phone-as-webcam-host -- ...` examples are equivalent to invoking
`phone-as-webcam ...` directly.

Discovery/USB mode:

```powershell
cargo run -p phone-as-webcam-host -- discover --seconds 5
cargo run -p phone-as-webcam-host -- discover --discover-seconds 8 --no-adb
cargo run -p phone-as-webcam-host -- discover --connect-uid 00112233445566778899AABBCCDDEEFF --run-seconds 10
cargo run -p phone-as-webcam-host -- discover --connect-uid 00112233445566778899AABBCCDDEEFF --discover-seconds 5 --run-seconds 5 --width 1280 --height 720 --codec 1 --audio 1 --passcode secret
```

Direct mode options:

- `--connect <host:port>` (required; phone TCP 4699)
- `--width W --height H` select an advertised format (both required together)
- `--fps F` override selected fps (finite, `>= 1`)
- `--codec 1|2` H.264 (default, 1) or HEVC (2). Native HEVC requires a Windows
  HEVC decoder MFT (e.g. HEVC Video Extensions); missing decoders fail with a
  clear error before the handshake. Use `--decoder null` for count/dump-only
  HEVC capture without a decoder.
- `--audio 0|1` request Opus audio capture (default 1)
- `--passcode <string>` answer a `0x17` passcode challenge
- `--seconds N` stop after N seconds; `0` = until peer closes (default 10)
- `--dump <dir>` writes `video.h264` / `video.hevc`, `audio_opus.bin`
  (`u32le` length-prefixed Opus packets), and `summary.txt`
- `--ack-mode decode-start|receive` default reference-style decode-start
- `--decoder native|null` native = Media Foundation H.264/HEVC (hardware with
  software fallback) + libopus decode (default); `null` = Phase 2A count/dump-only
  diagnostics. `null` automatically disables both sinks (prints a notice if sink
  flags differ from `none`).
- `--video-decoder auto|hardware|software` acceleration preference for the native
  video decoder (default `auto`; aliases `hw`/`sw`). `hardware` fails before the
  handshake if no usable Direct3D 11 path (or HEVC MFT) is available; `software`
  forces the software decoder.
- `--audio-output <mode>` `default` (system output device), `none`, or a
  case-insensitive device-name substring (discover names with
  `phone-as-webcam audio-devices` or
  `cargo run -p phone-as-webcam-host -- audio-devices`; `audio-devices --help`
  prints usage). Opened only
  when the native decoder is active, `--audio 1`, and the phone advertises
  audio; failure prints a warning and the session continues without playback.
- `--video-sink <none|shm>` `shm` (default, native decoder only) publishes
  decoded NV12 frames to a triple-buffered named shared-memory mapping;
  `none` = decode/count only. Failed mapping creation (e.g. name already used
  or a leftover stale file after a hard crash on Windows: delete
  `%TEMP%\shared_memory-rs\<name>` or choose another name) prints a warning and
  the session continues without a sink. When the machine-wide IPC directory
  `C:\ProgramData\phone-as-webcam\shm` exists (created by the
  `sinks/win-vcam-mf` installer) or `PHONE_AS_WEBCAM_CROSS_SHM_DIR` is set,
  the sink also mirrors every frame to a cross-session file-backed mapping in
  that directory for the Media Foundation virtual camera (FrameServer service,
  session 0); a mirror failure is logged as a rate-limited warning and does not
  stop the primary sink.
- `--shm-name <name>` shared-memory mapping name for `--video-sink shm`
  (default `phone_as_webcam_nv12_v1`; 1–128 chars from ASCII letters, digits, `_`,
  `-`, `.`, not ending with `.`, and not a Windows reserved device name). Read
  it from another process (only one reader at a time; reconnecting after a
  reader exits is safe) with
  `cargo run -p phone-as-webcam-sinks --example shm_reader -- <name> <seconds>`.
- `--queue-bytes N` compressed video queue cap (default 7,000,064)
- `--read-timeout-ms`, `--connect-timeout-ms`, `--write-timeout-ms`

Discover mode options:

- `--seconds N`, `--discover-seconds N` discovery timeout (default 5; must be
  > 0). `--seconds` is shorthand for `--discover-seconds` only when no session
  is requested.
- `--no-udp`, `--no-dns-sd`, `--no-adb` disable individual sources (at least
  one source must remain enabled).
- `--adb-path <path>` explicit `adb` executable or bare name on `PATH`
  (cannot be combined with `--no-adb`). A missing `adb` prints a warning and
  discovery continues with the remaining sources.
- `--connect-uid <32-hex UID>` case-insensitive 32-hex device UID. Discovery
  stops as soon as that UID has a reachable session target, prints all peers,
  then runs the existing session runner against it. The ADB forward
  `127.0.0.1:<adb_port>` is preferred when the peer came from ADB; if the UID
  appears first via UDP/DNS-SD while the ADB watcher is still starting, the
  wait continues briefly for the watcher's first poll (bounded by 2 seconds and
  the discovery deadline) so a USB-attached phone still wins over direct TCP.
  Otherwise the direct IPv4/IPv6 session address is used. If the UID is not
  found within the discovery timeout, the command exits nonzero.
- With `--connect-uid`, the direct-mode session options are accepted:
  `--run-seconds N` (session duration, default 10, `0` = until peer closes),
  `--width`, `--height`, `--fps`, `--codec`, `--audio`, `--passcode`, `--dump`,
  `--ack-mode`, `--decoder`, `--video-decoder`, `--audio-output`, `--video-sink`,
  `--shm-name`, `--queue-bytes`, `--read-timeout-ms`, `--connect-timeout-ms`,
  `--write-timeout-ms`.

`--seconds` is rejected together with `--connect-uid` to avoid conflating the
discovery timeout with the session duration; use `--discover-seconds` and
`--run-seconds` explicitly in that case. Session options require
`--connect-uid`.

## Behavior notes

- Handshake waits for `0x0a`, sends `0x11 {12,17}` then `0x0b`; no `0x0c`/`0x1a`.
- Passcode challenge `0x17`: replies with `challenge ^ FNV1a64(passcode)` when a
  non-empty passcode is supplied; otherwise withholds `0x0b` and exits with a
  `PasscodeRequired` error.
- Compressed video queue is byte-bounded; overflow clears queued frames
  (retaining config-only frames), enters wait-for-IDR, coalesces drop-ack
  markers, and still accepts a single oversized IDR for recovery.
- Annex B classification handles H.264/HEVC parameter sets, IDR/keyframes, and
  caches latest VPS/SPS/PPS NALs per codec type, prepending missing sets to IDRs
  (real-device SPS/PPS/VPS are sent once before the first IDR with a duplicate
  PTS).
- `decode-start` mode sends one `0x09` per decoded IDR/P access unit (config-only
  units are coalesced with the following IDR); `receive` mode acks immediately.
- Native video decode produces tightly packed NV12 (`width*height*3/2`). On
  Windows, H.264 and HEVC use the Media Foundation backend in
  `phone-as-webcam-winmedia`:
  - hardware: synchronous MFT with a Direct3D 11 device manager, decoded DXGI
    NV12 textures copied through a staging texture and cropped to the visible
    aperture (e.g. 1280x736 coded -> 1280x720 output);
  - HEVC: first MFT accepting `MFVideoFormat_HEVC` (e.g. `HEVCVideoExtension`);
    hardware first if available, else software; hardware output that is mostly
    blank/zero in both luma and chroma is rejected as corrupt so `Auto` falls back
    to software before publishing a frame; software HEVC buffers a few frames and
    is drained by `flush()`;
  - H.264 fallback: `OpenH264` (`phone-as-webcam-media`) when the Media
    Foundation hardware path fails before producing any frame; `Auto` only
    falls back on a failing self-contained IDR (carrying SPS/PPS);
  - `--video-decoder` selects `Auto` / `Hardware` / `Software`; non-Windows
    builds compile an `Unsupported` stub.
  The decoder is reset before the first IDR after a drop/decode error and flushed
  on teardown. `audiopus` decodes 48 kHz mono Opus to i16 PCM; session summaries
  report decoded video frames, decoded audio packets/samples, and separate
  video/audio decode error counts. Raw Opus packets remain length-prefixed in
  dumps for offline inspection.
- After a decode error, non-IDR frames are skipped until the next IDR (up to
  Android's ~15 s keyframe interval), avoiding error storms; in `decode-start`
  mode the skipped frames are drop-acked (in `receive` mode they were already
  acked on receipt). `Other` non-VCL/non-config access units are ignored and
  acked in `decode-start` mode. Decoder and dump files are created before the
  handshake is sent, so decoder init failure (including HEVC without an
  installed decoder MFT) never starts the phone encoder or leaves empty media
  dumps.
- Mid-stream epoch resync: after the first IDR, a changed parameter-set set
  (SPS/PPS/VPS arriving in a config-only unit or an access unit, compared with
  the cached sets) or a backward video PTS jump (`pts + 0.25 < last_vcl_pts`)
  marks a new encoder epoch. The worker increments `epochs`, sets a worker-local
  "reset before next IDR" flag, skips non-IDR units until that IDR
  (`decode-start` mode drop-acks the skipped units; `receive` mode already acked
  them on receipt), and calls `decoder.reset()` when the IDR arrives (or
  immediately if the epoch-breaking unit itself is an IDR). `MfVideoDecoder::reset()` drops the
  MFT transform and Direct3D state, clears its replay buffer and visible
  geometry, and keeps its cached parameter sets so a bare IDR can reinitialize
  the fresh transform; `H264Decoder` drops its OpenH264 instance so the next
  decode recreates it.
- The SHM sink watches frame geometry: when a frame with new `(width, height)`
  arrives (e.g. after a mid-stream `0x0b` format change), the old publisher is
  dropped and a new mapping is created at the new size, `video_sink: resizes=`
  is incremented, and readers can reopen the mapping at the new geometry. The
  single-reader lock applies to readers only, so the virtual camera can hold the
  reader lock while the host publishes; the nsh GUI preview uses the in-process
  `PreviewHub` and never takes the SHM reader lock. When the cross-session
  mirror is active, each frame (and each resize geometry) is also published to
  `CrossSessionShmPublisher` in the IPC directory: a fresh unique backing file
  `<name>.<pid>.<time>.<n>.shm`, an atomically replaced ASCII pointer
  `<name>.current`, and the same 64-byte header/triple-buffer layout; the log
  prints `[video-sink] cross-session mirror name="..." dir="..." WxH NV12` and a
  corresponding `resized` line. Readers (the MF virtual camera media source)
  serialize on `<name>.lock` and follow the pointer across host restarts.
- Compressed queue overflow always emits an internal `Reset` marker (both ack
  modes) so the decoder resets before the next IDR; teardown `flush()` is
  skipped after an unrecovered decode error and flushed-frame metadata is
  matched through a bounded FIFO; repeated decode errors are rate-limited to
  one line per second.
- Decoded video frames are counted in `video: decoded=...` and delivered via a
  bounded 3-slot FIFO queue (`drop-newest` on full, preserving timestamp order;
  drops counted in `video_sink: dropped=...`) to the SHM sink thread. Flushed
  decoder frames are delivered too. The sink publishes canonical NV12
  (`width*height*3/2`) into the triple-buffered mapping using the classic
  `middle`-swap protocol (see `crates/sinks/README.md`).
- Session summary adds:
  - `video: processed= decoded= skipped= dropped_acks= epochs= decode_errors=`
  - `video_sink: shm name=... published= dropped= publish_errors= resizes=`
    (when SHM sink started)
  - `audio: processed= decoded= samples= bytes= dropped= decode_errors=`
  - `audio_output: device="..." format=... rate=... channels=... frames=...
    audio_frames=... prefill_frames=... underruns=... trimmed_samples=...
    trims=... queue_pushed=... queue_dropped=... stream_errors=<n>` plus
    optional `stream_error="<debug>"` (when audio playback started; pipeline
    and stream-error counters are snapshotted after the device stream is
    dropped/joined at teardown, so `frames == audio_frames + prefill_frames +
    underruns` holds)
- Audio output pipeline (`phone-as-webcam-media` + `phone-as-webcam-sinks`): decoded 48 kHz mono
  PCM goes into a bounded lock-free queue (1 s capacity, oldest overwritten on
  overflow), then the cpal callback pulls one resampled sample per output frame
  with prefill gating (~50 ms default), linear rate conversion to the device
  rate, ±0.5% soft watermark drift control (60 ms target, 10 ms deadband), and
  hard trim above 200 ms backlog. Mono is duplicated to all device channels.
- Handshake `0x11`/`0x0b` send failure is fatal (including `0x03`/`0x04`
  replies); audio worker exits on stop without draining queued packets.
- UI bridge (`crate::ui`, used by `phone-as-webcam-ui`): `run_session_ui` runs
  the same session while publishing `UiSnapshot` (phase, peer name/UID, formats,
  selection, cameras, stats, last button, last error, passcode flag, summary)
  and the latest decoded NV12 frame through an in-process `PreviewHub` to a
  cloneable `UiHandle`. `ControlCommand::{Button, FocusPoint, FocusDistance,
  ChangeFormat, Stop}` are encoded on a dedicated control thread once streaming
  starts; `ChangeFormat` sends `0x0b` with the negotiated codec/audio setting and
  calls `VideoQueue::request_epoch_reset()` so the decoder resets at the next
  IDR. `Stop` sets `user_stop` (`StopReason::UserStop`); before the handshake the
  main loop polls the command channel for `Stop` each read cycle, so Disconnect
  works while waiting for the phone's format list (the initial blocking TCP
  connect is not cancellable, and a read wait can delay it by up to
  `--read-timeout-ms`). Summary phase is `Ended` for non-error stops (including
  `user_stop`) and `Error` for failures; passcode-required failures set
  `passcode_required`.
- Related components: `crates/ui` is the nsh 0.10 desktop GUI
  (live preview, format/camera pickers, zoom/focus/mic/mirror/AE/flash controls,
  passcode modal, stats/activity log, tray); `sinks/win-vcam-mf` is the Windows 11
  Media Foundation virtual camera `phone-as-webcam (Windows Virtual Camera)` that
  reads the cross-session mirror through FrameServer (visible to MF/WinRT and
  DirectShow apps); `sinks/win-vcam` is the legacy per-user DirectShow virtual
  camera `phone-as-webcam Virtual Camera` that reads the primary named SHM
  mapping (single reader). Not yet implemented: Linux/macOS virtual cameras,
  automated virtual-audio-cable routing for meeting apps (audio playback uses
  `cpal` output devices), hardware HEVC without an installed HEVC MFT extension,
  and soak/fuzz hardening.
- Discovery merges all sources into one `PeerTable`: DNS-SD-resolved
  addresses/ports are authoritative and are never overwritten by later UDP
  datagrams (which hardcode port 4699); device blocks fill in name/category;
  ADB adds `127.0.0.1:<adb_port>` and marks the peer USB while keeping direct
  endpoints.
- Discovery prints each peer with UID hex, name, category, source flags, direct
  IPv4/IPv6 endpoints, ADB port, USB flag, and selected session target, or
  `no peers found` when the table is empty.
- Shutdown joins the UDP discovery and ADB watcher threads and shuts down the
  DNS-SD daemon. The ADB watcher removes only the forwards created by this run
  (`adb -s <serial> forward --remove tcp:<port>`) and never calls
  `adb kill-server`. Runtime ADB errors (failed `adb devices`, forward, or
  4697 fetch) are printed as warnings (deduplicated across polls).
- When `--connect-uid` selects an ADB target, the ADB watcher pauses further
  polling while its forward stays alive for the session, then is stopped and
  removes its own forward when the session ends. A direct target stops the ADB
  watcher before connecting.
- Ctrl-C requests cooperative cancellation (`ctrlc` handler flips an atomic
  flag); discovery/session loops unwind through their normal cleanup paths,
  removing this run's own ADB forwards and exiting with status 130.
