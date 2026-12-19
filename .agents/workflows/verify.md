# Workflow: verify a change

There is no CI pipeline, so the author's checks plus a reviewer's checks are the gate. Run the strongest checks that apply to your change and say exactly what you ran in the PR — never claim a hardware test you did not perform.

## Flow

```mermaid
flowchart TD
    A["Make the change"] --> B{"Rust workspace touched?"}
    B -->|yes| C["cargo fmt --all -- --check"]
    B -->|no| F{"Android sender touched?"}
    C --> D["cargo test --workspace"]
    D --> E["cargo clippy --workspace --all-targets -- -D warnings"]
    E --> F
    F -->|yes| G["Gradle :app:assembleDebug plus real-device run"]
    F -->|no| H{"Virtual camera or sink touched?"}
    G --> H
    H -->|yes| I["build + register + mf-vcam-selftest.exe or target-app check"]
    H -->|no| J
    I --> J["Report exact commands, OS/device and known gaps"]
    J --> K["Definition of done checklist"]
    K --> L["Auto-commit session work (finish-session workflow)"]
```

After verification, finish the session with an automatic local commit — see [`finish-session.md`](finish-session.md) and [`rules/auto-commit.md`](../rules/auto-commit.md).

## Quick path (Rust workspace)

From the repo root (PowerShell or bash):

```powershell
cargo fmt --all -- --check        # or format only files you touched
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p phone-as-webcam-host -- --help
```

Or run the three Rust checks with the helper script, which stops on the first failure:

```powershell
pwsh .agents\scripts\verify.ps1
```

```bash
bash .agents/scripts/verify.sh
```

Both support skipping a step (`-SkipFormat`, `-SkipTests`, `-SkipClippy` in PowerShell; `--skip-format`, `--skip-tests`, `--skip-clippy` in bash). See [`scripts/README.md`](../scripts/README.md).

## Checks by area

| Area | Command / check |
|---|---|
| Rust formatting | `cargo fmt --all -- --check` (or at least format touched files) |
| Rust tests | `cargo test --workspace` |
| Rust lints | `cargo clippy --workspace --all-targets -- -D warnings` |
| CLI sanity | `cargo run -p phone-as-webcam-host -- --help` and the subcommand you changed |
| GUI | `cargo run -p phone-as-webcam-ui`, exercise the changed panel on a real session if possible |
| Android build | `:app:assembleDebug` via the Gradle 8.14.9 command in [`android/README.md`](../../android/README.md) |
| Android on-device | Install on a real phone (ADB forward or Wi-Fi); run H.264 and HEVC if available; check video upright/mirrored, Opus audio packets, controls echo and reconnect |
| Virtual cameras | `mf-vcam-selftest.exe` / target-app check (Windows Camera, Chromium, OBS or similar), plus the legacy filter if touched |
| Brand assets | `python <logo-design skill>/scripts/svg_audit.py brand/logo/*.svg` or at least inspect changed SVG/PNG at small and large sizes; keep the kit regenerable from `brand/work/` |

Prerequisites: Rust ≥ 1.90, CMake (vendored libopus sets `CMAKE_POLICY_VERSION_MINIMUM=3.5` in `.cargo/config.toml`), NASM on `PATH` for OpenH264 SIMD (optional). Android: SDK platform 35, build-tools 35/36, NDK `27.0.12077973`, CMake `3.22.1`, JDK 17, Gradle 8.14.9 (no checked-in wrapper). Virtual cameras: VS 2022 Build Tools, Windows SDK, CMake.

## Test guidelines

- Add or update tests when you change behavior. Pure logic (protocol parsing, rotation math, resampling, model formatting) belongs in unit tests; hardware-dependent behavior needs a clear manual recipe.
- Never weaken, ignore or delete a test to make a build pass without explaining why in the PR.
- If you could only test on one OS/device, say so. "Verified on Windows 11 + Redmi Note 9 Pro; not tested on Wi-Fi discovery" beats a generic "tested".
- Do not attach raw dumps, captures or logs that contain passcodes, UIDs, IPs or video/audio of people. Redact first.

## Definition of done

- [ ] The change matches the relevant spec/FR; docs (README/spec/plan/component README) updated for any behavior, CLI, UI or limitation change.
- [ ] New behavior has tests where the logic is pure; hardware-dependent changes include a manual verification recipe and what you observed.
- [ ] `cargo fmt` on touched code; `cargo test --workspace`; `cargo clippy --workspace --all-targets -- -D warnings` pass (or the PR explains precisely what could not run and why).
- [ ] Android changes: `:app:assembleDebug` succeeds and a real-device run is described (device, Android version, codec/resolution, result).
- [ ] Virtual camera changes: build + registration/selftest or target-app check described; first-time UAC/admin steps called out.
- [ ] Diff is focused; no unrelated formatting, no committed build artifacts/dumps/secrets, no widened `unsafe` or protocol drift.
- [ ] PR description says what changed, why, how it was tested, known gaps/risks, and references the issue/FR ID.
- [ ] Commit messages use Conventional Commits with scopes (`feat(android):`, `fix(host):`, `docs(agent):`, etc.).
- [ ] Agent chat sessions: session work is committed automatically before the chat ends (see [`finish-session.md`](finish-session.md)); the working tree is clean and the commit hash(es) are reported.
- [ ] For brand work: assets match `brand/guidelines.md`, masters remain outlined/filter-free, and the kit's generator scripts/docs stay in sync.

Also check [`SECURITY.md`](../../SECURITY.md) before changing parsing, auth, permissions, IPC or network behavior.
