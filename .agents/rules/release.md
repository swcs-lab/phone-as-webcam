# Rule: releases & SemVer tagging

Releases are cut exclusively from `main` and triggered automatically by pushing a SemVer Git tag (`v*`). Do not use separate `release` or `stable` branches.

## Single-branch release model

- `main` is the only source of truth for releases. All release prep — version bumps, workflow changes, packaging and release docs — lands on `main` first (directly or via PR into `main`).
- Do **not** create, resurrect or promote through `release` or `stable` branches.
- Do **not** auto-bump versions or auto-tag from CI; tagging is always a deliberate manual action by a developer or an agent following this rule.

## SemVer tag format

- Tags must follow `vMAJOR.MINOR.PATCH` for stable releases or `vMAJOR.MINOR.PATCH-<prerelease>` for prereleases (only `-beta.N` and `-rc.N` are used — do **not** use `-alpha.N`).
- Prerelease tags containing `-` are published as GitHub prereleases automatically by `.github/workflows/release.yml`.
- Always use annotated tags whose message is **strictly** `Release v<tag ver>` (exact case, no extra text, body, or trailers): e.g. `git tag -a v0.2.0 -m "Release v0.2.0"` or `git tag -a v0.2.0-rc.1 -m "Release v0.2.0-rc.1"`. Never move, force-push or reuse a published release tag; cut a new patch or prerelease tag instead.

## How to determine the next version (Conventional Commits)

Inspect commits since the previous `v*` tag (`git log <last-tag>..HEAD --oneline`) and pick the **highest bump** that applies (see [`commit-message.md`](commit-message.md)):

| Commit since last tag | Pre-1.0 (`0.x.y`) | Post-1.0 (`x.y.z`) | Notes |
|---|---|---|---|
| Any `!:` or `BREAKING CHANGE:` | **MINOR** (`0.(x+1).0`) | **MAJOR** (`(x+1).0.0`) | Breaking wire/CLI/config/API/packaging change, or incompatible protocol update |
| `feat` | **MINOR** (`0.(x+1).0`) | **MINOR** (`x.(y+1).0`) | New user-visible feature or capability |
| `fix` | **PATCH** (`0.x.(y+1)`) | **PATCH** (`x.y.(z+1)`) | Bug fix or regression fix |
| `perf` | **PATCH** (`0.x.(y+1)`) | **PATCH** (`x.y.(z+1)`) | Performance improvement without breaking behavior |
| `refactor` (user-visible or runtime impact) | **PATCH** (`0.x.(y+1)`) | **PATCH** (`x.y.(z+1)`) | If purely internal with no shipped behavior change, skip cutting a release |
| `build` / `chore` / `packaging` affecting shipped binaries or installer | **PATCH** (`0.x.(y+1)`) | **PATCH** (`x.y.(z+1)`) | Dependency/SDK/packaging/driver changes that affect release artifacts |
| `docs`, `test`, `style`, `ci`, internal `chore` only | **No release** | **No release** | Batch with the next release unless explicitly requested |

**Additional bump rules:**

- **Highest bump wins:** if a range contains both `fix` and `feat`, bump `MINOR`; if it also contains a breaking change (`!:`), bump `MAJOR` (or `MINOR` while pre-1.0).
- **Reset lower counters:** bumping `MAJOR` resets `MINOR` and `PATCH` to `0`; bumping `MINOR` resets `PATCH` to `0`.
- **Wire protocol check:** any breaking wire change incompatible with existing peers counts as breaking (`MINOR` pre-1.0, `MAJOR` post-1.0) and must include updated specs and migration/compatibility notes.
- **When to promote to `1.0.0`:** only by explicit maintainer decision once the core wire contract, desktop host/GUI, Android sender, virtual camera path, and packaging are considered stable enough for backward-compatibility guarantees. Never auto-promote `0.x.y` to `1.0.0`.
- **Agent recommendation:** when asked to prepare a release without an explicit version, inspect `git log <last-tag>..HEAD` and propose the calculated version with a one-line rationale before bumping or tagging.

## Prerelease rules (`-beta.N` and `-rc.N` only)

Do **not** create `-alpha.N` tags. Use only:

- **`-beta.N`** (`vX.Y.Z-beta.1`, `vX.Y.Z-beta.2`, ...): feature-incomplete or early-testing builds for an upcoming `X.Y.Z` release where new `feat` or adjustments are still expected.
- **`-rc.N`** (`vX.Y.Z-rc.1`, `vX.Y.Z-rc.2`, ...): release candidate — feature-frozen build intended to become stable `vX.Y.Z` unless testing finds a bug.

**Progression & numbering:**

- Start counters at `1` (`-beta.1`, `-rc.1`) and increment monotonically (`-beta.2`, `-rc.2`).
- Typical flow: `vX.Y.Z-beta.1` → `vX.Y.Z-rc.1` → `vX.Y.Z` (never go backward from `-rc.N` to `-beta.N` for the same `X.Y.Z`).
- During `-rc.N`, allow only `fix`, critical `perf`, and release/doc fixes. If a new `feat` or breaking change must ship, cut a new `-beta.1` for the next target version or defer it to after `vX.Y.Z`.
- When promoting `vX.Y.Z-rc.N` to stable `vX.Y.Z`, drop the `-rc.N` suffix (do not bump `PATCH`).
- Keep `Cargo.toml` / `tools/wire-probe/Cargo.toml` / `android/app/build.gradle.kts` aligned with `X.Y.Z` (or `X.Y.Z-<pre>` where supported; Windows INF `DriverVer` always uses numeric `X.Y.Z.0`).

## Version parity before tagging

Before creating a release tag `vX.Y.Z` (or `vX.Y.Z-<pre>`), verify that every package version matches `X.Y.Z` (or the base `X.Y.Z` for drivers that require numeric versions):

| Component | File | Field |
|---|---|---|
| Rust workspace (`proto`, `media`, `transport`, `sinks`, `winmedia`, `host`, `ui`) | `Cargo.toml` | `[workspace.package].version` |
| Wire probe CLI (standalone) | `tools/wire-probe/Cargo.toml` | `[package].version` |
| Android sender default | `android/app/build.gradle.kts` | `appVersionName` fallback (CI also passes `-PappVersionName`) |
| Windows virtual mic INF (if bumped) | `sinks/win-vmic/inf/phone_as_webcam_vmic.inf` | `DriverVer` (`MM/DD/YYYY,X.Y.Z.0`) |

Also note: `packaging/windows/phone-as-webcam.iss` takes `AppVersion` from `build-installer.ps1`, so it does not hardcode a release version.

## Cut-release checklist (dev or agent)

1. Ensure you are on `main`, clean working tree, and synced with `origin/main` (`git checkout main && git pull --ff-only`).
2. Bump versions in the files above (plus `Cargo.lock` via `cargo check --workspace` or `cargo metadata --format-version 1 > /dev/null` if needed).
3. Run verification from the repo root:
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
4. Commit the bump with Conventional Commits (`chore(release): bump version to X.Y.Z`) and push to `main`. Wait for `Checks` workflow on `main` to pass if CI is running.
5. Create and push the annotated tag on that commit (message **must** be exactly `Release vX.Y.Z` with nothing else):
   - `git tag -a vX.Y.Z -m "Release vX.Y.Z"`
   - `git push origin vX.Y.Z`
6. Confirm `.github/workflows/release.yml` runs and publishes the GitHub Release (changelog from `cliff.toml`, desktop artifacts, Android APK).
7. Never trigger a release from an unmerged feature branch or dirty working tree. Agents must ask for confirmation before pushing a release tag unless the user explicitly requested the release/tag push.
