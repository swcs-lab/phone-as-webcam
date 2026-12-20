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
- The setup shows `VB-CABLE-NOTICE.txt` before installation and requires the
  user to explicitly select the optional VB-CABLE component. It never installs
  the driver silently.
- Both microphone tasks (`vbcable` and `renameendpoints`) are **unchecked by
  default**. The host itself can be installed per-user without Administrator
  elevation; the optional cable tasks request elevation. Selecting endpoint
  renaming shows a confirmation warning because it changes names used by other
  apps (OBS/Discord/VoiceMeeter) and restarts the Windows Audio service.
- If written confirmation is not available, ship the host/setup without the
  bundled vendor binary and keep the manual download/selection guidance.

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
```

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
  microphones (FR-005) remain gated on a signed Synchronous Audio Router
  0.14.0+ release (or the experimental native driver); see
  [`docs/WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md`](../../docs/WINDOWS_AUDIO_KERNEL_DRIVER_RESEARCH.md).
