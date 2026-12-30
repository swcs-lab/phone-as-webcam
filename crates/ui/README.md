# phone-as-webcam-ui

Clean-room desktop GUI for the `phone-as-webcam` host, built with **nsh (Native Shell) 0.10**.
It embeds the host's UI bridge (`phone_as_webcam_host::{new_ui_session, run_session_ui, UiHandle, ...}`),
renders decoded NV12 preview frames through a wgpu `gpu_view`, and drives the phone's camera controls.

## Build & run

```powershell
# From the workspace root (D:\Documents\Projects\phone-as-webcam)
cargo build -p phone-as-webcam-ui
cargo run -p phone-as-webcam-ui

# Tests, lints and formatting for this crate
cargo test -p phone-as-webcam-ui
cargo clippy -p phone-as-webcam-ui --all-targets --no-deps -- -D warnings
cargo fmt -p phone-as-webcam-ui -- --check
```

`--no-deps` keeps clippy focused on this crate; without it, Cargo also lints the path dependencies
(`phone-as-webcam-host`, `phone-as-webcam-winmedia`, ...), which are maintained separately. `cargo fmt --all`
similarly formats/lints every workspace member.

The binary is `target\debug\phone-as-webcam-ui.exe` (title `phone-as-webcam`, initial size 1120x800).
Diagnostics go to `%LOCALAPPDATA%\phone-as-webcam\phone-as-webcam-ui.log` (append mode); if that directory cannot be
created it falls back to `phone-as-webcam-ui.log` in the working directory, and to stderr if no file can be opened.
The GUI currently targets Windows only (`nsh-platform-windows` 0.10 with the `shader` feature).

## Brand (P.A.W.)

The GUI wears the `phone-as-webcam` identity from `brand/guidelines.md`:

- `assets/brand-theme.json` supplies the nsh light/dark design tokens (Paper background, Ink text, Signal primary, warm borders).
- Space Grotesk (Medium/Bold) and JetBrains Mono (Medium/SemiBold) are registered from `brand/fonts/` at startup; section headers and field labels use tracked uppercase JetBrains Mono, body text uses Space Grotesk.
- The header shows the P.A.W. horizontal lockup plus the “Nothing in between.” tagline; the status pill stays neutral with a Signal dot when streaming.
- `assets/app.ico` (window, taskbar, notifications) and `assets/tray-paw.rgba` (tray) are the P.A.W. tile/paw icons; `assets/brand-horizontal.rgba` is the header lockup. They are generated from the brand kit by `brand/work/build_app_assets.py`.
- The window icon is materialised to `%LOCALAPPDATA%\phone-as-webcam\phone-as-webcam.ico` at startup because nsh takes the icon as a path.
- `build.rs` compiles `assets/app.ico` (identical to `brand/icon/app.ico`) and version metadata (`ProductName`, `FileDescription`, `CompanyName`, `OriginalFilename`, `LegalCopyright`) into the executable's Windows PE resources via the `winresource` build-dependency. This is what gives the installed `.exe` the P.A.W. tile in Windows Search, Start, Explorer, shortcuts and "Apps & features"; runtime `AppOptions.icon` only covers the live window/taskbar. Building requires `rc.exe` from the Windows SDK (included with the normal VS Build Tools setup and on `windows-latest` CI).

Screenshot: [`brand/applications/windows-ui.png`](../../brand/applications/windows-ui.png).

## Features

- **Connection panel**: editable endpoint (default `192.168.1.8:4699`), optional passcode field, codec selector
  (H.264 / HEVC), audio output selector (None / System default / enumerated output devices with **Refresh**;
  the list re-enumerates when opened; microphone-capable virtual-cable outputs come first and are labelled
  `Microphone: <render device> → <capture device>`), **Pair phone (QR)** and **Connect** / **Disconnect**.
  **Pair phone (QR)** (enabled while disconnected) opens a modal with a locally generated, single-use QR
  code (`paw-pair:1:<lan-ipv4>:<port>:<token>:<expiry>`), a 120 s countdown, **Regenerate** and **Cancel**;
  the host binds an ephemeral TCP pairing listener on the selected LAN interface only while the modal is open,
  and on a matching `PAWPAIR/1 <token>` request fills the endpoint with `<phone-ip>:4699` and connects using
  the current form settings. Closing/expiring/cancelling invalidates the offer; the QR payload/token is never
  logged. Endpoint, passcode,
  codec, audio output and Connect are locked while a session is active (the inputs use `readonly` in addition to
  `disabled`, because nsh 0.10's Windows text input ignores `disabled` for focus/editing, and Enter-submit is
  guarded). The chosen audio output is persisted to
  `%APPDATA%\phone-as-webcam\audio-output.txt` (or `$XDG_CONFIG_HOME`/`$HOME/.config` outside Windows), including
  stable render/capture endpoint IDs. If a saved device is missing the app shows **Not routed** rather than routing
  audio to speakers, and automatically restores the route when the endpoint returns. Disconnect requests a clean
  `ControlCommand::Stop`.
- **Audio & microphone panel**: honest microphone status derived from the phone's `audio_available` flag
  (`snapshot.format_audio_available`), the selected format's `audio_enable`, any audio output open error
  (`snapshot.audio_open_error`), the sender's echoed button-10 state (`snapshot.phone_mic_echo`, separate from
  transient `last_button` and synced back to the optimistic toggle only when the echo changes), live audio route
  state (`snapshot.audio_status`) and zero-audio-frame detection (3 s while the sender reports on). Shows
  `Mic live · <route>`, `Mic muted`, `Microphone unavailable` (with reason; toggle disabled for unavailable
  capability/format/open failure) or `Not routed`, plus a 12-segment peak level bar decoded from the playback
  pipeline. The canonical mic toggle lives here (sends `Button { button: 10, value: 0 }`). When no microphone-capable
  output exists it shows a checklist (Windows-signed VB-Cable/VoiceMeeter/Virtual Audio Cable options, Secure Boot
  can stay on, the render and capture endpoints to pick) and a **Rescan** button; when a cable is detected but the
  current choice is not a microphone route it shows a **Use as microphone** button that selects the cable's render
  endpoint, plus the capture endpoint to choose in the meeting app. It recognises both the baseline
  `CABLE Input`/`CABLE Output` names and the P.A.W. renamed `phone as webcam playback`/`phone as webcam microphone`
  endpoints, warns when the selected microphone route is the Windows default playback device, and offers
  **Pair capture manually** (persisted in `audio-pairings.txt`) when auto-detection misses a custom/renamed cable.
  Saved routes persist endpoint IDs; if a saved device disappears the app shows **Not routed** instead of
  falling back to speakers, and restores the route automatically when the cable returns. The host itself never
  downloads or installs a driver; the optional Windows setup can bundle the official VB-CABLE package with explicit
  consent. Audio route changes apply on the next Connect.
- **Phone battery**: while connected, the status card shows a persistent `Phone battery <n>%` row with a small battery
  glyph and segment fill. `≤ 20%` shows `· Low battery` (adaptive amber) and `≤ 10%` shows `· Critical battery`
  (destructive role); both carry non-colour text labels. After more than 5 s without a valid button-13 update the row
  dims both glyph and text and shows `Phone battery — · last seen <n> s ago`; the next valid reading restores it.
  Values outside `0..=100` are ignored by the host (first rejection logged once per session). The value clears on
  connect/disconnect; `last_button` still works as before for other controls.
- **Passcode-required reconnect**: when the initial session fails with `passcode_required`, the app shows the nsh
  `alert_dialog` with an input field. On platforms whose alert has no text field (Windows/Linux), the alert
  resolves with `value = null`; the app then opens an in-app passcode dialog (`nsh_base::dialog`, a focus-trapped
  modal layer) with a real text input so the code can still be typed, and reconnects with it. The dialog submits on
  Enter/Reconnect and cancels on Escape or Cancel; if the reconnect cannot be started it stays open with the
  specific error and the entered code preserved (the Connection form's passcode is only updated after a successful
  start).
- **Live preview**: `gpu_view` with a custom `GpuRenderer` (`src/renderer.rs`) that uploads tightly packed NV12
  (`width*height` Y bytes + interleaved UV pairs) into `R8Unorm` / `Rg8Unorm` textures with 256-byte row padding,
  samples them with a BT.601 limited-range shader and draws the frame as an aspect-fit quad (two triangles strictly
  inside the image rectangle, so non-16:9 frames are letterboxed/pillarboxed cleanly without edge smearing). Textures
  are recreated when the frame resolution changes (initial format or mid-stream `0x0b` change) and released when the
  preview is cleared; uploads happen only when the preview sequence changes. The GPU view's `tick` prop is bumped
  only when a new frame arrives or the preview is cleared, while a ~30 Hz ticker polls the backend only while a
  session/preview is active. With no frame, the view shows the dark placeholder with phase-specific status text.
- **Tap-to-focus**: clicking the preview maps the press to normalized coordinates inside the aspect-fit video area
  (letterbox bars are ignored) and sends `FocusPoint { x, y, action: TapLock }` while streaming. **AF at center**
  is available as a button fallback.
- **Status / stats**: phase pill, endpoint, peer name and UID, selected format/codec/audio, last phone button event
  (`snapshot.last_button`), last error, stop reason, live counters (video decoded / published / publish errors /
  epoch resets, audio decoded / samples / dropped), FPS estimate (sliding-window rate meter), and the shared-memory
  name (`phone_as_webcam_nv12_v1`) with a hint that the `phone-as-webcam Virtual Camera` shim consumes it.
- **Activity log**: timestamped in-app history (last 40 entries) in a scrollable pane; the newest entry is on top and
  long entries wrap onto a second line.
- **Formats**: cascading **Resolution** and **FPS** dropdowns populated only from the phone's advertised
  `snapshot.formats` (`0x0a`): resolutions are deduplicated and ordered by descending pixel count, fps options are the
  distinct advertised rates for the chosen resolution (highest first, rates within 0.05 collapsed) and include the
  maximum advertised rate. Changing resolution keeps the current fps when advertised, otherwise picks the nearest
  advertised rate (ties toward higher); changing either dropdown sends exactly one
  `ControlCommand::ChangeFormat { width, height, fps }` while connected/streaming (a matching selection is a no-op).
  Both dropdowns follow `snapshot.selected` so mid-stream refreshes and reconnects stay in sync and show deterministic
  fallbacks. Advertised capability may exceed sustained fps; live stats show the real rate.
- **Cameras**: camera list as buttons (`index: name`, current index highlighted) sending
  `Button { button: 14, value: index }`, plus **Next camera** (`button: 5`). An empty list shows
  "Phone did not report a camera list".
- **Controls**:
  - Mirror toggle -> `Button { button: 3, value: 0 }`
  - AE/AWB lock toggle -> `Button { button: 1, value: 1 }` (lock) / `0` (unlock)
  - Flash toggle -> `Button { button: 2, value: 0 }`
  - Zoom 0..100 -> clickable bar and `−` / `+` (+/-5) -> `Button { button: 4, value }`
  - Focus auto/unlock -> `FocusDistance { flags: 0, distance: -1.0 }`
  - Focus point -> `FocusPoint { x, y, TapLock }`
- **Lifecycle**: each Connect spawns a supervisor thread running `run_session_ui`; the UI thread polls
  `UiHandle` without blocking. Finished session threads are joined on a detached reaper thread. The app runs
  with nsh `QuitMode::Explicit`; the window is created with `close_on_press: false` so the close button follows the
  persisted **Close button** preference in the Settings drawer: **Hide to tray** (default) hides the window while the
  session, audio and SHM/virtual-camera path keep running (preview redraw ticks pause while hidden and resume on
  show), and **Quit application** requests an explicit quit. `desktop::on_app_quit` unregisters global
  hotkeys, sends `Stop` and waits up to 150 ms (nsh's quit timeout is 200 ms) for the session thread so the
  connection and shared-memory publisher normally close first. If the wait times out (for example a slow WASAPI
  teardown or a stalled connect), the join is handed to a detached reaper and the process exits.
- **Tray / background integration (FR-008)**: a persistent P.A.W. tray icon with live tooltip and state-aware menu
  (**Show/Hide window**, **Start/Stop streaming**, **Mute/Unmute microphone**, saved-**Devices** submenu when idle,
  **Quit**), plus primary-click window toggle. Tray items and global hotkeys dispatch through
  `Ui::dispatch_shell_action`/`dispatch_hotkey` and the pure `shell::action_enabled` gate so disabled actions are
  not fired and double presses while connecting/stopping are ignored. Pure state/mapping lives in `src/shell.rs`
  (`ShellSettings`, `HotkeyBindings`, `tray_model`, `action_enabled`, `normalize_hotkey`, `hotkey_from_key_event`,
  `truncate_utf16`).
- **Settings drawer**: the header **Settings** button opens a right-side drawer over a backdrop with the close-button
  preference, global hotkeys and **Camera doctor**; the backdrop or **Close** dismisses it (an active capture is
  cancelled first). **Camera doctor** surfaces the host's virtual-camera diagnostics: it checks the Windows 11 Media
  Foundation virtual-camera files, COM registration, cross-session SHM directory and per-user camera visibility, showing
  a summary (`No issues found` or `N issue(s), M warning(s)`) and a compact row per check with `[✓]`/`[!]`/`[✗]`/`[i]`
  status, detail and fix hint (failures destructive, warnings amber, info muted). **Run doctor** refreshes the report;
  **Repair camera** runs the same check with `fix = true` (unelevated per-user `register-camera` re-registration,
  equivalent to `phone-as-webcam doctor --fix`; missing files, COM registration or the SHM directory still need the
  elevated `register.ps1`). The first time Settings opens it runs the doctor automatically if no report is cached; each
  run also logs a short summary in the activity log.
- **Global hotkeys**: defaults **Ctrl+Alt+W** (show/hide), **Ctrl+Alt+S** (toggle streaming), **Ctrl+Alt+M**
  (mute); parsed/validated with nsh's `Shortcut` syntax and requiring Ctrl, Alt, Win or F1–F24. The Settings drawer
  shows each binding with **Capture** and **Clear**; capture opens a focus-trapped overlay (`KeyCapture::All`)
  and unregisters all hotkeys while active so the keys being configured never fire. Registration failures/conflicts
  are shown per action; bindings are persisted with the close preference in
  `%APPDATA%\phone-as-webcam\shell-settings.txt` (corrupt/invalid values fall back safely). Hotkeys unregister on
  change and quit. Launching a second instance enables nsh `single_instance`, forwards to the running instance and
  fires `on_reopen`, which shows/focuses the existing window. A passcode-required prompt also shows a hidden
  window rather than waiting invisibly.

## Threading model

- **UI/engine thread**: nsh component, signals (`Ui` in `src/controller.rs`), ticker, event handlers.
- **Session thread** (`pw-session-N`): created by `Backend::start` (`src/backend.rs`), runs
  `phone_as_webcam_host::run_session_ui(&HostConfig, UiRuntime)` and sends its `Result<RunSummary, HostError>`
  through an `mpsc` channel when it finishes.
- **Reaper thread** (`pw-session-reaper`): joins a finished session thread off the UI thread.
- **Renderer thread**: nsh's GPU render thread runs `Nv12Renderer`; it reads the latest frame from a
  `Mutex<SlotInner>` (`PreviewSlot`) shared with the UI thread. Only cheap `Arc` clones cross threads; the host
  copies decoded pixels only when the UI ticker calls `handle.latest_preview()` (and only when
  `PreviewHub::seq()` advanced). Frames whose byte length or dimensions do not form a valid NV12 layout are
  ignored (warning logged once per session) so they cannot evict the last valid frame.

## Controls summary

| UI control | Wire effect |
|---|---|
| Connect / Disconnect | starts session / `ControlCommand::Stop` |
| Resolution / FPS dropdowns | `ControlCommand::ChangeFormat { width, height, fps }` |
| Settings drawer: close button / hotkeys | persisted in `shell-settings.txt`; hotkeys use `RegisterHotKey` via nsh |
| Settings drawer: Camera doctor (Run doctor / Repair camera) | host doctor checks; Repair runs the per-user virtual-camera `register-camera` repair |
| Tray menu / global hotkeys | same controller actions as window controls (`Show/Hide`, Start/Stop, Mute/Unmute, Connect saved, Quit) |
| Camera button / Next camera | `Button 14 (index)` / `Button 5 (0)` |
| Mic (Audio & microphone panel) / Mirror / Flash | `Button 10 / 3 / 2` (value 0; phone toggles) |
| AE/AWB lock | `Button 1` with `1` (lock) or `0` (unlock) |
| Zoom bar / − / + | `Button 4` with `0..=100` |
| AF at center / preview click | `FocusPoint { x, y, TapLock }` |
| Focus auto (unlock) | `FocusDistance { flags: 0, distance: -1.0 }` |
| Endpoint / Passcode / Codec / Audio output | applied to `HostConfig` at the next Connect (locked while active) |

## Limitations

- **Windows only** in this crate (uses `nsh-platform-windows` 0.10; nsh 0.10.1 sources were the compile target).
- **Tray/hotkey limits**: global hotkeys are OS-registered shortcuts; elevated/UAC apps may receive keys first, and
  registration conflicts are reported rather than retried. Default hotkeys are documented above; clear or rebind
  them if another app owns the combination. Single-instance focus across virtual desktops/elevation boundaries
  follows nsh/Windows behavior. Manual Windows verification of hide-to-tray streaming, live tray actions, hotkeys
  while another app is focused, conflict feedback, second-launch focus and clean Quit remains a release check.
- **HEVC**: selecting HEVC sends `codec_raw = 2` and uses the host's native Media Foundation decoder (auto
  preference: hardware Direct3D 11 first, software fallback). It requires a registered Windows HEVC decoder MFT such
  as Microsoft HEVC Video Extensions; without one, session start fails before the handshake and the failure is shown
  in the status/activity log. The GUI always uses the host's `auto` preference (no hardware/software toggle in the UI;
  use `phone-as-webcam --video-decoder` from the CLI if needed).
- **Native alert dialog text input**: on Windows/Linux the nsh `alert_dialog` renders no text field (its result has
  `value = null`), so passcode entry falls back to the in-app modal after the alert's Connect action.
- **In-app passcode dialog**: uses `nsh_base::dialog` (keyboard focus stays inside the dialog; Escape/back,
  Cancel and Enter/Reconnect work). Clicking the dimmed backdrop does not dismiss it.
- **Initial TCP connect is not cancellable**: the GUI passes `read_timeout_ms = 100`, so Disconnect (including while
  `Connecting`, waiting for the phone's format list) stops the session within roughly one read timeout — the host
  polls the UI command channel for `Stop` before the handshake, and uses its control thread afterwards. The initial
  blocking TCP connect itself (up to `connect_timeout_ms` = 5 s per resolved address, e.g. to an unreachable host or
  multi-address hostname) cannot be interrupted: `Stop` is delivered as soon as the connect succeeds or times out,
  and the window can still be closed promptly.
- **Audio device matching**: the host/sinks crate matches `AudioOutputMode::Device(name)` by ASCII
  case-insensitive substring against enumerated device names. The GUI passes the full selected device name, but if
  one enumerated name is a substring of another, the first containing device wins.
- **Virtual microphone (FR-002 Option A is primary, Secure Boot stays on)**: the app routes to an existing
  Windows-signed virtual audio cable's render endpoint, detects known cable names (VB-Audio/VB-Cable, VoiceMeeter,
  Virtual Audio Cable) via `cpal` input enumeration, offers one-click **Use as microphone** when a cable is detected,
  refreshes the list on open and persists the choice; it does not ship or install a driver. The experimental
  clean-room native driver (FR-002 Option B) in `sinks/win-vmic/` is not required for this path: it compiles and is
  test-signed but not installed/hardware-verified, cannot load with Secure Boot on without Microsoft
  attestation/WHQL signing + EV certificate, and its capture endpoint is not selectable in the GUI/CLI; the host
  does publish decoded PCM to the driver's shared-memory ring when its directory exists. The meeting app's own
  microphone selection (the cable's capture endpoint) remains a manual step. A missing or restarted cable during a
  session surfaces the `cpal` stream error and degrades to `Not routed`; video keeps running. Conferencing-app
  checks (Teams/Zoom/Discord/Meet, OBS/Audacity, browser WebRTC) require a real Windows 11 machine with a signed
  cable installed and are not covered by automated tests.
- **Live level / stream errors**: `snapshot.audio_status` is refreshed by the host session thread at most every
  100 ms (guarded by `ui_state.is_some()`), so the level bar and error banner update at roughly 10 Hz regardless of
  how fast video packets wake the socket read. Zero audio frames while the sender reports mic on for more than 3 s
  surfaces `Microphone unavailable` with the reason and clears when frames resume.
- **Fixed preview viewport**: the GPU preview is a 700x394 (16:9) viewport; frames with other aspect ratios are
  letterboxed/pillarboxed inside it.
- **No minimum window size**: nsh 0.10's `AppOptions` has no `min_size`; shrinking the window below about 1084 px
  width clips the sidebar (content is `overflow_hidden`).
- **Camera doctor is synchronous**: opening Settings for the first time or pressing **Run doctor**/**Repair camera**
  runs `phone_as_webcam_host::run_doctor` on the UI thread (typically ~0.1–0.5 s; hidden `reg` and registrar subprocesses
  on Windows), so the window may pause briefly during the check. The latest report stays cached until the next run, and
  the repair only covers the per-user camera registration; elevated install/COM/IPC fixes remain manual.
- Zoom/toggle states are optimistic UI state for the current session and reset on every Connect; the phone does not
  report zoom/AE/mirror state back over this UI bridge. `snapshot.last_button` is shown separately.
- Passcodes are masked in the inputs and never logged (only character counts); leading/trailing whitespace is trimmed
  before use.
- Manual focus distance is not exposed as a slider (only auto/unlock and tap-to-focus).
