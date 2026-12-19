# AGENTS.md

The full onboarding guide for contributors and coding agents is **[`.agents/AGENTS.md`](.agents/AGENTS.md)**. Read it before changing code — it maps the architecture, protocol, commands, invariants, current limitations and common traps so you don't start from zero.

The `.agents/` directory holds the detailed agent kit: [`rules/`](.agents/rules/) (clean-room, wire compatibility, memory safety, privacy, brand, auto-commit), [`workflows/`](.agents/workflows/) (verify, finish-session, protocol, Android, desktop and virtual-camera changes), [`skills/`](.agents/skills/) (task-oriented `SKILL.md` files per area) and [`scripts/`](.agents/scripts/) (`verify.ps1` / `verify.sh`). Security policy and private vulnerability reporting live in [`SECURITY.md`](SECURITY.md).

Quick rules (the full guide has the details):

- **Clean-room only.** Derive code and assets from `docs/` specs and public APIs, never from decompiled binaries, vendor captures or reference-app assets.
- **Keep the wire compatible.** Protocol changes need both specs updated, tests in `phone-as-webcam-proto`, and a compatibility note.
- **`proto` is pure and zero-I/O; queues are bounded; RX never blocks.** No panics on untrusted input.
- **`unsafe` stays fenced.** Core crates are `#![forbid(unsafe_code)]`; only scoped, audited helpers in `sinks`/`winmedia` may use it.
- **No secrets or personal captures** (passcodes, UIDs, LAN IPs, raw video/audio, `.pcap`/`.bin`). `tools/fixtures/raw/` and `tools/fixtures/personal/` are ignored.
- **Verify and report honestly:** `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, formatting on touched code, plus real-device/Gradle/VCam checks when relevant. No CI currently exists.
- **Brand uses `brand/` and `brand/guidelines.md`.** Never use vendor marks as branding.
- **Release work starts on `main`.** Commit and push anything intended for a release on `main` first. If you are currently on another branch (feature, `release`, or `stable`), check out `main` before committing or pushing; promote releases only through pull requests (`main → release`, then `release → stable`), never by pushing release changes directly to `release`/`stable`.
- **Auto-commit at the end of every agent chat.** When a session finishes, commit the session's work locally with Conventional Commits automatically — do not wait for a manual commit request, and do not push unless asked. Never commit secrets, personal captures or build artefacts. See [`.agents/rules/auto-commit.md`](.agents/rules/auto-commit.md) and [`.agents/workflows/finish-session.md`](.agents/workflows/finish-session.md).
- **Process:** `CONTRIBUTING.md`; proposed features: `docs/FEATURE_REQUESTS.md`; wire truth: `docs/ANDROID_PROTOCOL_SPEC.md` and `docs/DESKTOP_PROTOCOL_SPEC.md`.
