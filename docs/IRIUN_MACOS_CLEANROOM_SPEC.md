# Iriun Webcam 2.9.1 (macOS) — Clean-Room Architecture & Protocol Reference

Scope: the macOS host side of **Iriun Webcam 2.9.1** (`IriunWebcam-2.9.1.pkg`): discovery, transport, authentication, wire protocol, media receive/decode, the CoreMediaIO camera extension, and the `IriunMic` HAL audio plug-in. It is derived from static analysis of the x86_64 slices of the shipped Mach-O binaries:

- `Contents/MacOS/IriunWebcam` (main application, Swift/AppKit + Objective-C + statically linked C++ engine, FFmpeg and libopus)
- `Contents/Library/SystemExtensions/com.iriun.macwebcam.extension.systemextension/Contents/MacOS/com.iriun.macwebcam.extension` (CoreMediaIO system extension, Swift)
- `Library/Audio/Plug-Ins/HAL/IriunMic.driver/Contents/MacOS/IriunMic` (CoreAudio HAL plug-in, C++)
- `Contents/MacOS/adb` (bundled Android Debug Bridge binary)

Companion documents:
- `IRIUN_CLEANROOM_SPEC.md` — Windows host / `engine.dll` protocol reference (v1.1022-era build).
- `IRIUN_ANDROID_CLEANROOM_SPEC.md` — Android v2.9.7 phone reference (pulled APK `com.jacksoftw.webcam`).

> **Clean-room note:** everything below describes observable behavior, wire formats, and macOS API contracts. Internal object offsets/addresses appear only as verification evidence in the appendix; an independent implementation should implement the behavior and wire protocol, not copy vendor internal layouts or code. macOS internal IPC (camera extension, audio shared memory) is **not** part of the phone wire protocol and may be redesigned in a clean-room host.

---

## 1. Executive summary

- The macOS host is a **statically linked copy of the same Iriun C++ engine core** seen on Windows, wrapped in Objective-C `Engine` and Swift/AppKit UI. It speaks the same wire protocol to the Android v2.9.7 phone, with a few host-side differences (section 8).
- **Discovery:** DNS-SD/Bonjour `_iriunwebcam._tcp.`, UDP multicast on `239.255.188.58:4698` / `[FF02::2:D644]:4698`, and **ADB only** for USB (bundled `adb` at `/Applications/IriunWebcam.app/Contents/MacOS/adb`). There is **no usbmuxd / iOS USB path** on macOS.
- **Transport:** TCP port **4699** for the session stream; TCP port **4697** is the ADB device-info service (read `0x118` bytes over the forwarded port). Framing is 4-byte LE `(type << 24) | total_len`.
- **macOS host limits:** maximum accepted frame length is **`0x3d0900` (4,000,000) bytes** (Windows: `0x4c4b40` / 5,000,000); idle timeout is **10.0 s** for every TCP connection; connect timeout ~4 s.
- **Handshake constants:** macOS sends **`15, 15`** in `0x11` and in the first two dwords of `0x0c` (Windows sends `12, 17`). Android treats them as analytics/version constants; `0x0c` is diagnostic only.
- **Authentication:** same FNV-1a 64-bit passcode hash and `0x17` challenge XOR reply as Windows. Passcode slots are persisted in `NSUserDefaults` (`pu0..pu49`, `ph0..ph49`, `pIdx`), not the Windows registry.
- **Video decode:** static FFmpeg subset (`libavcodec`/`libavutil`/`libswscale`, no `libavformat`/`libswresample`) and static libopus, all in the main executable. H.264 is decoded in software; HEVC attempts VideoToolbox hardware decode and falls back to H.264 on failure.
- **Virtual camera:** the main app decodes frames, scales/crops to ARGB, wraps them in `CVPixelBuffer`/`CMIOSampleBuffer`, and pushes them through CoreMediaIO. The separate system extension relays `CMSampleBuffer`s from its `IriunVideoSink` stream to its `IriunVideoSource` stream; **video does not use shared memory**.
- **Audio:** the app decodes Opus (48 kHz mono), converts to float32, and appends to POSIX shared memory `/A82983DF6C1<index>` (`0x17aa8` bytes). The `IriunMic` HAL plug-in consumes that FIFO and emits 48 kHz stereo float32 (the mono sample duplicated to both channels).

---

## 2. Package / bundle layout and components

`IriunWebcam-2.9.1.pkg` is a Xar flat installer package containing `multicam.pkg` (Bom/Resources only) and `webcam.pkg` (gzip'd cpio Payload). Installed layout:

```
/Applications/IriunWebcam.app/
  Contents/
    Info.plist                  com.iriun.macwebcam, version 2.9.1, LSMinimumSystemVersion 12.3
    embedded.provisionprofile    Team ID R84MX49LQY (Iriun Oy); system-extension install entitlement;
                                application groups group.com.iriun.macwebcam and R84MX49LQY.*
    MacOS/
      IriunWebcam               main app (universal x86_64 + arm64; 8.5 MB x86_64 slice)
      adb                       bundled Android Debug Bridge (universal)
    Library/SystemExtensions/
      com.iriun.macwebcam.extension.systemextension/
        Contents/
          Info.plist            CFBundleIdentifier com.iriun.macwebcam.extension, version 1.4 (5)
                                CMIOExtensionMachServiceName = R84MX49LQY.com.iriun.macwebcam
          MacOS/com.iriun.macwebcam.extension
    Resources/
      uninstall.sh              kills app via --quit, removes /Library/Audio/Plug-Ins/HAL/IriunMic.driver,
                                runs killall coreaudiod, removes /Library/Preferences/com.iriun.webcam.multicam,
                                removes app bundle
      Main.storyboardc, Assets.car, AppIcon.icns
/Library/Audio/Plug-Ins/HAL/IriunMic.driver/
  Contents/
    Info.plist                  com.iriun.mic, version 1.5 (6);
                                factory UUID 99A15A8B-DA3C-42C3-BD5D-D035A0C2377B
                                audio plug-in type 443ABAB8-E7B3-491A-B985-BEB9187030DB
    MacOS/IriunMic              HAL plug-in (universal)
    Resources/DeviceIcon.icns, en.lproj/Localizable.strings
```

### 2.1 Main application internal structure

| Layer | Implementation | Notes |
|---|---|---|
| UI | Swift / AppKit (`CameraController`, `CameraImageView`, `TabController`, `AppDelegate`, `SwiftCameraCallBack`, `IOUSBDetector`) | macOS storyboard; preview drawing via `NSBitmapImageRep`; Swift `DispatchQueue.main.async` marshals engine callbacks to UI |
| ObjC bridge | `Engine`, `CameraCallBack` | `Engine` wraps a C++ `EngineClient` (`0xb658` bytes on macOS) and exposes open/close/select/control methods |
| Protocol/core | static C++ (`EngineClient` and helper objects) | discovery, ADB watcher, TCP connection, framing, dispatcher, Opus decoder, passcode, tick thread |
| Media decode | static FFmpeg subset + static libopus | no `libavformat`/`libswresample`; no engine/FFmpeg/Opus dylib loaded |
| Video output | in-app CoreMediaIO client code (`CVPixelBuffer`, `CMSimpleQueue`, `CMSampleBuffer`, `CMIOStreamClock*`) | pushes frames into the extension's CoreMediaIO device |
| Audio output | POSIX shared memory (`/A82983DF6C1<index>`) | consumed by `IriunMic.driver` |

Only system libraries are dynamically linked: `VideoToolbox`, `Accelerate`, `CoreMedia`, `CoreMediaIO`, `Foundation`, `AppKit`, `CoreFoundation`, `CoreGraphics`, `CoreText`, `CoreVideo`, `IOKit`, `SystemExtensions`, `libobjc`, `libc++`, `libSystem`, Swift runtime libraries, `libiconv`.

### 2.2 Component collaboration

```
Android phone (TCP 4699 / UDP 4698 / DNS-SD / ADB 4697+4699)
        │
        ▼
IriunWebcam main app
  ├─ Swift/AppKit UI ── ObjC Engine ── C++ EngineClient
  │      │                                ├─ discovery (instance index 0)
  │      │                                ├─ ADB watcher (instance index 0)
  │      │                                ├─ TCP connection + dispatcher
  │      │                                ├─ Opus decoder ──► POSIX shm ──► IriunMic.driver (HAL)
  │      │                                └─ FFmpeg video decode
  │      └─ preview (NSBitmapImageRep, RGBA, max 1280×720)
  └─ video output (sws_scale/vImage → ARGB → CVPixelBuffer → CMIOSampleBuffer → CMIO queue)
                                                     │
                                                     ▼
com.iriun.macwebcam.extension (CoreMediaIO system extension)
  IriunVideoSink (consumes client sample buffers) ──► IriunVideoSource (sends to host camera clients)
```

---

## 3. Ports, discovery, and transport

### 3.1 Ports / endpoints

| Port | Protocol | Use |
|---|---|---|
| 4697 (`0x1259`) | TCP | Phone device-info service (0x118 device block). macOS reaches it through an `adb forward tcp:<local1> tcp:4697` local port; local forwarding starts at **4600** |
| 4698 (`0x125a`) | UDP | Multicast discovery listener; IPv4 `0.0.0.0:4698`, IPv6 `[::]:4698` (`IPV6_V6ONLY=1`); phones advertise the 0x118 device block |
| 4699 (`0x125b`) | TCP | Main session/streaming connection (direct Wi-Fi or ADB-forwarded local port starting at 4600) |

### 3.2 DNS-SD / Bonjour

- Service type: **`_iriunwebcam._tcp.`**, default domain, no TXT records.
- Uses direct `DNSServiceBrowse` / `DNSServiceResolve` / `DNSServiceGetAddrInfo` / `DNSServiceRefSockFD` / `DNSServiceProcessResult` / `DNSServiceRefDeallocate`; no Windows `dnsapi` fallback code on macOS.
- Discovery thread is created only for engine instance index 0; it runs for the engine lifetime. The shared-code refresh-countdown field is initialized to 10 but **never decremented** on macOS: **no periodic browse cancel/restart** (unlike Windows).
- Browse callback resolves the service; resolve callback:
  - requires instance full name length ≥ 32 characters and parses the **first 32 hex characters** into the 16-byte UID;
  - calls `DNSServiceGetAddrInfo` for the host target;
  - stores port (network-order) and UID keyed by `DNSRecordRef`.
- Address callback adds/updates a peer with `uid`, category **7** (hardcoded), empty name, resolved sockaddr, and resolved port (normally 4699). The real name arrives later in the `0x01` session frame.
- Poll loop: for every DNS-SD ref, `select` with 10 ms timeout, then `DNSServiceProcessResult`; every pass also processes UDP sockets and sleeps roughly 500 ms total.

### 3.3 UDP multicast discovery

Same multicast protocol as Windows/Android.

- Multicast groups: IPv4 **`239.255.188.58:4698`**; IPv6 **`[FF02:0:0:0:0:0:2:D644]:4698`**.
- Interface filter on macOS `getifaddrs` (accept only AF_INET/AF_INET6):
  - reject names containing `ipsec`, `tun`, `utun`, `tap`, `vgate`, `xfrm*`, `pdp_ip`, `nan*`, `awdl`, `rmnet`, `p2p`, `dummy`, `ifb*`, `epdg`, `anpi`, `lo`;
  - accept only names containing `en`, `llw`, `ccmni`, `ap0`, `ap1`, `bridge`, `wlan`, `radio`, `eth`, `rndis`.
- Socket behavior:
  - IPv4: `SOCK_DGRAM`, 500 ms send/recv timeouts, `SO_REUSEADDR`, `SO_REUSEPORT` (macOS-specific extra), bind `0.0.0.0:4698`, `IP_ADD_MEMBERSHIP` on the group per interface address.
  - IPv6: same options + `IPV6_V6ONLY`, bind `[::]:4698`, `IPV6_JOIN_GROUP` with `ipv6mr_interface`.
- Socket list is rebuilt every **5.0 s** only when the interface address set changes (compare current `getifaddrs` with cached list); old sockets are destroyed and recreated. Initial build is lazy when the socket vector is empty.
- Datagram validation: `recvfrom` length **≥ `0x118`**, header high byte `0x01`, low-24 length `≥ 0x118`. Peer add uses UID at datagram `+4`, category `u16` at `+0x14`, name C-string at `+0x18`, source sockaddr, and port fixed to **4699**.
- No other discovery mechanisms (no broadcast scan, relay, or cloud discovery). `IOUSBDetector` only wakes the ADB watcher.

### 3.4 ADB / USB transport

There is **no usbmuxd** on macOS: the shared core's usbmuxd fields/methods exist but nothing calls/writes them. All USB traffic uses ADB.

- Helper runs the bundled binary by shelling `"/Applications/IriunWebcam.app/Contents/MacOS/adb " + args + " 2>&1"` via `popen` and reads stdout/stderr.
- Commands:
  - `adb devices` (enumeration);
  - per device serial: `adb -s <serial> forward tcp:<local1> tcp:4697` and `adb -s <serial> forward tcp:<local2> tcp:4699`;
  - on watcher exit: `adb kill-server`.
- ADB watcher thread starts with engine instance 0, before EInitialize. Loop:
  1. Re-run `adb devices`; parse lines containing `device`, trim whitespace; **skip lines containing `:5555`** (network ADB devices); skip serials already tracked; append new entries.
  2. When at least one new entry appears, allocate two local TCP ports per entry starting at **4600** (`0x11f8`), skipping any local port already used by tracked entries; execute the two `forward` commands.
  3. For each entry, connect a TCP connection object to `127.0.0.1:<local1>` (10 s timeout) and wait up to **2.0 s** for a type-`0x01` frame (20 × 100 ms polls). The reader copies the `0x118` device block into the entry and signals status 2.
  4. On status 2: copy the block, add/update the peer identified by the block UID with name/category and ADB sockaddr `127.0.0.1:<local2>`, marking it USB (`[USB]`/priority).
  5. Entries that did not freshly produce device info are removed from the peer table and vector.
  6. Wait up to **8 s** in 100 ms slices for shutdown or a USB-change event; then wait up to 2 s while event flag is set; clear flag; repeat.
- USB hotplug: Swift `IOUSBDetector` uses IOKit `IONotificationPortCreate` + `IOServiceMatching("IOUSBDevice")` with `IOServiceAddMatchingNotification` for first-match and terminate on a dedicated dispatch queue; its callback calls `-[Engine usbEvent:]`, which sets a global event flag (1 or 2) that wakes ADB thread waits so it re-enumerates.
- Transport selection for a peer: direct IPv4/IPv6 discovered address unless an ADB peer record is present (ADB sockaddr `127.0.0.1:<local2>`); ADB selection marks the engine's USB flag used by the UI `[USB]` suffix.

### 3.5 Peer table and session stages

- Shared peer table across all instances, keyed by 16-byte UID; each peer stores category u16, name (0x100), IPv4 and IPv6 sockaddrs/ports, ADB sockaddr + USB flag, and a **stage** value.
- Stage transitions (identical to Windows semantics):
  - `0` disconnected/reset (incoming `0x02`, timeout/error cleanup);
  - `1` connect failure (connect exception, failure path);
  - `2` TCP connected (set after connect succeeds, before reader loop);
  - `4` passcode challenge received (incoming `0x17`);
  - `3` authenticated/streaming (incoming `0x05` or first `0x08`).
- On stage change (except stage 2), the core posts a peer-list refresh to all instances and forwards status to UI (`CameraCallBack peerStatusChanged:status:` with the engine's public instance index).
- Timeout/error path: timeout handler does nothing if peer stage is 4; otherwise sets stage 0/1 and resets active connection/decoder/virtual-camera state; failure path resets then sets stage 1. Connect timeout is ~4 s via `poll(POLLOUT)`; reader idle timeout is 10 s.

---

## 4. Wire framing and device-info block

All TCP session streams use:

```
+0  u32le header
      bits 0..23 : total frame length in bytes, INCLUDING this 4-byte header
      bits 24..31: message type
+4  payload (length - 4 bytes)
```

- Minimum frame length 4 (header only). No checksum, no sequence, no encryption, no compression. Little-endian throughout.
- macOS receive path:
  - reader allocates a **4,000,000-byte (`0x3d0900`)** reassembly buffer;
  - after reading the 4-byte header, if `total_len >= 0x3d0901` (i.e. `> 0x3d0900`) logs an error and closes the connection;
  - maximum accepted frame = **4,000,000 bytes**. (Android's send limit is `0x4c4b38` payload + 8-like total ≤ `0x4c4b40`; a clean-room phone targeting macOS must keep frames ≤ 4,000,000 total bytes.)
- Reader uses `poll` with 100 ms slices, pipelined frame extraction, and dispatches complete frames synchronously on the reader thread.
- Idle timeout: if configured timeout (`10.0 s`) has elapsed since the **last complete frame**, the reader returns and the connection closes. Completion refreshes the timer. No periodic host keepalive; `0x09` is sent per video frame.

Device-info block (**0x118 bytes**, identical to Windows/Android):

| Offset | Size | Field |
|---|---|---|
| 0x00 | 4 | Header `(type << 24) | total_len`; type `0x01`, total_len ≥ `0x118` (canonical `0x01000118`) |
| 0x04 | 16 | UID bytes |
| 0x14 | 2 | Category u16 (Android 2.9.7 sends `2`; DNS-SD peers get hardcoded `7`) |
| 0x16 | 2 | u16 constant (Android sends `2`; host ignores) |
| 0x18 | 0x100 | Device name, NUL-terminated UTF-8 |

Appears in: UDP discovery datagram, TCP frame type `0x01`, and raw 0x118-byte response on port 4697.

---

## 5. Message catalog (host perspective)

Frame dispatcher switch is on `type = byte[3]`. Unless noted, layouts match `IRIUN_CLEANROOM_SPEC.md` §8 and `IRIUN_ANDROID_CLEANROOM_SPEC.md` §4.

### 5.1 Incoming (phone → macOS host, TCP 4699)

| Type | Handler / payload | macOS behavior |
|---|---|---|
| `0x01` | `0x118` device block (UID abs +0x04, category u16 abs +0x14, name[0x100] abs +0x18) | Updates every peer matching frame UID or connection UID with category and name; refreshes peer lists. No stage change. |
| `0x02` | Header only (4 B) | Stage 0 + reset: clears active session connection, resets decoder/renderer frame timings, deactivates virtual camera stream, notifies UI; does not necessarily free decoder. |
| `0x03` | Header only | Calls no-op slot, conditionally sends `0x0c` (see below), sends 4-byte reply **`0x04000004`**. Legacy handshake/ping. |
| `0x05` | Any (4 B observed) | If peer stage != 3 → stage 3; calls no-op slot. Effective "authorized/ready". Android 2.9.7 never sends it. |
| `0x07` | `≥ 8`: abs +0x04 skipped, abs +0x08 raw Opus packet | Opus decode (48 kHz mono, max 0x5a00 samples) → int16 → float32 → shared-memory audio FIFO. No auth/stage check. |
| `0x08` | `≥ 8`: abs +0x04 **float PTS seconds**, abs +0x08 encoded H.264/HEVC access unit | If stage != 3 → stage 3; enqueue `{ts_bits, len}` + bytes into decoder ring (7,000,000-byte ring, `0x6ad000` AVPacket). |
| `0x09` | 16 B (host timing feedback) | Ignored (no-op) when received by host. |
| `0x0a` | flags u32 abs +0x04, count u32 abs +0x08, entries `{u32 w, u32 h, float fps}` from abs +0x0c | Sets active connection; only **bit 16** of flags (HEVC request) is read; bit0 audio-available is ignored. Selects format from phone list, destroys old decoder, creates decoder (HEVC→H.264 fallback), sends `0x11`, optional `0x0c`, `0x0b`, `0x1a`, activates virtual camera stream. |
| `0x0e` | any | No-op. |
| `0x10` | 12 B: abs +4 u32 button, abs +8 u32 value_bits | Forwards to UI `CameraCallBack`/`SwiftCameraCallBack` via button dispatch (2 flash, 3 flip, 4 zoom, 5 camera, 10 mic, 11 shutdown, 12 focus-enable, 13 battery, others ignored on UI bridge). |
| `0x13` | 20 B: 4 × u32 at abs +4..+16 | ISO telemetry → `handleIsoMsg:mini:maxi:value:manual:`. |
| `0x14` | 20 B: floats min/max/value + u32 manual | Exposure-time telemetry → UI. |
| `0x15` | 20 B: float min/max/step/value | Exposure-bias telemetry → UI. |
| `0x16` | 20 B: u32 min/max/value/manual | White-balance telemetry → UI. |
| `0x17` | 16 B: u32 reserved abs +4, u64 challenge abs +8 | Stage 4; look up stored hash for connection UID. If nonzero, reply `{0x17000010, 0, hash ^ challenge}` (lower dword XOR lower dword, upper XOR upper); if zero, send nothing. Also prompts UI passcode view with UID/name. |
| `0x18` | count u32 abs +4, currentIdx u32 abs +8, count × `char[0x100]` at abs +0x0c | Join non-empty names with `/`, forward `handleCamListMsg:names:currentIdx:`. |
| `0x19` | 12 B: flags u32 abs +4, float distance abs +8 | Focus-distance telemetry → UI. |
| other | — | Ignored. |

### 5.2 Outgoing (macOS host → phone)

| Type | Bytes / layout | When sent |
|---|---|---|
| `0x04` | `{0x04000004}` | Reply to incoming `0x03`. |
| `0x09` | `{0x09000010, float ts, float interval, float renderDuration}` | Before `avcodec_send_packet` for each `0x08`: echoes current frame's timestamp plus **previous** frame's decode/transfer interval and render/scale duration. Host time after send recorded for next interval. |
| `0x0b` | `{0x0b000018, u32 audio_enable=1, u32 codec, u32 w, u32 h, float fps}`; codec `1`=H.264, `2`=HEVC | After decoder creation in `0x0a` handler; and by tick thread when selected format/decoder changes while connected. |
| `0x0c` | `{0x0c00010c, u32 15, u32 15, char[0x100]}` | On incoming `0x03` and `0x0a`, only if `NSUserDefaults` key **`e`** exists; the key is read and removed. The string (log text such as `"so.123"`/`"mc.77"`, ≤255 bytes) is copied to +0x0c, rest zero. If absent, `0x0c` is **not sent**. Android logs this as diagnostic `"perr-15@15:<string>"`. |
| `0x10` | `{0x1000000c, u32 button, u32 value_bits}` | UI actions (see §7.3). |
| `0x11` | `{0x1100000c, u32 15, u32 15}` | Sent on incoming `0x0a`, before `0x0c`/`0x0b`. (Windows sends 12,17.) |
| `0x12` | `{0x12000010, float x, float y, u32 af}` with `af = (bool)` | Focus tap/lock from `-[Engine focus:af:]`; coordinates normalized 0..1. |
| `0x17` | `{0x17000010, u32 0, u64 (challenge ^ hash)}` | Reply to passcode challenge when a stored hash exists. |
| `0x19` | `{0x1900000c, u32 flags, float distance}` | Focus distance from `-[Engine setFocusDistance:distance:]`. |
| `0x1a` | `{0x1a000010, u32 totalCameras, u32 instanceIdx, u32 statusVal}` | Sent at end of `0x0a` handling with `statusVal = 0`, and by tick thread when status value changes (`1` or `2`). `totalCameras = cameraCount` passed at open (1 or 4), `instanceIdx = publicIdx`. Android only acts on it when totalCameras ≥ 2 (status icon index/color). |

### 5.3 Handshake sequence (Android v2.9.7 phone → macOS host)

```
App connects TCP to phone:4699 (direct or ADB-forwarded 127.0.0.1:<local2>)
Reader ready, stage 2

Phone on accept: stop UDP broadcaster; if passcode configured send 0x17 challenge;
                 send 0x01 device block, 0x0a format list (flags bit0 audio, bit16 HEVC), 0x18 cam list.

macOS on 0x17: stage 4; UI prompt/lookup hash; if hash != 0 reply 0x17 {0, challenge ^ hash}.
macOS on 0x01: update peer name/category.
macOS on 0x0a: choose format; create decoder (HEVC if bit16 and VideoToolbox succeeds, else H.264);
               send 0x11 {15,15};
               if NSUserDefaults "e" present: send 0x0c {15,15,string};
               send 0x0b {audio=1, codec, w, h, fps};
               send 0x1a {cameraCount, publicIdx, 0};
               activate virtual-camera stream.

Phone on 0x11: store host constants (15,15) for analytics; status-icon container check (type==12 && ver<16) false.
Phone on 0x0c: log "perr-15@15:<text>"; no state effect.
Phone on 0x0b: reset stream clock/stats; if auth_pending -> "Access denied", no stream;
               else start/reconfigure MediaCodec (codec,w,h,fps) and enable Opus if audio flag != 0.
Phone sends 0x08 video (float pts + AU) and 0x07 Opus audio, plus 0x10 buttons and 0x13-0x16/0x18/0x19 telemetry.
macOS on first 0x08 (or 0x05): stage 3.
macOS per 0x08: enqueue decode; decoder worker sends 0x09 echo/interval/render before send_packet.
```

Details:
- Passcode hash = **FNV-1a 64-bit** over UTF-8 passcode bytes: offset basis `0xCBF29CE484222325`, prime `0x100000001B3`; empty passcode → 0.
- `setPasscode` also finds the peer by UID and resets its stage to 0 to force re-auth.
- Stored passcode slots: `NSUserDefaults.standardUserDefaults`:
  - `pu0..pu49` = NSData 16-byte UID;
  - `ph0..ph49` = integer 64-bit hash;
  - `pIdx` = next rotation index (0..49, wraps after 49: code increments if idx <= 48 else 0).
  - Lookup loops `i = 0..49`, stops at first missing `pu<i>` or entry whose length != 16.
- Passcode UI text default peer name is `"Phone"` when unknown.
- Auth is enforced phone-side; macOS does not gate outgoing controls/media on auth result. It simply answers `0x17` and waits for first `0x08`/`0x05` to reach stage 3.

### 5.4 Format negotiation / selection

- Incoming `0x0a` flags: only bit 16 (HEVC) is examined; bit 0 audio-available is ignored; `0x0b` always sends `audio_enable = 1`.
- If count == 0, default entry `{640, 480, 30.0f}` is inserted.
- Selection target preference:
  - if virtual-camera stream reports an active format (via CMIO `'fpt '`/`'rate'`), use its dimensions/aspect as target;
  - else if preview is enabled (`-[Engine enablePreview:]`), prefer **1280×720**;
  - else prefer **640×360**;
  - match against phone-advertised list by size/aspect with tolerance, picking best fit; fallback to 640×480.
- Selected actual `{w,h,fps}` used for `0x0b` and decoder output scaling. No format-list UI callback is implemented on macOS (dispatcher slot returns 0); the format list is not shown to the user as on Windows.

---

## 6. Media pipelines

### 6.1 Video receive and decode

- Static FFmpeg subsystem contains `libavcodec`, `libavutil`, `libswscale`; no `libavformat`, `libavfilter`, or `libswresample`. Exact version string is not embedded; source-path strings/layout indicate an FFmpeg 7.x/8.x-era subset (`libavcodec/hevc/...`, `aom_film_grain.c`, `AVFrame` 0x1b8 bytes, `AVCodecContext` 0x360 bytes).
- Decoder setup:
  - **H.264** (`AV_CODEC_ID_H264 = 0x1b`): FFmpeg software decoder, no hardware config scan.
  - **HEVC** (`AV_CODEC_ID_HEVC = 0xad`): scans `avcodec_get_hw_config` for a config with `AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX` and device type **6 = VideoToolbox**; sets `pix_fmt` to that HW pixel format, custom `get_format` callback, creates `AVHWDeviceType 6` device context, stores device ref. If decoder creation fails, retries with **H.264** (there is no software-HEVC fallback).
  - No extradata, no `avcodec_parameters_to_context`, no parser; SPS/PPS must be in-band in access units.
  - Sets option `refcounted_frames = 1`; no `avcodec_flush_buffers` or EOS drain; no parser.
- Input queue:
  - 7,000,000-byte ring accumulator (`ring` + `av_new_packet` 7,000,064 bytes).
  - `0x08` handler stores `ts` as **raw IEEE-754 float bits** and enqueues `{ts_bits, len}` metadata + bytes. If the chunk exceeds remaining ring space, logs `"sd.L<len>.F<free>"` and drops whole chunk.
  - Worker thread pops one chunk, copies into `AVPacket`, sets `pkt->pts = ts_bits` (not rescaled), `pkt->size = len`.
  - **Before** `avcodec_send_packet` calls timing callback to send `0x09` (current echo ts + previous stats) and records current time.
  - Calls `avcodec_send_packet`; then calls `avcodec_receive_frame` **once** per packet (no receive loop). Non-zero return including EAGAIN is treated as failure for that frame → publishes black frame; no flush/drain.
  - HW pixel formats `0x9d` (VideoToolbox) or `0x33` are received into temporary frame then `av_hwframe_transfer_data` into the pool frame.
  - Decoded frame stored in 2-slot frame pool with `ts_bits`; chooses older ready frame by timestamp (FIFO).
- Decode timing:
  - `interval` for next `0x09` = time from previous `0x09` send to start of frame completion handling (decode + HW transfer wait).
  - `renderDuration` = frame completion handling duration (scale/crop/copy/publish), stored for next `0x09`.
  - FFmpeg output PTS is unused; only the phone-provided float timestamp is echoed and carried as metadata.

### 6.2 Video frame conversion and virtual-camera publish

After a decoded frame arrives (or error/blank indication):

1. Read target virtual-camera format (`width,height`, target format code, fps) from the CoreMediaIO stream properties (defaults 1280×720, fps 30, format code **3**).
2. Source pixel format: snapshot decoded frame format; deprecated `YUVJ420P` (12) normalized to `YUV420P` (0).
3. Target format code mapping to swscale destination:
   - code `1` → `AV_PIX_FMT_YUYV422` (1);
   - code `2` → `AV_PIX_FMT_YUV420P` (0);
   - code `3` (default) → `AV_PIX_FMT_ARGB` (25);
   - other → log `"qc"` and skip frame.
4. Computes aspect-preserving center crop/letterbox/scale rectangle from source to target dimensions.
5. `sws_getCachedContext` + `sws_scale` with flags `0x10` (`SWS_POINT`) into the virtual-camera raw frame buffer (max 3840×2160×4 = `0x1fa4000` bytes). For 4K-width cases where dimensions differ, first scales to a `srcW*srcH*4` temp buffer and then `vImageScale_ARGB8888` into the ARGB buffer; failure fills buffer with `0x7f`.
6. Sample buffer creation:
   - drops frame if `CMSimpleQueueGetCount > 1` or >= capacity;
   - `CVPixelBufferCreate` with attrs `kCVPixelBufferIOSurfacePropertiesKey={}`, `kCVPixelBufferCGImageCompatibilityKey=true`, `kCVPixelBufferCGBitmapContextCompatibilityKey=true`;
   - pixel format: format code 3 → **`kCVPixelFormatType_32ARGB` (`0x20`)**; otherwise **`'y420'` (`0x79343230`, bi-planar 4:2:0 YUV)**;
   - copies rows into the pixel buffer (ARGB single plane or Y/UV planes for `'y420'`);
   - timing from `clock_gettime_nsec_np(CLOCK_UPTIME_RAW=8)` converted to `CMSampleTimingInfo`; lazily creates `CMIOStreamClock` via `CMIOStreamClockCreate` and posts `CMIOStreamClockPostTimingEvent`;
   - `CMVideoFormatDescriptionCreateForImageBuffer` + `CMIOSampleBufferCreateForImageBuffer`, sequence = incrementing u64, then `CMSimpleQueueEnqueue`.
7. Preview snapshot stored for UI: format/width/height/linesize/data pointers in engine fields; UI later converts via separate sws context to RGBA (`AV_PIX_FMT_RGBA = 26`, flags 1 = bilinear).

Error/blank path: zeroes raw frame buffer, publishes black frame through same sample-buffer path.

### 6.3 UI preview and placeholders

- Preview (`-[Engine drawPreviewImage:width:height:]`): `NSBitmapImageRep` 8 bps, 4 samples/pixel, alpha, non-planar, device RGB, 32 bits/pixel, bytesPerRow = width*4 (RGBA). Uses sws_scale from last decoded frame snapshot to RGBA (fast bilinear).
- `CameraImageView` clamps preview bitmap to **≤ 1280×720** preserving aspect ratio; draws aspect-fit centered.
- App-side placeholder pump (when virtual-camera stream not active and stream running):
  - draws dark background; title `"Iriun Webcam"` or `"Iriun Webcam #N"` (N = index+1) in Lucida Grande; `"Looking for the phone"` in Courier Bold (with a mirrored/reflected copy);
  - if `blankVideo` flag set: solid green frame;
  - creates same 32ARGB CVPixelBuffer/CMIOSampleBuffer and enqueues; loops roughly every 10 ms; when active does nothing.
- Extension-side placeholder: when its sink stream is not started, timer generates BGRA pool frames drawing `"Please start Iriun Webcam"` in Courier Bold 20 on dark background (with reflected copy) and sends them on its source stream.

### 6.4 Audio decode and shared-memory output (main app)

- Opus decoder created per engine instance: `opus_decoder_create(48000, 1)` (48 kHz, mono). Static libopus decoder (`opus_decode_float` wrapped with float→int16 conversion). Exact libopus version not embedded (likely 1.4/1.5-era layout).
- Incoming `0x07`:
  - `payload = frame + 8`, `len = total_len - 8`; abs +4 dword ignored.
  - Decode up to `0x5a00` = 23,040 samples into int16 buffer. Wrapper scales float × 32768, clamps `[-32768, 32767]`, rounds to int16. Negative/error frames are not guarded before `samples * 2` (same class of bug as Windows).
- Producer converts each int16 sample to float32 (`sample / 32768.0f`) and appends into POSIX shared memory FIFO under mutex, capped at `0xbb7c` check → maximum **`0xbb80` bytes (12,000 samples / 250 ms)** added. Excess samples in a decode result are dropped.
- Shared-memory contract (designed for interop with `IriunMic` 1.5):

Name:
```
"/A82983DF6C" + "1" + decimal(deviceIndex)
```
for device indices 0..3 → `/A82983DF6C10`, `...11`, `...12`, `...13`.

Creation/attach:
- `IriunMic` HAL plug-in is the **creator**: `shm_open(name, O_RDWR, 0666)`; if that fails, `shm_open(name, O_RDWR|O_CREAT, 0666)` + `ftruncate(fd, 0x17aa8)`; then `mmap(NULL, 0x17aa8, PROT_READ|PROT_WRITE, MAP_SHARED, fd, 0)`. On creation it zeroes the segment, writes magic `1` at `0x0`, initializes a process-shared mutex at `0x17728` (`pthread_mutexattr_setpshared(..., PTHREAD_PROCESS_SHARED)`).
- Main app only **attaches**: `shm_open(name, O_RDWR, 0666)` (never creates), `mmap` same flags/size, validates magic must be `1`, increments attach refcount, writes streaming-enable flag, marks app-attached. It retries lazily from its periodic tick if the segment does not exist.
- Refcount at `0x4`: incremented on attach by both, decremented on detach; side that sees previous value ≤ 1 calls `shm_unlink(name)`.

Segment layout (`0x17aa8` = 96,936 bytes):

| Offset | Size | Type | Meaning |
|---|---|---|---|
| `0x00000` | 4 | int32 | Magic/initialized marker; must be `1` |
| `0x00004` | 4 | int32 | Attach/reference count |
| `0x00008` | 0x18 | — | Reserved/zero |
| `0x00020` | `0x17700` | float32[24000] | Linear FIFO of mono float32 samples (96,000 B = 500 ms @ 48 kHz), always left-aligned at `0x20`, compacted by memmove, **not** a wrapping ring |
| `0x17720` | 4 | uint32 | FIFO byte length `count` (multiple of 4, 0..`0x17700`) |
| `0x17724` | 1 | uint8 | App-attached flag (1 while main app mapped, 0 on detach); not read by plug-in |
| `0x17725` | 1 | uint8 | Streaming enable flag: written by app (from virtual-camera active state); plug-in outputs silence when 0 |
| `0x17726` | 2 | — | Padding |
| `0x17728` | 0x40 | pthread_mutex_t | Process-shared mutex protecting FIFO samples + `count` (macOS x86_64 pthread_mutex_t = 64 bytes) |
| `0x17768` | 0x40 | — | Reserved/zero |
| `0x177a8` | `0x300` (768) | char[768] | Error-description string buffer: plug-in writes `"mi:" + "<subsystem>:<decimal code>"` when empty; app on detach saves non-empty string to `NSUserDefaults` key `"e"` and clears first byte |
| end | | | `0x17aa8` |

- No timestamps, sequence numbers, sample-rate/channel header, or atomics in shared memory; audio format is a hard-coded contract: **48 kHz mono float32 normalized −1..1**. Synchronization is the single process-shared mutex plus plain byte flags.
- No video data ever enters this segment.

### 6.5 `IriunMic` HAL plug-in (version 1.5)

- Bundle id `com.iriun.mic`; factory `IriunMic_Create`; requires `/Applications/IriunWebcam.app` to exist (`access(..., F_OK)`).
- IOAudio selector→device index mapping (from table at `0x58e0`): **selector 12 → index 1, 13 → 0, 14 → 2, 15 → 3**. Index is used in shm name suffix.
- Number of microphones exposed is 4 if `/Library/Preferences/com.iriun.webcam.multicam` exists, otherwise 1.
- Supported property selector mask `0xd008` (selectors 3, 12–15); stream format is **48 kHz, stereo, interleaved float32** (`frameCount * 8` bytes).
- Read callback (`_FillAudioBuffer` → `CMacMic::FillAudioBuffer`):
  1. If shm missing or streaming-enable flag `0x17725 == 0`: zero-fill output and return silence.
  2. Record current FIFO byte count in an in-object 200-entry history; track min/max. Every 200 fills reset history/drop counters.
  3. Latency trim: `excess = 2*min - (max + frames*4) - 0x3c0` (target residual `0x3c0` = 960 bytes = 240 mono samples = 5 ms). If `excess > 0`, lock, subtract `excess` from `count`, memmove FIFO left by `excess` (drop oldest), unlock.
  4. Lock; for each output frame: if remaining < 4 bytes, compact leftover, unlock, zero-fill remaining, count underrun; otherwise read one float32 mono sample, write it to both left and right output channels, decrement count. After loop memmove leftover samples to front, unlock.
  5. HAL read multiplies all output floats by plug-in software volume scalar.
- Error reporting: `_MyErr` formats `"<subsystem>:<decimal>"` and appends to shared error string buffer after `"mi:"` (e.g. `"mi:mm:60"`); app persists it to defaults key `"e"` which later appears in `0x0c` diagnostic frame.
- Lifecycle: `_StartHW` allocates/constructs `CMacMic` and attaches/creates shm; `_StopHW` detaches (decrement refcount, munmap, conditional unlink, close). App-lazy attach on tick; app toggle updates streaming-enable flag immediately.

---

## 7. CoreMediaIO virtual-camera extension and app binding

### 7.1 Extension device model

Bundle `com.iriun.macwebcam.extension` (version 1.4 build 5), Mach service `R84MX49LQY.com.iriun.macwebcam`, Swift module `com_iriun_macwebcam_extension`.

- Swift classes: `ExtensionProviderSource` (`CMIOExtensionProviderSource`), `VideoExtensionDeviceSource`/`VideoExtensionStreamSource`/`VideoExtensionStreamSink`, plus audio counterparts (`AudioExtensionDeviceSource`/`AudioExtensionStreamSource`/`AudioExtensionStreamSink`).
- Provider reads `NSUserDefaults(suiteName: "R84MX49LQY.com.iriun.webcam")` key **`"cameraCount"`**; value 1..4 creates that many devices, otherwise default 1. (The writer of this setting in the main app was not identified statically; main app multicam gate is `/Library/Preferences/com.iriun.webcam.multicam`.)
- Devices (index 0..3):
  - names: `Iriun Camera`, `Iriun Camera #2`, `Iriun Camera #3`, `Iriun Camera #4`;
  - fixed UUID device IDs: `5A0B78EA-4C72-485C-B87D-086EC8E5E180`, `...E181`, `...E182`, `...E183`;
  - provider manufacturer property: `"Iriun"`;
  - device available properties: transport type, model, and custom property **`"4cc_coun_glob_0000"`** (camera count; app compares/writes).
- Streams per device:
  - **`IriunVideoSource`**, direction 0 (source; extension → host camera clients);
  - **`IriunVideoSink`**, direction 1 (sink; receives sample buffers from client);
  - audio source/sink streams exist analogously.
  - Both video streams are added to each device with identical 7-format tables; defaults active format 0, frame duration 1/30, frame rate 30.0, not running.

### 7.2 Advertised formats and properties

| # | Width | Height | Orientation |
|---|---|---|---|
| 0 | 1280 | 720 | landscape |
| 1 | 640 | 360 | landscape |
| 2 | 640 | 480 | landscape |
| 3 | 1920 | 1080 | landscape |
| 4 | 3840 | 2160 | landscape |
| 5 | 720 | 1280 | portrait |
| 6 | 1080 | 1920 | portrait |

- Every format description uses pixel format **`'BGRA'` (`0x42475241`, `kCVPixelFormatType_32BGRA`)**.
- Each stream format: max frame duration `CMTimeMake(1, 30)`, min frame duration `CMTimeMake(1, 60)`, valid frame durations `[1/30, 1/60]`.
- Buffer pool per format: BGRA, IOSurface-backed, width/height keys, aux allocation threshold = 5.
- Stream properties:
  - `CMIOExtensionPropertyStreamActiveFormatIndex` (default 0);
  - `CMIOExtensionPropertyStreamFrameDuration` (default 1/30);
  - sink custom **`"4cc_rate_glob_0000"`** = float frame rate (`timescale / value`);
  - sink custom **`"4cc_runn_glob_0000"`** = bool running state.

### 7.3 Extension sample-buffer relay

- Source stream start/stop increments/decrements a device streaming counter and starts/stops a dispatch timer; while `sinkStarted` is false the timer produces placeholder frames via a CoreGraphics/CoreText-drawn BGRA CVPixelBuffer:
  - background + `"Please start Iriun Webcam"` (Courier Bold 20) + reflected/mirrored copy; sent on `IriunVideoSource` with host-clock timing.
- Sink stream `startStream` sets `sinkStarted = 1` and calls `CMIOExtensionStream.consumeSampleBufferFromClient:completionHandler:`. When a client sample buffer arrives:
  - records host time, computes `hostTimeInNanoseconds`, creates `CMIOExtensionScheduledOutput(sequenceNumber, hostTimeInNanoseconds)`;
  - if any source stream client is active, calls `IriunVideoSource.sendSampleBuffer:discontinuity:0 hostTimeInNanoseconds:` with the **same `CMSampleBuffer`** unchanged;
  - notifies sink's `scheduledOutputChanged`;
  - re-arms `consumeSampleBufferFromClient`. If empty result, sleeps 1 ms or 10 ms and re-arms.
- The extension does not inspect/convert pixels, use shared memory, network, or files.

### 7.4 Main-app binding to the CMIO device

- For each engine instance (public index 0..3), the low-level video/camera module:
  1. maps the audio shm (section 6.4);
  2. enumerates all CMIO devices via `CMIOObjectGetPropertyData` (`'dev#'`), matches device `'uid '` against the fixed UUID table (index = publicIdx, case-insensitive) and optionally sets custom `'coun'` property to requested `cameraCount`;
  3. enumerates device streams (`'#stm*'`), inspects format descriptions (`'pfta'`/`'ptfa'`), selects a video stream (`media type 'vide'`), stores device and stream object IDs;
  4. calls `CMIOStreamCopyBufferQueue` (no-op callback) to obtain the queue and `CMIODeviceStartStream(device, stream)`;
  5. spawns app placeholder pump thread (section 6.3).
- On each publish, app reads stream properties:
  - `'fpt '` → `CMVideoFormatDescriptionGetDimensions` → target width/height (default 1280×720);
  - `'rate'` → float frame rate (default 30.0), only when OS version flag set;
  - `'runn'` → whether stream running.
- Static caveat: the app enumerates a video stream and enqueues sample buffers via the queue returned by `CMIOStreamCopyBufferQueue`; the extension receives client buffers on its **sink** stream and forwards them to its **source** stream. The exact stream picked by the `'#stm*'` enumeration was not dynamically validated; direction-consistent interpretation is app → extension sink → extension source → consuming camera apps. A clean-room implementation can use the documented CMIOExtension client sink API directly rather than reproducing this legacy queue pattern.

---

## 8. Engine API, instances, callbacks, controls

### 8.1 ObjC `Engine` wrapper → C++ core

`Engine` ivars: `publicIdx`, `cameraCount`, `client`, `bitmapRep`, `bitmapWidth`, `bitmapHeight`.

| ObjC method | Behavior |
|---|---|
| `initWithIndex:cameraCount:` | Stores publicIdx/cameraCount; zeroes preview fields |
| `open` | Allocates C++ EngineClient (`0xb658`), constructs with cameraCount/publicIdx, registers in global client vector, sets client, calls EInitialize: allocates virtual-camera/audio context (`0x1fa48c8`), starts tick thread; returns 0 on success |
| `close` | Removes client from vector, destroys engine (joins tick thread, destroys virtual-camera/decoder/audio, discovery+ADB if instance 0) |
| `onAppExit` | Iterates all clients and destroys them |
| `drawPreviewImage:width:height:` | Pulls RGBA preview from client snapshot and draws into view |
| `selectPhone:` | Matches tag string to peer and enqueues connect message for tick thread |
| `toggleCamera` / `toggleMic` / `toggleFlash` / `flipImage` | Send `0x10` buttons **5 / 10 / 2 / 3**, value 0 |
| `focus:af:` | Sends `0x12 {float x, float y, u32 af}` (`af = (arg != 0)`) |
| `setIso:` | `0x10` button 6, raw int |
| `setExpTime:` | `0x10` button 7, raw **float bits** |
| `setExpBias:` | `0x10` button 8, raw **float bits** |
| `setWB:` | `0x10` button 9, raw int |
| `setFocusDistance:distance:` | `0x19 {u32 flags, float distance}` |
| `setZoom:` | `0x10` button 4, raw int |
| `setBlankVideo:` | Sets virtual-camera blank flag (drives green placeholder when stream inactive) |
| `setPasscode:code:` | FNV hash + reset peer stage; persist NSUserDefaults passcode slot |
| `enablePreview:` | Sets preview-enable flag used in format preference |
| `shutDown` | `0x10` button 11, value 2 |
| `usbEvent:` | Wakes ADB watcher with event flag (1 or 2) |
| `selectCamera:` | `0x10` button 14, index |

All senders silently drop when there is no active session connection; sends are mutex-protected on the connection.

### 8.2 Multi-camera / instances

- `CameraController viewDidLoad` computes `cameraCount = access("/Library/Preferences/com.iriun.webcam.multicam", 0) == 0 ? 4 : 1` and creates `Engine` with its controller index and that count.
- Core has global `engines[4]` table; only instance with `publicIdx == 0` creates discovery + ADB subsystems (shared peers/tables).
- Every instance has its own tick thread (10 ms tick, message queue for select/refresh), decoder, active connection, virtual-camera/audio context, selected peer UID, and status cache.
- Tick thread processes:
  - select/connect requests (enqueued by `selectPhone:`);
  - peer-list refresh (queued by peer add/update/stage changes) → builds UI entries;
  - every ~10 ticks checks status-indicator value and selected format changes → sends `0x1a` / `0x0b`.

### 8.3 Peer list and selection quirk

- Peer list excludes peers with stage 3 unless they are the selected UID.
- UI tag for a peer is **decimal string of the first 4 UID bytes interpreted as signed little-endian u32** (not full 16-byte UID). Selection compares this string against peers with category 7 or 2.
- Display text: peer name plus `" [USB]"` if ADB/USB, else `" [WiFi]"` only if category != 7 (DNS-SD-discovered peers show no suffix unless USB).

### 8.4 Callback bridge and threading

- Native core callbacks go to an embedded `CameraCallBack` ObjC object per engine, which forwards to a shared Swift `SwiftCameraCallBack` singleton.
- `SwiftCameraCallBack` methods marshal to the main UI queue (`DispatchQueue.main.async`) and look up the `CameraController` by `idx` in a global table:
  - `peerStatusChangedWithIdx:status:`;
  - `updatePreviewWithIdx:width:height:` (sets needDisplay on preview);
  - `handleCameraButtonMsgWithIdx:value:`, `handleMicButtonMsg...`, `handleFlashButtonMsg...`, `handleFlipButtonMsg...`;
  - `handleIsoMsgWithIdx:mini:maxi:value:manual:`;
  - `handleExpTimeMsgWithIdx:mini:maxi:expTime:manual:`;
  - `handleExpBiasMsgWithIdx:mini:maxi:step:value:`;
  - `handleWBMsgWithIdx:mini:maxi:value:manual:`;
  - `handleFocusDistanceWithIdx:flags:distance:`;
  - `handleBatteryInfoMsgWithIdx:level:`;
  - `handleZoomMsgWithIdx:value:`;
  - `handleShutDownMsgWithIdx:value:`;
  - `handleEnableFocusMsgWithIdx:`;
  - `handleCamListMsgWithIdx:namesData:currentIdx:`;
  - `setPhoneSelectionWithIdx:menuIndex:tagData:txtData:selected:`;
  - `configurePasscodeViewWithIdx:uid:name:` (looked up/direct call; UID as 16-byte NSData).
- Native callback threads: connection reader thread for incoming control/auth/stage changes; tick thread for status/format/peer lists; discovery/ADB threads for peer changes. UI controls call send directly from main thread under connection mutex.

### 8.5 Incoming button events (phone → host)

UI callback button IDs handled on macOS bridge:
- `2` flash, `3` flip, `4` zoom, `5` camera menu, `10` mic, `11` shutdown panel, `12` focus-enable, `13` battery percentage; other IDs ignored by UI bridge (but still consumed by native logger/state).
- Values for buttons 7/8 in outgoing host packets are IEEE-754 float bits; other buttons pass integer bits (e.g. button 11 value 2 on shutdown).

---

## 9. macOS-specific differences vs Windows / Android summary

| Area | Windows (`engine.dll`, v1.1022-era) | macOS 2.9.1 |
|---|---|---|
| Wrapper | P/Invoke exports | ObjC `Engine` + Swift UI |
| Engine object | `0xb5b8` | `0xb658` |
| Discovery refresh | DNS-SD browse cancelled/restarted every 8 s during countdown | DNS-SD never restarted; UDP interface sockets rebuilt only when interface addresses change (5 s check) |
| Max TCP frame | `0x4c4b40` (5,000,000) | **`0x3d0900` (4,000,000)**, reject `>= 0x3d0901` |
| TCP idle timeout | 5 s usbmuxd path | **10.0 s** for all connections; connect timeout ~4 s |
| USB | usbmuxd + external `adb.exe` | **ADB only**, bundled `/Applications/IriunWebcam.app/Contents/MacOS/adb` via `popen`; no usbmuxd; IOKit USB detector wakes watcher |
| Host constants `0x11`/`0x0c` | `12, 17` | **`15, 15`** |
| `0x0c` gate / payload | Registry `erd` read+delete; 0x100 zero bytes | NSUserDefaults key **`e`** (log string) read+delete; string at payload +0x0c (≤255 chars) |
| Passcode store | Registry `pu<N>`/`ph<N>`/`pIdx` | `NSUserDefaults` same keys (`pu` NSData, `ph` integer, `pIdx` integer) |
| Phone selection tag | full 16-byte UID string/tag | decimal string of signed LE first u32 of UID for UI tag |
| Multicam | 4 WPF tabs | 4 controllers iff `/Library/Preferences/com.iriun.webcam.multicam` exists, else 1 |
| HEVC decode | DXVA2 HW | **VideoToolbox** HW; fallback **H.264** on decoder creation failure |
| Decoder loop | loops receive_frame | **one** `avcodec_receive_frame` per packet; no flush/drain; non-zero → black frame |
| Audio sink | `DeviceIoControl(0x222010)` to virtual audio driver | POSIX shm `/A82983DF6C1<idx>` consumed by `IriunMic.driver` (48 kHz mono float32 FIFO → HAL 48 kHz stereo float32) |
| Video output | DirectShow/D3D render object | sws/vImage → ARGB buffer → `CVPixelBuffer`/`CMIOSampleBuffer` → CMIO extension relay |
| UI format list | FormatListCb exposed | dispatcher slot returns 0; no format-list UI callback |
| Preview max | depends on WPF UI | `CameraImageView` clamps ≤ 1280×720; RGBA `NSBitmapImageRep` |
| `0x1a` status | sent on `0x0a` and status change | sent as `{cameraCount, publicIdx, 0}` at end of `0x0a`, then tick updates 1/2 on status change |

Everything else in the wire protocol — framing, ports, multicast groups, device block, message payloads, FNV-1a passcode, `0x09` timing semantics, `0x0b` format request, control/telemetry messages — matches the Windows/Android reference. (Android v2.9.7 recognizes the same incoming host messages regardless of whether host sends 12,17 or 15,15; only analytics/UI checks differ.)

---

## 10. Clean-room implementation checklist (macOS host)

### 10.1 Wire-compatible host core

1. **Discovery**
   - Join IPv4 `239.255.188.58:4698` and IPv6 `[FF02::2:D644]:4698` per eligible interface; accept datagrams ≥ `0x118` with header type 1 and length ≥ `0x118`; parse UID/category/name and source address; register peer with port 4699.
   - Browse DNS-SD `_iriunwebcam._tcp.`; require ≥32-char instance name, parse first 32 hex chars as UID; resolve host/port; add peer with category 7 and empty name; update on later `0x01`.
   - Enumerate interfaces via `getifaddrs` with the same reject/accept name filters; recreate UDP sockets when interface set changes; set `SO_REUSEADDR` + `SO_REUSEPORT`, `IPV6_V6ONLY` for IPv6, group memberships.
2. **ADB USB**
   - Spawn bundled/own `adb`; run `devices`, skip `:5555` lines, dedupe serials; allocate local ports from 4600 skipping in-use; run `-s <serial> forward tcp:<l1> tcp:4697` and `... tcp:<l2> tcp:4699`; connect `127.0.0.1:<l1>` and read one `0x118` type-1 frame within 2 s; add peer with ADB `127.0.0.1:<l2>`; remove stale entries; clean `adb kill-server` on exit; wake enumeration on USB hotplug notifications.
3. **Session TCP**
   - Connect with ~4 s timeout, TCP_NODELAY, SO_NOSIGPIPE; 10 s idle timeout refreshed on each complete frame; frame length cap 4,000,000 bytes; 4-byte LE header `(type<<24)|total_len`; no encryption/checksum; dispatch complete frames in stream order; support pipelined frames.
4. **Handshake/auth**
   - On incoming `0x01` update peer name/category (subset by UID + connection UID) and refresh list.
   - On incoming `0x0a`: parse flags (bit16 HEVC only), count, entries; default 640×480@30 if empty; select format (prefer active camera format → 1280×720 if preview enabled → 640×360; fallback 640×480); create decoder; send `0x11 {15,15}`; optionally send `0x0c {15,15,<diagnostic>}`; send `0x0b {1, codec, w,h,fps}`; send `0x1a {cameraCount, instanceIdx, 0}`; activate camera stream.
   - On incoming `0x17`: set stage 4; lookup stored passcode hash for UID (50 slots rotation); if nonzero reply `{0x17000010, 0, challenge ^ hash}`; if zero send nothing. FNV-1a 64 exact constants.
   - On incoming `0x05` or `0x08`: stage 3. On `0x02`: stage 0 and reset session/decoder/camera stream. On `0x03`: reply `0x04000004`.
   - Do not trust passcode as strong security: protocol sends challenge and XOR hash in the clear; implement bounds checks missing in vendor code.
5. **Media**
   - `0x08`: enqueue `{float ts bits, payload start +8}`; decode H.264 (software) or HEVC via VideoToolbox HW with H.264 fallback; no extradata/parser (expect in-band parameter sets); handle one or more frames per packet robustly; echo `0x09` before decode with current ts + previous decode interval/render duration; treat decode errors as black frame; preserve FIFO timestamp order; do not crash on frames > ring/packet limits (drop safely). Cap frames to 4,000,000 total for interoperability with vendor macOS host; accept what your own phone sends up to your chosen buffer limit.
   - `0x07`: decode Opus 48 kHz mono from offset +8; produce PCM for virtual microphone.
   - Controls/telemetry: handle `0x10` buttons, `0x13`/`0x14`/`0x15`/`0x16` camera telemetry, `0x18` camera list, `0x19` focus distance, and send `0x10`/`0x12`/`0x19`/`0x0b`/`0x09` matching layouts.

### 10.2 macOS sinks (clean-room design freedom)

- **Virtual camera:** implement a CMIOExtension system extension (or equivalent approved mechanism) that exposes a camera device; the clean-room host may pass frames to the extension via a private shared-memory/IPC contract chosen by you (the vendor's CMIO sample-buffer relay is internal and not part of the phone wire protocol). If compatibility with vendor extension is desired, match its advertised BGRA formats/properties and sample-buffer behavior in section 7; otherwise choose sane formats (e.g. BGRA/NV12) and document them. Note the vendor extension hard-codes 7 formats, max/min frame durations 1/30 and 1/60, and BGRA pools with IOSurface + threshold 5.
- **Virtual microphone:** if you ship your own Audio Server Plug-in (HAL), you can choose your own IPC; if interoperating with existing `IriunMic` 1.5, implement the exact `/A82983DF6C1<idx>` shm contract (magic, refcount, FIFO at `0x20`, count at `0x17720`, flags, process-shared mutex at `0x17728`, error string at `0x177a8`, 48 kHz mono float32 in / 48 kHz stereo float32 out, selector mapping 12→1,13→0,14→2,15→3).
- **Installation:** vendor uses bundled installer to place HAL driver in `/Library/Audio/Plug-Ins/HAL` and system extension inside app; clean-room should use its own bundle IDs, team identifiers, device UUIDs and names (avoid vendor marks). Fill `cameraCount`, device UUID mapping, stream formats and custom property names consistently between app and extension.
- **UI/preview:** preview can be capped at 1280×720 and converted to RGBA for display; placeholder rendering is cosmetic; multi-camera gate can be simplified or controlled in app settings.
- **Errors/lifecycle:** recreate/recover on interface changes, ADB unplug/replug, connection close/timeout, camera extension restart, and audio plugin restart; never require a specific engine instance index beyond your own mapping.

### 10.3 Scenario matrix

| Scenario | Expected behavior |
|---|---|
| Android phone on Wi-Fi, no passcode | UDP or DNS-SD finds peer; TCP 4699; phone sends 0x01/0x0a/0x18; host sends 0x11/0x0c?/0x0b/0x1a; video/audio/control flows; host echoes 0x09 per video AU |
| Android phone with passcode | First frame 0x17 challenge; host prompts/uses stored hash; replies 0x17 if known; phone enforces auth on 0x0b; unknown passcode → no video, "Access denied" on phone |
| ADB USB phone | ADB watcher forwards local ports, reads 0x118 from 4697, adds USB peer; session uses forwarded 4699; UI shows `[USB]` |
| Phone disconnect/idle | 10 s without complete frame closes session; host stage 0/1, resets decoder/virtual-cam, UI returns to idle; phone stops broadcaster and restarts it |
| HEVC advertised, VideoToolbox available | Host selects codec 2 if decoder creation succeeds; otherwise falls back to codec 1 (H.264) and sends 0x0b accordingly |
| Frame > cap | Host rejects/closes on > 4,000,000 (vendor macOS); clean-room should reject safely or negotiate smaller resolution |

---

## 11. Open questions / caveats

1. **Legacy CMIO queue direction:** static evidence shows extension sink consumes client sample buffers and forwards to source, while main app enumerates a video stream and enqueues on the queue from `CMIOStreamCopyBufferQueue`. Exact stream chosen and runtime behavior across macOS versions should be validated dynamically. The wire protocol and media conversion are unaffected.
2. **Extension `cameraCount` provisioning:** extension reads NSUserDefaults suite `R84MX49LQY.com.iriun.webcam` key `cameraCount`; where the main app (or installer) writes it was not located statically (main app gates on `/Library/Preferences/com.iriun.webcam.multicam`). A clean-room implementation should set its own count consistently.
3. **Pixel format mismatch under static reading:** extension advertises `'BGRA'` format descriptions, while the main app's CVPixelBuffer for default code 3 is created as `32ARGB` (`0x20`) and swscale writes `AV_PIX_FMT_ARGB`. Dynamic capture of a real session is needed to confirm what host camera clients ultimately see (likely CMIO/CoreVideo handles/reinterprets formats); clean-room should use BGRA consistently.
4. **FFmpeg/libopus versions:** not embedded. FFmpeg 7.x/8.x-era layout inferred; libopus likely 1.4/1.5-era. Behavioral/protocol spec does not depend on exact patch level.
5. **Audio shm error/lifecycle edge cases:** plugin writes error string via unchecked `strcat`; main app saves/clears it on detach; reserved ranges and exact behavior if shm persists across crashes are not fully specified. Clean-room should bound-check and use robust cleanup.
6. **Windows vs macOS `0x0c`:** Android v2.9.7 treats it only as diagnostic log; clean-room host can omit or send with local diagnostic text; do not rely on it for negotiation.
7. **Hard-coded vendor IDs/names:** bundle IDs, system extension Mach service, device UUIDs, HAL factory UUID, and display names are vendor-specific. A clean-room product should generate/own its identifiers and branding; include table only to understand wire/device interop.

---

## Appendix A — Key native address map (x86_64 slice, verification only)

### A.1 Main app `IriunWebcam` (base VM `0x100000000`)

| Address | Role |
|---|---|
| `0x10000916c` | Base engine ctor (constants 15/15 set by caller, Opus decoder 48k mono, discovery/ADB if index 0) |
| `0x10000b8d8` / `0x10000d9e4` | Wrapper/derived engine ctor (`0xb658` bytes), final primary vtable `0x1004627b0` |
| `0x10000dd68` | EInitialize: allocate virtual-camera/audio context (`0x1fa48c8`), tick thread |
| `0x1000097a8` | Frame dispatcher switch on header type byte |
| `0x10000944c` / `0x100009740` | Set / get peer stage and status callback |
| `0x100009e42` | Transport selection + connect TCP |
| `0x10000c712` / `0x10000c872` / `0x10000ca6a` / `0x10000cc6e` / `0x10000ce54` | Connection ctor / init+thread / connect worker / send / reader+framing (4,000,000 buffer, 10 s timeout) |
| `0x100005f8c` | Discovery thread (DNS-SD poll + UDP + 5 s interface refresh) |
| `0x1000067d6`, `0x100005a50`, `0x100005aca`, `0x100005bec`, `0x100005d6a`, `0x100005d88` | DNS-SD browse/resolve/address callbacks and peer insertion |
| `0x100006afc` / `0x1000067fa` / `0x100006f7e` / `0x1000071f4` / `0x1000073d4` | Interface filter / socket vector builder / IPv4 socket / IPv6 socket / IPv6 destructor |
| `0x100003e52` / `0x1000040ac` / `0x100004cbc` / `0x100004d60` / `0x10000526e` | ADB popen helper / parse+forward / ADB object ctor+thread / watcher loop / dtor |
| `0x10000a186` | Discovery peer add/update |
| `0x10000a450` / `0x10000a62c` | ADB peer add / remove |
| `0x10000a7d0` / `0x10000a994` | usbmuxd peer add / remove (dead on macOS) |
| `0x10000f428` | `0x0a` format negotiation handler |
| `0x10000e7de` / `0x10000e6d6` / `0x10000e724` / `0x10000f202` | Send `0x0b` / send `0x1a` / format match / preferred format |
| `0x100009bb0` / `0x100009b18` / `0x100009cd6` / `0x10000a144` | Send `0x11` / send `0x0c` / `0x17` reply / send `0x09` |
| `0x100008024` / `0x100008094` | Decoder create / FFmpeg setup (H.264 software, HEVC VideoToolbox device type 6) |
| `0x10000841a` | VideoToolbox `get_format` callback |
| `0x1000089d6` / `0x100008454` | Video enqueue into ring / decoder worker |
| `0x10000f79c` → `0x1000089d6` | `0x08` dispatch slot |
| `0x10000f81e` | Frame completion: snapshot for preview, scale/crop, publish |
| `0x10000ff58` | Preview sws_scale to RGBA |
| `0x100002908` / `0x100002c84` | CMIO sample-buffer publish / app placeholder pump |
| `0x10000f7b8` → `0x100003722` | `0x07` audio sink / shm producer |
| `0x10040be30` / `0x10040df30` / `0x10040bf20` | `opus_decoder_create(48000,1)` / decode+float→int16 / `opus_decode_float` |
| `0x100001ad0` | Virtual-camera/audio context ctor (default 1280×720@30, format 3, shm name) |
| `0x100001fca` / `0x100001d70` | Attach/map shm (`0x17aa8`) / detach/unmap/unlink |
| `0x100002864` | Set virtual-camera active flag + mirror to shm `0x17725` |
| `0x10000916c` / `0x1000092a6` | Audio/network base ctor (Opus) / base dtor |
| `0x10000aab8` / `0x10000b466` / `0x10000ba36` | FNV-1a hash+stage reset / setPasscode+NSUserDefaults persistence / passcode prompt+lookup |
| `0x10000b841` / `0x10000b7c2` | Read+delete NSUserDefaults `e` / write `e` |
| `0x10000bd66` | Button forward dispatch (2 flash, 3 flip, 4 zoom, 5 camera, 10 mic, 11 shutdown, 12 focus, 13 battery) |
| `0x100012e60`..`0x100013c50` | SwiftCameraCallBack methods |
| `0x100014a40` | CameraController viewDidLoad: multicam gate and Engine creation |
| `0x100022900` / `0x1000238f0` / `0x100023b90` | IOUSBDetector callback / init / IOKit notifications |

### A.2 `IriunMic` (base VM `0x100000000`)

| Address | Role |
|---|---|
| `0x758` | `CMacMic::CMacMic` (builds shm name `/A82983DF6C` + "1" + index) |
| `0xa4e` | `CMacMic::Initialize` (shm_open/mmap/create/init magic/mutex/refcount) |
| `0x93c` | `CMacMic::~CMacMic` (detach, refcount--, unlink, close) |
| `0xd56` | `CMacMic::FillAudioBuffer` (latency trim, pop mono→stereo, underrun) |
| `0x1014` / `0x10e3` / `0x111c` | `_StartHW` / `_StopHW` / `_FillAudioBuffer` |
| `0x1450` | `_MyErr` (writes error desc to shm `0x177a8` via `SetModuleErrorDesc`) |
| `0x1640` | `_IriunMic_Create` (factory; checks app exists; multicam file → 4 devices else 1) |
| `0x42c4` / `0x4386` | IOAudio start selector→index table `[1,0,2,3]` for selectors 12..15 / stop |
| `0x45e7` | HAL read callback (calls FillAudioBuffer, multiplies volume) |
| `0x1afb` | sample rate property handling (48000 = `0xbb80`) |

### A.3 `com.iriun.macwebcam.extension` (base VM `0x100000000`)

| Address | Role |
|---|---|
| `0x1000016b0` | main: create provider source, start CMIOExtensionProvider service, run loop |
| `0x1000084a0` | Provider init: read suite `R84MX49LQY.com.iriun.webcam` `cameraCount` (1..4), create provider/devices |
| `0x100001f50` | Device creation (Zword fallback; Kuna watchdog): names, UUIDs, 7 BGRA formats, source/sink streams, pools |
| `0x1000068f0` / `0x1000073c0` | Create `IriunVideoSource` (direction 0) / `IriunVideoSink` (direction 1) |
| `0x100003400` | Device available properties incl. custom `4cc_coun_glob_0000` |
| `0x100006ad0` / `0x100006c20` / `0x100007070` | Source formats / properties / set-properties |
| `0x100007b50` / `0x100007be0` / `0x100007ee0` | Sink formats / properties incl. `4cc_rate_glob_0000`, `4cc_runn_glob_0000` / set-properties |
| `0x100007100` / `0x1000072c0` | Source start/stop (streaming counter, timer) |
| `0x100008180` / `0x100008360` / `0x100008000` / `0x1000081f0` | Sink start/stop, `sinkStarted` handling |
| `0x100003bb0` | Placeholder timer: draw `"Please start Iriun Webcam"` BGRA buffer, send on source |
| `0x1000049b0` | Sink forward callback: consume from client → send to source, scheduled output notify, re-arm |
| `0x100004ef0` / `0x100005250` | Audio sink/source analogous relay |

---

## Appendix B — Constants cheat sheet

| Constant | Value |
|---|---|
| Bundle ID / versions | App `com.iriun.macwebcam` 2.9.1; extension `com.iriun.macwebcam.extension` 1.4 (5); HAL plugin `com.iriun.mic` 1.5 (6) |
| Extension Mach service | `R84MX49LQY.com.iriun.macwebcam` |
| Multicast | IPv4 `239.255.188.58:4698`; IPv6 `[FF02::2:D644]:4698` |
| Ports | 4697 device info; 4698 UDP discovery; 4699 session; ADB local forwards from 4600 |
| DNS-SD service | `_iriunwebcam._tcp.` |
| Frame cap / idle timeout | `0x3d0900` total bytes; 10.0 s idle; ~4 s connect |
| Host constants | `15, 15` in `0x11` and `0x0c` |
| Passcode | FNV-1a 64: offset `0xCBF29CE484222325`, prime `0x100000001B3` |
| NSUserDefaults keys | `pu0..pu49` (NSData 16), `ph0..ph49` (int hash), `pIdx`, `e` (diagnostic log string) |
| Multicam gate | `/Library/Preferences/com.iriun.webcam.multicam` exists → 4 instances else 1 |
| Virtual camera formats | 7 BGRA formats: 1280×720, 640×360, 640×480, 1920×1080, 3840×2160, 720×1280, 1080×1920; durations 1/30 (max), 1/60 (min) |
| Extension device UUIDs | `5A0B78EA-4C72-485C-B87D-086EC8E5E180` .. `E183` |
| Extension custom props | device `4cc_coun_glob_0000`; stream `4cc_rate_glob_0000` (float fps), `4cc_runn_glob_0000` (bool running) |
| App video target formats | code 1 → YUYV422, 2 → YUV420P, 3 (default) → ARGB; CVPixelBuffer 3→`32ARGB` else `'y420'`; sws flags 0x10 virtual camera, 1 preview; preview dst RGBA(0x1a) |
| App placeholder text | `"Iriun Webcam"` / `"Iriun Webcam #N"`; `"Looking for the phone"`; green if blankVideo |
| Extension placeholder text | `"Please start Iriun Webcam"` Courier Bold 20 |
| Audio shm | name `/A82983DF6C1<0..3>`; size `0x17aa8`; magic 1@0; refcount@4; mono float32 FIFO at `0x20` (0x17700 B / 24000 samples); count@0x17720; app-active@0x17724; streaming-enable@0x17725; mutex@0x17728 (0x40); error string@0x177a8 (0x300) |
| Audio formats | SHM/Opus: 48 kHz mono float32 (Opus decode via int16); HAL output: 48 kHz stereo interleaved float32; producer cap `0xbb80` B; drift target `0x3c0` B |
| HAL selector map | 12→1, 13→0, 14→2, 15→3 |

---

## Appendix C — Analysis artifacts

Detailed raw findings are preserved alongside this document in `D:\Documents\Projects\kuna\iriun-webcam\macos\`:

- `analysis_audio.md` — audio path, shm layout, HAL consumer
- `analysis_transport.md` — discovery, ADB, framing, message catalog, auth, engine API/callbacks
- `analysis_video_extension.md` — CoreMediaIO extension, CMIO binding, video producer/publish, placeholders
- `analysis_media.md` — FFmpeg/Opus decode pipeline, format negotiation, diffs vs Windows/Android
- `decompiled/IriunWebcam.kuna/`, `decompiled/extension.kuna/`, `decompiled/IriunMic.kuna/`, `decompiled/zword/` — source exports and fallback pseudocode
- `D:\Documents\Projects\kuna\iriun-webcam\macos\webcam\root` — extracted package binaries/resources
