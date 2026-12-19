# Contributing to phone-as-webcam

Thanks for taking the time to help. This project is a clean-room, local-first webcam stack: a Windows host and virtual camera, plus an Android sender. It works because every contribution respects a few hard rules — clean-room provenance, wire compatibility, and honest testing.

This guide covers the practical side: setting up, making a change, verifying it, and getting it reviewed. If something here does not match what you see in the repo, open an issue or a small PR to fix the guide.

**First time in this repository?** Read [`.agents/AGENTS.md`](.agents/AGENTS.md) first. It is the onboarding map — architecture, protocol crib sheet, command cheat sheet, current limitations and common traps — so you can start from where the project already is instead of from zero. Detailed rules, workflows, skills and verification scripts live under [`.agents/`](.agents/README.md).

## Ground rules

1. **Clean-room only.** Implementation code and assets in this repository are derived from the behavioral specifications in [`docs/`](docs/) and publicly documented platform APIs — never from decompiled binaries, leaked sources or the original app's assets. Do not paste decompiled code, packet captures of a vendor app, extracted resources or disassembly into issues, PRs, tests or fixtures.
2. **Keep the wire protocol compatible.** The sender and host target the Android v2.9.7 / desktop wire behavior described in [`docs/ANDROID_PROTOCOL_SPEC.md`](docs/ANDROID_PROTOCOL_SPEC.md) and [`docs/DESKTOP_PROTOCOL_SPEC.md`](docs/DESKTOP_PROTOCOL_SPEC.md). Compatibility workarounds need a spec reference and a test. Do not invent new message types or repurpose existing fields without updating both specs and explaining the compatibility story.
3. **No vendor names or marks as branding.** Third-party names and identifiers appear only where needed for factual interoperability (for example a DNS-SD service name). Brand assets live in [`brand/`](brand/) and follow [`brand/guidelines.md`](brand/guidelines.md).
4. **Local and private by default.** No accounts, telemetry, cloud relay or silent network calls in product code. Do not add a dependency or service that phones home.
5. **No secrets, no personal captures.** Never commit passcodes, device UIDs, IP addresses from your LAN, raw camera/audio dumps, `.pcap`, `.bin` captures or `tools/fixtures/raw/` / `tools/fixtures/personal/` (both are gitignored). Redact them in issues and PR descriptions.
6. **Be direct and generous in review.** Critique the change, not the person. "This test would fail when X happens" beats "this is bad".

## Set up

You do not need every toolchain to work on every part of the repo. Pick the area you are changing.

### Rust host / crates / CLI

Prerequisites:

- Rust **1.90 or newer** (edition 2021, workspace lints in `Cargo.toml`)
- CMake (the vendored libopus build needs `CMAKE_POLICY_VERSION_MINIMUM=3.5`, already set in `.cargo/config.toml`)
- NASM on `PATH` for OpenH264 SIMD speedups (optional; the build works without it, slower)
- Windows 10/11 for the GUI, Media Foundation decoder and virtual-camera sinks

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p phone-as-webcam-host -- --help
cargo run -p phone-as-webcam-ui
```

Crate map and usage examples are in [`README.md`](README.md). The short version:

- `phone-as-webcam-proto` — pure, zero-I/O wire codecs, framing, FNV-1a and state machine. Keep it zero-dependency and I/O-free.
- `phone-as-webcam-media` — OpenH264 H.264 software fallback, Opus decode, PCM ring/resampler/drift control.
- `phone-as-webcam-winmedia` — Windows Media Foundation hardware decode backend.
- `phone-as-webcam-sinks` — audio output (`cpal`), NV12 shared-memory publisher and cross-session mirror.
- `phone-as-webcam-transport` — discovery and framed TCP transport.
- `phone-as-webcam-host` — session host, CLI, queues, stats and the embeddable UI bridge.
- `phone-as-webcam-ui` — nsh desktop GUI.
- `tools/wire-probe` — capture/probe CLI for protocol work.

### Android sender

Prerequisites: Android SDK (platform 35, build-tools 35/36), NDK `27.0.12077973`, CMake `3.22.1`, JDK 17 and Gradle 8.14.9. There is no checked-in Gradle wrapper; use your own Gradle 8.14.9 install or the cached distribution path documented in [`android/README.md`](android/README.md). Full details, including the Redmi Note 9 Pro / MIUI install note, are in that README.

```powershell
# Use any local Gradle 8.14.9 install (the android/README.md lists the cached path on the dev machine).
$gradle = "gradle"
$env:JAVA_HOME = "C:\Program Files\Microsoft\jdk-17.0.15.6-hotspot"
& $gradle -p android :app:assembleDebug
```

The APK lands at `android/app/build/outputs/apk/debug/app-debug.apk`. Keep the protocol/session code in `android/app/src/main/java/dev/phoneaswebcam/sender/` aligned with the Android wire spec; native audio lives behind the small JNI boundary in `android/app/src/main/cpp/`.

### Windows virtual cameras

These are C++ / COM components with their own build and one-time registration steps:

- **Media Foundation virtual camera** (`sinks/win-vcam-mf`, Windows 11 build 22000+): `build.ps1` then `register.ps1` (prompts for UAC once), then run `mf-vcam-selftest.exe`. See [`sinks/win-vcam-mf/README.md`](sinks/win-vcam-mf/README.md).
- **Legacy DirectShow filter** (`sinks/win-vcam`, Windows 10/11, per-user HKCU, no admin): `build.ps1` then `register.ps1`. See [`sinks/win-vcam/README.md`](sinks/win-vcam/README.md).

You need VS 2022 Build Tools, the Windows SDK and CMake. On Windows 11 22H2+ the MF camera also appears to DirectShow apps, so register only one of the two during normal testing unless you are specifically testing coexistence.

## Making a change

1. **Open an issue first for anything non-trivial.** Describe the problem, the environment and what "done" looks like. For new features, check [`docs/FEATURE_REQUESTS.md`](docs/FEATURE_REQUESTS.md) and follow its FR format (summary, current behavior, goals/non-goals, requirements, acceptance criteria, technical notes, risks).
2. **Branch from `main`.** Use a short topic branch, e.g. `feat/android-orientation-sensor`, `fix/host-audio-drift`, `docs/contributing`.
3. **Release changes start from `main`.** Anything intended for a release (workflow, packaging, versioning, release docs) must be committed and pushed on `main` first, even when your workspace is currently on another branch — check out `main` before committing or pushing. Promote to `release`/`stable` only through pull requests (`main → release`, `release → stable`); never push release changes directly to `release` or `stable`.
4. **Keep the change focused.** One concern per PR. Do not mix refactors with behavior changes, and do not reformat untouched files. If you must touch shared code, say why in the PR.
5. **Update docs with the code.** Behavior, CLI flags, GUI controls, wire details and known limitations belong in the README(s), the relevant spec or implementation plan. A PR that changes user-visible behavior without updating the matching doc will be sent back for that update.
6. **Follow the existing style.** Match the surrounding naming, structure and comment density. Keep files cohesive and functions short. Prefer existing workspace helpers over new dependencies; if you add a dependency, explain what it replaces and check its licence is compatible with `MIT OR Apache-2.0`.

### Rust rules

- `cargo fmt --all` on touched code; `cargo clippy --workspace --all-targets -- -D warnings` must be clean.
- **Unsafe policy:** the core crates (`proto`, `media`, `transport`, `host`, `ui`, `wire-probe`) are `#![forbid(unsafe_code)]`. `sinks` and `winmedia` keep `#![deny(unsafe_code)]` at crate level and allow `unsafe` only in small, documented, audited helpers (shared-memory mapping, COM/D3D11). Do not remove or widen those boundaries without a strong reason and reviewer sign-off.
- Workspace Clippy has `pedantic` enabled at warn level; `-D warnings` makes it blocking. `#[allow(clippy::...)]` needs a nearby justification.
- Errors are explicit: no silent `unwrap()`/`expect()` on I/O or untrusted wire data; validate lengths and ranges at boundaries. Protocol decoders must never panic on hostile input.
- Keep the proto crate deterministic and allocation-light; add round-trip and malformed-input tests for every codec change.
- No new global state or background threads unless the lifecycle (shutdown, error path) is handled and tested.

### Wire-protocol changes

Any change touching `0x07`–`0x19` behavior, button semantics, discovery or timing feedback needs:

- a reference to the matching paragraph in `docs/ANDROID_PROTOCOL_SPEC.md` / `docs/DESKTOP_PROTOCOL_SPEC.md` (and an update to the spec if it is wrong or incomplete);
- compatibility notes for the Android v2.9.7 / desktop behavior — including what happens when the peer is older or sends unexpected values;
- unit/integration tests in `crates/phone-as-webcam-proto` (and golden fixtures under `tools/fixtures/` only if they contain no captured vendor data or personal information);
- if hardware behavior is involved, a note describing which device, Android version and command produced the observation. Do not claim a hardware result you did not observe.

### Android rules

- Kotlin + the existing JNI boundary; do not add new native libraries without a licence and size review.
- Respect runtime permissions: camera, microphone and notifications are requested in the UI; the foreground service types are `camera|microphone`. Streaming must degrade honestly when a permission is missing (for example, advertise video-only when audio cannot be captured).
- Keep the protocol/session/telemetry behavior aligned with the Android spec. Endpoint/port changes or new discovery records are wire changes — see above.
- UI text stays lowercase-brand-consistent where it already is (`phone-as-webcam`); do not add vendor/competitor names or logos.
- Manual device checks matter here: emulators cannot validate Camera2/MediaCodec/EGL behavior. Include the device model, Android build, codec, resolution and host command in your PR notes.

### Brand and docs

- Use the existing assets and wording in [`brand/`](brand/); read [`brand/guidelines.md`](brand/guidelines.md) before creating a new logo, icon, banner or deck. Do not recolour the paw separately, stretch lockups or replace the owner-supplied paw with stock clip-art.
- Documentation is Markdown under `docs/` (and per-component READMEs for sinks/Android). Keep links relative and check that referenced files exist.
- Do not add generated artefacts to git unless they are deliverables (for example the brand kit files) — build outputs belong in ignored folders.
- Fonts in `brand/fonts/` are SIL OFL 1.1; keep their licence texts alongside. Third-party components (libopus/OpenH264 etc.) keep their own licences.

## Verify

Run the strongest checks that apply to your change, and say exactly what you ran in the PR. There is no CI pipeline at the moment; review relies on the author's evidence plus a reviewer's own checks.

| Area | Command / check |
|---|---|
| Rust formatting | `cargo fmt --all -- --check` (or at least format touched files) |
| Rust tests | `cargo test --workspace` |
| Rust lints | `cargo clippy --workspace --all-targets -- -D warnings` |
| CLI sanity | `cargo run -p phone-as-webcam-host -- --help` and the subcommand you changed |
| GUI | `cargo run -p phone-as-webcam-ui`, exercise the changed panel on a real session if possible |
| Android build | `:app:assembleDebug` via the Gradle command in `android/README.md` |
| Android on-device | Install on a real phone (ADB forward or Wi-Fi), run H.264 and HEVC if available, check video upright/mirrored correctly, audio Opus packets, controls echo and reconnect |
| Virtual cameras | `mf-vcam-selftest.exe` / target app check (Windows Camera, Chromium, OBS or similar), plus the legacy filter if touched |
| Brand assets | `python <logo-design skill>/scripts/svg_audit.py brand/logo/*.svg` or at least inspect the changed SVG/PNG at small and large sizes; keep the brand kit regenerable from `brand/work/` |

Guidelines for tests:

- Add or update tests when you change behavior. Pure logic (protocol parsing, matrix/rotation math, resampling, model formatting) belongs in unit tests; hardware-dependent behavior needs a clear manual test recipe.
- Never weaken, ignore or delete a test to make a build pass without explaining why in the PR.
- If you could only test on one OS/device, say so. Reviewers would rather see "verified on Windows 11 + Redmi Note 9 Pro; not tested on Wi-Fi discovery" than a generic "tested".
- Do not attach raw dumps, captures or logs that contain passcodes, UIDs, IPs or video/audio of people. Redact first.

## Commits and pull requests

**Agent sessions auto-commit.** Coding-agent sessions commit their completed work automatically at the end of every chat — local commits only, no push unless the user asks. The rule, guardrails and procedure are in [`.agents/rules/auto-commit.md`](.agents/rules/auto-commit.md) and [`.agents/workflows/finish-session.md`](.agents/workflows/finish-session.md).

**Release pipeline.** Pushes to `main` only advance the release-candidate counter (no binaries). Merged pull requests targeting `release` from `main` build releases (minor bump), and merged pull requests targeting `stable` from `release` build stable releases (major bump); open or unmerged pull requests do not run the pipeline. The `x.xx.xxx` version scheme, cache usage, commit-based notes and attached desktop/Android artifacts are documented in [`.github/README.md`](.github/README.md) and implemented in [`.github/workflows/release.yml`](.github/workflows/release.yml).

Use [Conventional Commits](https://www.conventionalcommits.org/) with a scope where it helps:

```
feat(android): detect orientation from gravity sensor
fix(host): keep last battery percentage across button events
docs(brand): add icon usage examples
test(proto): cover malformed 0x10 payloads
refactor(ui): split status card helpers
chore: bump nsh to 0.10.1
```

- One logical change per commit; explain **why** in the body when it is not obvious from the diff.
- Reference issues or FR IDs (`Refs: FR-003`, `Closes #123`).
- Keep PRs small enough to review in one sitting. Draft PRs are welcome for early feedback; mark them ready only when the checks above pass.
- A useful PR description answers: **what changed**, **why**, **how it was tested** (commands, device, results), **what is not covered / known risks**, and **docs updated**.
- UI or brand changes: include a before/after screenshot or a short clip when practical.
- Do not force-push a branch while a review is in progress unless asked; add follow-up commits and let the maintainer decide whether to squash.
- Maintainers may ask for changes, squash commits or edit the PR branch to land it. Unmerged proposals remain the author's work; accepted contributions are licensed as described below.

## Reporting bugs and requesting features

Open a GitHub issue at <https://github.com/swcs-lab/phone-as-webcam/issues> and include:

- **What happened** vs **what you expected**, with exact steps to reproduce.
- **Environment:** Windows version/build, Android version and phone model, host/sender version or commit, connection path (ADB USB forwarding, Wi-Fi direct `--connect`, or discovered), codec/resolution/fps, audio device (`none`, speakers, virtual cable).
- **Evidence:** the host command or GUI steps, relevant output lines, and whether the issue reproduces with `--audio-output none --video-sink none` (count-only) or the synthetic `cross_shm_writer` example. Redact passcodes, UIDs, IPs and personal video/audio.
- **Scope check:** does the issue affect the clean-room sender, reference-sender compatibility, the host decoder, the GUI, or a virtual camera? If you can tell, say which.

For a new feature, use the structure in [`docs/FEATURE_REQUESTS.md`](docs/FEATURE_REQUESTS.md): current behavior, problem, goals and non-goals, numbered requirements, acceptance criteria, technical notes and open questions. Small docs fixes can go straight to a PR.

### Security issues

Do not open a public issue for a vulnerability (for example a passcode bypass, memory-safety bug in unsafe helpers, or a way to make the host/sender crash or execute code from network input). Report it privately to the maintainers via a GitHub security advisory on the repository, or contact a maintainer directly, with reproduction details and affected versions. Allow time for a fix before public disclosure. The full policy, threat model, scope and safe-harbor terms are in [`SECURITY.md`](SECURITY.md).

### Feature requests already on file

[`docs/FEATURE_REQUESTS.md`](docs/FEATURE_REQUESTS.md) tracks proposed work: battery percentage readout, microphone routing/system-input support, and landscape/portrait detection. If you want to implement one, comment on the matching issue/FR or open a draft PR that references its ID so effort is not duplicated.

## Licence and provenance

- The workspace is licensed under **MIT OR Apache-2.0**, as declared in `Cargo.toml`. By submitting a contribution you agree it is provided under those terms unless you clearly state otherwise.
- Third-party components keep their own licences: vendored libopus (BSD, see `android/app/src/main/cpp/third_party/opus/COPYING`), OpenH264 and other crate dependencies as declared in `Cargo.lock`, and the fonts in `brand/fonts/` (SIL OFL 1.1, licence texts included).
- The Outpaw paw shape was vectorised from a reference supplied by the project owner; brand assets are original work for this project except for the OFL fonts. Do not add third-party clip-art, icons or logo components without clear compatible licensing.
- By contributing you confirm you have the right to submit the work and that it was not copied from the original application, its binaries or other proprietary material.

## Where to ask

- Questions about the wire format or host behavior: open a discussion/issue linking the relevant doc section and what you observed.
- Questions about the Android build, MIUI install quirks or the virtual-camera registration: include the output of the failing command and the relevant README section.
- Unsure whether an idea fits? Open a short issue before writing a large patch — it is cheaper for everyone than reworking a surprise.
