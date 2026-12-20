# Rule: privacy and local-first

## No secrets or personal captures

Never commit or attach:

- passcodes, real device UIDs or names, LAN IP addresses;
- raw camera/audio dumps, `.pcap` or `.bin` captures, or any capture of people;
- logs or fixtures that have not been redacted.

`tools/fixtures/raw/` and `tools/fixtures/personal/` are gitignored; never force-add personal captures. Use dummy names/passcodes and test-card video or silent audio when probing. Redact issues, PR descriptions and committed fixtures. Sanitized fixtures must be synthetic or generated from dummy inputs, and you must have the right to share them.

## Local-first by default

- No accounts, telemetry, cloud relay or silent "phone home" calls in product code.
- No new dependency without a reason and a licence compatible with `MIT OR Apache-2.0`; explain what it replaces and keep third-party licence texts alongside (vendored libopus, OpenH264 crates, SIL OFL fonts).
- Discovery and transport stay on the local network / USB: DNS-SD, UDP multicast 4698, device-info TCP 4697, session TCP 4699, ADB forwarding, and the ephemeral local QR pairing listener opened only while the pairing QR modal is shown.
- Never log QR pairing payloads or tokens; the QR contains a short-lived one-time pairing token (not the passcode) and must stay local.

## Passcode reality

- The passcode gate is plaintext-compatible, not encrypted: `challenge ^ reply` exposes the reusable FNV-1a 64 hash to any observer. Prefer USB or a trusted LAN, and do not redesign the wire format unofficially.
- The clean-room Android sender must gate every state-changing message after successful auth, not only `0x0b`.
- Do not claim the microphone is private or encrypted; audio plays through `cpal` to an output device (a virtual audio cable is needed for meeting apps until FR-002).

## Android permissions

Respect runtime permissions (`camera`, `microphone`, notifications); the foreground service types are `camera|microphone`. Degrade honestly when a permission is missing (for example advertise video-only when audio cannot be captured) and do not add vendor/competitor names or logos.

## Reporting vulnerabilities

Security reports are private: use a GitHub security advisory or contact the maintainers directly; do not open a public issue. See [`SECURITY.md`](../../SECURITY.md) for scope, threat model, safe harbor and what to include.
