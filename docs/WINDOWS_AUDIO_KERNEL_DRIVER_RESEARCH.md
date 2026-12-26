# Windows Audio Kernel Driver Research

Status: research snapshot (2026-12-20), updated 2026-12-26 after the signed
SAR v0.14.0 release. This document records the investigation of how phone
audio can become a system microphone on Windows, the options compared, the
current repository state, and the recommended direction. It is not a protocol
specification or a feature-request replacement; see
[`FEATURE_REQUESTS.md`](FEATURE_REQUESTS.md) for FR-002 and FR-005.

> Policy note: Microsoft signing/certification requirements and third-party
> licensing terms can change. Re-check the linked primary sources before making
> a purchase, submission or distribution decision.

## 1. The actual goal

The phone captures a microphone, encodes it as Opus over TCP, and the desktop
host decodes it to 48 kHz PCM. The last mile is making Windows and meeting
applications see that PCM as a microphone input device.

Two different problems are easy to mix together:

1. **Routing** — getting phone audio into a capture endpoint applications can
   select.
2. **Identity** — what that endpoint is called and who owns the driver.

They have very different costs.

### Why Windows makes this hard

Windows' audio device model (WASAPI / MMDevice) has no public user-mode API for
creating a virtual microphone endpoint. There is a user-mode virtual camera API,
but no equivalent for audio. A microphone endpoint must be created by a
kernel-mode audio driver (PortCls/WaveRT/AVStream or ACX). User-mode
applications can only consume endpoints or attach processing objects (APOs) to
an endpoint that already exists; they cannot create one.

Kernel drivers run with full privileges, so Windows enforces a strict trust
model:

- With **Secure Boot on**, Windows only loads kernel drivers signed by a
  certificate chaining to Microsoft's trusted driver roots.
- Self-signed or test-signed drivers require `testsigning` and **Secure Boot
  disabled** — not acceptable for normal users.
- The legitimate way for a new kernel driver to load on normal Windows 10/11
  is a **Microsoft-signed driver**: attestation signing or WHQL/HLCP through an
  EV certificate and Partner Center hardware dashboard.

In other words, "it is just a virtual microphone driver" is true from a feature
perspective, but Windows treats any new kernel audio driver as high-trust code.
That is the wall.

## 2. Options compared

| Path | Secure Boot on? | Branded endpoint? | User setup | Cost / effort | Risk |
|---|---|---|---|---|---|
| **A. Existing signed virtual cable (current primary)** | Yes | No — shows VB-Cable/VoiceMeeter name | Install signed cable once; select route in host; select cable mic in app | Free | Low; works today; depends on a third-party driver |
| **A+ Rename cable endpoints in registry** | Yes | Yes (display alias) | Same as A + run rename script | Free | Medium-low: unsupported hack, resets on driver reinstall/update, name matching must stay compatible; local/branding caveats |
| **B. License/bundle a signed virtual cable from a vendor** | Yes | Maybe/OEM depending on vendor | Bundle installer | License fee/negotiation | Low technical, procurement/licensing dependency |
| **C. Native clean-room driver + Microsoft attestation signing** | Yes | Yes — `phone-as-webcam Microphone` | Install package once | EV cert (~hundreds USD/yr) + Partner Center registration + submission; weeks | Medium-high engineering risk: driver runtime unverified; each build needs signing; no Windows Update distribution for attestation |
| **D. Native driver + WHQL/HLCP certification** | Yes | Yes + "Windows Certified" | Install package once | C + HLK test lab/submission | High effort; the path for certification and Windows Update |

### Notes on the options

- **A+ registry renaming** is distinct from user-controlled friendly names.
  Microsoft explicitly supports users renaming audio endpoints through the
  Windows Sound control panel (`mmsys.cpl` → endpoint → Properties → General);
  see [Friendly names for audio endpoint devices](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/friendly-names-for-audio-endpoint-devices).
  A script that edits endpoint registry keys is unsupported and fragile by
  comparison. Even a supported user alias can leave some applications showing
  the underlying adapter name.
- **Bundling or rebranding a vendor cable** is not just a technical download.
  VB-Audio's published distribution policy permits distributing standard
  VB-CABLE unchanged alongside freeware and commercial applications, including
  embedding it in an installer, subject to conditions such as visible
  attribution, preserving the donationware model, and giving users an
  opportunity to contribute. Professional deployments can require paid
  licensing, additional A+B/C+D packages are excluded, and their general terms
  contain distributor restrictions. Obtain written confirmation for the exact
  packaging arrangement before shipping. See [VB-Audio licensing](https://vb-audio.com/Services/licensing.htm)
  and [VB-Audio terms of use](https://shop.vb-audio.com/en/content/3-Terms-of-use).
- **C vs D — changing signing rules.** Microsoft
  [announced on 2026-12-18](https://techcommunity.microsoft.com/blog/hardware-dev-center/driver-certification-requirements-are-changing-attestation-signing-for-testing-w/4583417)
  that it plans to require HLK testing and WHCP signing for **new production
  driver submissions beginning in the second half of 2027**, including drivers
  distributed through independent installers. Attestation is being reserved for
  testing and pre-release validation; existing installed drivers remain valid.
  Future Windows client enforcement is still being finalized. Current
  [driver signing offerings guidance](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings)
  already reserves attestation for testing/pre-production use, with
  preproduction signing for specially provisioned lab machines.
- **Enrollment for C/D** requires an organization, an Entra global
  administrator, an authorized legal contact and an EV certificate; a valid EV
  certificate must remain associated with the account at submission time.
  Microsoft also accepts a registered Authenticode certificate for individual
  submissions. See
  [Hardware program registration](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/hardware-program-register)
  and [Code signing requirements](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/code-signing-reqs).
- **A note on direct installers.** The announced 2027 production signing change
  covers drivers distributed through your own installer, not only Windows
  Update.
- **Blocking the 2028 non-PnP transition.** The current INF
  ([`inf/phone_as_webcam_vmic.inf`](../sinks/win-vmic/inf/phone_as_webcam_vmic.inf))
  and PortCls initialization
  ([`src/driver.cpp`](../sinks/win-vmic/src/driver.cpp)) describe a
  root-enumerated PnP audio device. The separate 2028 non-PnP transition should
  not be assumed to apply without checking the specific rules.
- **HLK applicability.** Microsoft runs HLK against its own virtual audio
  sample (Sysvad). The exact applicable tests for our device and whether this
  implementation passes still require
  [HLK target discovery](https://learn.microsoft.com/en-us/windows-hardware/test/hlk/getstarted/step-5--select-target-to-test)
  on a lab machine. See the
  [Sysvad virtual audio driver sample](https://learn.microsoft.com/en-us/samples/microsoft/windows-driver-samples/sysvad-virtual-audio-device-driver-sample/).

### Evaluated third-party open-source option: Virtual-Audio-Driver

[`VirtualDrivers/Virtual-Audio-Driver`](https://github.com/VirtualDrivers/Virtual-Audio-Driver)
(MikeTheTech) was reviewed as a possible shortcut or starting point. It is a
Sysvad-derived WDM/PortCls WaveRT driver exposing a virtual speaker (`Virtual
Audio Driver by MTT`) and a virtual microphone (`Virtual Mic Driver by MTT`).
Original code is MIT-licensed; the Microsoft Sysvad sample portions are MS-PL
and the repository includes the required `THIRD_PARTY_NOTICES.md`.

Key findings (checked against source, the 25.7.14 release package and its
issue tracker on 2026-12-20):

- **It does not solve the Windows signing wall.** The 25.7.14 release is signed
  by the SignPath Foundation with a GlobalSign code-signing certificate.
  `signtool verify /pa` succeeds, but `signtool verify /kp` (kernel policy)
  fails: it is Authenticode-signed, not Microsoft attestation-signed. The README
  still requires test signing, and users report Code 52 on normal Secure Boot
  machines unless `testsigning` is enabled. The maintainer states in issue #15
  that they are stuck in Microsoft attestation and need funding to complete it.
  So it is in the same position as our Option B, not an alternative to it.
- **It is not a loopback microphone.** The capture path's `WriteBytes()` in
  `Source/Main/minwavertstream.cpp` zero-fills the capture buffer (silence);
  there is no path copying rendered speaker audio into the microphone endpoint.
  Issue #18 reports blank audio from the virtual mic. The README's "custom
  named pipes, shared memory buffers, direct integration" is offered as a paid
  custom build, not shipped in the open repository.
- **It is a separate device set, not a host-fed microphone.** There is no
  documented IPC contract in the repository for a host process to publish PCM
  into the mic; adding one would be our own work. The project does expose
  formats from 8 kHz to 192 kHz and a speaker/mic topology, which is useful as
  a reference for endpoint/format design.
- **Compatibility caveat.** The source INF targets `NT$ARCH$.10.0...22000`
  (Windows 11), while the README claims Windows 10 1903+; issue #23 reports the
  signed package fails on Windows 10 build 19045. The CI workflow also has
  workaround steps (placeholder `infverif.dll`, dummy ARM64 catalog) that are
  not a substitute for real driver validation.
- **Licensing and clean-room impact.** Because it is derived from Sysvad under
  MS-PL, adopting or copying its driver code into this MIT/Apache-2.0 project
  would require retaining MS-PL notices and reviewing compatibility with the
  project's clean-room policy. Using the prebuilt package would still fail
  Secure Boot without Microsoft signing and would not feed our PCM anyway.
- **Bottom line:** useful as a public reference for Sysvad-style endpoint
  topology and formats, and as evidence that SignPath OSS signing alone does
  not satisfy Windows kernel signing. It is not a usable drop-in virtual
  microphone for P.A.W. and does not change the Option A/B/C/D decision.

### Evaluated third-party open-source option: Synchronous Audio Router

[`eiz/SynchronousAudioRouter`](https://github.com/eiz/SynchronousAudioRouter)
(SAR) was reviewed next. It is the closest prior art to FR-005: a Windows
audio driver that lets a user-mode **host** create an unlimited number of
playback and recording endpoints at runtime with custom names, alongside an
ASIO driver that lets a DAW be that host.

Key findings (checked against the `vnext` source tree, tags, releases and
issue tracker on 2026-12-20):

- **Best architectural match so far for dynamic per-device endpoints.** The
  `driver/docs/behavior.md` specification (MIT-licensed, 2026) describes a
  generic host/endpoint model: the driver creates endpoints on request from a
  user-mode host; applications and the host exchange PCM through a shared
  memory section plus a register table and notification events; the driver
  never touches samples and the host is the clock. Endpoint names are supplied
  by the host (up to 63 UTF-16 chars), channel counts 1-32, integer PCM at a
  host-chosen sample rate/bit depth. That could support `P.A.W: <device>`
  capture endpoints for FR-005, with our host acting as the host instead of a
  DAW.
- **Microsoft-signed release published 2026-12-25; installed and minimal host
  spike passed on 2026-12-26.** `v0.14.0` ships
  `SynchronousAudioRouter-0.14.0.433-x64.msi` (GitHub release asset SHA-256
  `cc3a22c972927ce7c0773118d79ef2e0369b700d12607aebc77959c552255de6`), with a
  Rust driver rewrite under MIT and HLCP signing.
  - Offline package checks (2026-12-26): the downloaded MSI hash matches
    `SHA256SUMS.txt` and the GitHub release digest; the MSI Authenticode
    signature is valid for `Itty Bitty Binaries, Inc.` (timestamped
    2026-08-05); the extracted `SynchronousAudioRouter.cat` and
    `SynchronousAudioRouter.sys` both pass `signtool verify /kp /v` chaining to
    `Microsoft Windows Hardware Compatibility Publisher`.
  - Installed machine check (owner's Windows 11 Pro build 26120 x64): Secure
    Boot on, VBS running (`Win32_DeviceGuard` status 2, HVCI service 2), no
    `testsigning` in `SystemStartOptions`; `pnputil /enum-drivers` shows
    `synchronousaudiorouter.inf` v0.14.0.433/signer Microsoft Windows Hardware
    Compatibility Publisher, device `ROOT\MEDIA\0002` status OK, service
    `SynchronousAudioRouter` running. Installed
    `C:\Windows\System32\drivers\SynchronousAudioRouter.sys` passes
    `signtool verify /kp /v` and matches the release driver's 102,104-byte
    binary / Authenticode hash.
  - Throwaway host prototype (built only from the MIT `behavior.md`; kept
    outside the repository, not merged): opened the control interface
    unprivileged, set a 1 MiB / 10 ms / 48 kHz mono s16 layout, created
    named recording endpoints `P.A.W: Spike A` and `P.A.W: Spike B`, fed
    440 Hz / 880 Hz tones from the host tick, handled notification events,
    and closed the handle. Both endpoints appeared to Windows/DirectShow;
    `ffmpeg -f dshow` captured steady audio (A ~440 Hz, B ~880 Hz, ~8.5k
    peak, no silent 100 ms windows in 3.7 s captures while both existed);
    endpoint stream open/close was independent. Forced-kill of the host
    while capturing removed both endpoints without BSOD/stuck endpoints, no
    per-endpoint UAC; the DirectShow/ffmpeg capture process itself hung after
    endpoint withdrawal (needs a WASAPI/meeting-app follow-up check). Windows
    10 2004+ was not tested; the host tick was not latency-tuned.
  - Kernel driver is MIT (`driver/LICENSE`); user-space SAR (`SarAsio` etc.)
    is GPLv3 and was not used. Decision (2026-12-26): bundle the unmodified
    official `v0.14.0` MSI in the single P.A.W. Windows installer wizard;
    the wizard shows the upstream license/notices and sets up SAR for the
    user, so no separate manual SAR install is needed. Packaging must pin and
    verify the official MSI/driver signatures, preserve all notices, mirror
    the exact `v0.14.0` source archive, and keep the host decoupled from
    GPLv3 `SarAsio`; see [`packaging/windows/README.md`](../packaging/windows/README.md).
    Workspace `Cargo.toml` license metadata was aligned to `GPL-3.0-only`
    (matching root `LICENSE`). Older unsigned `v0.13.2` (test-signing) and
    `v0.13.1` remain rejected; issue #120 closed as completed after v0.14.0.
- **The signed target requires Microsoft HLCP/attestation, which SAR completed.**
  `BUILDING.md` describes the EV certificate + Partner Center signing flow;
  SAR's signed release proves the path is practical for a small project, but
  adopting their signed release makes us depend on their release cadence and
  installer. We would not own the driver or its signing identity.
- **The host contract is real work.** To use SAR without a DAW, P.A.W. would
  have to implement the SAR host side: open the control interface, negotiate
  the buffer layout, allocate/map the shared section, maintain the register
  table, handle notification events, create/remove endpoints and keep the
  audio clock running. That is simpler than writing a kernel driver and does
  not require our own EV certificate, but it is a substantial user-mode
  project with its own compatibility and failure-mode risks. The reference
  host implementation (`SarAsio`) is GPLv3; the kernel driver and behavior
  spec are MIT, so we would implement our own host from the MIT spec rather
  than copy GPLv3 code. The `SarConfigure`/installer path and the README's
  ASIO/DAW workflow are aimed at DAW users, not an embeddable webcam host.
- **Platform limits.** The vnext driver is x64, Windows 10 2004+ and Windows
  11 only (no ARM64 yet). The signed MSI installer requires administrator
  approval; endpoint lifetime and audio routing are tied to the host process.
  The physical-ASIO-clock requirement in the SAR README is a property of the
  SAR ASIO plugin use case, not a hard requirement of the driver itself, but
  our host would still need to provide a correct clock/buffer schedule.
- **Bottom line:** SAR **passed the feasibility spike** on 2026-12-26: the
  Microsoft-signed v0.14.0 installed under Secure Boot + VBS/HVCI and a
  clean-room host prototype created, fed, and destroyed named recording
  endpoints that a real DirectShow consumer captured. FR-005A now defines the
  production host client, single-installer bundling, endpoint naming/lifecycle,
  and automated verification plan. Owner decision: once SAR is signed off as
  reliable (automated checks + manual Discord test), SAR is the **sole**
  Windows virtual-microphone path with **no Option A/VB-Cable fallback** at
  runtime. It is still pending implementation/sign-off, not yet a dependency.

### Evaluated option: local USB/IP + UAC 1.0 virtual USB microphone

An alternative architecture avoids writing/attesting our own audio driver
entirely: run a local user-mode USB/IP server on `127.0.0.1` that emulates a
standard **USB Audio Class 1.0 microphone** with custom `iProduct` /
`iInterface` strings (for example `P.A.W: Pixel 8`), and attach it through
[`vadimgrn/usbip-win2`](https://github.com/vadimgrn/usbip-win2). Windows binds
its inbox `usbaudio.sys` class driver; no custom kernel audio driver is needed.

This is credible, not merely theoretical:

- usbip-win2 is BSD-2-Clause (driver and userspace) and ships Microsoft-signed
  drivers: `0.9.7.3` was WHLK-certified for x64, later releases are
  attestation-signed, and `0.9.8.1` (2026-09-27) supports Windows 10 x64 1903+
  and Windows 11 ARM64. The README states Secure Boot works with the signed
  releases; test signing is only needed for CI builds. Source/docs:
  [README](https://github.com/vadimgrn/usbip-win2#readme).
- Loopback `usbip attach -r 127.0.0.1` is already used with a user-space
  emulated composite UAC1 device: issue #181 describes a user-space DualSense
  (UAC1 audio control + ISO audio OUT/IN + HID) attached over loopback, with
  Windows binding `usbaudio.sys` (`wdma_usb.inf`) under Windows 11, Secure Boot
  and HVCI. Issue #207 confirms UAC1 audio works with the usbip2 filter's
  `QueryBusTime` answered.
- USB Audio Class 1.0 is simple enough for a microphone-only device: standard
  AudioControl + AudioStreaming interfaces, 48 kHz mono 16-bit PCM, one
  isochronous IN endpoint, standard class requests, and Windows inbox
  `usbaudio.sys` binding. Each attached USB device gets its own `iProduct`
  string and unique serial; multiple virtual microphones can coexist, which
  directly fits FR-005's per-device `P.A.W: <device name>` requirement without
  our own Microsoft attestation.

Important caveats and gates:

- **The signed release is currently behind develop on safety/audio fixes.**
  `0.9.8.1` has a confirmed `PFN_LIST_CORRUPT (0x4E)` BSOD in the IN receive
  path (issue #209, fixed only on `develop`), and audio-related fixes from
  #200 (`QueryBusTime` frame epoch for isochronous audio) and #203 (control IN
  short data) landed on `master` on 2026-11-08, after the `0.9.8.1` release.
  The maintainer indicated the next release is likely in January 2027. Do not
  ship on `0.9.8.1` for this use case; wait for a signed release containing
  #200/#203/#209 and retest.
- **Still a kernel-mode dependency with a large blast radius.** usbip-win2 is a
  UDE USB host controller + companion filter driver (`usbip2_ude` +
  `usbip2_filter`). Its default filter package is a device-specific Extension
  INF matching the shared hardware ID `USB\ROOT_HUB30`, **not** a class-wide
  upper filter; because every USB 3.0 root hub exposes that HWID, the package
  still binds to all physical and virtual root hubs, which is why the default
  installer restarts all USB 3.0 hubs. At runtime the filter checks
  `is_above_vhci` and passes physical hubs through, but install/removal and
  PnP restarts still touch them. HIDMaestro demonstrates a narrower approach:
  reuse the official signed `usbip2_filter.sys` as a pinned-hash service listed
  in `UpperFilters` of **only** its own virtual root hub, restarting only that
  hub once when no device is attached (HIDMaestro issue #76 fix). That avoids
  knocking physical peripherals offline, but it is an unofficial installation
  path (do not modify/re-sign the driver binary; preserve/verify its Microsoft
  signature and hash, and test uninstall/upgrade). If we use the official
  installer, expect the all-USB-3-hub restart; if we scope it ourselves, budget
  for installer validation. Either way driver bugs can bugcheck the machine —
  it is a dependency we track, not our own driver to certify.
- **"Tiny TCP server" understates the work.** We would implement the USB/IP
  1.1.1 protocol (DEVLIST/IMPORT/SUBMIT/UNLINK, ISO packet descriptors) plus a
  UAC1 USB device stack, class requests, endpoint scheduling, and a jitter
  buffer/drift clock at 1 ms USB frames. It is all user mode and Rust, but it
  is a real subsystem, not a weekend adapter.
- **ISO IN URB pacing and the `QueryBusTime` 20 ms drain trap.** Windows
  `usbaudio.sys` pipelines isochronous IN URBs (roughly 20 ms of 1 ms frames).
  First, the usbip2 root-hub filter must be present on the virtual host
  controller so `QueryBusTime` is answered; without it, issue #207 / HIDMaestro
  #76 measured `usbaudio.sys` draining/refilling endpoints in 20 ms bursts
  (the ultimate cause there was the missing filter, not TCP timing). Second,
  our USB/IP server must still **pace ISO URB completions to real wall-clock
  1 ms USB frame intervals** (honoring `start_frame` / packet windows) rather
  than returning each URB as soon as it arrives over loopback TCP; fill empty
  jitter-buffer slots with zero-filled silence frames. Process control/bulk
  submissions asynchronously while ISO completions are waiting, and implement
  UNLINK cancellation so a pending ISO URB cannot stall the connection. Use
  usbip-win2's `--receive-mode=low-latency` option if needed and validate with
  a sustained capture test.
- **Audio timing/quality must be measured locally.** Loopback avoids network
  latency, but Windows URB scheduling, 1 ms ISO packets, TCP scheduling and
  host decode jitter need a sustained capture test (dropouts, latency, CPU).
  Do not assume a UAC1 microphone built from a naive datagram loop will be
  glitch-free.
- **Naming/lifecycle must be verified on Windows.** `wdma_usb.inf` /
  `usbaudio.sys` typically derives the recording endpoint name as
  `<Input Terminal or interface name> (<USB iProduct>)`, e.g.
  `Microphone (P.A.W: Pixel 8)`; setting the UAC1 Input Terminal `iTerminal`
  string equal to `iProduct` may duplicate it (`P.A.W: Pixel 8 (P.A.W: Pixel
  8)`), so test `iTerminal = 0` vs a distinct terminal string. Confirm exact
  formatting across Windows 11 Sound Settings, Device Manager, WASAPI, and
  Chromium/Electron/Zoom pickers during the spike. Keep serials unique and
  stable (usbip-win2 limits the attach serial override to 15 alphanumeric
  ASCII characters), and test detach/reattach cleanup, endpoint
  re-enumeration, and two simultaneous virtual microphones. Current vhci
  device ACL comments indicate attach may not require UAC elevation, but
  verify on the target release. Bundling or reusing usbip-win2 requires BSD-2
  attribution/notice and its own admin/reboot UX.
- **Decision:** keep it as a serious **Option F prototype** gated on the next
  signed usbip-win2 release (expected after January 2027), alongside the SAR
  0.14.0+ spike. It could satisfy FR-005 branding and per-device isolation
  without our own driver, but it does not replace Option A until a clean
  Windows 11 Secure Boot + real-app + stability test passes.

## 3. Current reality in the repository

- **Option A (shipped):** the host routes decoded PCM through `cpal` into an
  existing Windows-signed virtual audio cable's **render** endpoint (`CABLE
  Input`), the cable driver loops it to its **capture** endpoint (`CABLE
  Output`), and the meeting app selects `CABLE Output` as its microphone.
  - Works with Secure Boot on; no signing, no certificate.
  - The repository added cable detection, `Microphone: <render> → <capture>`
    labels, one-click **Use as microphone**, persistence, CLI hints and setup
    guidance.
  - Detection lives in
    [`crates/sinks/src/audio.rs`](../crates/sinks/src/audio.rs);
    persistence/fallback in
    [`crates/ui/src/controller.rs`](../crates/ui/src/controller.rs).

- **Option B (experimental, built but not usable):**
  [`sinks/win-vmic`](../sinks/win-vmic/README.md) is our clean-room WDM
  PortCls/WaveRT + Topology capture driver exposing `phone-as-webcam
  Microphone`.
  - It compiles against the NuGet WDK with `/W4 /WX`, passes `inf2cat`, and is
    test-signed locally.
  - It has **never been loaded, installed, or tested** on this machine (Secure
    Boot on, non-elevated shell). The runtime sections of
    [`VERIFICATION.md`](../sinks/win-vmic/VERIFICATION.md) are unexecuted.
  - It cannot load on retail Secure Boot machines without a Microsoft
    signature.

### FR-005 requirement gap

The repository adds a third requirement beyond "a working microphone": FR-005
calls for at least two phones to have independently named, isolated
microphones, e.g. `P.A.W: <device name>` per device
([`FEATURE_REQUESTS.md`](FEATURE_REQUESTS.md), FR-005.7/FR-005.11). A single
third-party virtual cable cannot provide automatically created per-device
endpoints, and the current experimental driver exposes only one fixed endpoint
with a fixed name/device. It was not designed for multi-endpoint support.

## 4. Findings from verification on this machine

These findings come from host audio enumeration, synthetic name tests against
the actual Rust matching code, source review and Microsoft InfVerif. No audio
was recorded and no Windows settings were changed during the research.

### 4.1 This PC's current audio configuration

Using the host's `audio-devices` enumeration (device metadata only):

| Endpoint | Observed status |
|---|---|
| `CABLE In 16ch` | Detected, 2ch, 48000 Hz |
| `CABLE Input` | Detected, 2ch, 48000 Hz, **default playback**, tagged `[microphone]` |
| `CABLE Output` | Successfully paired as the meeting-app microphone |
| Communications playback | Separate endpoint |

Windows reports a separate communications playback device, so the default
playback cable alone does not determine what a particular call uses. There is
still an important problem: **VB-CABLE currently receives default desktop
playback**. Applications using that default could send music, notifications or
other sounds into the meeting microphone.

Intended configuration:

```text
Phone microphone
       │
       ▼
 P.A.W. Host ──► CABLE Input ──► CABLE Output ──► Meeting microphone

 Windows audio ─────────────────► Headphones
 Meeting audio ─────────────────► Headphones
```

Keep VB-CABLE dedicated to phone audio. The research left the settings
unchanged.

### 4.2 Pairing/detection gaps in Option A

`pair_capture_for_output` normalizes case/whitespace and matches either an
exact normalized capture name or a whole-word `Input` ↔ `Output` swap. The
capture endpoint must also look like a virtual cable for the target to be
classified as microphone-capable.

Synthetic-name results against the actual implementation:

| Playback name | Recording name | Detected |
|---|---|---|
| `CABLE Input` | `CABLE Output` | ✅ |
| `CABLE Input` | `P.A.W. Microphone` | ❌ |
| `P.A.W. CABLE Input` | `P.A.W. CABLE Output` | ✅ |
| `P.A.W. Input` | `P.A.W. Output` (no vendor info) | ❌ |

This creates two real gaps:

- A **capture-only rename** (for example renaming the recording side to
  `P.A.W. Microphone`) defeats automatic pairing.
- **Newer Voicemeeter names** such as `Out B1` defeat the Input/Output swap
  logic.

Windows permits independent playback and recording names, so symmetric naming
is a workaround rather than a requirement Windows imposes. A user-controlled
alias can solve a personal naming requirement, but some applications may still
show the underlying adapter name.

### 4.3 Saved-route fallback can send audio to the wrong device

The research confirmed a missing saved cable can send audio to the default
output on the next connection. In
[`controller.rs`](../crates/ui/src/controller.rs):

- `refresh_audio` replaces an unavailable `AudioChoice::Device(name)` with
  `AudioChoice::Default`.
- `restore_audio_choice` does the same when a saved device is not found.

If the saved device was a virtual cable microphone route, falling back to
`System default` could route phone audio to speakers (or to another endpoint
without a paired capture side) instead of degrading to "not routed". **Fixed:**
the host now shows **Not routed**, keeps the saved file for automatic restoration
when the endpoint returns, and persists stable endpoint IDs.

### 4.4 Option A polish gaps identified (implemented in the current Windows phase)

- Persist render and capture endpoint **IDs** independently, with names used
  for display; `cpal` 0.18.2 exposes device IDs and Windows endpoint IDs survive
  friendly-name renames.
- Support manual pairing when automatic detection fails (`Pair capture
  manually`, stored in `audio-pairings.txt`).
- Warn when a microphone cable is also the default playback device (GUI and
  `audio-devices` CLI).
- Prevent a missing saved microphone route from automatically falling back to
  speakers.
- Recognise renamed `phone as webcam playback` ↔ `phone as webcam microphone`
  endpoints (including bare names without the VB-Audio adapter suffix) while
  keeping full support for the baseline `CABLE Input`/`CABLE Output` pair.
- Ship the optional official VB-CABLE package in `packaging/windows/` behind
  explicit consent + attribution, with an elevated, backed-up and reversible
  registry rename helper; written VB-Audio confirmation remains a release gate.
- Still open: an explicit capture-side microphone test in the GUI and real-app
  verification on a clean Windows 11 VM.

### 4.5 Native driver readiness findings (Option B)

Purchasing an EV certificate today would be premature. Beyond never having
been loaded, the current driver has known engineering gaps:

- **Device stop/restart is unfinished.**
  [`driver.cpp`](../sinks/win-vmic/src/driver.cpp) explicitly notes that
  stop/restart is not implemented; starting while a previous PCM source exists
  fails cleanly. The [README](../sinks/win-vmic/README.md) lists adapter
  teardown/re-start as an open item.
- **PCM synchronization needs attention.** The Rust publisher in
  [`audio_shm.rs`](../crates/sinks/src/audio_shm.rs) uses
  ordinary file writes (`seek` + `write_all`) while the driver maps the backing
  file (`ZwMapViewOfSection` in
  [`paw_pcm_source.cpp`](../sinks/win-vmic/src/paw_pcm_source.cpp)). Microsoft
  does not guarantee coherence between file access and a mapped view; see
  [MapViewOfFile remarks](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-mapviewoffile).
- **Package isolation needs improvement.** Microsoft InfVerif 10.0.26100.6584
  was run against the current INF:
  - `/h`, `/h /rulever 25h2`, and `/h /rulever vnext` passed.
  - `/w` failed with error 1322 because the package uses DIRID 12
    (`DefaultDestDir = 12`, `ServiceBinary = %12%\...`).
  - Microsoft currently allows that exception under `/h` and recommends moving
    to DIRID 13. See [InfVerif `/h`](https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/infverif_h).
- **Runtime remains unverified.** Driver installation, endpoint enumeration,
  WaveRT capture flow, kernel section mapping under load, Driver Verifier,
  stop/restart, uninstall and the Windows 10/11 + Secure Boot/VBS matrix have
  not been run. See [`VERIFICATION.md`](../sinks/win-vmic/VERIFICATION.md).

These are manageable engineering problems, but they show why signing should
follow validation rather than precede it. A driver bugcheck in real users'
calls would be a support problem; test-signing locally is only for development.

## 5. How to think about the decision

Separate the two questions.

### Question 1: Do users need a *branded* microphone name, or just a working microphone?

- **Working microphone is the requirement:** Option A is already the pragmatic
  answer. Users install one signed virtual cable, the host detects it, one
  click routes it, and they pick the cable's capture endpoint in the meeting
  app. Secure Boot stays on; no certificate or driver maintenance is needed.
- **Branded name is the requirement:** either alias it locally (support the
  documented user-controlled alias; avoid registry scripts), or go native
  (Option C/D), which is a real product investment.

### Question 2: Is a third-party virtual cable acceptable as a dependency?

- **Yes:** Option A is done. Polish onboarding (download link/instructions,
  detect when missing, explain the two selections), fix the detection and
  fallback gaps above, and consider an optional integrated installer under the
  vendor's terms.
- **No — zero dependency, branded endpoint and one-click install are required:**
  only a Microsoft-signed native driver gets there. That is a funded,
  ongoing project:
  - budget the EV certificate and Partner Center account,
  - get a real Windows test environment/VM to validate the driver (test-signing
    locally is development-only; end users never disable Secure Boot),
  - submit and validate the Microsoft-signed package,
  - repeat signing for each release,
  - pursue HLK/WHCP certification if Windows Update or enterprise distribution
    is required (and likely for new production submissions from 2H 2027).

### Question 3: What about per-device microphones (FR-005)?

- A single third-party cable cannot provide independently named, isolated
  capture endpoints per phone.
- Satisfying FR-005 therefore either needs a multi-endpoint signed virtual
  audio driver (native Option C/D, or an OEM/vendor driver that supports
  programmable multi-endpoint naming), or an explicit documented limitation if
  FR-005 ships camera endpoints first.
- If an OEM candidate is evaluated, require a demonstration of two simultaneous
  phones, independent mute, branded endpoint names, reconnect behavior and
  Secure Boot compatibility, and get actual licensing/certification costs
  before comparing with native development.

## 6. Recommended plan

### Phase 1 — Make the existing solution dependable (no kernel work)

1. Persist render and capture endpoint IDs independently, with names for
   display.
2. Support manual pairing when automatic detection fails (including renamed
   capture endpoints and newer Voicemeeter names).
3. Warn when a microphone cable is also the default playback device.
4. Prevent a missing saved microphone route from falling back to speakers
   automatically.
5. Add an explicit microphone test that verifies the capture side.
6. Investigate optional VB-CABLE installation under the vendor's distribution
   terms, with written confirmation for the exact packaging arrangement.

### Phase 2 — Evaluate the commercial/OEM alternative

1. Require an OEM candidate to demonstrate two simultaneous phones,
   independent mute, branded endpoint names, reconnect behavior and Secure Boot
   compatibility.
2. Get actual licensing and certification costs before comparing them with
   native development.

### Phase 3 — Decide whether driver ownership is worth it

If zero third-party dependency remains a fundamental product requirement,
pursue the native driver with:

- a dedicated validation environment (clean Windows 10/11 VMs, Driver
  Verifier, audio DDI checks, test-signing with Secure Boot disabled only for
  development),
- a multi-endpoint design for FR-005,
- HLK testing and WHCP certification,
- Microsoft attestation/preproduction signing only where permitted;
  preproduction signing is limited to specially provisioned test machines with
  Secure Boot enabled.

## 7. Recommendation

For an independent, open-source project like P.A.W.:

| Investment | Decision |
|---|---|
| Existing signed cable support (Option A) | **Continue** |
| Supported user-controlled aliases | **Allow** |
| Registry modification scripts | **Avoid** |
| Optional integrated cable installation | **Investigate under vendor terms** |
| Programmable OEM SDK / vendor driver | **Evaluate for FR-005** |
| Native driver development (Option B) | **Retain as experimental** |
| Third-party OSS driver (Virtual-Audio-Driver) | **Reference only; not a signing shortcut** |
| Third-party OSS driver (Synchronous Audio Router) | **Gated spike passed feasibility 2026-12-26 on signed v0.14.0; FR-005A written (sole Windows mic path after sign-off, no Option A fallback); implementation + automated tests + manual Discord sign-off + bundled-MSI wizard pending (§8/§9)** |
| Purchasing an EV certificate | **Defer until the driver is validated** |
| Disabling Secure Boot for users | **Reject** |

The most valuable distinction is between **owning the user experience and
owning the kernel driver**. The user experience can be improved substantially
today via Option A polish and supported aliases. Owning the kernel driver
becomes worthwhile when independent, automatic, per-phone microphones justify
its ongoing cost.

## 8. Targeted feasibility spike: Synchronous Audio Router (gated on signed 0.14.0+)

**Status: feasibility spike passed on the owner's Windows 11 machine
(2026-12-26); follow-up sub-FR written as FR-005A; implementation and
sign-off pending.** Microsoft-signed SAR `v0.14.0` was published on
2026-12-25, installed with Secure Boot on / VBS + HVCI running / no
testsigning, and the clean-room host prototype created and fed named recording
endpoints that `ffmpeg -f dshow` captured (see evaluation and §9). FR-005A in
[`FEATURE_REQUESTS.md`](FEATURE_REQUESTS.md) defines the host client,
per-device control-handle lifecycle, installation wizard/licensing flow and
no-fallback decision. Remaining before SAR is a shipping dependency: implement
FR-005A; automated latency/glitch soak and Windows 10 2004+ / Windows 11
Secure Boot install-upgrade-uninstall VM tests; WASAPI/meeting-app plus
owner's manual Discord sign-off; and implement the bundled-MSI wizard with
notices/source mirror (see [`packaging/windows/README.md`](../packaging/windows/README.md)).
Do not merge the throwaway spike prototype.

### Gate (all must be true before starting)

- An official SAR release `0.14.0` or later with a **downloadable Windows x64
  driver/installer artifact** is actually published (not just a `vnext` version
  string, README claim, source tag, or CI workflow). **MET 2026-12-25:**
  `v0.14.0` ships `SynchronousAudioRouter-0.14.0.433-x64.msi`; MSI hash,
  Authenticode signer and extracted catalog/driver kernel-policy signature were
  checked offline on 2026-12-26.
- On a clean Windows 11 x64 machine with **Secure Boot and VBS/HVCI enabled**,
  the released driver installs and enumerates without `testsigning`, without
  disabling Secure Boot, and without Code 52. Verify the package with kernel
  policy (`signtool verify /kp /v` on the driver binaries/catalog, plus
  `pnputil /enum-drivers`), not only `verify /pa`. **Offline signature check
  passed; clean-machine install still NOT DONE.**
- Record the exact release version/date, artifact SHA-256 and signer; confirm
  the driver and behavior specification remain MIT-licensed and usable
  without copying GPLv3 `SarAsio` code; check redistribution/installer terms
  before proposing any bundled dependency.

### Spike scope (time-boxed prototype, throwaway code)

1. **Environment:** clean Windows 11 22H2+ x64 VM or physical machine with
   Secure Boot + VBS/HVCI, plus a Windows 10 2004+ check if practical (SAR
   vnext is x64 only; no ARM64). Record OS build and SAR artifact hash.
2. **Install:** run the signed SAR MSI as administrator; verify driver
   signature/policy and whether a reboot is required; note the one-time admin
   setup and any UAC prompts when endpoints are created later.
3. **Minimal host client:** implement from the MIT `driver/docs/behavior.md`
   specification (never copy `SarAsio`): open the control interface, negotiate
   the buffer layout, map the shared section/register table, handle
   notification events, create one recording endpoint with a custom name
   (within the 63 UTF-16-char limit) and feed 48 kHz mono PCM16 — first a test
   tone, then the host's decoded phone PCM.
4. **End-to-end verification:** confirm the endpoint appears in Windows Sound
   and at least one real consumer (OBS/Audacity/recorder/browser or a
   conferencing app) captures intelligible audio; check latency, glitches,
   clock/drift behavior under the host-as-clock model, and CPU/memory.
5. **Lifecycle and FR-005 proxy:** remove/stop the endpoint when the host
   exits; test host crash, restart, and orphan cleanup; create **two
   simultaneous differently named endpoints** (for example
   `P.A.W: Device A` / `P.A.W: Device B`), send independent audio to each and
   verify independent capture/mute. This is the minimum FR-005.7/FR-005.11
   proxy.
6. **Limits and cleanup:** record x64/Windows-version restrictions, admin
   requirements, endpoint visibility across apps, and driver uninstall/update
   behavior. Restore the test machine state and remove the prototype.

### Go/no-go criteria

- **GO:** signed 0.14.0+ installs under Secure Boot + VBS/HVCI; the minimal
  host creates/feeds/destroys a named recording endpoint; a real app captures
  the PCM; two simultaneous named endpoints work independently; host crash
  does not leave stuck endpoints or blue-screen; no per-endpoint UAC; licence
  terms are compatible; latency/glitches are acceptable.
- **NO-GO:** no signed release artifact, signature fails kernel policy, Secure
  Boot/testsigning changes required, host contract cannot be implemented from
  the MIT spec without GPLv3 code, endpoint lifecycle is unreliable, or the
  dependency/redistribution terms are unacceptable.
- **Outcome:** on **GO**, FR-005A was written on 2026-12-26 to replace the
  native multi-endpoint microphone plan with a SAR host client and record the
  user-facing setup/licence dependency. Owner decision: after SAR passes the
  automated latency/glitch and Windows 10/11 install tests plus the manual
  Discord sign-off, SAR is the sole Windows virtual-microphone path with no
  Option A/VB-Cable runtime fallback (missing/broken SAR shows an actionable
  error). On NO-GO, keep SAR as reference architecture only, keep Option A
  primary, and keep native Option B experimental. Do not merge the spike
  prototype into the host.

### Non-goals

- No use of the unsigned `v0.13.2` or older SAR release; no test-signing or
  Secure Boot changes; no copying GPLv3 `SarAsio`; no kernel driver work for
  this spike; no change to Option A.

## 9. Verification record and limitations

During the SAR spike (2026-12-26, throwaway prototype outside the repository):

- Offline artifact checks: MSI SHA-256 matched release digest/sums; MSI
  Authenticode signer `Itty Bitty Binaries, Inc.`; extracted catalog and
  driver passed kernel-policy `signtool verify /kp /v` (Microsoft Windows
  Hardware Compatibility Publisher).
- Owner's installed machine (Windows 11 Pro 26120 x64): Secure Boot on, VBS
  status 2, HVCI service running, no testsigning; installed driver matched
  the release binary and passed `signtool verify /kp /v`; PnP device OK;
  `SynchronousAudioRouter` service running.
- Clean-room host prototype from MIT `behavior.md` (not merged): created
  recording endpoints `P.A.W: Spike A` / `P.A.W: Spike B`; notification
  events delivered/signaled; `ffmpeg -f dshow` captured steady 440 Hz /
  880 Hz tones (~8.5k peak, 0 near-silent 100 ms windows) on both endpoints
  independently; host tick 10 ms with 40 ms client buffer; no per-endpoint
  UAC.
- Forced host kill during capture removed the endpoints and left the system
  healthy; the ffmpeg DirectShow capture process hung after endpoint
  withdrawal (follow-up to check WASAPI/meeting-app behavior). Windows 10
  2004+ not tested; uninstall/update not tested (to avoid disturbing the
  installed driver); installer redistribution terms not decided.

During the research (before this document was added):

- The existing cable classification/unit tests and all 20 UI model tests
  passed.
- Synthetic endpoint names were tested against the actual Rust pairing
  implementation.
- The installed audio endpoints were enumerated with the host's
  `audio-devices` command using device metadata only; no audio was recorded.
- The INF was checked with Microsoft InfVerif (`/h`, `/h /rulever 25h2`,
  `/h /rulever vnext`, `/w`); no driver installation, edits to driver source,
  or runtime testing took place.
- Windows audio settings were left unchanged. No repository files were changed
  at that time (the working tree was clean); this document records the
  findings afterward.
- Real meeting-app audio capture through the cable and native driver runtime
  remain unverified.

## 10. References

- [Microsoft: Friendly names for audio endpoint devices](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/friendly-names-for-audio-endpoint-devices)
- [Microsoft: Audio endpoint stable ID property](https://learn.microsoft.com/en-us/windows/win32/coreaudio/pkey-audioendpoint-stableid)
- [Microsoft: MapViewOfFile remarks](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-mapviewoffile)
- [Microsoft: Driver certification requirements are changing (2026-12-18)](https://techcommunity.microsoft.com/blog/hardware-dev-center/driver-certification-requirements-are-changing-attestation-signing-for-testing-w/4583417)
- [Microsoft: Driver signing offerings](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings)
- [Microsoft: Hardware program registration](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/hardware-program-register)
- [Microsoft: Code signing requirements](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/code-signing-reqs)
- [Microsoft: InfVerif `/h`](https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/infverif_h)
- [Microsoft: Sysvad virtual audio device driver sample](https://learn.microsoft.com/en-us/samples/microsoft/windows-driver-samples/sysvad-virtual-audio-device-driver-sample/)
- [Microsoft: HLK — select target to test](https://learn.microsoft.com/en-us/windows-hardware/test/hlk/getstarted/step-5--select-target-to-test)
- [VB-Audio: Licensing](https://vb-audio.com/Services/licensing.htm)
- [VB-Audio: Terms of use](https://shop.vb-audio.com/en/content/3-Terms-of-use)
- [VirtualDrivers/Virtual-Audio-Driver (GitHub)](https://github.com/VirtualDrivers/Virtual-Audio-Driver)
- [Virtual-Audio-Driver 25.7.14 signed release](https://github.com/VirtualDrivers/Virtual-Audio-Driver/releases/tag/25.7.14)
- [Virtual-Audio-Driver issue #15 — driver signature problem](https://github.com/VirtualDrivers/Virtual-Audio-Driver/issues/15)
- [Virtual-Audio-Driver issue #18 — blank audio from virtual mic](https://github.com/VirtualDrivers/Virtual-Audio-Driver/issues/18)
- [Virtual-Audio-Driver issue #23 — signed driver build restriction](https://github.com/VirtualDrivers/Virtual-Audio-Driver/issues/23)
- [eiz/SynchronousAudioRouter (GitHub)](https://github.com/eiz/SynchronousAudioRouter)
- [SynchronousAudioRouter releases](https://github.com/eiz/SynchronousAudioRouter/releases)
- [SynchronousAudioRouter v0.14.0 — Microsoft-signed release](https://github.com/eiz/SynchronousAudioRouter/releases/tag/v0.14.0)
- [SynchronousAudioRouter BUILDING.md — signing and release flow](https://github.com/eiz/SynchronousAudioRouter/blob/vnext/BUILDING.md)
- [SynchronousAudioRouter driver behavioral specification](https://github.com/eiz/SynchronousAudioRouter/blob/vnext/driver/docs/behavior.md)
- [SynchronousAudioRouter issue #86 — SAR still unsigned](https://github.com/eiz/SynchronousAudioRouter/issues/86)
- [SynchronousAudioRouter issue #120 — signed driver update request](https://github.com/eiz/SynchronousAudioRouter/issues/120)
- [vadimgrn/usbip-win2 — USB/IP client for Windows](https://github.com/vadimgrn/usbip-win2)
- [usbip-win2 release 0.9.8.1](https://github.com/vadimgrn/usbip-win2/releases/tag/v.0.9.8.1)
- [usbip-win2 issue #181 — loopback UAC1 composite audio device and usbaudio.sys](https://github.com/vadimgrn/usbip-win2/issues/181)
- [usbip-win2 issue #207 — UAC1 isochronous audio over usbip2_ude](https://github.com/vadimgrn/usbip-win2/issues/207)
- [usbip-win2 issue #209 — 0.9.8.1 PFN_LIST_CORRUPT fix on develop](https://github.com/vadimgrn/usbip-win2/issues/209)
- [HIDMaestro issue #76 — 20 ms `usbaudio.sys` drain cadence and the missing root-hub filter](https://github.com/hifihedgehog/HIDMaestro/issues/76)
- [USB/IP protocol documentation](https://www.kernel.org/doc/html/latest/usb/usbip_protocol.html)
- Repository: [`sinks/win-vmic/README.md`](../sinks/win-vmic/README.md) and [`VERIFICATION.md`](../sinks/win-vmic/VERIFICATION.md)
- Repository: [`docs/FEATURE_REQUESTS.md`](FEATURE_REQUESTS.md) (FR-002, FR-005)
