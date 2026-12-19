# `.github/` — release automation

The only GitHub Actions workflow in the repository is
[`workflows/release.yml`](workflows/release.yml). It performs release builds and
publishes GitHub releases; it does not run on feature branches or unrelated
pull requests.

## Triggers

| Event | Branch flow | Version mode | Result |
|---|---|---|---|
| Push to `main` | commit(s) on `main` | release candidate | prerelease tag `vX.Y.Z-rc1` |
| Pull request targeting `release` | head `main` → base `release` | release | release tag `vX.Y.Z` (minor `xx` incremented) |
| Pull request targeting `stable` | head `release` → base `stable` | stable | release tag `vX.Y.Z` (major `x` incremented) |

The workflow uses **pull request** events (`opened`, `synchronize`, `reopened`)
and checks out the PR **head commit** (`github.event.pull_request.head.sha`); it
does **not** wait for or depend on a merge/`closed` event. Merging a PR does not
trigger a new run. Only pull requests with the expected head/base branch pair
(`main → release` or `release → stable`) run; other PRs and branches do nothing.
Direct pushes to `release`/`stable` do not trigger the workflow — use pull
requests.

Pull-request runs build the PR head commit, so the version and desktop jobs copy
`.github/scripts/` from the PR base branch (`release`/`stable`) into the
checkout before running it. That keeps release tooling under the target
branch's control and lets an older `main` head without the pipeline files still
build; pushes to `main` still require the workflow and scripts to be present on
`main` itself.

## Version scheme (`x.xx.xxx`)

`x.xx.xxx` is stored in `v`-prefixed Git tags and release titles, and the same
semantic version is applied to the Rust workspace and Android build properties
at build time (the repository source stays at its checked-in version).

- **`x` (major):** incremented on a pull request from `release` into `stable`,
  keeping the release's `xx.xxx` (`v1.3.4` → `v2.3.4`).
- **`xx` (minor / release):** incremented on a pull request from `main` into
  `release`.
- **`xxx` (patch / release-candidate commit count):** total commits in the
  current release candidate since the previous release baseline. A second push
  with 4 more commits after a 1-commit push produces `xxx = 5`.
- The first push on `main` in a new cycle starts `xxx` at `1`; after a release
  is published the baseline resets so the next `main` push starts at 1 again.
- Before any release tag exists, the base `x.xx` comes from the workspace
  version in `Cargo.toml` (`0.1.0` currently) and commits are counted from the
  branch root.

The reset baseline for `main` is recorded as a hidden
`<!-- paw-main-baseline: <sha> -->` marker in the annotated release/stable tag
message, so squash/rebase strategies on `release` do not make the cumulative
count drift. Release notes and the annotated tag description are generated from
the Conventional Commit messages in the relevant commit range, grouped by scope
and type (features, fixes, performance, docs, tests, build, CI, chores,
reverts).

Examples:

```text
main commit 1                           -> v0.1.1-rc1  (prerelease)
main commits 2..5 (cumulative 5)        -> v0.1.5-rc1  (prerelease)
pull request main -> release            -> v0.2.5      (release)
pull request release -> stable          -> v1.2.5      (stable)
next main commit (reset, 1 commit)      -> v1.2.1-rc1  (prerelease)
```

## Build artifacts attached to the GitHub release

The workflow runs on GitHub-hosted runners with Rust caching
(`Swatinem/rust-cache`) and Gradle dependency caching
(`gradle/actions/setup-gradle`):

- **Windows:** `phone-as-webcam-<version>-windows-<arch>.zip` containing
  `phone-as-webcam.exe`, `phone-as-webcam-ui.exe`, `LICENSE` and `README.md`.
- **Linux:** `phone-as-webcam-<version>-linux-<arch>.tar.gz` containing the
  host CLI `phone-as-webcam` (the nsh desktop GUI is currently Windows-only;
  see FR-010).
- **macOS:** `phone-as-webcam-<version>-macos-<arch>.tar.gz` containing the
  host CLI `phone-as-webcam`.
- **Android:** `phone-as-webcam-<version>-android.apk` and
  `phone-as-webcam-<version>-android.aab` from Gradle
  `:app:assembleRelease :app:bundleRelease`. The repository has no release
  signing configuration, so these are unsigned release outputs until a signing
  configuration is added; the workflow injects `appVersionName` and
  `appVersionCode` Gradle properties.

Desktop builds use Python (`actions/setup-python`) for the small packaging
script [`scripts/package_desktop.py`](scripts/package_desktop.py); version
calculation and release notes come from
[`scripts/release_version.py`](scripts/release_version.py). Tags/releases are
created with the workflow's `GITHUB_TOKEN` (`contents: write`), and existing
tags/releases are updated idempotently on re-runs.

## Prerequisites on GitHub

- Branches named `main`, `release` and `stable` (the workflow only watches
  these names).
- Pull requests from `main` to `release` and from `release` to `stable`; the
  workflow runs on the PR events listed above (no merge/closed event required).
- Repository Actions have permission to create tags/releases (`contents:
  write` in the workflow; a token policy must allow it).
- No extra secrets are required for the build. Release signing for Android or
  code-signing for macOS/Windows, if added later, must be supplied separately.
