# AGENTS.md

The full onboarding guide for contributors and coding agents is **[`.agents/AGENTS.md`](.agents/AGENTS.md)**. Read it before changing code — it maps the architecture, protocol, commands, invariants, current limitations and common traps so you don't start from zero.

The `.agents/` directory holds the detailed agent kit: [`rules/`](.agents/rules/) (clean-room, wire compatibility, memory safety, lints, privacy, brand, commit messages, releases), [`workflows/`](.agents/workflows/) (protocol, Android, desktop and virtual-camera changes) and [`skills/`](.agents/skills/) (task-oriented `SKILL.md` files per area). Security policy and private vulnerability reporting live in [`SECURITY.md`](SECURITY.md).

Quick rules (the full guide has the details):

- **Clean-room only.** Derive code and assets from `docs/` specs and public APIs, never from decompiled binaries, vendor captures or reference-app assets.
- **Keep the wire compatible.** Protocol changes need both specs updated, tests in `phone-as-webcam-proto`, and a compatibility note.
- **`proto` is pure and zero-I/O; queues are bounded; RX never blocks.** No panics on untrusted input.
- **`unsafe` stays fenced.** Core crates are `#![forbid(unsafe_code)]`; only scoped, audited helpers in `sinks`/`winmedia` may use it.
- **No secrets or personal captures** (passcodes, UIDs, LAN IPs, raw video/audio, `.pcap`/`.bin`). `tools/fixtures/raw/` and `tools/fixtures/personal/` are ignored.
- **Verify and report honestly:** always run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`, plus real-device/Gradle/VCam checks when relevant.
- **Fix lint root causes, don't bypass the compiler.** Never silence warnings/denies with `#[allow(...)]` or relaxed `[workspace.lints]` unless it is a genuinely unavoidable or known trade-off with a concise comment explaining why. See [`.agents/rules/lints.md`](.agents/rules/lints.md).
- **Brand uses `brand/` and `brand/guidelines.md`.** Never use vendor marks as branding.
- **Releases are cut from `main` via SemVer tags.** Do not use `release` or `stable` branches. Bump package versions on `main` first (`chore(release): bump version to X.Y.Z`), ensure checks pass, then manually push an annotated `vX.Y.Z` (or `vX.Y.Z-<pre>`) tag to trigger `.github/workflows/release.yml`. See [`.agents/rules/release.md`](.agents/rules/release.md).
- **Process:** `CONTRIBUTING.md`; proposed features: `docs/FEATURE_REQUESTS.md`; wire truth: `docs/ANDROID_PROTOCOL_SPEC.md` and `docs/DESKTOP_PROTOCOL_SPEC.md`.
