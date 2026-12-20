# Verification - `sinks/win-vmic` (virtual microphone driver)

This file is the manual acceptance matrix for installing and verifying the
virtual microphone driver. The driver now compiles, passes `inf2cat`, and is
test-signed with the NuGet WDK (see section B). Runtime sections E–J have
**not** been executed yet because this machine has Secure Boot enabled and the
agent shell is not elevated; test-signing on it requires disabling Secure Boot
in UEFI, enabling `testsigning`, and rebooting manually.

> **Do not treat any runtime item below as passed until you have run it and
> recorded the OS build, WDK version and certificate used.**

## A. Environment

- [ ] Windows 10 x64 **2004 / build 19041+** (the driver uses
      `ExAllocatePool2`) and/or Windows 11 x64 test machine (VM/snapshot
      recommended; test-signing changes boot configuration).
- [ ] Visual Studio 2022 + Desktop C++ workload, Windows SDK, Windows Driver
      Kit (matching versions), WDK Visual Studio extension.
- [ ] Elevated PowerShell available; `pnputil.exe` present; `signtool.exe`,
      `inf2cat.exe`, `stampinf.exe`, `devcon.exe` from the WDK/SDK found.
- [ ] Code-signing certificate available in `Cert:\CurrentUser\My` (or
      `Cert:\LocalMachine\My` with `-MachineStore`), with the Code Signing EKU
      and currently valid dates (never commit the key).
- [ ] Record: OS build (`winver`), `Get-ItemProperty
      'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots'` for WDK/SDK
      versions, Secure Boot state (`Confirm-SecureBootUEFI` when supported),
      VBS/HVCI state (`msinfo32`).

### Secure Boot / test-signing caveats (read before enabling)

- Test-signing requires `bcdedit /set testsigning on` **as Administrator** and
  a reboot. On many machines with **Secure Boot enabled**, test-signed drivers
  are refused even with test-signing on; the test VM may need Secure Boot
  disabled (or a custom Secure Boot key enrolled).
- With **VBS / HVCI / Memory Integrity** enabled, an unsigned or test-signed
  driver may be blocked regardless of test-signing state. Prefer a clean VM
  without VBS/HVCI for the first test pass, and also test with them enabled
  once the package is production-signed.
- Test-signed builds are **development-only** and must never be distributed.
  Re-enable enforcement (`bcdedit /set testsigning off` + reboot) afterwards.

## B. Checks actually run here (build/sign stage)

Executed on the dev machine (Windows 11, no local WDK, no admin, Secure Boot on):

- [x] Compiled `tools/paw_audio_shm_writer.cpp` with MSVC 14.44 (VS 2022 Build
      Tools `cl.exe` via `VsDevCmd.bat`) using `/W4 /WX /std:c++17` in a
      **temporary directory** outside the repo: success.
- [x] Compiled and ran a temporary user-mode harness (not committed) against
      `src/paw_audio_shm.h` + `src/paw_pcm_ring.h` exercising:
      name/backing-name validation (valid names plus traversal/separator/bad
      hex/bad suffix rejections), header validation (bad magic/version/
      capacity/state, truncated view, size bound), unbound/underrun silence,
      full/partial reads, zero-fill, stale-host resync, host restart
      (`write_frame` backwards), writer lapping the reader (drop oldest), ring
      wrap copy and LE sample helpers: all checks passed.
- [x] Ran the compiled writer live in a temp directory for 3 s with
      `--tone 440 --amplitude 8000` while the temp harness mapped
      `.current` → backing file, validated the 64-byte header/size, and read
      5,760 frames in 12 polls: peak = 8000, RMS = 5658.9 (expected
      `8000/√2 ≈ 5656.9`). After graceful exit, both the `.current` pointer
      and the backing file were removed.
- [x] Downloaded/extracted the NuGet WDK `Microsoft.Windows.WDK.x64`
      `10.0.26100.6584` (cached under `%LOCALAPPDATA%\phone-as-webcam\wdk-nuget`)
      and added a `build.ps1` fallback that compiles with `cl.exe`/`link.exe`
      using `/kernel /W4 /WX /std:c++17 /GR- /EHs-c-`.
- [x] `build.ps1 -Configuration Release -Clean` built
      `phone_as_webcam_vmic.sys` (22,528 bytes unsigned / 23,976 bytes after
      embedded signing: `driver.cpp`, `wave_rt_miniport.cpp`,
      `topology_miniport.cpp`, `paw_pcm_source.cpp`, `/O2 /INTEGRITYCHECK`)
      and `paw_audio_shm_writer.exe` with no warnings.
- [x] `Inf2Cat.exe /driver:build\bin /os:10_X64` parsed the INF and generated
      `phone_as_webcam_vmic.cat`: **0 errors, 0 warnings**.
- [x] Created a self-signed code-signing test certificate in
      `Cert:\CurrentUser\My` (thumbprint
      `191A93FDFF35FB5FC946E166B9483FFF5A2AA6CB`, public `.cer` under
      `build\certs\`) and ran
      `sign.ps1 -TestSign -CertThumbprint 191A93FDFF35FB5FC946E166B9483FFF5A2AA6CB`;
      `signtool` embedded signed the `.sys` and signed the `.cat`.
      `signtool verify /pa` fails only with the expected untrusted-self-signed-root
      error until the test cert is trusted in LocalMachine stores (admin).
- [x] Parsed `build.ps1`, `sign.ps1`, `install.ps1`, `uninstall.ps1` with the
      PowerShell parser (no syntax errors).
- [ ] **Not run:** driver install/device creation, test-cert trust, endpoint
      enumeration, audio capture, Event Viewer checks, Driver Verifier,
      uninstall. Test-signing is blocked here by Secure Boot + no elevated
      shell; see README "Using the test-signed build on this machine".

## C. Build

- [x] `powershell -ExecutionPolicy Bypass -File .\build.ps1 -Clean` builds
      with the NuGet WDK fallback on a machine without a local WDK.
- [x] Driver source compiles with `/W4 /WX` (errors/warnings treated as
      errors) and links against `portcls.lib`/`ntoskrnl.lib`/`hal.lib`/`ks.lib`.
- [x] `build\bin\phone_as_webcam_vmic.sys` (x64 kernel driver), `.inf` and
      `build\bin\paw_audio_shm_writer.exe` exist; `.sys` has
      `FORCE_INTEGRITY` (`/INTEGRITYCHECK`).
- [ ] Run WDK **Code Analysis / Static Driver Verifier** and **Driver
      Verifier** (`verifier /standard /driver phone_as_webcam_vmic.sys`, or
      the audio DDI rules) on the test VM: no violations.
- [x] `inf\phone_as_webcam_vmic.inf` passes `inf2cat /os:10_X64` with 0
      errors / 0 warnings.
- [ ] `build\bin\paw_audio_shm_writer.exe --help` prints usage.

## D. Sign

- [ ] `sign.ps1` without `-CertThumbprint` fails with clear guidance (no
      secrets invented, nothing modified).
- [ ] `sign.ps1 -TestSign -CertThumbprint <thumb>` on an unsigned build:
      `signtool sign` succeeds for `.sys`, `inf2cat` creates
      `phone_as_webcam_vmic.cat`, `.cat` is signed. `signtool verify /pa`
      fails until the test cert is trusted and test-signing enabled; after
      trust + reboot it succeeds. If `inf2cat` rejects the unrelated
      `paw_audio_shm_writer.exe` in `build\bin`, move the writer out (or stage
      only INF/.sys into a clean directory) and re-run with `-BuildDir`.
- [ ] Production path: `sign.ps1 -CertThumbprint <thumb> -MachineStore
      -TimestampUrl <https-url>` signs and verifies with a real/attestation
      certificate (then submit for Microsoft attestation/WHQL — not automated
      here).
- [ ] `.gitignore` keeps `build/`, `*.cer`, `*.pfx`, `*.pvk`, `*.cat`,
      `*.sys` out of git (`git status` clean of artefacts).

## E. Install (elevated PowerShell)

- [ ] `install.ps1` unelevated → refuses with a clear Administrator message.
- [ ] `install.ps1` with a missing `.inf`/`.sys`/`.cat` or an INF outside
      `build\bin` → fails before changing anything. An **unsigned** package
      passes the script's file checks, prepares the ProgramData ACLs and is
      then rejected by `pnputil` (expected; clean up with `uninstall.ps1`).
- [ ] Test-signing on, cert trusted (or explicit
      `-TrustTestCertPath build\certs\<name>.cer`): `pnputil /add-driver`
      stages the package (or returns "no matching devices" 259 and the script
      continues).
- [ ] A root device node with hardware ID `ROOT\phone_as_webcam_vmic` exists
      after install (typically instance ID `ROOT\MEDIA\0000`; the scripts find
      it via `Win32_PnPEntity.HardwareID`, or Device Manager → Sound, video and
      game controllers). If `devcon.exe` was needed, verify `devcon install`
      worked and that exactly one node was created; otherwise follow the
      manual instructions printed by the script.
- [ ] Device has no error code (no yellow bang / Code 10 / Code 43 / Code 52).
- [ ] `icacls C:\ProgramData\phone-as-webcam\audio`:
      `SYSTEM:(OI)(CI)F`, `Administrators:(OI)(CI)F`,
      `LOCAL SERVICE:(OI)(CI)RX`, interactive user `(OI)(CI)M`; inheritance
      disabled; owner SYSTEM/Administrators.
- [ ] Parent `C:\ProgramData\phone-as-webcam` ACL: SYSTEM/Administrators full,
      LOCAL SERVICE + interactive user read/execute; any existing `shm\`
      (virtual camera) still works after the parent DACL reset.
- [ ] Security negative tests: create a junction/symlink at
      `C:\ProgramData\phone-as-webcam\audio` (or parent) → `install.ps1`
      refuses; a directory owned by a standard user → refused.
- [ ] Re-running `install.ps1` when already installed is safe/idempotent (or
      stops with a clear message).

## F. Enumeration (the whole point of Option B)

- [ ] Settings → System → Sound → Input lists **`phone-as-webcam Microphone`**
      (reboot if the endpoint does not appear immediately; check that the INF
      friendly name matches exactly).
- [ ] Classic Sound control panel (`mmsys.cpl` → Recording) shows the device
      as default-capable/available with the same name.
- [ ] WASAPI/MMDevice enumeration (e.g. a tiny `IMMDeviceEnumerator` probe, or
      a future host capture-device list) returns the capture endpoint as
      `eCapture` with friendly name `phone-as-webcam Microphone`.
- [ ] `ffmpeg -f dshow -list_devices true -i dummy` (if dshow proxy exposes
      it) and/or OBS Audio Input Capture shows the device.
- [ ] Device Manager shows the root device under Sound, video and game
      controllers / Audio inputs and outputs without errors; `Get-PnpDevice`
      status is `OK`.
- [ ] Format check: endpoint supports 48,000 Hz, 1 channel, 16-bit PCM in
      shared mode; verify with `mmsys.cpl` → Properties → Advanced (or a
      WASAPI `GetMixFormat`/`IsFormatSupported` probe): 48000 Hz mono 16-bit.
      Document what Windows actually offers if it reports a different mix
      format.

## G. Capture with the synthetic writer

Run in one terminal (as an interactive user, while not elevated unless
needed):

```powershell
.\build\bin\paw_audio_shm_writer.exe --dir C:\ProgramData\phone-as-webcam\audio --seconds 20 --tone 440 --amplitude 8000
```

- [ ] Windows **Sound Recorder / Voice Recorder** (or Audacity/OBS): select
      `phone-as-webcam Microphone`, record 5–10 s while the writer runs,
      play back → clear ~440 Hz tone, no dropouts/clicks beyond minor
      scheduling jitter.
- [ ] Browser WebRTC input check (`getUserMedia({audio:true})` + level meter /
      MediaRecorder playback): device selectable, tone audible, level moves.
- [ ] One conferencing client (Teams/Zoom/Discord/Google Meet) microphone
      test: device selectable, test call plays the tone.
- [ ] Level/peak: recorded tone amplitude ≈ 8000 (RMS ≈ 5657) with no
      clipping or gross gain change (no kernel DSP should alter it).
- [ ] Duration / drift sanity: 20 s writer run records ≈ 20 s of tone (no
      massive gaps or runaway buffer); CPU usage is low.
- [ ] Multiple apps capturing simultaneously (e.g. Sound Recorder + browser)
      both receive audio (single kernel stream; verify WASAPI sharing works).
- [ ] Run `paw_audio_shm_writer.exe --seconds 5 --tone 0` (or `--tone` with
      `--amplitude 0`): recording is silence (writer still active).

## H. Silence / robustness when the host is missing, stale or corrupt

Test each case while a recorder/app is capturing and check that playback is
**silence**, no crash/BSOD, no device drop, and capture recovers afterwards:

- [ ] No writer running, no `.current` file: silence.
- [ ] No `C:\ProgramData\phone-as-webcam\audio` directory at all (uninstall
      case): silence, no Event Log errors beyond at most a single benign
      failure per poll interval (poll is every 250 ms; do not flood the log).
- [ ] Writer stops gracefully (Ctrl+C or `--seconds` elapsed): silence within
      ~300 ms of the last published block; `.current` and backing removed.
- [ ] Writer is killed hard (Task Manager / `Stop-Process -Force`): silence
      within ~300 ms (stale resync). The `.current` pointer is left behind and
      is ignored; the backing file is normally deleted when its last handle
      closes, but may linger while the driver still has it mapped — either way
      it is ignored. Starting a new writer recovers audio within ~250–400 ms
      (new backing name, pointer replaced).
- [ ] Writer stopped and restarted while capture stays open: audio resumes,
      no replay of old audio, no need to restart the recording app.
- [ ] `.current` pointer content: nonexistent backing name → silence;
      `..\evil.shm` / absolute path / empty file / huge file / binary junk →
      rejected, silence, no crash.
- [ ] Backing file corruption: truncate to < 64 bytes → silence; zero/corrupt
      magic → silence; wrong version/rate/channels/capacity (e.g. 0, > 1,440,000)
      → silence; header valid but declared ring larger than file → silence;
      state = 0 (inactive) → silence.
- [ ] Pointer to a valid-looking backing file that is actually a directory or
      reparse point → no follow, silence.
- [ ] Standard (non-admin) user cannot modify files in the parent directory
      or replace the SHM with files outside the allowed ACL, but the
      interactive user can publish to `audio\` (Modify).
- [ ] After every failure case, start the writer again: audio recovers.

## I. Event Viewer / stability checks

- [ ] No BugCheck event (`Event ID 1001, source BugCheck`, or Kernel-Power
      41) during any test step.
- [ ] System log: no repeated `Kernel-PnP` / `SetupAPI` / driver-load errors
      for `phone_as_webcam_vmic`; check `C:\Windows\INF\setupapi.dev.log` for
      install failures.
- [ ] Application log: Windows Audio service (`Audiosrv`)/audio endpoint
      errors are absent or understood.
- [ ] Device Manager: no error codes before/after host start/stop/kill cycles.
- [ ] Driver Verifier with the audio/standard rules enabled: no violations on
      install, capture, host restart and uninstall.
- [ ] Sleep/resume (S3/S0ix) and reboot with the device installed: endpoint
      returns; capture works/silence as expected; no crash.

## J. Uninstall

- [ ] `uninstall.ps1` unelevated → refuses with a clear message.
- [ ] Elevated `uninstall.ps1`: device removed, staged package removed
      (`pnputil /enum-drivers` no longer lists `phone_as_webcam_vmic.inf`),
      `C:\ProgramData\phone-as-webcam\audio` removed; `shm\` and other
      `C:\ProgramData\phone-as-webcam` content preserved.
- [ ] Junction/reparse negative test on `audio\`: uninstall removes only the
      link (or refuses on the parent), never target contents.
- [ ] Endpoint disappears from Sound settings after uninstall (reboot if
      needed); no leftover device with Code 45/unknown.
- [ ] Reinstall after uninstall works cleanly.
- [ ] Manual cleanup done if test-signing was used: test cert removed from
      `LocalMachine\Root`/`TrustedPublisher`; `bcdedit /set testsigning off` +
      reboot; Secure Boot/VBS settings restored.

## K. Sign-off record (fill in when run)

| Item | Result | Notes |
|---|---|---|
| Date / tester | | |
| Windows build / edition | | |
| WDK / SDK version | | |
| Secure Boot / VBS / HVCI | | |
| Certificate (test/prod, thumbprint prefix, not the key) | | |
| C: Build + Driver Verifier | | |
| D: Sign + verify | | |
| E: Install + ACLs | | |
| F: Endpoint enumeration / name / format | | |
| G: Synthetic capture in apps | | |
| H: Silence/robustness cases | | |
| I: Event Viewer / sleep-resume | | |
| J: Uninstall / reboot | | |
| Known failures / follow-ups | | |
