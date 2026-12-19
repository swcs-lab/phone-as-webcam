# wire-probe

Phase 0 throwaway capture/probe CLI for the clean-room phone-as-webcam host.
It connects to a real phone running the reference Android v2.9.7 webcam sender
(or any peer speaking the documented wire protocol), captures raw wire fixtures,
and prints typed frame summaries using the pure `phone-as-webcam-proto` crate.

- Zero external dependencies (only `phone-as-webcam-proto` via path dependency).
- Edition 2021, workspace lints, `#![forbid(unsafe_code)]`.
- Hand-rolled argument parser; std-only networking, files, threads and timing.

## Build

```powershell
cargo build -p wire-probe
cargo test -p wire-probe
cargo clippy -p wire-probe --all-targets
```

Run `wire-probe --help` (or `cargo run -p wire-probe -- --help`) for the full
option reference. Exit status: `0` success, `1` probe/IO/protocol/handshake
failure, `2` invalid command-line usage.

## Commands

### `block` — raw 0x118 device block (TCP 4697)

```powershell
wire-probe block --host <ip> [--port 4697] [--out <dir>] [--timeout-ms 2000]
```

Connects to the phone info server, reads exactly one 0x118-byte (280-byte)
device block within the overall `--timeout-ms` deadline (the budget covers TCP
connect via `connect_timeout` plus the block read), validates/decodes it
with `DeviceBlock::from_block` / `FrameHeader`, and prints header type/len, UID
hex (uppercase, DNS-SD form), category, constant and name. With `--out`, the
exact block bytes are saved as `device_block_4697.bin`. Truncated, timed-out or
invalid blocks exit nonzero with a clear error.

### `session` — framed stream capture (TCP 4699)

```powershell
wire-probe session --host <ip> [--port 4699] [--out <dir>] [--seconds 5]
                   [--codec 1|2] [--width W --height H --fps F]
                   [--audio 1|0] [--passcode <string>]
                   [--no-ack | --ack-receive] [--ack-delay-ms N]
                   [--max-bytes N]
```

Capture stops at the first of: `--seconds` elapsed from connect, peer close or
reset, `--max-bytes` raw RX bytes received (default 50 MiB), or the handshake
idle-abort grace after an impossible handshake (missing passcode or empty
format list). Writes use a 2 s write timeout. Reads use bounded 64 KiB chunks
fed to `phone_as_webcam_proto::FrameBuffer`, which rejects invalid lengths before
allocating (max frame 0x4c4b40 = 5,000,000 bytes); capture files are written
incrementally, so memory stays bounded. A partial trailing frame at stop is
reported and ignored. Malformed framing exits nonzero; typed decode failures
for known frame types are logged in the summary and also make the session exit
nonzero after the raw bytes are captured. A 0x0a that cannot be decoded aborts
negotiation (no 0x11/0x0b) and exits nonzero.

Every received frame is decoded and summarized with `phone-as-webcam-proto` typed codecs:
`0x01` device, `0x07` audio (reserved, Opus length and TOC/mode/bandwidth/
duration), `0x08` video (pts, access-unit length, Annex B vs length-prefixed
framing, listed NAL types, keyframe/SPS/PPS flags, first-byte prefix), `0x0a`
format list (flags, audio/HEVC bits, unknown bits, entries), `0x10` button,
`0x13`–`0x16` telemetry, `0x17` challenge, `0x18` camera list (names and
current index/name), `0x19` focus distance, plus host-side/legacy types and
unknown types (payload length + hex prefix).

#### Handshake behavior

Handshake frames are sent **only after** a `0x0a` format list arrives, and
only once:

1. `0x11` `HostConstants {12, 17}` is always sent before `0x0b`.
2. `0x0b` `FormatSelect {audio_enable, codec, width, height, fps}` is sent
   once (codec is always 1 or 2; fps must be finite and > 0).
3. `0x0c` (diagnostic) and `0x1a` (status indicator) are never sent.
4. A later `0x0a` is logged but does not trigger another `0x0b`.

Format choice: `--width/--height/--fps` (all three together) override the
advertised list. Otherwise auto-pick prefers `1280x720@30` (fps tolerance
0.005), then `640x480@30`, then the first usable entry (nonzero size, finite
fps > 0). If the `0x0a` list has zero entries or either a `0x0a` or `0x17`
frame cannot be decoded, the probe prints an error, sends no `0x11`/`0x0b`,
keeps capturing the initial frames, and exits nonzero.

Passcode: when a `0x17` challenge arrives and `--passcode` hashes to a nonzero
value (`passcode_hash("") == 0`), the probe replies with `0x17
{0, challenge ^ hash}` using `Challenge::reply_for_hash`. If no usable
passcode was given, it prints the challenge, sends no `0x17` reply, no `0x11`
and no `0x0b`, still captures the initial `0x17`/`0x01`/`0x0a`/`0x18` frames,
and exits nonzero telling you to pass `--passcode <string>`. The TX log line
for the reply omits the reply value so the log does not hand out
`challenge ^ reply = hash`. Once a handshake abort is latched (for example a
malformed `0x0a`/`0x17` or an empty format list), later `0x17` challenges are
logged but not answered, so the reusable hash is not exposed on the wire.

#### `0x09` timing ack policy

Default (`--ack-receive`): the probe sends `0x09` immediately on each `0x08`
video frame (after optional `--ack-delay-ms N`, 0..=60000, default 0). The ack
is 16 bytes: `echo_ts` = that frame's `pts_seconds`; `interval` = seconds since
the previous `0x09` was sent, measured at ack time (`0.0` on the first ack);
`render_duration` = 0.0 (the probe does not decode/render). The optional ack
delay is capped to the remaining `--seconds` budget and no ack is sent once
the deadline has passed, so a large delay cannot overshoot the capture window.
`--no-ack` disables all `0x09` frames; it cannot be combined with
`--ack-receive` or a nonzero `--ack-delay-ms`. Malformed `0x08` payloads are
never acked. Ack counters only count frames actually written to the socket.

#### `--out <dir>` layout

- `stream_raw.bin` — exact raw bytes received from the phone (RX only), all
  chunks/frames concatenated, including any partial trailing bytes.
- `NNN_type=0xTT_len=LEN.bin` — one file per complete RX frame, containing the
  full wire bytes including the 4-byte header. `NNN` is the zero-based frame
  index (at least 3 digits), `TT` is lowercase hex message type, `LEN` is the
  total frame length. Names are built only from index/type/length (no payload
  text, no path characters).
- `summary.txt` — human-readable per-frame log (same lines printed to stdout)
  plus TX lines, warnings, notes and a final summary with stop reason, frame
  counts/bytes per type, total raw bytes, handshake state, selected format,
  challenge state, ack statistics, and decode/malformed counters.

Without `--out`, nothing is written to disk; log lines still go to stdout.
Reusing a non-empty `--out` directory prints a warning: `stream_raw.bin` and
`summary.txt` are overwritten, but old per-frame files are not deleted (use a
fresh directory per capture). Per-frame files are streamed header-then-payload
without building an extra encoded copy in memory.

## Examples

```powershell
wire-probe block --host 192.168.1.50 --out tools/fixtures/raw/phone1
wire-probe session --host 192.168.1.50 --seconds 10 --out tools/fixtures/raw/phone1
wire-probe session --host 192.168.1.50 --passcode 123456 --width 1280 --height 720 --fps 30
wire-probe session --host 192.168.1.50 --codec 2 --audio 0 --no-ack --seconds 5
wire-probe session --host 192.168.1.50 --ack-delay-ms 50 --seconds 10
```

## Fixture hygiene

Raw captures are personal data:

- `0x01` device blocks contain the real UID and device name.
- `0x18` camera lists contain real camera names.
- `0x07` frames contain real microphone audio; `0x08` frames contain real video.
- `summary.txt` prints device/camera names, the `0x17` challenge and decoded
  telemetry. (The passcode itself and the raw `0x17` reply value are not logged.)

Before capturing: set a dummy device name and dummy passcode in the phone app,
point the camera at a test card/synthetic scene, and use silence or a
synthetic tone. Keep raw captures out of git — `tools/fixtures/raw/` and
`tools/fixtures/personal/` are gitignored (and `*.bin` is ignored globally,
which covers `stream_raw.bin` and the per-frame `.bin` files). `summary.txt`
is **not** covered by the global ignore: it is only ignored when written under
`tools/fixtures/raw/` or `tools/fixtures/personal/`, so do not place captures
containing `summary.txt` elsewhere in the repository. Commit only sanitized
fixtures under `tests/fixtures/`, preserving fixed slot sizes, exact frame
totals and header lengths, and document provenance.
