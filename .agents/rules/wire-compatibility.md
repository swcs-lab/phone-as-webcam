# Rule: keep the wire compatible

Framing, message IDs, offsets, button semantics, ports and discovery records are a contract with Android v2.9.7 and desktop peers. Byte-level truth lives in:

- [`docs/ANDROID_PROTOCOL_SPEC.md`](../../docs/ANDROID_PROTOCOL_SPEC.md)
- [`docs/DESKTOP_PROTOCOL_SPEC.md`](../../docs/DESKTOP_PROTOCOL_SPEC.md)

The crib sheet in [`AGENTS.md`](../AGENTS.md) §5 is a memory aid only; read the matching spec section before editing a codec.

## Non-negotiables

- Any wire change needs **both specs updated**, tests in `crates/phone-as-webcam-proto`, and a compatibility story for older/unexpected peer behavior.
- Prefer tolerant decoding (ignore unknown/trailing bytes where the reference does) over tightening the wire.
- Do not invent new message types or repurpose existing fields without the spec change above.
- Framing stays: 4-byte little-endian header `(type << 24) | total_len`, total includes the header, valid range `4..=0x4c4b40` (`5,000,000` bytes). No checksum, sequence, encryption or compression.
- Ports stay: TCP 4699 (phone is the server), device-info 4697, UDP discovery 4698. DNS-SD advertises `_iriunwebcam._tcp.` with the 32-hex UID as the instance name; DNS-SD-resolved ports must not be overwritten by later UDP datagrams that hardcode 4699.
- `0x0b` format select must never send codec `0`; a mid-stream re-select resets the stream base.
- `0x11` informational `{12, 17}` goes before the first `0x0b`.
- Passcode gating: the host answers `0x17` within Android's 10 s inactivity window with `challenge ^ fnv1a64(passcode)`. The clean-room sender gates every state-changing message after auth, not only `0x0b` — do not replicate the reference app's auth weakness.
- Reference v2.9.7 with `0x0b` `audio_enable=0` does not stop an already-running audio stream; button 10 is the real toggle. The clean-room sender additionally stops audio on `audio_enable=0` (documented improvement).

## Checklist for a wire change

- [ ] Matching spec paragraphs referenced and updated if the semantics were unclear or incomplete.
- [ ] Compatibility notes: what an older/desktop peer or Android v2.9.7 does with the new/changed bytes.
- [ ] Round-trip and malformed-input tests in `phone-as-webcam-proto` (bounds, negatives, trailing bytes).
- [ ] Host/Android handling updated without overloading unrelated state (for example `last_button` in `UiSnapshot`).
- [ ] Real-device or `tools/wire-probe` evidence described honestly, including device and Android version.

See [`workflows/protocol-change.md`](../workflows/protocol-change.md) and [`skills/wire-codec/SKILL.md`](../skills/wire-codec/SKILL.md).
