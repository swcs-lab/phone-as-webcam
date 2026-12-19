# Wire fixtures

Raw phone captures belong under `tools/fixtures/raw/` and are gitignored.

Hygiene rules before capturing:

- Set a dummy device name and dummy passcode in the phone app.
- Point the camera at a test card/synthetic scene and use silence or a synthetic tone.
- Raw `0x01` blocks contain the real UID/device name; `0x07`/`0x08` contain real microphone audio and video.
- Never commit raw personal captures. Commit only sanitized fixtures under `tests/fixtures/`, preserving fixed slot sizes, exact frame totals, and header lengths.

Suggested sanitized fixture set:

- `connect_no_passcode`: stream bytes from TCP 4699 accept through `0x01`, `0x0a`, `0x18`.
- `passcode_challenge`: `0x17` frame plus a synthetic valid/invalid reply pair.
- `video_h264_keyframes`: one IDR access unit (including any standalone config buffer or prepended SPS/PPS) and one P-frame.
- `audio_opus`: one `0x07` frame.
- `controls`: one each of `0x10`, `0x13`, `0x14`, `0x15`, `0x16`, `0x18`, `0x19`.
- `udp_4698_block` / `tcp_4697_block`: exact 0x118 device blocks with dummy identity.
