# Windows setup helpers (VB-CABLE + endpoint naming)

This directory contains the Windows installer support for the current
microphone path: ship the official, unmodified VB-CABLE package as an optional
component, then rename its standard endpoints to:

- `phone as webcam playback` (playback / render)
- `phone as webcam microphone` (recording / capture, selected in meeting apps)

The host's built-in detection still supports the original `CABLE Input` /
`CABLE Output` names, so renaming is optional and can be rolled back.

## Compliance and release gate

- Do **not** commit the VB-CABLE installer or certificates to git. Keep the
  vendor binary in release packaging only.
- Confirm VB-Audio's written distribution terms for the exact packaging before
  publishing a bundle. VB-Audio's published policy permits distribution of the
  standard unmodified VB-CABLE package alongside applications under its
  conditions (visible attribution, donationware model preserved, opportunity to
  contribute; professional deployments may need a license). See
  <https://vb-audio.com/Services/licensing.htm> and
  <https://vb-audio.com/Cable/>.
- Use the official x64 installer unchanged, pin its SHA-256, and verify its
  Authenticode signature in `build-installer.ps1`.
- The setup does not put the full `VB-CABLE-NOTICE.txt` in the install flow. The
  Welcome page carries one **Terms & Conditions** button that opens the notice
  in the default text viewer; the notice is also installed under `{app}` and
  linked from the Start Menu. The optional VB-CABLE component remains an
  explicit opt-in and is never installed silently.
- Both microphone tasks (`vbcable` and `renameendpoints`) are **unchecked by
  default**. The host itself can be installed per-user without Administrator
  elevation; the optional cable tasks request elevation. Selecting endpoint
  renaming shows a confirmation warning because it changes names used by other
  apps (OBS/Discord/VoiceMeeter) and restarts the Windows Audio service.
- If written confirmation is not available, ship the host/setup without the
  bundled vendor binary and keep the manual download/selection guidance.

## Bundled Synchronous Audio Router (licensing/bundling decision)

Decision (2026-12-26): bundle the official, **unmodified** SAR `v0.14.0`
release (MSI containing the MIT Microsoft-signed kernel driver plus the GPLv3
user-space components) in the single P.A.W. Windows installer so users download
one `.exe`/MSI, see the license/notice screen in the installation wizard, and
let the wizard install/configure everything without a separate manual SAR
download or setup step.

Implementation obligations for that decision:

- Pin the official `v0.14.0` MSI SHA-256
  (`cc3a22c972927ce7c0773118d79ef2e0369b700d12607aebc77959c552255de6`) and
  verify the Authenticode publisher (`Itty Bitty Binaries, Inc.`) plus the
  extracted `SynchronousAudioRouter.cat`/`.sys` kernel-policy signature
  (`signtool verify /kp /v`). Do not patch, rebuild or repackage the signed
  driver/MSI; redistribution is of the unmodified official release.
- Present the upstream licenses and notices in the wizard/installed files
  (`driver/LICENSE` MIT, `COPYING.txt` GPLv3+, `COPYING-V2.txt` GPLv2+ where
  applicable, and any upstream third-party notices); keep copyright notices
  intact and do not impose extra restrictions on SAR.
- Mirror the exact `v0.14.0` source archive (tag commit `2a83775`) alongside the
  release assets for GPLv3 corresponding-source compliance; do not rely only on
  the upstream GitHub URL.
- Keep the P.A.W. host decoupled: implement the host client from the MIT
  `driver/docs/behavior.md`, never link or copy GPLv3 `SarAsio` code.
- Root `LICENSE` is GPL-3.0; workspace `Cargo.toml` license metadata is
  `GPL-3.0-only`. Any future packaging change must keep this decision and the
  license/source notices in sync.
- Runtime path decision: once SAR passes the FR-005A automated checks and
  owner's manual Discord sign-off, SAR is the sole Windows virtual-microphone
  path. Keep **no Option A/VB-Cable runtime fallback**; if SAR is missing or
  broken, show repair guidance and do not silently reroute to a cable or
  speakers as a microphone substitute. Option A remains only the transitional
  implementation until that sign-off.

## Build

Requirements: Inno Setup 6 (`ISCC.exe`), the built host executable, and the
official VB-CABLE x64 setup executable.

```powershell
# From the repository root
cargo build --release --locked -p phone-as-webcam-ui
powershell -ExecutionPolicy Bypass -File .\packaging\windows\build-installer.ps1 `
  -AppVersion 0.2.0 `
  -HostExe .\target\release\phone-as-webcam-ui.exe `
  -VendorInstallerPath C:\path\to\official\VBCABLE_Setup_x64.exe `
  -VendorInstallerSha256 <64-hex-sha256>

# Host-only setup without the bundled VB-CABLE component
powershell -ExecutionPolicy Bypass -File .\packaging\windows\build-installer.ps1 `
  -AppVersion 0.2.0 `
  -HostExe .\target\release\phone-as-webcam-ui.exe
```

The release workflow builds the host-only setup by default. If repository secrets
`VBCABLE_INSTALLER_BASE64` and `VBCABLE_INSTALLER_SHA256` are configured, it decodes the
vendor installer and builds the bundled setup instead; the script still verifies the hash
and Authenticode signature.

The vendor setup runs interactively (unmodified) only when the user selects
the VB-CABLE task. The endpoint rename helper runs only when the user selects
the separate rename task, after confirming the warning; it self-elevates with
`-Elevate` and restarts `Audiosrv` only with `-RestartAudioService`. If
VB-CABLE requires a reboot before its endpoints exist (or you run the Start
Menu shortcut manually), run the installed **P.A.W. Microphone setup (name
VB-CABLE endpoints)** shortcut after reboot, or rerun the setup with the rename
task selected. The manual shortcut does not restart the Windows Audio service
automatically; reboot or restart `Audiosrv` to refresh names.

`-WhatIf` on `rename-vbcable-endpoints.ps1` inspects the endpoint registry
without writing anything or requiring elevation:

```powershell
powershell -ExecutionPolicy Bypass -File .\packaging\windows\rename-vbcable-endpoints.ps1 -WhatIf
```

## Icon and version resources

Windows Search, Start, Explorer, shortcut targets and "Apps & features" read the icon embedded in the executable, not the runtime window icon. Both layers are branded:

- `crates/ui/build.rs` embeds `crates/ui/assets/app.ico` (same bytes as `brand/icon/app.ico`, 16-256 px P.A.W. tile) plus `ProductName` / `FileDescription` / `CompanyName` / `OriginalFilename` version info into `phone-as-webcam-ui.exe` with `winresource`. This runs automatically for every Windows build, including the CI release build; `rc.exe` from the Windows SDK must be available.
- `phone-as-webcam.iss` uses `SetupIconFile={#SetupIcon}` (default `brand/icon/app.ico`, passed by `build-installer.ps1` via `/DSetupIcon`) for the setup executable and "Apps & features", sets `VersionInfo*` metadata, and gives the Start Menu shortcuts `IconFilename: "{app}\phone-as-webcam-ui.exe"`. The uninstaller display icon also points at the installed exe.

If you installed an older build, rebuild/reinstall (and refresh the Windows icon cache or restart Explorer if the old generic shortcut icon is still cached). The icon is not part of the VB-CABLE component and works with or without the optional microphone tasks. Regenerate the ICO with `brand/work/build_app_assets.py` after changing the brand mark.

The Welcome page is enabled (`DisableWelcomePage=no`) so the **Terms & Conditions** button has a home. The full `VB-CABLE-NOTICE.txt` is embedded with `dontcopy` and extracted to `{tmp}` when the button is clicked; there is no blocking pre-install Information page and no "accept the agreement" click-through.

## What the rename helper does

- Finds only `VB-Audio Virtual Cable` endpoints in
  `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\{Render,Capture}`.
- Only touches exact baseline names `CABLE Input` / `CABLE Output` (or already
  applied P.A.W. names); custom names and auxiliary `CABLE In 16ch` endpoints
  are left alone.
- Writes the endpoint `Properties` friendly-name and device-description values
  to the new names and saves originals (including whether each property
  existed) to `C:\ProgramData\phone-as-webcam\audio-endpoint-backup.json`.
  The exact property set should still be confirmed against a manual
  `mmsys.cpl` rename on a clean Windows VM before release. Stale backup entries
  for endpoints that no longer exist are pruned on the next rename.
- Does not restart the Windows Audio service unless `-RestartAudioService` is
  passed; otherwise it prints that a reboot or `Audiosrv` restart is needed.
  The installer asks for confirmation before passing `-RestartAudioService`.
- `-Restore` restores only endpoints whose names still match what the helper
  applied, and removes backup entries it restores.
- Requires Administrator when applying/restoring, or pass `-Elevate` to
  self-elevate via UAC. `-WhatIf` is read-only.

Endpoint GUIDs are generated per driver install, so the helper discovers them
by adapter/device instance instead of hardcoding GUIDs. A VB-CABLE driver
update or reinstall can reset the names; rerun the helper from the Start Menu
shortcut or setup.

## Notes

- Registry endpoint rename automates an unsupported Windows detail. Microsoft
  supports renaming through the Sound control panel, not registry edits; keep
  `-Restore` and the baseline-name fallback in the host.
- This path still provides one shared microphone endpoint. Per-device
  microphones (FR-005) use the Microsoft-signed Synchronous Audio Router
  feasibility spike (passed 2026-12-26 on `v0.14.0`) and the Windows setup
  bundles the unmodified signed release in the single installer wizard
  (licensing/bundling decision above); host integration and remaining
  checks are tracked in
  [`docs/WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md`](../../docs/WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md).
