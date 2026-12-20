# Security Policy

phone-as-webcam is a clean-room, local-first webcam stack: an Android sender, a Windows desktop host and virtual cameras, connected over your local network or USB ADB forwarding. There is no account, cloud service or telemetry in product code. Security therefore focuses on the local trust boundary: wire parsing, the passcode gate, discovery/transport, shared memory, Android permissions and the Windows virtual-camera components.

## Supported versions

This project is pre-1.0 (`Cargo.toml` version `0.1.0`) and has no CI pipeline or formal release process yet. Security fixes target the `main` branch and the latest available commit/build; there are no LTS branches or backports. If you are reporting an issue, please confirm it against the latest `main` if you can.

## Reporting a vulnerability

**Do not open a public issue for a vulnerability.**

- Preferred: open a private **GitHub security advisory** on the repository: <https://github.com/swcs-lab/phone-as-webcam/security/advisories/new>.
- Alternative: contact a maintainer directly through their GitHub profile and ask for a private reporting channel.

Please include:

- affected component (for example `phone-as-webcam-proto`, `host`, `media`, `sinks`, `winmedia`, `ui`, the Android app, `sinks/win-vcam*`), commit or version;
- environment: Windows version/build, Android version and device model, connection path (ADB USB forwarding, Wi-Fi direct, discovery);
- reproduction steps or a minimal proof-of-concept, the impact you observed and what you expected;
- any suggested fix or mitigation, if you have one.

Redact before sending: passcodes, real device UIDs/names, LAN IP addresses, raw video/audio of people, and `.pcap`/`.bin` captures. Use dummy values, test-card video and silent audio. Never attach personal captures — `tools/fixtures/raw/` and `tools/fixtures/personal/` are gitignored for this reason.

### What to expect

This is a volunteer-maintained project with no CI pipeline, on-call rotation or formal SLA; responses are best-effort. We will try to acknowledge your report, confirm and scope the issue, coordinate a fix and credit you unless you prefer otherwise. Please allow time for a fix or mitigation before any public disclosure.

## Scope

### In scope

- Wire/framing parsing and memory safety in the host, `phone-as-webcam-proto` and the Android sender — including anything that crashes, panics, corrupts memory or executes code from network input.
- Bugs in the `unsafe` helpers in `phone-as-webcam-sinks` / `phone-as-webcam-winmedia` or the C++ virtual cameras (`sinks/win-vcam`, `sinks/win-vcam-mf`).
- Passcode gate (`0x17`) bypasses: state-changing messages accepted before auth, or bypasses of the clean-room sender's auth gating.
- Break-outs of the local-first promise: telemetry, unexpected network calls, cloud dependency or hidden "phone home" behavior in product code.
- Shared-memory / cross-session IPC isolation on Windows (named NV12 mapping, `C:\ProgramData\phone-as-webcam\shm` mirror), including unauthorized writes/reads by another local user.
- Android permission handling and data exposure by the sender app (camera/microphone/notifications, foreground service).
- Build/registration scripts writing outside their intended locations or weakening ACLs/permissions.

### Out of scope

- The reference vendor app, its binaries or its services.
- The documented passcode limitation itself: the challenge/reply exposes a reusable FNV-1a 64 hash, so the passcode gate is plaintext-compatible rather than encrypted. Prefer USB or a trusted LAN; a new way to bypass the gate beyond this documented tradeoff is still in scope.
- Issues that require a compromised local administrator/root account, physical access or a malicious local app with equal privileges.
- Functional gaps and known limitations with no security impact (for example no built-in virtual microphone, HEVC decoder MFT not installed, missing UAC approval, UDP multicast dropped by an AP, stale orientation while the screen is off). Use the issue tracker for those.
- Vulnerabilities in third-party dependencies with no exploit path in this project — report those upstream, but tell us if they affect the project.

## Threat model and known limitations

- **Passcode gate is plaintext-compatible.** The host answers `0x17` with `challenge ^ fnv1a64(passcode)` within Android's 10 s inactivity window. `challenge ^ reply` reveals the reusable hash to any observer, so prefer USB/trusted LAN and treat the passcode as access control for a cooperative local peer, not encryption. The clean-room sender gates every state-changing message after auth, not only `0x0b`; the host must reconnect and answer a fresh challenge after a timeout.
- **Plaintext wire.** TCP 4699 (phone is the server), device-info 4697 and UDP discovery 4698 are unencrypted with no authentication beyond the passcode gate. Do not use the stack across untrusted networks.
- **QR pairing is local and additive.** The host opens an ephemeral pairing TCP port on one LAN IPv4 address only while the QR modal is open. The QR carries a 128-bit one-time token that expires (default 120 s), is single-use, compared in constant time and never logged; it does not contain or bypass the `0x17` session passcode. Anyone who can read the screen/QR on the trusted LAN can race the pairing intentionally, like scanning it; use Cancel/Regenerate if the QR was exposed.
- **Discovery and transport are local.** DNS-SD advertises `_iriunwebcam._tcp.` (instance = 32-hex UID), UDP multicast goes to `239.255.188.58:4698` and `[ff02::2:d644]:4698`, and the host talks TCP 4699. ADB forwarding is local USB. UDP multicast is best-effort on some APs — a drop is an availability issue, not a vulnerability.
- **Untrusted input is treated as hostile.** `phone-as-webcam-proto` is pure and zero-I/O: checked arithmetic, explicit bounds, validation before slicing/indexing and no panics on malformed or hostile input. Length/count/string fields are bounded byte arrays (never rely on a NUL terminator).
- **Bounded queues, never-block RX.** The receive loop keeps draining so phone pacing/backpressure cannot stall audio/controls. The compressed video queue is byte-bounded (~7 MB); on true overflow it drops and waits for the next IDR (or forces a new `0x0b`), never blocks RX. Audio and decoded-frame queues are small and bounded.
- **Unsafe is fenced.** `proto`, `media`, `transport`, `host`, `ui` and `wire-probe` are `#![forbid(unsafe_code)]`. `sinks` and `winmedia` keep crate-level `#![deny(unsafe_code)]` with narrowly scoped, documented, audited `#[allow(unsafe_code)]` helpers (shared-memory mapping in `sinks/src/shm.rs`; COM/D3D11 Media Foundation in `winmedia/src/mf/`). The C++ virtual cameras in `sinks/win-vcam` and `sinks/win-vcam-mf` contain their own scoped COM/DirectShow/Media Foundation code.
- **Shared-memory contract.** Header magic `0x49524E46`, version 1, three NV12 slots, `state = (middle << 2) | reader_slot`, single-reader lock; shared by the Rust publisher/reader and both C++ virtual cameras. The host mirrors decoded frames into `C:\ProgramData\phone-as-webcam\shm` when the IPC directory exists; the MF camera's one-time elevated registration replaces directory DACLs with protected ACLs (see [`sinks/win-vcam-mf/README.md`](sinks/win-vcam-mf/README.md) §Security model). The legacy DirectShow filter is per-user HKCU and needs no admin.
- **Android permissions.** The sender requests camera, microphone and notifications at runtime and uses foreground service types `camera|microphone`. When a permission is missing it should degrade honestly (for example advertise video-only when audio cannot be captured).
- **Local-first.** No accounts, telemetry, cloud relay or silent network calls in product code; new dependencies need a reason and a licence compatible with `MIT OR Apache-2.0`. No secrets or personal captures are committed; raw/personal fixture directories are gitignored.

## Safe harbor

Good-faith security research that follows this policy will not be pursued or reported. To qualify:

- Test only devices, networks and accounts you own or have explicit permission to test.
- Do not access, record, store or publish other people's video or audio; use dummy passcodes, test-card video, silent audio and dummy UIDs.
- Do not attempt social engineering, physical attacks, supply-chain tampering or disruption of other users' devices/networks.
- Give us reasonable time to fix or mitigate the issue before public disclosure, and coordinate disclosure timing with the maintainers.
- Do not exfiltrate data beyond the minimum needed to demonstrate the issue; delete captured personal data promptly.

## Related documents

- [`CONTRIBUTING.md`](CONTRIBUTING.md) — reporting process, ground rules, licensing and provenance.
- [`.agents/rules/privacy-local-first.md`](.agents/rules/privacy-local-first.md) — secrets, local-first and permission rules.
- [`.agents/rules/memory-safety.md`](.agents/rules/memory-safety.md) — untrusted-input parsing, bounded queues and the unsafe fence.
- [`.agents/rules/clean-room.md`](.agents/rules/clean-room.md) — source provenance rules.
- [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md) §5.7 — protocol security notes.
- [`sinks/win-vcam-mf/README.md`](sinks/win-vcam-mf/README.md) — Media Foundation virtual camera security model.
