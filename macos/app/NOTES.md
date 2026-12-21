# Outpaw Webcam.app (macOS AppKit front-end) — notes

Native, programmatic AppKit front-end for the bundled Rust host CLI
`phone-as-webcam`. No storyboard, no XIB, no third-party dependencies. The app
is a thin shell around the host: it launches the child process, forwards
controls on stdin, renders `[status]` lines and shows the host's preview
shared-memory mapping.

## Files

| File | Purpose |
|---|---|
| `main.swift` | Entry point: `NSApplication`, `SIGPIPE` ignored, app delegate, `.regular` activation policy. |
| `AppDelegate.swift` | Menu, window (~1000×720, min 900×660), all controls, status panel, preview view, log view, frame-poll timer, session/scan state machine. |
| `HostProcess.swift` | `Process` wrapper: binary lookup, pipes, line-buffered stdout/stderr readers, `[status]` routing, stdin commands, `stop` → SIGTERM → SIGKILL, exit-after-EOF coordination. |
| `HostStatus.swift` | Tolerant parser/merger for `[status] {...}` JSON lines. |
| `Discovery.swift` | Parser for `phone-as-webcam discover --seconds 2` output (`format_peers`). |
| `ShmFrameSource.swift` | POSIX shared-memory triple-buffer reader for `/phone_as_webcam_preview_v1` + NV12→BGRA→`CGImage`. |
| `PreviewView.swift` | `PreviewView` (aspect-fit letterboxed drawing), `PhaseDotView`, `StatusPanelView`, brand colours. |
| `paw_atomic.h` | Bridging header: `paw_atomic_load_u32`, `paw_atomic_load_u32_relaxed`, `paw_atomic_cas_u32` around Clang `__atomic_*` builtins; includes `paw_nv12.h`. |
| `paw_nv12.h` | Header-only BT.601 limited-range NV12→BGRA8 converter (256-entry fixed-point tables). |
| `Info.plist` | Bundle metadata (`dev.phoneaswebcam.app`, `Outpaw Webcam`, executable `OutpawWebcam`, min macOS 12.3, `NSPrincipalClass=NSApplication`, local-network + microphone usage strings, `NSBonjourServices=[_iriunwebcam._tcp]`, category `public.app-category.video`). |
| `build.sh` | Compiles the Swift sources with `swiftc` and assembles the `.app` (bash 3.2 compatible). |
| `OutpawWebcam.entitlements` | Added by the top-level macOS packaging work (not authored here): system-extension install entitlement + application-group placeholder (`TEAMID.dev.phoneaswebcam.camera`). `build.sh` passes it to `codesign --entitlements` when `CODESIGN_IDENTITY` is set; the top-level packaging script is expected to substitute the real Team ID and re-sign. |

## Build

```bash
bash macos/app/build.sh                 # -> macos/build/Outpaw Webcam.app
bash macos/app/build.sh --output "/tmp/Outpaw Webcam.app"
```

Environment variables understood by `build.sh`:

- `APP_OUT` — output `.app` path (default `macos/build/Outpaw Webcam.app`).
- `BUILD_DIR` — scratch/build dir (default `macos/build`).
- `HOST_BINARY` — explicit host binary to embed. Without it the script tries
  `target/release/phone-as-webcam`, `$BUILD_DIR/host/phone-as-webcam`,
  `macos/host/phone-as-webcam`; if none exists it keeps an already embedded
  `Contents/MacOS/phone-as-webcam` and otherwise prints a warning.
- `SWIFTC` (default `swiftc`), `MACOS_MIN` (default `12.3`).
- `CODESIGN_IDENTITY` — optional; when set, the embedded host binary (if any)
  and the app bundle are signed with `codesign --force --sign`.

Compile command used:

```bash
swiftc -O -swift-version 5 \
  -target "$(uname -m)-apple-macos12.3" \
  -import-objc-header macos/app/paw_atomic.h \
  -framework AppKit -framework Foundation -framework CoreGraphics -framework QuartzCore \
  -o "…/Contents/MacOS/OutpawWebcam" \
  main.swift AppDelegate.swift HostProcess.swift HostStatus.swift \
  Discovery.swift ShmFrameSource.swift PreviewView.swift
```

`build.sh` also writes `Contents/Info.plist`, `PkgInfo`, optionally generates
`Contents/Resources/OutpawWebcam.icns` from `brand/web/icon-512.png` with
`sips` + `iconutil` (best effort), and embeds the host binary. `QuartzCore` is
linked because the app sets `CALayer` properties on the preview view.

## Expected bundle layout

```text
Outpaw Webcam.app/
  Contents/
    Info.plist                       CFBundleExecutable = OutpawWebcam
    PkgInfo
    MacOS/
      OutpawWebcam                   Swift/AppKit front-end
      phone-as-webcam                Rust host CLI (also accepted in Contents/Resources/)
      paw-camera-feed                camera helper, launched by the host (top-level packaging)
      adb                            optional, used by the host for USB discovery
    Resources/
      OutpawWebcam.icns              optional icon
    Library/SystemExtensions/…       assembled by the top-level macos/build.sh
```

The host binary is located at runtime in this order:

1. `$OUTPAW_HOST_BIN` (development override),
2. `<directory of OutpawWebcam>/phone-as-webcam` → `Contents/MacOS/phone-as-webcam`,
3. `Bundle.main.resourceURL/phone-as-webcam` → `Contents/Resources/phone-as-webcam`.

The top-level `macos/build.sh` may either call `macos/app/build.sh` (setting
`APP_OUT`/`HOST_BINARY`) or copy the already-built `OutpawWebcam` binary and
`Info.plist` into its own assembled bundle; the app is self-contained.

## Host protocol assumptions

### Session launch

```text
phone-as-webcam --connect <host:port> --seconds 0 --audio-output default \
  --video-sink shm --shm-name phone_as_webcam_nv12_v1 --stdin-control \
  --codec 1|2 [--passcode <passcode>]
```

- `--codec 1` is always passed for H.264, `--codec 2` for HEVC.
- `--passcode` is only appended when the secure field is non-empty. The
  passcode is **not** written to the log (the logged command line shows `••••`).
- `--shm-name phone_as_webcam_nv12_v1` addresses the primary camera mapping,
  which belongs to `paw-camera-feed`; the app never opens that mapping.
- While `--stdin-control` is active the host publishes a **second** mapping,
  `phone_as_webcam_preview_v1` (POSIX shm object `/phone_as_webcam_preview_v1`),
  with the same 64-byte header + 3-slot triple-buffer protocol. That preview
  mapping is the only mapping this app maps/reads. It is expected to be removed
  by the host when the session ends.

### stdin commands sent by the app

| UI | Command |
|---|---|
| Mic | `button 10 0` |
| Flash | `button 2 0` |
| Flip | `button 3 0` |
| Next camera | `button 5 0` |
| Shut down | `button 11 2` |
| Disconnect | `stop` |

Each command is written as one `\n`-terminated line. Control buttons are
enabled only while a session child is running and the last `[status]` phase is
`connected` or `streaming`. Disconnect sends `stop\n`, then SIGTERM after
~2 s, then SIGKILL 1 s later if the child is still alive; clicking the
"Stopping…" button again escalates immediately to SIGTERM. `SIGPIPE` is
ignored app-wide and writes are `try`-ed, so a host that exited mid-click
cannot kill the app.

### `[status]` lines

Lines beginning with `[status] ` are parsed with `JSONSerialization`; anything
else on stdout/stderr goes to the log view. Recognised keys: `phase`
(`connecting|connected|streaming|ended|error|idle`), `endpoint`, `peer`,
`peer_uid`, `selected`, `codec`, `battery`, `mic`, `audio_available`, `error`,
`passcode_required`. Semantics: a key present with `null` clears the field; a
missing key leaves the previous value (tolerant merge); unknown keys are
ignored; an unparseable `[status] ` line is logged as ordinary text. The app
also synthesises a local `connecting` state at launch and `ended`/`error`
(plus the exit code/signal text) when the child exits.

### Discovery

Scan runs `phone-as-webcam discover --seconds 2` asynchronously (same binary,
own child process; never at the same time as a session). The parser consumes
`[discover]` lines: `[n] uid=<32hex> name="…"` headers and the following
`… session_target=<direct addr|adb addr|none>` continuation. The endpoint
filled into the field is the address after `direct ` or `adb ` in
`session_target=`; if that is missing/`none`, it falls back to
`127.0.0.1:<adb_port>` when `adb_port != none`, else `<ipv4>:4699`. `name=` is
decoded from Rust `{:?}` quoting (`\"`, `\\`, `\n`, `\r`, `\t`, `\0`,
`\u{HEX}`). Results appear in the `NSPopUpButton` next to Scan; choosing an
entry fills the endpoint field. Peers with no route are listed disabled.
`no peers found` yields an empty list. Scan stdout/stderr is also logged.

### Preview shared memory reader

Mirrors `ShmFrameReader` in `crates/sinks/src/shm.rs`:

- `shm_open("/phone_as_webcam_preview_v1", O_RDWR)`, `fstat`, require
  `st_size >= 64`, `mmap(PROT_READ|PROT_WRITE, MAP_SHARED)`.
- Validate before reading any slot: magic `0x49524E46` (acquire), version 1,
  width/height > 0, even, ≤ 8192, pixel_format 0, slot_count 3,
  slot_size `== w*h + w*h/2`, slot_stride `== (slot_size+63)&~63`,
  slots_offset `== 64`, state valid (`state & ~0xF == 0`, middle/reader < 3,
  middle != reader), and `slots_offset + slot_stride*3 <= mapping length`.
- Local reader state: `read_slot = state & 3`, `last_seq = 0`.
- Each 30 Hz poll: CAS loop swapping `state` to `(reader << 2) | middle`
  (seq-cst via `paw_atomic_cas_u32`; up to 64 attempts), the old `middle`
  becomes `read_slot`; acquire-load `slot_seq[slot]`; if newer than `last_seq`
  (wrapping-u32 compare, 0 never newer) copy `slot_size` bytes from
  `slots_offset + slot*slot_stride` and update `last_seq`. Slots are tightly
  packed NV12 (w*h Y, then w*h/2 interleaved UV).
- Missing mapping: `attachIfNeeded()` is retried every 0.5 s. While attached,
  once a second the app re-opens the name and compares `st_dev`/`st_ino` with
  the mapped object; if the host unlinked it (exit) or replaced it (restart),
  the mapping is dropped and re-attached on the 0.5 s cadence.
- No preview yet, stale for > 1.5 s, or mapping gone → preview cleared and
  "No signal" shown.
- The app does **not** take the Rust reader's `.lock` file; the host publisher
  is the only writer and the preview mapping has this app as its single reader.
- NV12→BGRA uses `paw_nv12_to_bgra` (BT.601 limited range, fixed point; no
  clamping of intermediate luma before chroma is added, final clamp only).
  BGRA8 is wrapped as `CGImage` with `byteOrder32Little | noneSkipFirst`,
  drawn aspect-fit, centred, on an Ink (#111111) background inside a rounded
  view capped by layout (height ≤ 620 pt at priority 750, window min 900×660).

## UI behaviour summary

- Connection row: endpoint field (placeholder `192.168.1.8:4699`, Return
  triggers the default Connect button), Scan, peer popup, passcode secure
  field, codec popup (H.264 / HEVC), Connect/Disconnect button.
- Status panel: coloured dot (orange connecting, Signal #FF4F1F connected/
  streaming, red error, grey otherwise), primary line (phase + peer), detail
  line (format from `selected`, codec, battery %, mic on/off, phone audio
  availability, passcode-required hint, short UID), and a red error line that
  collapses when empty.
- Phone controls row: Mic, Flash, Flip, Next camera, Shut down; disabled until
  live.
- Host log: 132 pt scrollable, non-editable, selectable, monospaced 11 pt
  `NSTextView`, newest 500 stdout/stderr/app lines, auto-scrolls only when the
  view was already at the bottom. App-generated lines are prefixed `[app] `.
- Only one child process at a time (session or scan); Connect/Scan are guarded
  in code as well as disabled in the UI. Closing the window quits the app;
  `applicationWillTerminate` runs `HostProcess.shutdownForAppExit()` (`stop`,
  brief waits, SIGTERM, SIGKILL) so no host is orphaned.
- Colours: system semantic colours for all chrome, Ink preview background,
  Signal only on the live-status dot. Fonts: system SF + system monospaced (the
  Space Grotesk / JetBrains Mono masters are not bundled into the app, so the
  wordmark is set as plain title text in the system font; no brand marks are
  redrawn or recoloured).

## Verification status — what is and is not verified

Verified on this Windows machine (no macOS toolchain):

- `paw_atomic.h` + `paw_nv12.h` compiled with `gcc -std=c11 -Wall -Wextra
  -Werror -O2 -fsanitize=address,undefined` (Ubuntu via WSL) and exercised by
  a throwaway harness:
  - NV12→BGRA output matches a floating-point BT.601 limited-range reference
    within 1 LSB per channel across a 64×36 gradient frame (max diff 1),
    black/white points (Y=16→0, Y=235→255), out-of-range Y clamping,
    saturated chroma clamping, and invalid/odd geometry is ignored.
  - `paw_atomic_load_u32`/`_relaxed`/`paw_atomic_cas_u32` behave as expected
    (success, failure updates `expected`).
  - A single-threaded writer/reader triple-buffer simulation using the same
    CAS steps as `ShmFrameSource.readLatest` and `ShmFrameWriter` keeps
    `write_slot != reader_slot`, `write_slot != middle`, and reads the final
    sequence (20/20). No ASan/UBSan findings.
- `bash -n macos/app/build.sh` passes.

**Not verified (cannot be on Windows):**

- `swiftc` compilation of the Swift sources: every AppKit/Foundation/CoreGraphics/
  QuartzCore/Darwin API use was written against public Apple documentation and
  checked by hand, but the Swift code has never been compiled or type-checked.
  Expect the usual first-compile fixes on the Mac (e.g. optionality or
  argument-label differences in AppKit calls).
- Runtime behaviour on macOS: shm name/`shm_open` interaction with the Rust
  `shared_memory` crate on macOS, actual layout/truncation of the Auto Layout
  stack views, appearance switching, icon generation, codesigning (including
  the `OutpawWebcam.entitlements` placeholder), and the app sandbox (not
  enabled).
- End-to-end runs against a real phone (H.264/HEVC, passcode, discovery over
  Wi-Fi/ADB, controls, shutdown).
- `swift-version 5` is passed explicitly so Swift 6 toolchains do not enable
  strict concurrency errors; `DispatchQueue.main.async` hops inside
  `HostProcess`/`AppDelegate` were written with Swift 5 mode in mind.
- Info.plist references `OutpawWebcam.icns`; if `sips`/`iconutil` are
  unavailable the file is simply absent and macOS shows the generic icon (no
  failure).

## Known limitations / choices

- Portal-style or signalling discovery beyond the host's `discover --seconds 2`
  output is not implemented; Scan is a 2-second snapshot. There is no manual
  refresh of the peer list other than pressing Scan again.
- The preview shows frames only while the host is publishing to the preview
  mapping (i.e. a session launched by this app with `--stdin-control`); frames
  from an unrelated host process using the camera mapping are not read.
- No focus-point/focus-distance/format/zoom UI yet; the control commands are
  supported by the host stdin protocol and can be added as further buttons.
- The log holds at most 500 lines in memory; nothing is persisted to disk.
- No "force quit" menu item: quitting from the Dock/menu runs the same
  stop→SIGTERM→SIGKILL cleanup.
