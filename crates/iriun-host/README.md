# iriun-host

Clean-room desktop session runner plus peer discovery/USB integration. The
session layer implements the wire session, bounded video/audio queues, `0x09`
timing feedback, raw media dumps, native H.264/Opus decoding via `iriun-media`
(`OpenH264` + `audiopus`/libopus), and pluggable decoder factories. Decoded
video frames pass through a small bounded FIFO queue into the triple-buffered
NV12 shared-memory publisher, and decoded 48 kHz mono Opus PCM feeds the cpal
audio output sink through `iriun-media`'s resampling/clock-drift pipeline
(`iriun-sinks`). Discovery merges UDP multicast, DNS-SD, and ADB USB forwarding
from `iriun-transport` into one peer table.

## Usage

Direct TCP mode (unchanged):

```powershell
cargo run -p iriun-host -- audio-devices
cargo run -p iriun-host -- --connect 192.168.1.8:4699 --seconds 10
cargo run -p iriun-host -- --connect 192.168.1.8:4699 --seconds 5 --dump out\capture
cargo run -p iriun-host -- --connect 192.168.1.8:4699 --width 1920 --height 1080 --codec 1
cargo run -p iriun-host -- --connect 192.168.1.8:4699 --seconds 10 --audio-output VA2432 --video-sink shm --shm-name iriun_open_nv12_v1
cargo run -p iriun-host -- --connect 192.168.1.8:4699 --seconds 5 --audio-output none --video-sink none
```

Discovery/USB mode:

```powershell
cargo run -p iriun-host -- discover --seconds 5
cargo run -p iriun-host -- discover --discover-seconds 8 --no-adb
cargo run -p iriun-host -- discover --connect-uid 00112233445566778899AABBCCDDEEFF --run-seconds 10
cargo run -p iriun-host -- discover --connect-uid 00112233445566778899AABBCCDDEEFF --discover-seconds 5 --run-seconds 5 --width 1280 --height 720 --codec 1 --audio 1 --passcode secret
```

Direct mode options:

- `--connect <host:port>` (required; phone TCP 4699)
- `--width W --height H` select an advertised format (both required together)
- `--fps F` override selected fps (finite, `>= 1`)
- `--codec 1|2` H.264 (default, 1) or HEVC (2). Native decoder currently
  supports H.264 only; HEVC returns a clear error (use `--decoder null` for
  count/dump-only HEVC capture until a HEVC backend is added)
- `--audio 0|1` request Opus audio capture (default 1)
- `--passcode <string>` answer a `0x17` passcode challenge
- `--seconds N` stop after N seconds; `0` = until peer closes (default 10)
- `--dump <dir>` writes `video.h264` / `video.hevc`, `audio_opus.bin`
  (`u32le` length-prefixed Opus packets), and `summary.txt`
- `--ack-mode decode-start|receive` default reference-style decode-start
- `--decoder native|null` native = OpenH264 H.264 + libopus decode (default);
  `null` = Phase 2A count/dump-only diagnostics. `null` automatically disables
  both sinks (prints a notice if sink flags differ from `none`).
- `--audio-output <mode>` `default` (system output device), `none`, or a
  case-insensitive device-name substring (discover names with
  `iriun-host audio-devices`; `audio-devices --help` prints usage). Opened only
  when the native decoder is active, `--audio 1`, and the phone advertises
  audio; failure prints a warning and the session continues without playback.
- `--video-sink <none|shm>` `shm` (default, native decoder only) publishes
  decoded NV12 frames to a triple-buffered named shared-memory mapping;
  `none` = decode/count only. Failed mapping creation (e.g. name already used
  or a leftover stale file after a hard crash on Windows: delete
  `%TEMP%\shared_memory-rs\<name>` or choose another name) prints a warning and
  the session continues without a sink.
- `--shm-name <name>` shared-memory mapping name for `--video-sink shm`
  (default `iriun_open_nv12_v1`; 1–128 chars from ASCII letters, digits, `_`,
  `-`, `.`, not ending with `.`, and not a Windows reserved device name). Read
  it from another process (only one reader at a time; reconnecting after a
  reader exits is safe) with
  `cargo run -p iriun-sinks --example shm_reader -- <name> <seconds>`.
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
  `--ack-mode`, `--decoder`, `--audio-output`, `--video-sink`, `--shm-name`,
  `--queue-bytes`, `--read-timeout-ms`, `--connect-timeout-ms`,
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
- Native `OpenH264` decodes H.264 access units to tightly packed NV12; the
  decoder is reset before the first IDR after a drop/decode error and flushed on
  teardown. `audiopus` decodes 48 kHz mono Opus to i16 PCM; session summaries
  report decoded video frames, decoded audio packets/samples, and separate
  video/audio decode error counts. Raw Opus packets remain length-prefixed in
  dumps for offline inspection.
- After a decode error, non-IDR frames are skipped and drop-acked until the next
  IDR (up to Android's ~15 s keyframe interval), avoiding error storms; `Other`
  non-VCL/non-config access units are ignored and acked. Decoder and dump files
  are created before the handshake is sent, so native HEVC rejection or decoder
  init failure never starts the phone encoder or leaves empty media dumps.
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
  `middle`-swap protocol (see `crates/iriun-sinks/README.md`).
- Session summary adds:
  - `video: processed= decoded= skipped= dropped_acks= decode_errors=`
  - `video_sink: shm name=... published= dropped= publish_errors=` (when SHM
    sink started)
  - `audio: processed= decoded= samples= bytes= dropped= decode_errors=`
  - `audio_output: device="..." format=... rate=... channels=... frames=...
    audio_frames=... prefill_frames=... underruns=... trimmed_samples=...
    trims=... queue_pushed=... queue_dropped=... stream_errors=<n>` plus
    optional `stream_error="<debug>"` (when audio playback started; pipeline
    and stream-error counters are snapshotted after the device stream is
    dropped/joined at teardown, so `frames == audio_frames + prefill_frames +
    underruns` holds)
- Audio output pipeline (`iriun-media` + `iriun-sinks`): decoded 48 kHz mono
  PCM goes into a bounded lock-free queue (1 s capacity, oldest overwritten on
  overflow), then the cpal callback pulls one resampled sample per output frame
  with prefill gating (~50 ms default), linear rate conversion to the device
  rate, ±0.5% soft watermark drift control (60 ms target, 10 ms deadband), and
  hard trim above 200 ms backlog. Mono is duplicated to all device channels.
- Handshake `0x11`/`0x0b` send failure is fatal (including `0x03`/`0x04`
  replies); audio worker exits on stop without draining queued packets.
- Not yet implemented: virtual-camera consumer shim (OBS plugin / Windows Media
  Foundation virtual camera / DirectShow filter) reading the SHM mapping, GUI,
  HEVC native decode, and mid-stream format/epoch resync beyond queue resets.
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
