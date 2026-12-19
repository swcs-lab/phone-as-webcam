# phone-as-webcam — Windows virtual microphone (`sinks/win-vmic`)

> ## Status: SCAFFOLD ONLY — NOT COMPILED, NOT SIGNED, NOT INSTALLED, NOT TESTED
>
> This directory is a clean-room **scaffold** for FR-002 Option B: a real
> Windows virtual audio capture driver that exposes a WASAPI/MMDevice input
> named **`phone-as-webcam Microphone`**.
>
> **Nothing here has been built, signed, installed or hardware-verified.**
> The scaffolding environment had **no WDK**, **no administrator rights**,
> **VBS/Secure Boot enabled** and **no signing certificate**, so the kernel
> driver could not be compiled, test-signed, installed or exercised. Only the
> user-mode pieces (`paw_audio_shm.h`, `paw_pcm_ring.h`, the synthetic
> `paw_audio_shm_writer` tool and PowerShell syntax checks) were exercised, on
> a dev machine, in a temporary directory. Do **not** claim the microphone
> works, do **not** ship this, and treat every `TODO(WDK)` marker as
> unverified. See [`VERIFICATION.md`](VERIFICATION.md) for the manual test
> matrix a developer with WDK + admin + signing certificate must run.

## Goal

Today FR-002 Option A only routes the host's decoded phone audio through
`cpal` to an existing **third-party** virtual audio cable (VB-Cable etc.); the
user must install and configure that cable themselves and Windows shows the
cable's name, not ours.

Option B (this project) is the end-state: a clean-room, signed Windows audio
driver that itself provides a **real MMDevice/WASAPI capture endpoint** named
`phone-as-webcam Microphone`, selectable directly in Windows Sound settings,
Voice Recorder, OBS/Audacity, browsers/WebRTC and conferencing apps. The host
publishes decoded 48 kHz mono PCM into a cross-session file-backed shared
memory (the same pattern as the NV12 virtual-camera mirror); the driver's
capture stream reads it and outputs **silence** whenever the host is not
publishing.

## Why no bundled signed driver exists yet

- A kernel-mode audio driver is required to create an OS capture endpoint;
  user-mode code (`cpal`/WASAPI) cannot create one.
- The driver source is a scaffold: it has never been compiled against a real
  WDK (the WDK headers, `inf2cat.exe`, `stampinf.exe` and the WDK Visual Studio
  integration were absent on the scaffolding machine). Expect compile fixes
  for the `TODO(WDK)` items before there is a binary.
- Distributing a driver needs signing. Test-signing is not distributable; a
  production package needs an EV/Attestation code-signing certificate plus
  Microsoft attestation/WHQL submission (and likely HLK/audio driver review).
  No signing certificate or secrets exist in this repository, and none should
  ever be committed.
- Driver installation needs Administrator rights (UAC), may be blocked or
  flagged by enterprise policy / Secure Boot / VBS / memory-integrity / AV,
  and uninstallation leaves endpoint history unless the device and package are
  removed cleanly. Shipping an unsigned or test-signed kernel binary for
  general users is not acceptable.
- The host-side PCM publisher is now implemented in
  `crates/phone-as-webcam-sinks/src/audio_shm.rs` (`AudioShmPublisher`) and is
  created automatically by the host session when `C:\ProgramData\phone-as-webcam\audio`
  exists (created by `install.ps1`) or `PHONE_AS_WEBCAM_AUDIO_SHM_DIR` is set.
  Even with the publisher, the unbuilt driver here produces no endpoint.

## Architecture

**Model chosen: WDM PortCls adapter + WaveRT capture miniport**
(`DriverEntry` → `PcInitializeAdapterDriver` → `AddDevice` →
`PcAddAdapterDevice` → `StartDevice` → `PcNewPort(CLSID_PortWaveRT)` +
`IPort::Init` + `PcRegisterSubdevice`). This is the classic, publicly
documented Windows audio driver model with a single capture pin and the
`IMiniportWaveRTStreamNotification` notification-event path.

Why not WDF/ACX in this scaffold: ACX is the modern WDF-based model and a
reasonable future migration, but its circuit/pin/stream API surface was too
large to scaffold credibly without the ACX WDK headers. PortCls/WaveRT is
WDM, not WDF, so there is intentionally **no `EvtDeviceAdd`**: the documented
WDM equivalents are `PawAddDevice` and `PawStartDevice` in
`src/driver.cpp`. The public API signatures used were checked against
Microsoft Learn (PortCls/WaveRT DDI pages) where possible and are still marked
`TODO(WDK)` where they depend on installed headers.

```text
  phone-as-webcam host (crates/phone-as-webcam-sinks AudioShmPublisher)
    decoded 48 kHz mono s16 PCM
        │  write PCM samples, then release-store write_frame
        ▼
  C:\ProgramData\phone-as-webcam\audio\
    phone_as_webcam_pcm_v1.current      pointer file: "<backing name>\n"
    phone_as_webcam_pcm_v1.<pid>.<hex>.<n>.shm   64-byte header + i16 LE ring
        │  250 ms pointer poll, header + name validation
        ▼
  phone_as_webcam_vmic.sys  (kernel, SYSTEM)
    driver.cpp               PortCls adapter: DriverEntry/AddDevice/StartDevice
    wave_rt_miniport.cpp     WaveRT capture miniport + stream, worker thread,
                             notification events, cyclic buffer
    paw_pcm_source.cpp       fixed ProgramData path → Zw [file/section] mapping,
                             read-only, PASSIVE_LEVEL, bounded, never raises
    paw_pcm_ring.h           pure ring reader: cursor, stale resync, underrun
                             zero-fill, drop-oldest on lapping
    paw_audio_shm.h          shared contract (header layout, names, atomics)
        │  OS audio stack (MMDevice/WASAPI -> audio engine)
        ▼
  "phone-as-webcam Microphone" capture endpoint
```

### PCM SHM contract (v1)

Defined in [`src/paw_audio_shm.h`](src/paw_audio_shm.h) (shared by the driver
and `tools/paw_audio_shm_writer.cpp`):

| field | offset | value |
|---|---|---|
| magic | 0 | `0x41574150` (`"PAWA"` little-endian) |
| version | 4 | `1` |
| sample_rate | 8 | `48000` (fixed) |
| channels | 12 | `1` (fixed; mono duplicated to stereo later if needed) |
| ring_capacity_frames | 16 | `1024..1440000` (default `48000` = 1 s; 30 s hard cap) |
| header_size | 20 | `64` |
| data_offset | 24 | `64` |
| state | 28 | `0` inactive / `1` active |
| write_frame | 32 | `u64` monotonic total frames written (release/acquire) |
| reserved | 40 | 24 bytes, zero |
| PCM ring | 64 | mono `i16` LE samples; frame `k` at `data_offset + (k % capacity) * 2` |

- Directory: `C:\ProgramData\phone-as-webcam\audio`
  (`PHONE_AS_WEBCAM_AUDIO_SHM_DIR` overrides it for **user-mode tools only**;
  the kernel driver always uses the fixed path).
- Pointer file: `phone_as_webcam_pcm_v1.current`, ASCII backing file name +
  `\n`, published by atomic rename.
- Backing file name: `phone_as_webcam_pcm_v1.<pid>.<hex>.<n>.shm`; readers
  validate it strictly (no separators, no `..`, no non-ASCII, generated
  three-part stem).
- Writer: writes samples first, then release-stores `write_frame`. Reader
  acquire-loads `write_frame`, validates magic/version/rate/channels/capacity/
  state/size before touching the ring.
- Reader behaviour: starts at the current `write_frame` (no replay); underrun
  is always zero-filled; stale host (no progress for 300 ms) → silence and
  cursor resync; `write_frame` going backwards → resync; writer lapping the
  reader → drop oldest frames.
- Inactive state, missing/invalid pointer, missing/truncated/corrupt backing →
  **silence**. No kernel audio processing (no gain/EQ/AGC/resampling/echo
  cancellation); the capture format is 48 kHz mono 16-bit PCM only.

### Security / safety posture

- The driver runs as SYSTEM but only **reads** files under
  `C:\ProgramData\phone-as-webcam\audio` (created by `install.ps1` with an
  explicit protected ACL). It never accepts user-mode pointers or paths,
  never allocates unbounded memory (adapter/miniport/stream objects and the
  WaveRT cyclic buffer capped at 1 MiB; SHM backing file capped at 2,880,064
  bytes by `kMaxBackingFileBytes`, section `MaximumSize` capped at the
  validated file size, and the page-rounded section view rejected beyond
  2,880,064 + 4,096 bytes), and bounds every buffer/name/header field.
- All SHM parsing is defensive: fixed stack buffers, byte-exact name
  validation, no path traversal, magic/version/format/capacity/state/size
  checks; the driver opens pointer/backing files with
  `FILE_OPEN_REPARSE_POINT` and rejects reparse-point attributes, so a planted
  symlink/junction is never followed. Mapped-view reads run inside an SEH
  guard (`__try`/`__except`) while attached to the System process address
  space, so a hostile truncation of the backing file yields silence instead of
  a bugcheck. Bad content just detaches and returns silence.
- Only one capture stream is allowed at a time (the PCM source is
  single-threaded); a second concurrent stream gets a clean failure. The
  worker thread is a system thread; `ObReferenceObjectByHandle` is used to
  wait on the thread object in `StopWorker`, and the buffer is never freed
  while the worker may still be writing.
- All file/section I/O happens at PASSIVE_LEVEL on the stream's system
  worker thread; `paw_pcm_source.cpp` is isolated so uncertain kernel mapping
  details are in one place with explicit `TODO(WDK)` comments.
- `install.ps1` fails closed: requires elevation, refuses reparse points (files
  and path components) and untrusted directory owners, validates the
  INF/.sys/.cat under `build\bin`, replaces the DACLs explicitly (the parent
  `C:\ProgramData\phone-as-webcam` gets the same explicit rule set as
  `sinks/win-vcam-mf/register.ps1`; sibling directories keep their own
  protected DACLs), locates the device by hardware ID rather than assuming an
  instance ID, and only trusts a test certificate when `-TrustTestCertPath` is
  explicitly passed (and only a public `.cer` without a private key under
  `build\certs`). `sign.ps1` only uses certificate thumbprints already in a
  certificate store (requiring the Code Signing EKU and valid dates) — no PFX,
  no passwords, no generated secrets. `uninstall.ps1` never follows reparse
  points and leaves `shm\` (virtual camera data) alone.
- No accounts, telemetry or network access anywhere in this project.

## Files

| File | Purpose |
|---|---|
| `src/paw_audio_shm.h` | Shared v1 PCM SHM contract, name/header validation, atomics |
| `src/paw_pcm_ring.h` | Pure ring reader/cursor logic (stale/underrun/lap handling) |
| `src/paw_kernel_alloc.h` | Kernel pool `PawNewObject`/`PawDeleteObject` helpers (WDK validation TODO) |
| `src/paw_pcm_source.{h,cpp}` | Kernel read-only SHM mapping, SEH guard, single-threaded + silence fallback |
| `src/wave_rt_miniport.{h,cpp}` | WaveRT miniport/stream skeleton (capture, notification events, worker) |
| `src/driver.cpp` | PortCls adapter entry points (`DriverEntry`, `AddDevice`, `StartDevice`) |
| `src/driver.vcxproj` | WDK MSBuild project (x64, WDM, `portcls.lib`) |
| `inf/phone_as_webcam_vmic.inf` | Device/interface/service INF (`phone-as-webcam Microphone`) |
| `build.ps1` | Checks VS/MSBuild/WDK, builds driver + writer into `build\` |
| `sign.ps1` | `signtool`/`inf2cat` test or production package signing (store thumbprint only) |
| `install.ps1` / `uninstall.ps1` | Elevated install/uninstall, ProgramData ACLs, `pnputil` (+ `devcon` for root node) |
| `tools/paw_audio_shm_writer.cpp`, `tools/CMakeLists.txt` | User-mode synthetic PCM writer (sine/silence, duration) |
| `VERIFICATION.md` | Manual build/sign/install/runtime/uninstall test matrix |

## Prerequisites (for a developer who wants to take this further)

- Windows 10 (2004 / build 19041+, required by `ExAllocatePool2`) or Windows 11 x64 test machine (a VM is strongly recommended for
  test-signing), **Administrator** rights, **Visual Studio 2022** with Desktop
  C++ workload, a matching **Windows SDK + Windows Driver Kit (WDK)** and the
  **WDK Visual Studio extension** (provides the `WindowsKernelModeDriver10.0`
  toolset, `portcls.h` under `km\`, `inf2cat.exe`, `stampinf.exe` and
  `devcon.exe`).
- A code-signing certificate: self-signed test certificate for development
  (with `bcdedit /set testsigning on` + reboot, and Secure Boot disabled on
  many systems) or an EV/Attestation production certificate for release.

## Build, sign, install, test, uninstall

Run from `sinks\win-vmic` in PowerShell. Full checklist and expected results
are in [`VERIFICATION.md`](VERIFICATION.md).

```powershell
# 1. Build (fails with a clear WDK-missing error on a machine without the WDK).
#    Outputs: build\bin\phone_as_webcam_vmic.sys, .inf and paw_audio_shm_writer.exe
powershell -ExecutionPolicy Bypass -File .\build.ps1 -Configuration Release -Clean

# 2. Sign (test-signing example; requires a code-signing cert in Cert:\CurrentUser\My
#    or Cert:\LocalMachine\My with -MachineStore; no secrets are passed to scripts).
powershell -ExecutionPolicy Bypass -File .\sign.ps1 -TestSign -CertThumbprint <40-hex-thumbprint>
#    Production (after a real/attestation certificate is installed):
powershell -ExecutionPolicy Bypass -File .\sign.ps1 -CertThumbprint <40-hex-thumbprint> -MachineStore -TimestampUrl https://<timestamp-server>

# 3. Test-signing prerequisites (MANUAL, elevated, once per test machine):
#    - export the public test cert (.cer) to build\certs\ and trust it, or let
#      install.ps1 do it explicitly with -TrustTestCertPath
#    - bcdedit /set testsigning on   (reboot; Secure Boot may need to be off)

# 4. Install (elevated PowerShell). Creates C:\ProgramData\phone-as-webcam\audio
#    with explicit ACLs, stages the package with pnputil, creates ROOT device.
powershell -ExecutionPolicy Bypass -File .\install.ps1
#    Optional explicit test-cert trust (public .cer under build\certs only):
#    powershell -ExecutionPolicy Bypass -File .\install.ps1 -TrustTestCertPath .\build\certs\paw_vmic_test.cer

# 5. Test without a phone (synthetic 440 Hz sine at 48 kHz mono):
.\build\bin\paw_audio_shm_writer.exe --seconds 15 --tone 440 --amplitude 8000
#    Select "phone-as-webcam Microphone" in Windows Sound / Sound Recorder and record.
#    With no writer running the capture must be silent.

# 6. Uninstall (elevated) — removes device, staged package and audio\ directory.
powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
#    Then optionally: bcdedit /set testsigning off  (reboot)
```

### Signing notes

- `sign.ps1` finds `signtool.exe` / `inf2cat.exe` in
  `Windows Kits\10\bin\<ver>\x64` or on `PATH`; `-SignToolPath` /
  `-Inf2CatPath` override. It signs the `.sys` first, builds the catalog with
  `inf2cat /driver:build\bin /os:10_X64` (adjust `-Os` for your WDK's valid
  list) and signs the `.cat`. It never runs `bcdedit`, never installs certs
  and never handles PFX passwords.
- To create a self-signed test certificate manually (example; private key
  stays in your user store, never commit it):
  `New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=phone-as-webcam Test Signing" -CertStoreLocation Cert:\CurrentUser\My`
  — then export the **public** `.cer` to `build\certs\` and trust it in
  `LocalMachine\Root` and `LocalMachine\TrustedPublisher` (or pass
  `-TrustTestCertPath` to `install.ps1`).
- `-TestSign` only prints reminders; the signed package is identical either
  way. Windows decides whether to accept it based on test-signing/trust or a
  production chain.
- Production release: sign with an EV/Attestation certificate (hardware token
  or cloud HSM flow; not scripted here), submit to Microsoft for
  attestation/WHQL signing, then distribute the signed package. Until then no
  signed driver exists in the repository.

## Host integration contract — host publisher implemented, GUI/CLI selection follow-up

The Rust host publisher is implemented in
`crates/phone-as-webcam-sinks/src/audio_shm.rs` and wired into the session
audio worker:

1. **[Done]** Decoded 48 kHz mono PCM is tapped before the output-device
   resampler (fixed 48 kHz mono s16 LE for the virtual microphone).
2. **[Done]** `AudioShmPublisher::create` requires the audio directory to exist
   (`PHONE_AS_WEBCAM_AUDIO_SHM_DIR` overrides for tools/tests; the installer
   creates `C:\ProgramData\phone-as-webcam\audio` with ACLs: interactive user
   Modify, SYSTEM full), creates a fresh uniquely named backing file of
   `64 + capacity*2` bytes, writes the v1 header, atomically publishes
   `phone_as_webcam_pcm_v1.current` (temp file + rename), writes each decoded
   block into the ring, then publishes `write_frame`. The host session enables
   it automatically when the directory exists, independent of `--audio-output`.
3. **[Done]** On drop the publisher marks `state = 0`, removes the pointer only
   if it still names its backing file, and removes the backing file. Stale
   files from crashes are cleaned on the next publisher create; readers
   validate names/headers and stay silent.
4. **[Follow-up]** Expose the native capture endpoint (`phone-as-webcam
   Microphone`) in device discovery/UI/CLI so the user can choose "Virtual
   microphone → phone-as-webcam Microphone" alongside speaker output and
   legacy cable routing; keep the Option A virtual-cable path intact.
5. **[Done]** Rust unit tests cover header/pointer creation, ring wrap,
   drop-oldest, stale cleanup and inactive drop in `audio_shm.rs`.

For synthetic testing without a phone or driver, use
`build\bin\paw_audio_shm_writer.exe` or the Rust publisher tests.

## Current gaps / TODO

- [ ] **Driver has never been compiled.** All `TODO(WDK)` items in
  `wave_rt_miniport.*`, `driver.cpp`, `paw_pcm_source.cpp`,
  `paw_kernel_alloc.h`, `driver.vcxproj` and `inf/phone_as_webcam_vmic.inf`
  need checking against the installed WDK (IUnknown/STDMETHODIMP signatures
  and `IID_*` names, `IMiniportWaveRT::Init` Port type, `IPort::Init`
  5-argument call, kernel `__try`/`__except` without C++ EH, placement-new
  helper, `FILE_OPEN_REPARSE_POINT`, `ObReferenceObjectByHandle`,
  System-process attach for section mapping).
- [ ] KS filter/pin descriptors and `DataRangeIntersection` are placeholders:
  the endpoint will not advertise/negotiate 48 kHz mono 16-bit PCM
  (`WAVE_FORMAT_PCM` or `WAVE_FORMAT_EXTENSIBLE`) until they are filled in and
  validated.
- [ ] A complete MMDevice capture endpoint usually needs a companion Topology
  filter (`KSNODETYPE_MICROPHONE`, `KSCATEGORY_TOPOLOGY`); this scaffold
  registers only the WaveRT subdevice. Validate whether Windows exposes the
  capture endpoint and friendly name without a topology subdevice, and whether
  the INF's `Include=ks.inf,wdmaudio.inf` / `Needs=` and AddInterface reference
  strings are right.
- [ ] Validate the WaveRT notification-event capture flow (and consider
  `IMiniportWaveRTInputStream::GetReadPacket` on Windows 10+), position
  semantics (`KSAUDIO_POSITION`), and whether `GetClockRegister` /
  `GetPositionRegister` returning `STATUS_NOT_SUPPORTED` is accepted.
- [ ] Validate kernel section mapping of the user-created backing file
  (`ZwCreateSection` / `ZwMapViewOfSection` with `NtCurrentProcess()` while
  attached to the System process) and keep it PASSIVE_LEVEL-only.
- [ ] Driver stop/restart/unload cleanup (adapter `PawPcmSource` teardown and
  re-start are not implemented in the scaffold) and Driver Verifier (audio
  rules) checks.
- [ ] INF validation with `chkinf`/`inf2cat` and a clean-VM install; confirm
  the friendly name in Sound/WASAPI is exactly `phone-as-webcam Microphone`;
  confirm root-device creation via `pnputil`/`devcon` (instance ID is assigned
  by Windows, e.g. `ROOT\MEDIA\0000`, and scripts locate it by hardware ID).
- [ ] Test-sign and hardware-verify on Windows 10 and Windows 11 (including
  Secure Boot / VBS environments), then production EV/WHQL signing.
- [x] Host PCM publisher (`AudioShmPublisher`) and automatic session mirror.
- [ ] GUI/CLI discovery and routing selection for the native capture endpoint
  (see above).
- [ ] Stereo capture variant (duplicate mono) if a target app cannot use mono.
- [ ] Per-device endpoints (`P.A.W: <device name>`) and multi-endpoint support
  for FR-005 are not designed here; the single fixed name/device is the
  scaffold's scope.
