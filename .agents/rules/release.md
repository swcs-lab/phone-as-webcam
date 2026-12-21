# Rule: releases & SemVer tagging

Releases are cut exclusively from `main` and triggered automatically by pushing a SemVer Git tag (`v*`). Do not use separate `release` or `stable` branches.

## Single-branch release model

- `main` is the only source of truth for releases. All release prep — version bumps, workflow changes, packaging and release docs — lands on `main` first (directly or via PR into `main`).
- Do **not** create, resurrect or promote through `release` or `stable` branches.
- Do **not** auto-bump versions or auto-tag from CI; tagging is always a deliberate manual action by a developer or an agent following this rule.

## SemVer tag format

- Tags must follow `vMAJOR.MINOR.PATCH` for stable releases or `vMAJOR.MINOR.PATCH-<prerelease>` for prereleases (for example `v0.1.0`, `v0.2.0`, `v0.2.0-rc.1`).
- Prerelease tags containing `-` are published as GitHub prereleases automatically by `.github/workflows/release.yml`.
- Pre-1.0 (`0.x.y`) conventions:
  - `PATCH` (`0.1.x`): bug fixes, docs/CI/packaging adjustments with no new features or breaking changes.
  - `MINOR` (`0.x.0`): new features, protocol/UI/behavior additions, or breaking changes while pre-1.0.
- Post-1.0 (`x.y.z`):
  - `MAJOR`: incompatible breaking changes.
  - `MINOR`: backward-compatible new features.
  - `PATCH`: backward-compatible bug fixes.
- Base the next version on Conventional Commits since the previous `v*` tag (see [`commit-message.md`](commit-message.md)).
- Always use annotated tags whose message is **strictly** `Release v<tag ver>` (exact case, no extra text, body, or trailers): e.g. `git tag -a v0.2.0 -m "Release v0.2.0"` or `git tag -a v0.2.0-rc.1 -m "Release v0.2.0-rc.1"`. Never move, force-push or reuse a published release tag; cut a new patch or prerelease tag instead.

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
