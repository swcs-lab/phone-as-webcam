# phone-as-webcam — Clean-Room Implementation Plan

Status: implemented through Phase 4/5 core (protocol, native Media Foundation hardware H.264/HEVC decode with software fallback, mid-stream format/epoch resync, discovery/USB, SHM NV12 publisher + reader + cross-session file-backed mirror, `cpal` audio output, Windows 11 Media Foundation virtual camera `phone-as-webcam (Windows Virtual Camera)` via `MFCreateVirtualCamera` in `sinks/win-vcam-mf`, legacy per-user DirectShow `phone-as-webcam Virtual Camera` shim in `sinks/win-vcam`, nsh desktop GUI with live preview + controls + passcode dialog) **plus the clean-room Android sender app in `android/`** (Kotlin + MediaCodec H.264/HEVC + EGL + Opus JNI, discovery/session/passcode/controls/foreground service; see `docs/ANDROID_IMPLEMENTATION_PLAN.md`). Feature requests FR-001 (persistent phone battery readout with validation/staleness), FR-002 Option A (primary virtual-cable microphone routing, works with Secure Boot on: `[microphone]` target classification, one-click **Use as microphone**, persistent route with fallback, honest mic status/level bar, guided setup/rescan, CLI capture-endpoint hints, live stream-error degradation) FR-003 (sensor-based Android orientation with hysteresis/dwell and display-rotation fallback), FR-004 (cascading Resolution/FPS dropdowns driven by the advertised `0x0a` formats with nearest-rate fallback) and FR-008 (live tray menu/tooltip, hide-to-tray background mode with close-to-tray default, Settings drawer, configurable global hotkeys with capture, single-instance launch) are implemented; see `docs/FEATURE_REQUESTS.md`. FR-002 Option B (experimental, not required) has a clean-room virtual-audio driver in `sinks/win-vmic/` (compiled with the NuGet WDK, INF passes `inf2cat`, test-signed package built; not installed/hardware-verified) plus the host-side `AudioShmPublisher` PCM mirror; it cannot load with Secure Boot on until Microsoft attestation/WHQL signed. Remaining: OS-specific virtual-camera shims for Linux/macOS, real Windows 11 meeting-app/OBS/browser microphone verification via a signed virtual cable, optional production signing of the experimental FR-002 Option B driver, real-device FR-003 orientation matrix verification, hardware HEVC decode without an installed MFT extension, Android polish (in-app preview) and soak/fuzz hardening (see `README.md`).

> Compatibility note: `phone-as-webcam` is an independent clean-room project,
> not affiliated with or endorsed by the vendor of the reference app;
> third-party names/identifiers are used only to describe compatibility and
> interoperability.

This plan is derived from the confirmed protocol behavior in:

- `DESKTOP_PROTOCOL_SPEC.md` (Windows host / `engine.dll` behavior)
- `ANDROID_PROTOCOL_SPEC.md` (Android v2.9.7 phone behavior)

The implementation should live in a **separate clean-room repository** (e.g. `phone-as-webcam/`) outside the reverse-engineering workspace. Clean-room developers should work from these two behavioral documents only; do not copy or reference decompiled source/assembly dumps or internal structure offsets from the appendices.

---

## 1. Goals and scope

- Build a clean-room desktop receiver compatible with the reference Android v2.9.7 webcam sender (and tolerant of the legacy PC-side message set).
- Phase order minimizes risk: wire format first, then a direct-TCP vertical slice, then discovery/USB, then virtual camera/audio sinks, then controls/UI/hardening.
- Optional later: a clean-room Android sender app for end-to-end replacement.
- Non-goals for v1: kernel-mode drivers, iOS usbmuxd support (feature-flagged later), HEVC as the default, protocol encryption.

---

## 2. Repository layout

```text
phone-as-webcam/
├─ Cargo.toml
├─ crates/
│  ├─ phone-as-webcam-proto/        # Pure wire codecs, framing, FNV-1a64, state machine (no I/O)
│  ├─ phone-as-webcam-transport/    # UDP multicast, DNS-SD, TCP 4699/4697, ADB watcher, optional usbmuxd
│  ├─ phone-as-webcam-media/        # H.264/Opus decode, PCM ring buffer + resampler + drift control
│  ├─ phone-as-webcam-sinks/        # cpal audio output + triple-buffered NV12 shared-memory publisher/reader
│  └─ phone-as-webcam-host/         # CLI runner (v1), then optional egui/eframe preview + control UI
├─ sinks/                 # Thin OS-specific virtual camera shims reading shared memory
│  ├─ win-vcam-mf/        # Windows 11 Media Foundation virtual camera (MFCreateVirtualCamera, C++20)
│  ├─ win-vcam/           # Legacy per-user DirectShow virtual camera filter (C++20)
│  ├─ linux-v4l2/         # (not implemented) v4l2loopback writer + PipeWire/PulseAudio virtual source
│  └─ macos-cmio/         # (not implemented) CoreMediaIO camera extension + CoreAudio AudioServerPlugIn
├─ android/               # Optional phone sender (Kotlin + small C++20 NDK module)
└─ tools/
   └─ wire-probe/         # Throwaway capture/replay/probe tool for Phase 0 fixtures
```

---

## 3. Tech stack

### Desktop host

| Layer | Choice | Notes |
|---|---|---|
| Language / concurrency | Rust, `std::thread`, bounded `crossbeam-channel` / `std::sync::mpsc::sync_channel`, `AtomicBool` | Memory-safe parsing of untrusted binary frames; no async runtime needed |
| Networking / discovery | `std::net` + `socket2` + `if-addrs` (or `network-interface`) + `mdns-sd` | Per-adapter multicast joins, IPv6 scope IDs, 500 ms timeouts; `mdns-sd` runs its own thread, no Bonjour DLL dependency |
| USB | `std::process::Command` for `adb`; optional `usbmuxd` behind a Cargo feature | ADB is the reliable Android USB transport |
| Video | `ffmpeg-next` (`libavcodec` + `libswscale`), software first; HW decode later | H.264 + HEVC with in-band parameter sets; probe fixtures confirm packet framing; scale to canonical NV12 in `phone-as-webcam-media` |
| Audio | `audiopus` (or `opus`) + `ringbuf` + `cpal` + `rubato` (or linear fallback) | 48 kHz mono Opus → int16 PCM ring buffer → resample to device rate if needed → output device (e.g. VB-Cable on Windows); watermark-based drift control |
| Shared memory | `shared_memory` or `memmap2` + OS event/futex | Triple-buffered **NV12** (single canonical v1 format) frame slot + header `{seq, w, h, pts, format}`; sinks convert only if they need another format |
| Diagnostics | `thiserror`, `tracing`, `tracing-subscriber`, `clap` | Frame/latency logging, `--connect`, `--dump-raw`, `--audio-device` |
| UI (later) | `eframe`/`egui` (+ `wgpu` texture upload) | Preview, peer/format/camera selection, controls, passcode prompt |
| Tests | `cargo test`, `proptest`, `cargo-fuzz` (`libFuzzer`) | Fuzz all decoders against truncation, huge counts, missing NULs |

Windows-only alternative: C++20 + CMake + FFmpeg + `libopus`; same thread architecture, less FFI, easier COM/DirectShow sink work.

### Sinks

| OS | Video v1 | Audio v1 | Avoid in v1 |
|---|---|---|---|
| Windows | `MFCreateVirtualCamera` DLL (Win11 22H2+), or OBS Virtual Camera source plugin / DirectShow filter for broader compatibility | `cpal`/WASAPI to VB-Cable | Kernel-mode virtual audio driver |
| Linux | `v4l2loopback` writer | PipeWire/PulseAudio virtual source | Custom kernel module |
| macOS | CoreMediaIO camera extension | CoreAudio `AudioServerPlugIn` | Deprecated DAL/kext |

Keep the sink behind the SHM publisher interface so the host works headless with `--connect` and sinks can be swapped.

### Optional Android sender

Kotlin + Camera2 + `SurfaceTexture`/`EGL14` + `MediaCodec` + `NsdManager`; foreground service with `camera|microphone` types; small C++20 NDK module using Oboe + libopus for 48 kHz mono 960-sample Opus frames. Protocol layer ~300 lines Kotlin or shared Rust via `uniffi`/JNI.

---

## 4. Host thread model and backpressure

```text
[Discovery thread]   UDP 4698 (v4+v6) + mdns-sd channel ──► PeerTable (Arc<Mutex<_>>)
[ADB watcher thread] adb devices / forward 4697,4699 ────┘

[Session RX thread]  TcpStream (TCP_NODELAY, read timeout)
                       ├─ 0x01/0x18/0x10/0x13–0x16/0x19 ──► ControlEvent channel ──► UI/CLI
                       ├─ 0x0a ──► negotiate format ──► enqueue 0x11, 0x0c?, 0x0b, 0x1a?
                       ├─ 0x17 ──► Passcode prompt/lookup ──► enqueue 0x17 reply (see timeout rule)
                       ├─ 0x08 ──► byte-bounded compressed queue (~7–8 MB; ref 0x6ad000) ──► [Video thread]
                       └─ 0x07 ──► bounded channel (size 8–16) ─► [Audio thread]

[Session TX thread]  drains outbound queue; prioritizes 0x09 and 0x17/control frames
[Video thread]       dequeues compressed frame ──► send 0x09 (timing policy: see rule 2) ──► FFmpeg decode ──► swscale NV12 ──► decoded-frame slots (2–4) ──► SHM/preview
[Audio thread]       Opus decode (48 kHz mono) ──► SPSC ringbuf ──► watermark/resample drift control ──► cpal RT callback
```

Rules:

1. **Bounded queues, sized by content type** so latency never balloons and RX never blocks on decode jitter:
   - **Compressed `0x08` queue**: byte-bounded (~7–8 MB; reference accumulator buffer is `0x6ad000` = 7,000,064 bytes) so the RX thread keeps draining TCP while the decoder catches up. A tiny 2–4 element queue either blocks RX (stalling `0x07` audio and `0x10`/`0x13`–`0x18` controls) or drops P-frames (corrupting video until the next IDR, up to 15 s because Android uses `i-frame-interval = 15`). On true overflow, drop and skip decode until the next keyframe/IDR (or send `0x0b` to force an encoder restart/IDR), never stall RX.
   - **Decoded-frame queue**: small (2–4 slots) between decode and render/SHM publication.
   - **Audio queue**: small bounded (8–16 chunks) to absorb jitter without unbounded latency.
2. **`0x09` timing ack policy needs Phase 0 validation.** Reference host sends `0x09` from the decoder worker immediately before `avcodec_send_packet`, so a backlog delays the ack (real backpressure). However, holding `0x09` while ≥2 compressed frames are queued leaves Android “behind”; Android’s `nativeWaitForVideoAck()` then returns true and `oy0` **does not pause encoding** — it skips waiting for a new camera frame and re-renders the current texture, producing stale/duplicate frames while MediaCodec keeps encoding. In Phase 0, compare: (a) ack at decode start (reference behavior), (b) ack on receive with decoder/render dropping to latest, (c) shallow hybrid queue. Default to (a) for reference parity and make the policy configurable until measured on a real phone.
3. **`0x09` fields** (16 bytes total): header `0x09000010`, `float echo_ts` (the `0x08` frame’s `+4` float), `float interval`, `float render_duration`. In the reference host, `interval` is computed at **render start minus the previous `0x09` send time** (`render_start - last_0x09_send`, covering decode and any wait before render), and `render_duration = render_end - render_start`; initialize both to 0 on the first frame. If the clean-room worker measures ack-to-decode-start instead, label it consistently; don’t mix formulas. Use monotonic time (`Instant`) internally, cast to `f32` only on the wire.
4. **Frame selection trade-off**: reference host keeps two decoded-frame slots and selects the older/smaller timestamp first (FIFO) when both are ready. FIFO is the default for reference parity; if decode and render are decoupled and render lags, publishing the newer decoded frame can cut up to ~1 frame (~33 ms at 30 fps) of latency. Make the policy selectable or document the chosen behavior.
5. **TX queue**: bounded, never drop `0x09`/`0x17` control replies; `0x09` carries the echo ack the phone needs to pace.
6. **Session teardown**: TCP EOF/reset/timeout is the normal disconnect signal (Android v2.9.7 never sends `0x02`); reset decoder queues, timing state, and reconnect discovery cleanly.

---

## 5. Protocol behavior checklist (confirmed)

### 5.1 Framing

- 4-byte little-endian header: low 24 bits = total length including header, high 8 bits = type.
- Accept total length in `[4, 0x4c4b40]` (`5,000,000` bytes max; `0x4c4b41` is rejected by both reference receive loops).
- No checksum, sequence number, encryption, or compression. Treat all lengths/counts as untrusted; use checked arithmetic.
- `0x08` payload max is `0x4c4b38` bytes, making total `0x4c4b40`.

### 5.2 Discovery and peer identity

- **UDP multicast only** on port 4698: IPv4 group `239.255.188.58`; IPv6 group `FF02::2:D644` (per-adapter join, preserve link-local scope IDs). Reference sockets use `SO_REUSEADDR` and 500 ms receive/send timeouts; there is no broadcast socket setup. In Rust use `socket2`’s portable `set_read_timeout(Some(Duration::from_millis(500)))` / `set_write_timeout(...)` rather than raw optnames (Winsock expects `DWORD` ms; Linux/macOS expect `timeval`).
- Datagram / port-4697 block / session `0x01` block format: 0x118 bytes:
  - `+0x00` header `0x01000118`; `+0x04` UID[16]; `+0x14` u16 category (Android sends `2`); `+0x16` u16 constant (`2` from Android; ignore); `+0x18` NUL-padded name[0x100].
- **UID**: Android UID bytes are `LE64(pref_id0) || LE64(pref_id1)`; DNS-SD instance name is uppercase hex of those 16 bytes (32 hex chars). PC parses the first 32 hex chars of the resolved fullname.
- **DNS-SD**: browse `_iriunwebcam._tcp.`, resolve port (normally 4699). DNS-SD records have hardcoded category 7 and empty name; merge with `0x01`/UDP block by UID to get real category/name. Reference UDP peer path forces session port 4699.
  - **Merge precedence**: once a peer has a DNS-SD-resolved address/port, later UDP datagrams for the same UID (which hardcode port 4699) must **not** overwrite the DNS-SD-resolved port; update peer name/category/address carefully (e.g. keep DNS-SD port while a DNS-SD record exists, or reconnect cleanly if address changes).
- **TCP 4697**: info server; on accept phone sends the 0x118 block once, then closes after ~1 s idle timeout. Used over ADB/usbmuxd for device info.
- **TCP 4699**: session server on phone. Phone is the TCP server; PC connects.
- **ADB**: support `--adb-path` (or resolve `adb` from `PATH`) and gracefully disable USB discovery when ADB is not installed. `adb devices`; per device forward two local ports (`adb -s <serial> forward tcp:<p1> tcp:4697` and `tcp:<p2> tcp:4699`); fetch 0x118 from `p1`; add peer with 127.0.0.1:`p2` (USB flag). On shutdown remove only our own forwards (`adb -s <serial> forward --remove tcp:<p1>`, `--remove tcp:<p2>`) — **never run `adb kill-server`**, which would break Android Studio/emulator/other ADB sessions. Android discovery interface filtering rejects RNDIS/USB-tethering interface names, so ADB is the reliable Android USB path.

### 5.3 Connection state machine

```text
Disconnected ──TCP connect──► TcpConnected
  ├─ incoming 0x17 ──► PasscodeRequired ──reply 0x17 (or reconnect after prompt)──► TcpConnected
  ├─ incoming 0x0a ──► Negotiating (choose format; send 0x11, optional 0x0c, 0x0b, optional 0x1a)
  └─ first 0x08 (or legacy 0x05) ──► Streaming
Streaming ──EOF/reset/10 s inactivity──► Disconnected
```

Confirmed Android v2.9.7 connection behavior:

- On accept, Android stops UDP advertising and sends, in order:
  1. Optional `0x17` challenge `{0x17000010, 0, u64 challenge}` if a non-empty passcode is configured.
  2. `0x01` device block.
  3. `0x0a` format list: `{header, flags, count, {u32 w, u32 h, float fps} × count}`. Flags: bit0 = audio/mic capture object exists; bit16 = HEVC advertised. Android v2.9.7 Java always calls `nativeSetSizes(false,...)`, so bit16 is 0 even though the native encoder can handle `codec=2` in `0x0b`.
  4. `0x18` camera list: `{header, u32 count, u32 currentIdx, count × char[0x100]}`.
- Android sends `0x01`/`0x0a`/`0x18` even when a passcode challenge is outstanding; `auth_pending` is checked only when `0x0b` arrives. Do not wait for auth to parse these.
- Host sends:
  - `0x11` `{0x1100000c, u32 12, u32 17}` before `0x0b` (phone passes these to Java as encoder-start `type`/`version`; harmless informational).
  - Optional `0x0c` `{0x0c00010c, 12, 17, 0x100 zero}` — Android only logs it as `"perr-12@17:..."`; no protocol effect. Safe to omit.
  - `0x0b` `{0x0b000018, u32 audio_enable, u32 codec, u32 width, u32 height, float fps}` — codec `1 = H.264`, `2 = HEVC`; **never send codec 0** (Android stores the flag but does not invoke the encoder-start Java callback for `codec == 0`).
  - Optional `0x1a` `{0x1a000010, totalCameras, instanceIdx, statusVal}` — status icon only; Android ignores it when `totalCameras < 2` (single host can omit).
- **Passcode/timeout rule**: Android’s session reader closes after 10 s of no dispatched incoming frame (`last_rx_time` inactivity timeout). Do not hold a connection open indefinitely at a passcode prompt. Either prompt and reply within the timeout, or follow the reference pattern: if the user takes longer, close/reconnect after passcode entry and reply to the fresh `0x17` before sending `0x0b`.
- **Auth semantics**: phone sends `0x17` only if `FNV1a64(passcode) != 0`. Host replies `{0x17000010, 0, u64(challenge ^ hash)}`. Phone sets `auth_pending = ((challenge ^ stored_hash) != reply)` and on `0x0b` either reports "Access denied" or starts streaming. `auth_pending` is written only by case `0x17` and read only by case `0x0b`.
- **Host-initiated format changes**: send a new `0x0b`; Android clears pacing/stats and resets `stream_base = CLOCK_MONOTONIC`, so expect the phone’s `0x08` timestamps to restart near 0. Flush/reset decoder queues and timing stats.
  - **Mid-stream `0x0b` race**: in-flight `0x08` frames from the old encoder can still arrive after `0x0b` is sent, before Android restarts MediaCodec. Do not rely on a single one-shot flush: tag/discard stale frames until the new stream is recognized, and re-sync decoder state when resolution/format changes, SPS/PPS changes, or `pts` jumps backwards to near 0.

### 5.4 Media and timing semantics

- **`0x08` video**: `{header, float pts_seconds, access unit}`. Android sets `pts_seconds = (CLOCK_MONOTONIC - stream_base)` at EGL presentation time; MediaCodec carries it to `presentationTimeUs / 1e6`. Maximum payload `0x4c4b38`.
- **`pts_seconds` is float32**: it does not overflow at 24 h; its precision degrades as stream time grows (at 24 h the ULP is ~7.8 ms). Do not rely on it for precise long-session A/V sync; reset `stream_base` via `0x0b` or reconnect periodically/at long gaps; maintain own receive-side monotonic timing for sync.
- **`0x09` timing feedback**: host sends 16 bytes per `0x08` frame (reference behavior: from the decoder worker immediately before decoding; final ack point to be chosen from Phase 0 testing, see §4 rule 2). Phone stores echoed timestamp as `last_ack_ts`, computes network delay `(now - stream_base) - echo_ts`, stores `+8`/`+12` into 100-entry stats arrays, and notifies the pacing condition variable. Path: `nativeWaitForVideoAck` returns true while PC is behind (`0 <= last_ack_ts < prev_ts`), waits up to 100 ms, and lets the render thread skip waiting for a new camera frame and re-render the current texture (producing stale/duplicate frames while encoding continues).
- **`0x07` Opus audio**: `{header, u32 0, opus packet}`. 48 kHz mono, 960 int16 samples (20 ms), `OPUS_APPLICATION_AUDIO`, max encoded 0x1380 bytes. Guard received `total_len >= 8` and `decoded_frames > 0` before using `frames * 2` (reference PC handler lacks both checks).
- **Audio enable/mute quirk**:
  - On `0x0b` with `audio_enable != 0`, Android saves the flag, applies gain to an existing audio capture object, and sets its state to start/running.
  - On `0x0b` with `audio_enable == 0`, Android skips the audio object entirely (`tbz w1,#0`): an existing audio stream is **not** paused or stopped and gain is untouched.
  - To actually stop/start the phone mic mid-session, send `0x10` button 10 (toggles Android mic state; calls `nativeSetMic(-1)` to destroy or recreates the audio object). If the audio object is absent, `0x0b audio_enable=1` alone will not recreate it; send button 10 on first and track the phone’s button 10 echo to avoid feedback loops.
- **Audio decode chain**: Opus decoder returns float samples in a temporary buffer; convert to int16 for the PCM ring buffer feeding the audio output device. Handle mono-to-stereo device mapping in the sink, not in the wire decoder.
- **Audio clock skew and resampling**: the phone mic clock and PC audio device clock drift (typical tens of ppm), and the output device may run at 44.1 kHz rather than 48 kHz. Always resample from 48 kHz mono to the device format (`rubato`, or linear fallback). Add ring-buffer watermarks with drift control: when backlog crosses the high watermark, drop/duplicate single samples or apply light adaptive resampling (mirroring the reference PC audio path’s backlog trimming); at low watermark, repeat/interpolate; otherwise leave samples untouched. This is required for the 30+ minute stable-latency exit criterion, not optional polish.

### 5.5 Incoming control messages (phone → host)

| Type | Layout / meaning | Host action |
|---|---|---|
| `0x01` | 0x118 device block | Update peer UID → name/category; no stage change |
| `0x18` | `{count, currentIdx, char names[count][0x100]}` | Join names with `/` for UI; `currentIdx` is the phone-selected camera. Android never emits button 14; this is the camera-selection path |
| `0x10` | `{button, value_bits}` | Buttons: 1 AE/AWB lock (0/1), 2 flash (0 off, 1 on, 2 unavailable; 3/4 are host UI image states never emitted by Android v2.9.7), 3 flip (initial 0), 4 zoom 0..100, 5 camera switch availability, 10 mic, 11 close-app request, 12 focus enable, 13 battery %. No button 14 from Android |
| `0x13` | `{min, max, value, manual}` ISO u32 | Update control UI |
| `0x14` | `{float min, float max, float value, u32 manual}` exp time seconds | Update UI |
| `0x15` | `{float min, float max, float step, float value}` exp bias EV | Update UI |
| `0x16` | `{min, max, value, manual}` WB Kelvin u32 | Update UI |
| `0x19` | `{u32 flags, float distance}` | Focus distance; `0.0` = closest, `1.0` = infinity; manual if `flags & 1` |
| `0x17` | `{u32 reserved, u64 challenge}` | Stage 4; reply with hash XOR (if hash nonzero); reconnect if prompt exceeds idle timeout |
| `0x07`/`0x08` | media | See §5.4 |
| `0x03`/`0x05`/`0x02` | legacy/other peers | Android v2.9.7 never sends these; keep host tolerant (`0x03` → send `0x04`, `0x05`/`0x08` → stage 3, `0x02` → reset) |
| `0x09` | — | Android never sends `0x09` |

### 5.6 Outgoing controls (host → phone)

- `0x10` button values:
  - `1` AE/AWB lock toggle, `2` flash toggle, `3` mirror toggle, `4` zoom 0..100 raw, `5` next camera, `10` mic toggle, `11` close app (value ignored), `14` select camera index.
  - `6` ISO raw int (`<0` = auto), `9` WB Kelvin raw int (`<0` = auto).
  - `7` exposure time: PC UI passes `(int)(seconds * 10000)`; engine sends float bits of `value / 10000.0f`, except signed `value < 0` → `-1.0f` (auto). Phone converts float `× 1e9` → nanoseconds.
  - `8` exposure bias: UI passes `(int)(EV * 10000)`; engine sends float bits of `value / 10000.0f`; phone converts float `× 1000` → milli-units, then `(int)((milli / 1000.0f) / aeCompensationStep)`.
- `0x12` focus: `{0x12000010, float x, float y, u32 af}`; x,y normalized `[0,1]`. `af=0` = tap/tap-lock focus (set AF mode AUTO, AF/AE metering regions, then lock AE/AWB); `af=1` = unlock/continuous AF (set AF mode CONTINUOUS_VIDEO, unlock AE/AWB).
- `0x19` focus distance: `{0x1900000c, u32 flags, float distance}`; flags bit0 = manual; distance `-1`/flags 0 = auto; `0..1`: `0` closest, `1` infinity.
- `0x1a` status indicator: phone ignores when totalCameras `< 2`; `instanceIdx` 0..3 selects icon; `statusVal` 0 hide, 1 gray, 2 red; other values no-op.
- `0x0c`: log-only on Android; optional.
- `0x04`: only a legacy reply to incoming `0x03`; Android receives it as stream-clock reset (`stream_base`), otherwise no effect.
- Never send `0x02`/`0x03`/`0x05` expecting Android to react; they are for legacy peers.

### 5.7 Security notes

- Wire protocol is plaintext TCP/UDP; passcode challenge `challenge ^ reply` exposes the reusable FNV-1a 64 hash to any observer. Document this; prefer USB/trusted LAN. If both endpoints are clean-room, optionally add an out-of-band/versioned secure mode later.
- Do **not** replicate Android v2.9.7’s auth weakness in a clean-room phone server: gate all state-changing messages after a challenge on successful auth, not only `0x0b`.
- Treat all strings as bounded byte arrays; never rely on a NUL terminator being present in `0x01`/`0x18`/`0x0c` payloads.
- Use checked multiplication/addition when parsing counts in `0x0a` (`12 + 12*count`) and `0x18` (`12 + 0x100*count`).

---

## 6. Phased implementation plan

### Phase 0 — Ground-truth wire probe (≤1 day)

Write a throwaway `tools/wire-probe/` connecting to a real phone running the reference Android v2.9.7 app on TCP 4699; save raw frames as fixtures (`connect`, `0x01`, `0x0a`, `0x18`, `0x08` video incl. parameter sets, `0x07` audio, control telemetry, passcode challenge/reply).

Already answered from specs (do not re-litigate):
- UID byte order and uppercase hex DNS-SD naming.
- Opus format: 48 kHz mono, 960-sample 20 ms frames, packet at frame+8 with standard TOC; `+4` dword always 0.
- Button 2 states 3/4: host UI-only icon states; Android emits only 0/1/2.
- `0x10` button 7/8 scalings and `0x19` focus distance direction.

Probe targets that remain genuinely useful:
1. H.264/HEVC packet framing: Annex B start codes vs AVCC/length-prefixed, and whether SPS/PPS (and VPS/SEI) arrive as standalone codec-config buffers prepended to IDRs or both. (`my0` sends every output buffer with `size > 0` regardless of `BUFFER_FLAG_CODEC_CONFIG`; `MediaFormat` does not set `KEY_PREPEND_HEADER_TO_SYNC_FRAMES`, so actual encoder behavior must be captured.)
2. Real cadence of `0x08` frames, `0x09` echo/interval/render stats, and behavior when PC is intentionally slow (duplicate/stale frames). Compare `0x09` ack at decode-start vs ack on receive: with ≥2 queued compressed frames, verify whether Android’s `nativeWaitForVideoAck() == true` path skips the new-camera-frame wait and re-encodes/re-sends the current texture (stale frames), how long that persists, and whether panic/IDR recovery is needed. Also confirm the real keyframe interval (expected 15 s).
3. Portrait preset selection for `720x1280`/`1080x1920` (PC preset table raw entries 9–10 are unverified; phone advertises portrait formats only if Camera2 reports them).
4. `0x0a` flags observed on a real device (confirm bit16=0 and bit0 when mic is present) and camera list `0x18` contents.
5. **Fixture hygiene**: before capturing, set a dummy device name, dummy passcode, test-card video, and synthetic/silent audio. Raw `0x01`/`0x07`/`0x08` frames contain real UID, device name, video, and mic audio; keep personal captures out of the repo or sanitize/scrub them and document provenance.

Done when: fixtures exist for all message types above, are sanitized (or kept local/ignored), and are committed under tests/fixtures.

### Phase 1 — `phone-as-webcam-proto` (1–2 days)

Pure no-I/O crate:
- Framing codec with strict bounds `4 <= total_len <= 0x4c4b40`.
- Per-type codecs with checked count arithmetic and bounded NUL-safe string extraction.
- Control scaling helpers for `0x10` buttons 6/7/8/9 and `0x12`/`0x19`.
- FNV-1a 64-bit (`0xCBF29CE484222325`, `0x100000001B3`).
- Session state machine (`Disconnected → TcpConnected → PasscodeRequired → Negotiating → Streaming`) with explicit handling for legacy frames.
- Round-trip and negative tests for every fixture; property tests for truncation, oversized counts, non-terminated strings.
- `cargo-fuzz` target for all decoders with zero panics/OOMs.

Done when: fixtures round-trip and fuzzing runs cleanly.

### Phase 2 — Direct TCP vertical slice (2–3 days)

`phone-as-webcam --connect <phone-ip>:4699` (no discovery/UI/sinks):
- `TCP_NODELAY`; handle incoming optional `0x17` then `0x01`, `0x0a`, `0x18`.
- Send `0x11 {12,17}`, skip optional `0x0c`, send `0x0b {audio=1, codec=1, w, h, fps}` (always codec nonzero), optionally omit `0x1a`.
- Decode `0x08` H.264 via FFmpeg software first; byte-bounded compressed queue (~7–8 MB; drop-and-wait-for-IDR on true overflow, never block RX); video worker sends `0x09` using the Phase 0-validated policy; decoded-frame queue small (2–4) with FIFO default (make latest-wins selectable and document the latency trade-off); guard `0x07` length and decoded frame count.
- Audio: Opus decode → int16 ring buffer → resample to device rate (`rubato`/linear) → watermark-based clock-drift control → `cpal` output device (VB-Cable/speakers).
- Passcode: prompt user; reply within 10 s or reconnect after entry; handle `Access denied`.
- Format change sends `0x0b`, flushes decoder/timing, expects timestamp reset and handles in-flight stale frames from the old encoder (resync on format/SPS/PPS change or pts backwards jump).
- Clean disconnect/reconnect handling; Android never sends `0x02`.

Done when: 30+ minutes continuous 1080p30 video + audio with device clock drift handled (44.1/48 kHz and mic/device mismatch), stable latency, zero unbounded memory, and clean recovery from phone background/reopen.

### Phase 3 — Discovery and USB transports (2 days)

1. UDP multicast on 4698 (`239.255.188.58`, `FF02::2:D644`) per active non-loopback interface; scope IDs for IPv6; merge 0x118 blocks into peer table by UID.
2. DNS-SD `_iriunwebcam._tcp.` browsing via `mdns-sd`; parse first 32 hex chars as UID; merge with UDP records by UID; preserve resolved port — later UDP datagrams (which force 4699) must not overwrite a DNS-SD-resolved port.
3. ADB watcher: support `--adb-path`, gracefully disable if `adb` is missing; `adb devices`, `adb -s <serial> forward tcp:<p1> tcp:4697` and `tcp:<p2> tcp:4699`; fetch 0x118 from `p1`; connect sessions to 127.0.0.1:`p2`; on shutdown remove only our own forwards (`forward --remove tcp:<p>`) and **never `adb kill-server`**.
4. Optional usbmuxd behind a Cargo feature (iOS), last.

Done when: phone auto-appears over Wi-Fi and USB, and switching/unplugging updates peer state cleanly, with no impact on other ADB clients.

### Phase 4 — Virtual camera sink and audio routing (3–5 days)

- Triple-buffered SHM publisher publishing **one canonical format: NV12** in v1. Do not convert to NV12 + BGRA + YUYV inside `phone-as-webcam-media`; a sink converts to its required format only if needed.
- Implement one sink first: OBS Virtual Camera source plugin is fastest to verify; `MFCreateVirtualCamera` COM DLL (Win11 22H2+, plus COM registration/elevation and Frame Server caching friction during iteration) or a DirectShow filter as the broad-compatibility Windows path; v4l2loopback + PipeWire on Linux.
- Route `cpal` output to VB-Cable (Windows) / PipeWire virtual source (Linux); handle mono→stereo mapping and the resampler/watermark drift control from Phase 2.
- Done when Google Meet/Zoom/OBS sees both video and audio with acceptable A/V sync.

### Phase 5 — Controls, HW decode, UI, hardening (3–5 days)

- Wire incoming callbacks: `0x10`, `0x13`–`0x16`, `0x18` camera list, `0x19` focus distance, `0x01` peer update. Wire outgoing senders: `0x10`, `0x12`, `0x19`, `0x0b`, `0x11`, optional `0x0c`, optional `0x1a` (outbound-only status indicator; phone ignores it when `totalCameras < 2`).
- Handle audio mute using button 10 semantics where actual mic stop/start is required (not `0x0b` toggle alone).
- Optional HEVC (`codec=2`) and HW decode with fallback to software H.264; default H.264 because v2.9.7 advertises bit16=0.
- Minimal `egui` UI: peer list, format/fps picker, camera selector (`0x18 currentIdx`), flip/flash/mic/zoom/ISO/shutter/WB/focus controls, passcode modal.
- Hardening: fuzz, soak tests (format changes, mute/unmute, focus lock/unlock, wrong→right passcode, Wi-Fi drop, USB unplug, 24h+ timestamp precision behavior).

Done when soak test passes.

---

## 7. Non-negotiable safety and hardening rules

- Enforce `total_len >= 8` on `0x07`/`0x08`; require `decoded_frames > 0` before computing Opus PCM bytes; use checked math for counts; bound all string extraction to payload length.
- Keep all queues bounded; never let the RX thread leak memory on malformed/truncated frames. Compressed video queue must be byte-bounded (~7–8 MB) so RX never blocks; on overflow drop and skip until the next IDR (or force an encoder restart) rather than corrupting RX/audio/control flow.
- Audio pipeline must resample to the output device rate and maintain ring-buffer watermarks for clock drift; do not ship a fixed-rate/untracked ring buffer.
- ADB handling must be opt-in/configurable (`--adb-path`), gracefully disabled if absent, and must only remove the exit path's own forwarded ports — never call `adb kill-server`.
- Fixtures and logs must not leak real UID/device name/video/mic audio; sanitize or keep local.
- Do not mirror Android v2.9.7’s auth-only-on-`0x0b` weakness in any server you write; gate all authenticated/state-changing messages after a challenge.
- Be explicit in docs/UI that v1 compatibility is plaintext and the FNV-1a passcode hash is recoverable from one challenge/reply pair; recommend USB/trusted LAN; keep any future encryption/version negotiation optional and backwards compatible.
- Do not copy original implementation bugs (unchecked `total_len - 8`, unchecked negative Opus frame count, merged-vtable assumptions, unchecked socket writes).
- Respect third-party licenses (FFmpeg LGPL/GPL configuration, libopus BSD, crate licenses) when distributing binaries.

---

## 8. Known open items (probe/hardware-dependent)

- Raw `.rdata` preset table entries 9–10 (`720x1280`, `1080x1920` presumed) were not verified from `engine.dll` binary; confirm via phone probe/behavior.
- Encoder packet framing for H.264/HEVC (Annex B vs AVCC; SPS/PPS placement) depends on Android MediaCodec and must be verified from Phase 0 fixtures.
- Phone hardware-dependent camera IDs, supported resolutions/fps, and AE/AWB/ISO/focus ranges are orthogonal to wire format; UI must derive from `0x0a`, `0x18`, and `0x13`–`0x16`/`0x19`.
- Whether a clean-room sender should advertise HEVC (bit16) is a policy choice; official v2.9.7 does not, so default to H.264 advertisement and support `codec=2` only if explicitly requested and probed.
- `0x09` ack timing policy (decode-start vs receive-time vs shallow hybrid) must be chosen from Phase 0 results, specifically how Android behaves when `nativeWaitForVideoAck()` returns true and whether stale frames are re-encoded.
- Mid-stream `0x0b` stale-frame arrival window and decoder resync heuristics (pts backwards jump, SPS/PPS/format change) should be measured during Phase 0/2.
