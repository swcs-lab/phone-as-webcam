# phone-as-webcam — Clean-Room Android Protocol & Reference App Analysis (v2.9.7)

> Branding note: this document is a clean-room behavioral/protocol analysis of the third-party reference Android app, recorded for compatibility and interoperability. Third-party product labels, package/class names, broadcast actions, and wire identifiers (such as `_iriunwebcam._tcp.`) below are factual observations from the reference APK and its on-wire behavior, not branding for phone-as-webcam. phone-as-webcam is an independent clean-room project, not affiliated with or endorsed by the vendor of the reference app.

Scope: phone-side behavior of the reference **Iriun Webcam Android 2.9.7** app (versionCode 215, package `com.jacksoftw.webcam`), matching the PC host protocol documented in `DESKTOP_PROTOCOL_SPEC.md`. Derived from the pulled APK:
- `base.apk` (`classes.dex`, resources, manifest)
- `split_config.arm64_v8a.apk` (`libnative-lib.so`, `liboboe.so`, helper `.so`s)
- Decompiled Java (`android-jadx/`) and decompiled ARM64 native (`android-native.kuna/`)

Wire layouts below were confirmed in ARM64 assembly where decompiler argument types were ambiguous.

> This also resolves the open questions from the PC spec: the meaning of the `0x08` timestamp, the full `0x09` feedback loop, and the `0x1a` fields.

---

## 1. App structure and build facts

| Item | Value |
|---|---|
| Application label | `Iriun Webcam` |
| Package | `com.jacksoftw.webcam` |
| Version | `2.9.7` (215), minSdk 29, targetSdk 37 |
| Application class | `com.iriun.webcam.MainActivity` (main UI), `com.iriun.webcam.LocalService` (foreground service hosting all streaming/network/native logic) |
| Native library | `libnative-lib.so` (ARM64, 668 KB) loaded as `native-lib` from both `LocalService` and `MainActivity` |
| Other native libs | `liboboe.so` (AAudio/OpenSL audio I/O), `libc++_shared.so`, AndroidX path/datastore helpers |
| Signing | APK Signature Scheme v2; SHA-1 of signing cert = `cee10603fb059d6c396f37c55df46fd4fb84a798b20157838f8bfc5a55af6822`; Base64(SHA-1, Android DEFAULT incl. trailing `\n`) = `7wNAfLF+KAOK6M1/c2hQoNBb78U=\n` |

Java app classes (only 6 app classes; rest are R8-minified dependencies):
- `com.iriun.webcam.MainActivity` — UI, camera permission, foreground service binding, trial/pro/ads/billing, Native MainActivity callback.
- `com.iriun.webcam.LocalService` — foreground service; Camera2 capture, MediaCodec H.264/HEVC encoder, EGL render/encode thread (`oy0`), audio device selection, calls all streaming JNI methods.
- `com.iriun.webcam.SettingsActivity` / `PasscodePreference` / `IntroActivity` / `AutoFitTextureView`.
- Helpers in `defpackage`: `my0` (MediaCodec callback → `nativeSend`), `oy0` (GL/EGL encode thread), `ty0` (SurfaceTexture + transform + mirror/rotate), `by0`/`ay0`/`dy0`/`fy0`/`gy0` (handler tasks for capture controls and 1 s telemetry), `hy0` (NsdManager registration listener), `ja` (battery receiver), `py0` (network callback), `xz0` (status icon update).
- **The full transport, discovery, framing, auth, and audio encoding logic lives in `libnative-lib.so`.** The Java layer owns camera/encoder and UI.

### 1.1 Anti-tamper / signature checksum gate

`MainActivity.v()` computes `H0 = Base64.encodeToString(SHA1(APK signing cert DER), 0)` (Android `Base64.DEFAULT`, which includes a trailing `\n`). On `LocalService.onCreate`, Java calls:
`nativeInitialize(pref_id0, pref_id1, deviceName, H0)`.

Native computes `dat_aa890 = sum of all bytes of H0` and several JNI exports are no-ops unless `dat_aa890 == 0x823` (2083):
- `nativeCamButton`
- `nativeIsoInfo`, `nativeExpTimeInfo`, `nativeExpBiasInfo`, `nativeWBInfo`, `nativeFocusDistance`
- `nativeSetPasscode`
- `nativeSetCameraList`

For this APK the string `"7wNAfLF+KAOK6M1/c2hQoNBb78U=\n"` has byte sum **2083 = 0x823**, so the gate passes. Re-signing the APK with a different cert breaks passcode, camera list updates, and remote/phone camera-control callbacks.

---

## 2. Device identity and naming

On first `LocalService.onCreate`:
- Generate `UUID.randomUUID()`. Store its **leastSignificantBits** in SharedPreferences key `pref_id0` (jlong) and **mostSignificantBits** in `pref_id1` (jlong). Persist across runs.
- Call `nativeInitialize(pref_id0, pref_id1, deviceName, H0)`.

Native copies the 16-byte UID into the main object at offset `+0x16` (and later into discovery/config structures):
```
uid[0..7]  = little-endian bytes of pref_id0 (UUID least-significant 64 bits)
uid[8..15] = little-endian bytes of pref_id1 (UUID most-significant 64 bits)
```
DNS-SD service name (Java):
```
"%016X" % Long.reverseBytes(pref_id0)  +  "%016X" % Long.reverseBytes(pref_id1)
```
which is simply the uppercase hex encoding of the 16 UID bytes in wire order (32 hex chars). Registration:
- `NsdManager.registerService(_iriunwebcam._tcp., serviceName = <32 uppercase hex UID>, port = 4699)`, no TXT record, listener `hy0` promotes failure/log if name prefix mismatch.
- Device name string passed to native:
  - `Build.MODEL`; if `MODEL` does not contain `BRAND` (case-sensitive contains), use `BRAND + " " + MODEL`.
  - Capitalize first character (`str.substring(0,1).toUpperCase() + str.substring(1)`).
  - Fallback if Java passes null/empty: native uses `"Android Camera"`.

---

## 3. Transport overview (phone side)

The phone is the **TCP server** and **UDP advertiser**; the PC connects to it.

| Port | Protocol | Phone role |
|---|---|---|
| 4697 (`0x1259`) | TCP | Minimal info server: accepts connection, sends the 0x118 device block once via connection send; runs 1.0 s idle timeout, closes, loops for next client. Used by PC usbmuxd/ADB device-info fetch. |
| 4698 (`0x125a`) | UDP | Periodic multicast advertisement of the 0x118 device block on all eligible network interfaces (IPv4 and IPv6 groups). No receive path in phone. |
| 4699 (`0x125b`) | TCP | Main session server. Single active connection at a time; 10.0 s idle timeout; runs frame reader → protocol state machine. |

### 3.1 Native discovery broadcaster

Created on `nativeStart` (`sub_2aac0`) with `(main+0x10 = 2, main+0x14 = 2, UID, name)`; stopped (`sub_2b078`) when a PC connects or `nativeStop`/destroy. Runs a thread (`sub_2ac54`):
- Every ~1.9 s (`19 × 100 ms` sleeps), enumerates eligible network interfaces via Android netlink (`socket(AF_NETLINK, SOCK_RAW, NETLINK_ROUTE)` RTM_GETLINK/RTM_GETADDR) and filters by interface name:
  - Rejects names containing: `ipsec`, `tun`, `utun`, `tap`, `vgate`, `xfrm*`, `pdp_ip`, `nan*`, `awdl`, `rmnet`, `p2p`, `dummy`, `ifb*`, `epdg`, `anpi`, `rndis`, `lo`.
  - Accepts names containing: `en*`, `llw*`, `ccmni*`, `ap0*`, `ap1*`, `bridge*`, `wlan*`, `radio*`, `eth*`, `usb*`.
- For each interface address, creates a socket object (IPv4: vtable 0x9a2d8; IPv6: 0x9a300) that:
  - sets `SO_RCVBUF`/`SO_SNDBUF`, `SO_REUSEADDR` (IPv4 also multicast loop setting; IPv6 sets IPV6_MULTICAST_IF / membership);
  - binds IPv4 `0.0.0.0:4698` or IPv6 `[::]:4698`;
  - joins multicast group (IPv4 `239.255.188.58` = bytes `EF FF BC 3A`; IPv6 `FF02:0:0:0:0:0:2:d644`) as needed;
  - sends the 0x118 datagram with `sendto` to the group on that interface:
    - IPv4 dest `239.255.188.58:4698` (`sockaddr_in` size 0x10)
    - IPv6 dest `[FF02::2:D644]:4698` (`sockaddr_in6` size 0x1c)
- Datagram buffer (0x118 bytes) layout confirmed by assembly:
  - `+0x00` u32 header = `0x01000118` (type byte `0x01`, total length `0x118`)
  - `+0x04` byte[16] UID
  - `+0x14` u16 category / device class = `2` (from main+0x10 = 2)
  - `+0x16` u16 = `2` (from main+0x14 = 2; unknown/extra field, PC ignores it)
  - `+0x18` char[0x100] device name (NUL-padded)
- It only sends; the PC's UDP listener on 4698 consumes these datagrams. DNS-SD advertisement is separate (Java NsdManager).

### 3.2 4697 device-info server

`nativeStart` creates a 0x40-byte mini-server object (vtable `0x9a1e0`) and thread `sub_291d0`:
- Thread creates a connection/listener object (0xf0 bytes, vtable 0x9a430), sets timeout 1.0 s, starts TCP listener on port 4697 (`sub_2e940(...,0x1259)`).
- On accept: calls parent slot0 `sub_2944c(obj, conn)`, which builds the same 0x118 block:
  - header `0x01000118`
  - UID at +4
  - u16 at +0x14 = `2` (main+0x10 low 16)
  - u16 at +0x16 = `2` (main+0x14 low 16)
  - name at +0x18, max 0x100 bytes
  - sends via conn vtable +0x10
- Then reader loop runs with 1 s idle timeout; PC reads 0x118 bytes and closes. Accept loop repeats.

### 3.3 4699 session server

`nativeStart` creates the main connection object (0xf0 bytes, vtable `0x9a430`) stored at main+0x130, timeout 10.0 s, and starts TCP listener on 4699 (`sub_2e940(...,0x125b)`).
Accept thread `sub_2e9e8`:
1. `socket(AF_INET6, SOCK_STREAM|SOCK_CLOEXEC, 0)` (dual-stack), `TCP_NODELAY`, nonblocking, `SO_RCVBUF` up to `0x7d000`, `SO_REUSEADDR`, option 13 (Android `SO_REUSEPORT`-like) with `{1,1}`, bind `[::]:4699`, `listen(1)`.
2. Poll 100 ms; `accept4(..., SOCK_CLOEXEC|SOCK_NONBLOCK)`, set `TCP_NODELAY` + nonblocking; store fd at conn+0xe4, peer `sockaddr_storage` at conn+0x20.
3. Set conn+0xea=0; call **parent vtable slot0** (`sub_2c580`) with `(main, conn)`.
4. Start frame reader `sub_2f2d4(conn, 1)`.
5. On reader exit: close fd, call **parent vtable slot2** (`sub_2ca94`: disconnect cleanup), reset sockaddr fields, and loop back to poll/accept.

#### Connection establishment callback `sub_2c580(main, conn)`

1. Determine `is_localhost`: `conn == NULL` OR `(peer_family == AF_INET6 (10) && peer_addr[12] == 0x7f)` (IPv4-mapped 127.x.x.x). Stored at main+0x4c9520 (byte; not read anywhere else in current build).
2. Stop discovery broadcaster (destroy main+0x3fe0 object) so the phone stops advertising while connected.
3. **Passcode check:** main+0x4c9530 holds `passcode_hash` (u64, set by `nativeSetPasscode`; 0 means no passcode).
   - If `passcode_hash != 0`:
     - set `auth_pending` byte at main+0x4c9538 = 1;
     - initialize MT19937-64 generator seeded from `/dev/urandom` (`std::random_device`; state 0x270 qwords at 0xaa940, initialized once);
     - `challenge = uniform_int_distribution<u64>(0, UINT64_MAX)(rng)` → stored main+0x4c9528;
     - send **0x17** 16-byte frame `{0x17000010, u32 0, u64 challenge}` via conn send (if running/conn non-null).
   - Else set `auth_pending = 0`.
4. Call parent vtable slot19 (`sub_28b0c`): sends **0x01** (0x118 device block) then calls `sub_28800` which sends **0x0a** (format list).
5. Call `sub_2c94c(main)`: sends **0x18** (camera list).

So the first bytes on a fresh 4699 connection from phone are, in order:
```
(if passcode set) 0x17 { header=0x17000010, reserved=0, u64 challenge }
0x01 { header=0x01000118, UID[16], u16 category=2, u16 const=2, name[0x100] }
0x0a { header=0x0a0000??, flags, count, {w,h,fps}... }
0x18 { header=0x1800????, count, currentIdx, names[count][0x100] }
```
There is **no 0x03/0x04/0x05 handshake on the phone side** in v2.9.7. (The PC engine's 0x03→0x04 path is legacy/for other peers; phone no-ops 0x04 except resetting the stream base time.)

#### Frame reader `sub_2f2d4`

- Allocates a 4,000,000-byte receive buffer (`new[4000000]`).
- Loop while conn running:
  - Poll fd 100 ms; recv up to `4,000,000 - have` bytes with `recvfrom`.
  - Validate total frame length (`u32 & 0xffffff`) ≤ 4,000,000; if accumulated data contains a complete frame:
    - if not first frame (`a1` flag false) call parent slot0 (never happens in accept path since a1=1);
    - dispatch via **parent vtable slot3** (`sub_2cb48(main, conn, buffer)`) with frame pointer at buffer start;
    - update stream-time stats (`last_rx_time = monotonic_now`; last type byte);
    - shift remaining bytes to front of buffer; allow pipelined frames.
  - Idle timeout: if `conn->timeout > 0` and `monotonic_now - last_rx_time > timeout` (10 s), break/close. `last_rx_time` (register `d8` in `sub_2f2d4`) is initialized once at loop start and overwritten with `monotonic_now` after every dispatched frame (`bl 0x28e5c; fmov d8,d0`), so this is an inactivity timeout, not a total connection lifetime cap.

#### Connection send function `sub_2f0a8(conn, data, len)`

- Mutex-protected; requires `fd != -1`, running, and no prior error (`conn+0xea == 0`).
- Loop `sendto(fd, data, len, MSG_NOSIGNAL=0x4000, NULL, 0)`, handling partial writes and `EAGAIN` via `poll(fd, POLLOUT, 4000)`. On hard error sets `conn+0xea = 1`, returns false. Records last sent type byte in global `dat_ad058`.
- This is the connection vtable slot2 (+0x10) entry used by all send paths (including main+0x130 send calls).

---

## 4. Message catalog — phone perspective

Frame header is identical to PC: 4-byte LE `(type << 24) | total_length_including_header`. Max frame length on video send is `0x4c4b38` payload + 8 header-ish = checked in `nativeSend` (`a3 <= 0x4c4b38`).

### 4.1 Phone → PC messages

| Type | Length | Exact wire layout | When/how sent |
|---|---|---|---|
| `0x01` | 0x118 | `+0`: `0x01000118`; `+4`: UID[16]; `+0x14`: u16 category=2; `+0x16`: u16=2; `+0x18`: char name[0x100] | Immediately on session connect (after optional 0x17), and from 4697 info server. Built each time by `sub_28b0c` / `sub_2944c`. |
| `0x07` | `8 + opus_len` | `+0`: `0x07xxxxxx` (len=opus_len+8); `+4`: u32 `0` (placeholder, always zero); `+8`: raw Opus packet | Audio thread: 20 ms Opus frames (960 samples @ 48 kHz mono, `OPUS_APPLICATION_AUDIO`, max output buffer 0x1380). Sent while connected/audio enabled. |
| `0x08` | `8 + frame_len` | `+0`: `0x08xxxxxx` (len=frame_len+8); `+4`: **float timestamp** `pts_seconds`; `+8`: MediaCodec output buffer bytes (H.264/HEVC access unit as produced by Android encoder, includes in-band SPS/PPS/config as emitted) | From `nativeSend(byteBuffer, offset, size, pts)` called in `my0.onOutputBufferAvailable` while state==2. `pts = bufferInfo.presentationTimeUs / 1e6`; see §6. `payload len <= 0x4c4b38`. |
| `0x0a` | `12 + 12*count` | `+0`: `0x0a0000??`; `+4`: flags u32 (`bit0` = audio capture object exists, `bit16` = HEVC flag from `nativeSetSizes(z)`); `+8`: u32 count; `+12`: count × `{u32 width, u32 height, float fps}` | On connection setup, and every `nativeSetSizes` call (via `sub_28800`). Native stores format vector entries as 12-byte `{u32 w, u32 h, u32 fps}`; the 0x0a builder writes width/height unchanged and converts the third dword to IEEE float fps. |
| `0x10` | 12 | `{0x1000000c, u32 button, u32 value}` | `nativeCamButton(button,value)` when checksum gate passes. See §7.1 for phone-originated button codes. |
| `0x13` | 20 | `{0x13000014, u32 min, u32 max, u32 value, u32 manual}` | `nativeIsoInfo(min,max,value,manual)` via 1 s Java timer `gy0` while streaming. |
| `0x14` | 20 | `{0x14000014, float min, float max, float value, u32 manual}` (payload +4/+8/+12 floats, +16 int) | `nativeExpTimeInfo(min,max,value,manual)` 1 s timer. |
| `0x15` | 20 | `{0x15000014, float min, float max, float step, float value}` | `nativeExpBiasInfo(...)` 1 s timer. |
| `0x16` | 20 | `{0x16000014, u32 min, u32 max, u32 value, u32 manual}` | `nativeWBInfo(...)` 1 s timer. |
| `0x17` | 16 | `{0x17000010, u32 0, u64 challenge}` | Sent at connect only if passcode_hash != 0; challenge = uniform random u64. |
| `0x18` | `12 + count*0x100` | `{0x18000000|len, u32 count, u32 currentIdx, char names[count][0x100]}` (NUL-padded fixed 0x100 slots, names capped to 0x100) | On connect and on `nativeSetCameraList(names[], currentIdx)` (sub_2deac stores names vector + index and immediately sends if connected). |
| `0x19` | 12 | `{0x1900000c, u32 flags, float distance}` | `nativeFocusDistance(flags,distance)` 1 s timer while streaming. |

Not emitted by phone v2.9.7: `0x02`, `0x03`, `0x04`, `0x05`, `0x06`, `0x09`, `0x0b`, `0x0c`, `0x0d`, `0x0e`, `0x11`, `0x12`, `0x1a`.

### 4.2 PC → phone messages (phone handler `sub_2cb48`)

Dispatch is `switch (header >> 24)` via jump table; types 1..26 only.

| Type | Phone behavior |
|---|---|
| `0x01` | Ignored (returns). |
| `0x04` | `stream_base` (double at main+0x138) = current `CLOCK_MONOTONIC` seconds; then calls vtable slot11 (`0x28ce8`, no-op). |
| `0x06` | Calls vtable slot17 (`0x28cf4`, no-op). |
| `0x07`, `0x08` | Call vtable slots 15/16 (`0x28cec`/`0x28cf0`, no-ops — phone ignores incoming audio/video). |
| `0x09` | **Timing/ack feedback**. Requires frame length ≥ 16 for extra fields. See §6.3. Computes `network_delay = (monotonic_now - stream_base) - (double)float(frame+4)`, stores in circular double array `[0x4c8ed8 + idx*8]`; if length ≥ 16, stores `float(frame+8)` into float array `0x4c91f8 + idx*4` and `float(frame+12)` into `0x4c9388 + idx*4`; increments/wraps `idx` at main+0x4c9518 (0..98 then 0; code: if idx<=0x62 then idx+1 else 0); stores echoed timestamp `float(frame+4)` at main+0x4074 (`last_ack_ts`); `condition_variable::notify_all` at main+0x4014. |
| `0x0b` | **Start/reconfigure stream**: clears pacing fields at +0x406c..+0x4077 (`prev_ts=0`, `cur_ts=0`, `last_ack_ts=-1.0f`); `memset` stats arrays from 0x4c8bb8 length 0x968 (clears encode/net/interval/render arrays + index); sets `stream_base = monotonic_now`; reads flag byte `auth_pending` at main+0x4c9538. **If auth_pending != 0:** calls bridge slot5 → Java `LocalService.f()` ("Access denied") and does NOT start stream. Otherwise calls vtable slot12 `sub_2897c(main, bool(frame+4!=0), int(frame+8 codec), int(frame+0xc width), int(frame+0x10 height), float s0=frame+0x14 fps)`: sets main+0x4c959c = audio_enable flag; **when `audio_enable != 0`** and an audio object exists it writes gain main+0x4c9598 into audio+0x10 and sets audio state audio+0x160=1 (unless already 2). When `audio_enable == 0`, the audio object is skipped entirely (`tbz w1,#0` in `sub_2897c`): an existing/running audio stream is **not** paused or stopped and gain is not touched. If codec !=0 calls Java callback `a(codec, width, height, fps_int, main+0x128, main+0x12c)` via bridge slot0 → LocalService.a(...). `main+0x128/+0x12c` were set by last `0x11` frame (12,17). |
| `0x0c` | Diagnostic/log string handler `sub_2ce04`: requires total len == `0x10c` and dword at +8 (`a1[2]`) >= 15; builds string `"perr-" + to_string(u32@+4) + "@" + to_string(u32@+8) + ":" + NUL-terminated string at +0xc` then calls vtable slot18 → logs via Java `LocalService.c(String)` (Firebase event `"craa"` with code string). No protocol state change. (PC sends `{0x0c00010c, 12, 17, 0x100 zero bytes}` → phone logs `"perr-12@17:"`.) |
| `0x10` | **Button event**: reads button `u32(frame+4)`, value `u32(frame+8)` (as float bits for 7/8 conversion) → `sub_289e0(main, button, value_bits)`; converts: button 7 (`value_float * 1e9f` → int nanoseconds), button 8 (`value_float * 1000.0f` → int), all other buttons pass raw 32-bit unchanged; calls bridge slot3 → Java `LocalService.d(button, value_int)`. See §7.2. |
| `0x11` | Stores 8 bytes from frame+4 into main+0x128/+0x12c (host protocol constants, PC sends `u32 12`, `u32 17`). Later passed as last two args to Java `a(codec,w,h,fps,type=12,version=17)`: Java logs them as analytics `"start"` bundle `{type,version}` and uses `(type==12 && version<16)` to show the status-icon container; otherwise they do not affect streaming. |
| `0x12` | **Focus point**: `sub_28a30(main, frame)`: requires float x at +4 and float y at +8 both in `[0,1]` (checks `0 <= x <= 1` and `0 <= y <= 1`; rejects NaN/out-of-range); `autofocus` bool = (total length >= 0xd, i.e. >=13) ? (dword at +12 == 1) : false (asm checks length low24 >= 0xd for optional field +0xc; PC sends length 16 with +12 dword 0/1). Calls bridge slot4 → Java `LocalService.e(float x, float y, boolean autofocus)`. |
| `0x17` | **Passcode reply**: reads u64 at frame+8; sets `auth_pending` byte main+0x4c9538 = `(challenge ^ passcode_hash) != reply_u64` (i.e. 0 = accepted, 1 = denied). `auth_pending` is written only here (case 0x17) and read only by case 0x0b; no other incoming message type is gated on it. |
| `0x19` | **Focus distance**: reads u32 flags at frame+4, float distance at frame+8; tail-calls vtable slot22 `sub_28ab4` → bridge slot6 → Java `LocalService.g(int flags, float distance)` (Java forces distance -1.0f if `(flags & 1)==0`, i.e. AF not manual). |
| `0x1a` | **Status indicator**: reads u32 at frame+4; if `< 2` returns. Otherwise reads `w1=frame+8`, `w2=frame+12`, calls vtable slot23 `sub_28acc` → bridge slot7 → Java `MainActivity.a(int i, int i2)` → UI runnable `xz0`: `i` selects status icon index: 0→status_1, 1→status_2, 2→status_3, else status_4; `i2` controls visibility/color: 0 hide (`setVisibility(8)`), 1 gray (`-8882056`), 2 red (`-8912896`); any other `i2` value is a no-op (no color/visibility change). (PC sends cameraCount at +4, instanceIdx at +8, statusVal at +12.) |
| `0x13`–`0x16`, `0x18`, etc. | No-op/ignore. |

All other types return silently.

---

## 5. Handshake / authentication / streaming state

### 5.1 Normal connect sequence (no passcode)

```
PC connects TCP to phone:4699
Phone accept:
  - stops UDP discovery broadcaster (phase 1)
  - sends 0x01 (device block), 0x0a (formats), 0x18 (camera list)
PC (from desktop engine):
  - sends 0x11 {12,17}                       -> phone stores host ints
  - sends 0x0c {12,17,zeros}                 -> phone logs "perr-12@17:"
  - sends 0x0b {audio_enable=1, codec, w, h, fps} -> phone starts camera+encoder
  - sends 0x1a {cameraCount, instanceIdx, statusVal} -> phone status icon
Phone:
  - Java a(codec,w,h,fps,12,17) reconfigures MediaCodec; camera pipeline starts
  - Java S()/oy0 thread starts producing encoded frames -> phone sends 0x08 frames
  - Audio enabled via 0x0b flag=1 (if audio object exists) -> phone sends 0x07 Opus frames
  - Java L() sends camera list (0x18) and initial button states (0x10): flash 2, flip 3=0,
    zoom 4, camera menu 5, mic 10, close 11, focus 12, battery 13, AE/AWB lock 1
  - 1 s timer gy0 sends 0x13/0x14/0x15/0x16/0x19 while streaming flag v0 && F0
PC responds to each 0x08 frame with 0x09 timing packet {echo_ts, pc_interval, pc_render}
Phone uses 0x09 to update pacing/ack and stats.
```

### 5.2 Passcode flow

```
Phone passcode_hash = FNV1a64(UTF-8 passcode string); 0 if passcode string empty.
Only set if Settings prefPasscode non-empty AND Java pro/trial flag F0 AND native checksum gate passes.

On connection with passcode_hash != 0:
  auth_pending = 1
  challenge = random u64
  phone -> 0x17 {0x17000010, 0, challenge}
  phone -> 0x01, 0x0a, 0x18 (still sent before auth completes)
PC -> 0x17 {0x17000010, 0, challenge ^ passcode_hash_reply}
  phone sets auth_pending = ((challenge ^ passcode_hash) != reply)
PC -> 0x0b ...
  if auth_pending != 0: phone calls Java f() -> "Access denied"; stream does not start.
  else: stream starts normally.
```

- Hash algorithm (native `sub_2de2c`): FNV-1a 64-bit over the passcode string bytes: offset `0xCBF29CE484222325`, prime `0x100000001B3`. Empty string → 0.
- `nativeSetPasscode(String)`: computes hash and stores at main+0x4c9530.
- Challenge generator: `std::random_device("/dev/urandom")` seeds a `std::mt19937_64` (624 qwords; initialized once); `std::uniform_int_distribution<uint64_t>` over `[0, 2^64-1]` (constant bounds 0 and `0xffffffffffffffff` at 0x193e0/0x193e8).
- `auth_pending` (main+0x4c9538) is written only by incoming type `0x17` and read only by incoming type `0x0b`; every other PC message (`0x10` buttons, `0x12` focus, `0x19` focus distance, `0x09`, etc.) is processed regardless of its value.

### 5.3 Disconnect / idle

- Reader loop returns on peer close/error/idle timeout (10 s).
- Accept thread closes socket, calls main vtable slot2 `sub_2ca94`:
  - main+0x128 (stored host ints) cleared to 0;
  - condition variable notify_all (+0x4014) wakes `nativeWaitForVideoAck`;
  - calls main vtable slot20 (`0x28ae4`): clears audio_enable flag main+0x4c959c=0; if audio object exists sets audio state +0x160=3 (pause/idle); calls bridge slot1 → Java `LocalService.b()`;
  - restarts UDP discovery broadcaster (new object at main+0x3fe0).
- Java `b()` posts `by0 case 3`: resets streaming UI/analytics, clears static `v0`, joins render thread `U()`, optionally re-creates encoder `S()`; camera returns to preview/idle; native connection remains listening for next PC.

---

## 6. Media pipelines (phone side)

### 6.1 Video capture + encode (Java `LocalService` + helpers)

Camera2 capture:
- `onCreate` builds supported format list `s0`: starts with `640x480@30`; for each candidate `{3840x2160@30/60, 1080x1920@30/60, 720x1280@30/60, 2560x1440@30/60, 1920x1080@30/60, 1280x960@30/60, 1280x720@30/60, 960x540@30/60, 640x480@60, 640x360@30/60}` tests `MediaCodec H.264 VideoCapabilities.areSizeAndRateSupported(w,h,fps)` and keeps supported ones.
- `r()` queries Camera2 `SCALER_STREAM_CONFIGURATION_MAP.getOutputSizes(SurfaceTexture)` and `CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES`, filters `s0` to sizes/dimensions available on current camera (width <= 2000 unless pro F0; fps supported) → builds three parallel arrays `S[] widths`, `T[] heights`, `U[] fps`, and calls `nativeSetSizes(false, S, T, U)`.
  - If current camera entry has id "-1" (camera disabled placeholder), calls `nativeSetSizes(false, {640,1280}, {480,720}, {30,30})` → advertises 640x480@30 and 1280x720@30.
  - First arg `z` (HEVC capability flag) is always **false** at both call sites in v2.9.7 → phone's 0x0a flags bit16 = 0, so standard PC negotiation selects H.264. Native/Java can still handle codec=2 if PC sends it.
- Camera setup `S()`:
  - Creates `MediaCodec` encoder for current `this.l` (`video/avc` default; `video/hevc` when PC's 0x0b codec field == 2).
  - `MediaFormat`: `COLOR_FormatSurface` (2130708361 = `0x7F000789`), width/height = `this.i` (from PC 0x0b), bitrate computed:
    ```
    base = 2.7 * w * h + 1,500,000   (or table for standard sizes:
      3840x2160: 16 Mbps; 2560x1440: 10 Mbps; 1920x1080: 6,894,720;
      1280x960: 4.3 Mbps; 1280x720: 3,628,800; 960x540: 2.2 Mbps;
      640x480: 1,612,800; 640x360: 1.4 Mbps)
    if pro/trial F0: *10/9
    if fps > 40: *3/2
    if HEVC: *4/5
    clamp <= 16,000,000
    ```
    `frame-rate = this.j` (from 0x0b fps), `i-frame-interval = 15`, `priority=0`; for HEVC SDK>=27: `profile=1`, `level=131072`.
  - `createInputSurface()` → EGL context/renderer (`jz1`), starts GL/EGL thread `oy0`.
- Camera2 CaptureRequest includes preview SurfaceTexture plus, when `v0` (streaming active), the encoder input surface. Captures with repeating request; controls:
  - AE/AWB lock toggle (`y`), flash torch (`f`), focus/AF modes, manual ISO/exposure/WB/focus distance/zoom/AE compensation, mirror `g` (see §7).
  - Orientation: `s = (sensorOrientation - displayRotation) % 360`, with front camera sign flip; passed to GL transform.
- GL render thread `oy0`:
  - Sets up `ty0` (`SurfaceTexture` + OpenGL shader), optional watermark bitmap and camera-off icon bitmap for disabled camera mode.
  - When camera active: waits for new frame via SurfaceTexture `onFrameAvailable` unless `nativeWaitForVideoAck()` returns true; updates texture; renders camera frame (with rotation + mirror `g` transform) into encoder EGL surface; on disabled camera mode draws placeholder/watermark.
  - Sets `eglPresentationTimeANDROID(display, surface, (long)(nativeGetTimeStamp()*1e9))`, then `eglSwapBuffers`. Loops while `LocalService.A()==2` and static `v0` streaming flag.
  - Note: `ty0.a(size, rotation, mirror)`: `mirror` = LocalService.g causes `Matrix.scaleM(-1, 1, 1)`.
- MediaCodec output callback `my0.onOutputBufferAvailable`:
  - Only when `A()==2` (streaming state); `nativeSend(outputBuffer, bufferInfo.offset, bufferInfo.size, bufferInfo.presentationTimeUs / 1e6)`; releases output buffer.
  - `onError` code 1101 stops service; other errors reported to error reporter `yc0`.

### 6.2 Video send and stream clock (`nativeSend` = `sub_2d798`)

`nativeGetTimeStamp()` (`sub_2d768`) returns `(float)(CLOCK_MONOTONIC_now - stream_base)` as double. `stream_base` (double at main+0x138) is set to `CLOCK_MONOTONIC` when PC `0x04` or `0x0b` received (0x0b is the normal stream start).

`nativeSend(ByteBuffer, offset, size, double pts_seconds)`:
1. Obtains direct buffer address via JNI `GetDirectBufferAddress(env, byteBuffer)` (or byte array elements fallback); payload ptr = base + offset.
2. If size > `0x4c4b38`, logs error and clamps `size = 0x4c4b38`.
3. Computes encode-delivery delay and stores at circular index `idx = *(int*)(main+0x4c9518)` in `double encode_delay[100]` (base 0x4c8bb8):
   `encode_delay[idx] = (CLOCK_MONOTONIC_now - stream_base) - pts_seconds`.
4. Builds frame in main's tx buffer at main+0x4078:
   - `+0x4078`: header = `0x08000000 | (size + 8)`
   - `+0x407c`: float `pts_seconds` (this is the 0x08 +4 field)
   - `+0x4080`: payload memcpy (size bytes)
5. If main+0x3fe8 flag && connection object main+0x130 != NULL: send via connection vtable slot2 (send) length `size+8`. If send returns true:
   - `prev_ts (main+0x406c) = cur_ts (main+0x4070)`
   - `cur_ts (main+0x4070) = (float)pts_seconds`
   - return 1 (success). Otherwise return 0 (does not update prev/cur).
6. So 0x08 +4 is **not opaque**: it is the presentation timestamp of the rendered frame, in seconds since `stream_base` (0 at 0x0b arrival), set on the encoder input surface via EGL presentation time, and carried through MediaCodec output `presentationTimeUs / 1e6`.

### 6.3 Video pacing / 0x09 feedback (`nativeWaitForVideoAck`, `sub_2d5c8`)

State fields:
- `main+0x406c` float `prev_ts` (older sent timestamp)
- `main+0x4070` float `cur_ts` (latest sent timestamp)
- `main+0x4074` float `last_ack_ts` (echoed timestamp from PC 0x09; initialized -1.0f on construction and on 0x0b)
- condition_variable at main+0x4014 (notified by 0x09 handler and disconnect), mutex at main+0x4044.

`nativeWaitForVideoAck()` algorithm (decompiled from `sub_2d5c8`):
```
cur = cur_ts
if cur != 0.0f:
    if last_ack_ts >= 0.0f and last_ack_ts < prev_ts:
        lock mutex at main+0x4044
        wait on condition_variable at main+0x4014 with timeout 100 ms
        unlock
        cur = cur_ts
if cur != 0.0f and last_ack_ts >= 0.0f:
    return (last_ack_ts < prev_ts)
return false
```
In `oy0` camera rendering loop:
- If camera active (`a==false`): `if (!nativeWaitForVideoAck()) { wait for next SurfaceTexture frame; updateTexImage(); } sleep(10ms)`.
  - So when PC ack has caught up to `prev_ts` (or no ack yet), it waits for a fresh camera frame; when PC is behind (`last_ack_ts < prev_ts`), it does not wait for a new camera frame and re-renders the current texture immediately.
- Placeholder mode (`a==true`, camera disabled): sleeps up to 500 ms, calls `nativeWaitForVideoAck()` (return ignored), renders.

`0x09` received from PC:
- Layout used: `+4` float echoed phone timestamp; `+8` float pc_interval (PC's time from 0x09 send to render start, i.e. decode/transfer wait); `+12` float pc_render_time (PC's render/scale duration).
- Phone computes `net_delay = (CLOCK_MONOTONIC_now - stream_base) - echoed_ts` → stored as double in 100-entry circular array at 0x4c8ed8 + idx*8.
- Stores pc_interval at 0x4c91f8 + idx*4 (float), pc_render_time at 0x4c9388 + idx*4 (float).
- Stores `last_ack_ts = echoed_ts` at main+0x4074; increments idx (wrap at 99→0); notifies condition variable at main+0x4014.
- JNI getters `MainActivity.nativeNetDelay/nativeDecDelay/nativePpDelay` (unused by current Java UI? exported via JNI) average 100 entries:
  - `nativeNetDelay` (`sub_2dc90`): average of 100 doubles at 0x4c8ed8 (network/PC roundtrip delay).
  - `nativeDecDelay` (`sub_2dcdc`): average of 100 floats at 0x4c91f8 (PC interval field, decode/transfer wait).
  - `nativePpDelay` (`sub_2dd84`): average of 100 floats at 0x4c9388 (PC render duration field).
- Encode delivery delay array at 0x4c8bb8 (100 doubles) is filled by `nativeSend` from `(now - base) - pts`; no JNI getter found in current build.

Thus the PC's 0x09 statistics are used by the phone only for pacing/ack and optional latency stats; the core pacing signal is the echoed timestamp.

### 6.4 Audio capture + Opus encode

- Java `LocalService.onStartCommand`: if mic state `w0 == 2` calls `nativeSetMic(Q)` where `Q` is selected AudioDeviceInfo ID (0 default; Bluetooth SCO device type 7 when pro F0 with 3 s delayed start). Toggling mic sets `w0` 2/3, calls `nativeSetMic(Q)` or `nativeSetMic(-1)` and updates PC via `nativeCamButton(10, on/off)`.
- `0x0b` with `audio_enable == 0` does **not** pause/stop an already-running audio object; `sub_2897c` skips the audio object entirely when the flag is 0 (asm `tbz w1,#0`), leaving state/gain untouched.
- Native `nativeSetMic(deviceId)` (`sub_28c48`):
  - If existing audio object, destroys it; if `deviceId < 0`, stops (no capture).
  - Else allocates 0x168-byte audio object (vtable 0x9a220), stores pointer main+0x4c9570, pointer to main's audio callback base (main+0x4c9560) and gain main+0x4c9598 (from `nativeSetGain`, Java `prefGain` default 0).
  - Configures Oboe input stream (48 kHz mono 16-bit PCM by use with 960-sample frames; ring buffer 0x2580 = 9600 bytes ≈ 100 ms; object embeds Oboe builder/callback state, mutex at 0x4044-style).
  - Opens stream (`oboe::AudioStreamBuilder::openStream`); starts capture thread `sub_29ac4`.
  - If connection stream start (0x0b) had `audio_enable=1`, sets audio state +0x160=1 (start); otherwise idle.
- Audio thread `sub_29ac4`:
  - States: `0` idle (sleep 10 ms); `1` request Oboe start, drain ring, state=2; `2` wait until ≥0x780 bytes (1920 bytes = 960 int16 samples = 20 ms @ 48k mono), read 960 int16 samples, apply gain if nonzero:
    `sample_out = int16_saturate(sample_in * gain >> 10)` (gain 0 = unity/pass-through; gain = `10^(dB/20)*1024` from Java preference).
  - Calls main audio callback vtable slot0 (`sub_2d34c` at main+0x4c9560 base); if returns false (not connected/send failed), state=3; state `3` pauses/stops stream, state=0.
  - On object destroy/pause: pauses/stops stream and closes.
- Opus encoding `sub_2d34c(main, int16 samples)`:
  - Lazy-creates Opus encoder: `opus_encoder_create(48000, 1, 0x801)` = `OPUS_APPLICATION_AUDIO`, 48 kHz mono (default Opus int16 input, default bitrate mode).
  - Encodes 960 samples (20 ms) with `opus_encode(enc, samples, 960, out, 0x1380)`.
  - Builds 0x07 frame: header = `0x07000000 | (opus_len + 8)`, dword at +4 = 0, Opus bytes at +8; sends via main+0x130 connection object if running/connected.
  - On Opus error logs `"sr"` line code.

---

## 7. Controls and state callbacks

### 7.1 Phone → PC button events (`nativeCamButton(button,value)` → 0x10 frame)

Java calls `nativeCamButton` (native checksum gate required):
- `(13, batteryPercent)` — battery receiver `ja` updates `LocalService.N` on `ACTION_BATTERY_CHANGED`, calls `I()` → 0x10 button 13.
- `(1, y?1:0)` — AE/AWB lock state (`y` toggled by received PC button 1; PC managed UI has no handler for 1) → also sent in L().
- `(2, state)` — flash: unavailable=2, off=0, on=1 (K()). PC UI maps 0/1/2/3/4 flash icons/visibility.
- `(3, 0)` — camera flip/mirror state sent only in initial `L()` as 0 (PC uses button 3 to show flip button normal/active/hidden).
- `(4, zoom)` — zoom value 0..100 (M(z)).
- `(5, state)` — camera switch/menu button visibility/availability: 1 if SDK<30 || !J (camera list >1?), else 0; also onUnbind sends 0/1 depending SDK. PC UI shows/hides camera button based on state.
- `(10, state)` — microphone on(1)/off(0) (`y(z)` and L()).
- `(11, 1)` — request PC to show close-app panel (L()).
- `(12, hasContinuousAF?1:0)` — focus enabled indicator (`t(3)` checks `CONTROL_AF_MODE_CONTINUOUS_VIDEO` availability).
- No direct button 14 send: camera selection is communicated via updated 0x18 camera list (currentIdx) after `nativeSetCameraList`.

### 7.2 PC → phone button events (`0x10` → Java `LocalService.d(button, int value)`)

Conversion in native `sub_289e0` before calling Java:
- button 7: input value is raw float bits of exposure time seconds from PC (PC's engine converted UI value/10000 to float); phone converts `(int)(f * 1e9f)` → nanoseconds.
- button 8: input float bits (exposure bias EV-like value); phone converts `(int)(f * 1000.0f)` → milli-units.
- all other buttons: raw 32-bit value passed unchanged as int.

Java `LocalService.d(button, value)` actions:
| Button | Action on phone |
|---|---|
| 1 | Toggle AE/AWB lock (`y`); triggers AF; updates camera request and sends phone button 1 state. (Not generated by PC managed UI ButtonEvent whitelist, but supported.) |
| 2 | Toggle flash torch (`f`); updates capture request FLASH_MODE; sends button 2 state. |
| 3 | Toggle horizontal mirror `g`; updates GL transform (`ty0.a(...,mirror)`), UI preview (PC's flip/mirror button). |
| 4 | Zoom: `R(value)` adjusts `CONTROL_ZOOM_RATIO` (API>=30) or `SCALER_CROP_REGION`; updates phone zoom state, sends button 4. |
| 5 | Switch to next camera `V()` → `E((t+1)%cameraCount)` if state==2 && >=2 cameras; restarts camera/encoder; updates camera list. |
| 6 | ISO manual: `G(value)`; value<0 → auto AE; else if camera supports manual AE (CONTROL_AE_MODE_OFF) sets `CONTROL_AE_MODE=0`, `SENSOR_SENSITIVITY=value`, uses stored exposure time. |
| 7 | Exposure time manual: `F(nanoseconds)`; value<0 → auto; else `CONTROL_AE_MODE=0`, `SENSOR_EXPOSURE_TIME=clamp(ns, range)` (and stored ISO). |
| 8 | Exposure compensation: `value_milli / 1000.0f / aeCompensationStep` → int steps; `CONTROL_AE_EXPOSURE_COMPENSATION`. |
| 9 | White balance: `Q(value)`; value<0 → auto AWB (`CONTROL_AWB_MODE=1`); else manual color correction gains from Kelvin temperature via Tanner Helland formula `LocalService.x(temp)` (`CONTROL_AWB_MODE=0`, `COLOR_CORRECTION_GAINS`, `COLOR_CORRECTION_TRANSFORM`). |
| 10 | Toggle microphone: sets `w0` 2 (on) / 3 (off), calls `nativeSetMic(Q or -1)`, sends button 10 state. |
| 11 | Broadcast `com.iriun.webcam.close` (close app UI). |
| 14 | Select camera by index: `E(value)`. |

Other PC `0x10` buttons ignored.

### 7.3 Focus controls

- PC `0x12` → Java `LocalService.e(x, y, autofocus)` posts `dy0` (camera must be active, state 2):
  - **`autofocus == false`** (PC tap/lock focus): only if AF mode 1 (AUTO) is available (`t(1)`): trigger AF, set `CONTROL_AF_MODE = 1` (AUTO), clear `AE_LOCK`/`AWB_LOCK`, compute a metering rectangle around normalized `(x,y)` (`rect width/16` or `height/16` half-size, clamped to active array; x is flipped when sensor orientation `s == 0`), set `CONTROL_AF_REGIONS` and/or `CONTROL_AE_REGIONS` for whichever `CONTROL_MAX_REGIONS_AF/AE > 0` (weight 1000), trigger AF once more, then set `AE_LOCK = true` and `AWB_LOCK = true`, `E = true`, and show the focus-lock overlay on the phone UI.
  - **`autofocus == true`** (PC long-press / unlock): only if AF mode 3 (CONTINUOUS_VIDEO) is available (`t(3)`): `B = false`, `E = false`, set `CONTROL_AF_MODE = 3`, clear `AE_LOCK`/`AWB_LOCK`, and show the "AE/AF unlocked" overlay/toast on the phone UI.
- PC `0x19` → Java `LocalService.g(flags, distance)`: if `(flags & 1)==0` force `distance = -1`; posts `fy0`: if `distance >= 0`: `B = true`, `CONTROL_AF_MODE = 0` (OFF), `LENS_FOCUS_DISTANCE = (1 - distance) * minFocusDistance`; else `B = false`, set `CONTROL_AF_MODE = 3` (CONTINUOUS_VIDEO) if available else `1` (AUTO) — auto focus.
- Phone sends `0x19` every 1 s via `nativeFocusDistance(manual?1:0, z())` where `z()` returns normalized focus distance `1 - currentFocusDistance/minFocusDistance` (or -1 if no focus distance reading / range).

### 7.4 Camera info telemetry (1 s timer `gy0`)

While `v0` (streaming) and `MainActivity.F0` (pro/trial), Java posts every 1000 ms:
- If manual ISO active: `nativeIsoInfo(minIso, maxIso, currentIso, manualFlag)` → 0x13.
- If exposure time range available: `nativeExpTimeInfo(minSec, maxSec, clampedCurrentSec, manualFlag)` → 0x14.
- If AE compensation range nonzero: `nativeExpBiasInfo(min*step, max*step, step, current*step)` → 0x15 (floats).
- If AWB range valid: `nativeWBInfo(minKelvin, maxKelvin, manual?currentKelvin:-1, manualFlag)` → 0x16.
- If focus distance >=0: `nativeFocusDistance(manual?1:0, normalizedDistance)` → 0x19.

### 7.5 Status indicator callback

`MainActivity.a(int iconIndex, int colorState)` (registered via `MainActivity.nativeCreate` caching JNI method `(II)V`) is called from native when PC sends `0x1a`:
- `iconIndex` 0..3 selects status icon 1..4 (values ≥ 3 show `status_4`); `colorState` 0 hides it (visibility 8), 1 gray (`-8882056`), 2 red (`-8912896`); any other `colorState` value is a no-op (neither color filter nor visibility is changed). Only updated if PC `0x1a` first field ≥ 2 (multi-camera PC configuration).

---

## 8. JNI surface

### 8.1 Java → native methods

`LocalService`:
| Java native method | Native address | Behavior |
|---|---|---|
| `nativeInitialize(long pref_id0, long pref_id1, String name, String H0)` | 0x26a54 | Store app handles; on first call allocate 0x4c95b0-byte main object with vtable 0x9a0a8/0x9a180/0x9a1b8, seed UID/name + constants (2,2); compute signature checksum `dat_aa890` from H0. |
| `nativeStart(LocalService)` | 0x27000 | Cache JavaVM + LocalService jobject + method IDs (`a,b,c,d,e,f,g`); start base server (`sub_2d1cc`): discovery broadcaster + 4699 TCP server; start 4697 mini info server. |
| `nativeStop()` | 0x271f0 | Stop 4697 server + base stop (`sub_2d2c8`: stop discovery, destroy connection object). |
| `nativeDestroy()` | 0x26be0 | Base object destructor (`vtable slot5=0x28680` → `sub_285d0`/delete). |
| `nativeSend(ByteBuffer, int offset, int size, double ptsSec)` | 0x272d8 | Frame encoder 0x08 + pacing/stats (see §6.2). |
| `nativeWaitForVideoAck()` | 0x272a8 | Pacing wait (see §6.3). |
| `nativeGetTimeStamp()` | 0x27ae8 | Return `(float)(monotonic_now - stream_base)`. |
| `nativeSetSizes(boolean z, int[] w, int[] h, int[] fps)` | 0x26c18 | Store format vector (12-byte entries), set HEVC flag = z (writes main+0x4c9578), reset vector, send 0x0a via `sub_28800`. |
| `nativeSetCameraList(String[] names, int currentIdx)` | 0x277bc | Store vector of std::string names + currentIdx (main+0x4c9540/+0x4c9558), send 0x18 via `sub_2c94c`. |
| `nativeSetPasscode(String)` | 0x27638 | If checksum gate passes: FNV-1a 64 of UTF-8 string → store main+0x4c9530 (empty string → 0). |
| `nativeSetMic(int deviceId)` | 0x27620 | If ≥0 create/start Oboe audio object; if <0 destroy. |
| `nativeSetGain(int)` | 0x27518 | Store gain main+0x4c9598; propagate to audio object+0x10. |
| `nativeCamButton(int, int)` | 0x27424 | Gated by checksum; send 0x10. |
| `nativeIsoInfo(int,int,int,boolean)` | 0x27530 | Gated; send 0x13. |
| `nativeExpTimeInfo(float,float,float,boolean)` | 0x2756c | Gated; send 0x14. |
| `nativeExpBiasInfo(float,float,float,float)` | 0x27598 | Gated; send 0x15. |
| `nativeWBInfo(int,int,int,boolean)` | 0x275bc | Gated; send 0x16. |
| `nativeFocusDistance(int,float)` | 0x275f8 | Gated; send 0x19. |
| `MainTest.nativeTestDisconnect/ServerStart/ServerStop/ServerIsConnected` | 0x274a8/0x274bc/0x274d8/0x274f4 | Minimal test hooks (disconnect conn; start/stop main; isConnected). |

`MainActivity`:
| Java native method | Native address | Behavior |
|---|---|---|
| `nativeCreate()` | 0x26ef8 | Associate JavaVM + MainActivity jobject; cache method `(II)V` = `MainActivity.a(int,int)` in dat_aa898/dat_aa8a0. |
| `nativeDestroy()` | 0x26fc0 | Release MainActivity global ref. |
| `nativeNetDelay/DecDelay/PpDelay()` | 0x27aa0/0x27ab8/0x27ad0 | Return average stats float (see §6.3). |

### 8.2 Native → Java callbacks (bridge object vtable `0x99fd8` at global `0xaa7f0`)

All bridge calls are made from worker threads with a cached JavaVM; they attach the current thread, lock global mutex `0xaa848`, call the Java method, detach — synchronous callbacks into `LocalService` / `MainActivity` which then post to handlers/UI threads.

| Bridge slot | Function | Java method/callback | Signature/meaning |
|---|---|---|---|
| 0 | `0x27b00` | `LocalService.a` | `(int codec, int width, int height, int fps, int hostA, int hostB)` — start/reconfigure encoder; hostA/hostB from PC 0x11 (12,17). |
| 1 | `0x27c2c` | `LocalService.b` | `()` — disconnect/reset streaming (called on connection teardown). |
| 2 | `0x27d08` | `LocalService.c` | `(String)` via `sub_268a8` — native log/error string delivered to Java (analytics event `"craa"` with `code`); built as `"nerr-<tag><line>"` or `"perr-..."`. |
| 3 | `0x27d10` | `LocalService.d` | `(int button, int value)` — PC button event after 7/8 conversion. |
| 4 | `0x27dfc` | `LocalService.e` | `(float x, float y, boolean autofocus)` — touch focus point. |
| 5 | `0x27ef0` | `LocalService.f` | `()` — access denied (passcode failed at 0x0b). |
| 6 | `0x27fc4` | `LocalService.g` | `(int flags, float distance)` — manual/auto focus distance. |
| 7 | `0x280b0` | `MainActivity.a` | `(int iconIndex, int colorState)` — status icons from PC 0x1a. |

Native logging utility `sub_28f00(stringTag,line)` formats `"nerr-"+tag+std::to_string(line)` and sends to bridge slot2 → Java `c(String)`.

---

## 9. Key native structures / offsets (main 0x4c95b0-byte object)

| Offset | Size | Meaning |
|---|---|---|
| 0x00 | 8 | vptr 0x9a0a8 (derived from base 0x9a328) |
| 0x08 | 8 | secondary vptr 0x9a180 (base 0x9a3f8) |
| 0x10 | 4 | constant 2 (from nativeInitialize arg1; category/device class sent at block+0x14) |
| 0x14 | 2 | constant 2 (from nativeInitialize arg2; sent at block+0x16) |
| 0x16 | 16 | Device UID bytes |
| 0x26 | 0x100 | Device name (NUL-terminated) |
| 0x128 | 8 | Host ints stored from PC 0x11 (12, 17), passed to Java a() as last two args; zeroed on disconnect |
| 0x130 | 8 | Connection/server object pointer (0xf0 bytes; TCP 4699 listener + active connection; send via vtable byte offset +0x10) |
| 0x138 | 8 | `stream_base` double (CLOCK_MONOTONIC seconds set on PC 0x04/0x0b) |
| 0x3fe0 | 8 | Discovery broadcaster object pointer |
| 0x3fe8 | 1 | Running/service-enabled flag (start/stop) |
| 0x3fec | 0x28 | Connection-creation mutex wrapper |
| 0x4014 | ... | condition_variable for `nativeWaitForVideoAck` (notified by 0x09 and disconnect) |
| 0x4044 | ... | mutex wrapper for ack wait |
| 0x406c | 4 | float `prev_ts` (older sent frame pts) |
| 0x4070 | 4 | float `cur_ts` (latest sent frame pts) |
| 0x4074 | 4 | float `last_ack_ts` (echoed from PC 0x09; -1 initially) |
| 0x4078 | 4 | Tx frame header staging |
| 0x407c | 4 | Tx frame timestamp staging |
| 0x4080 | ~? | Tx payload staging (max ~0x4c4b38) |
| 0x4c8bb8 | 800 | double encode_delay[100] (nativeSend `(now-base-pts)`) |
| 0x4c8ed8 | 800 | double network_delay[100] (0x09 `(now-base-echo_ts)`) |
| 0x4c91f8 | 400 | float pc_interval[100] (0x09 +8) |
| 0x4c9388 | 400 | float pc_render[100] (0x09 +12) |
| 0x4c9518 | 4 | Stats ring index 0..99 |
| 0x4c951c | 4 | padding/unknown |
| 0x4c9520 | 1 | `is_localhost` flag (peer sockaddr check) |
| 0x4c9528 | 8 | 64-bit passcode challenge |
| 0x4c9530 | 8 | FNV-1a 64 passcode_hash (0 = no passcode) |
| 0x4c9538 | 1 | `auth_pending` / passcode failed flag (1 until correct 0x17 reply) |
| 0x4c9540 | 0x18 | Camera-name list `std::vector<std::string>` (3 pointers); current index at 0x4c9558 |
| 0x4c9560 | 8 | Secondary base vptr 0x9a1b8 (audio callback interface used by audio thread; slot0=0x28c24→`sub_2d34c`) |
| 0x4c9568 | 8 | Bridge object pointer (`&global_bridge 0xaa7f0`) |
| 0x4c9570 | 8 | Audio capture object pointer (0 if mic disabled) |
| 0x4c9578 | 1 | HEVC capability flag from `nativeSetSizes(z)` (0 in v2.9.7) |
| 0x4c9580 | 0x18 | Format vector `std::vector<{u32 w,u32 h,u32 fps}>` (12-byte elements, 3 pointers) |
| 0x4c9598 | 4 | Audio gain (int, 0 = unity) |
| 0x4c959c | 1 | Audio enabled flag from PC 0x0b +4 |
| 0x4c95a0 | 8 | 4697 info-server object pointer (0x40 bytes, vtable 0x9a1e0) |

Connection/listener object (0xf0 bytes, vtable `0x9a430`):
- `+0x00` vptr `0x9a430` (64-bit); `+0x20` peer `sockaddr_storage` (filled from `accept4`); `+0xa0` parent main-object pointer; `+0xa8` double idle timeout (10.0 s for 4699, 1.0 s for 4697); `+0xb0` thread handle; `+0xb8` mutex; `+0xe0` byte running flag; `+0xe4` socket fd; `+0xe8` u16 port; `+0xea` byte error flag.
- Observed vtable call: `(**(code **)(*conn + 0x10))(conn, data, len)` for send (byte offset `+0x10` = slot 2) → `sub_2f0a8`. Destroy/destructor functions are `sub_2e7b0` (non-deleting) and `sub_2e810` (deleting).

Discovery object (0x130 bytes, constructed by `sub_2aac0`):
- `+0x08` thread handle; `+0x10` byte run flag (set to 1 when broadcast thread starts, cleared on stop); `+0x14` u32 category (2); `+0x18` u16 const (2); `+0x1a` UID[16]; `+0x2a` char name[0x100].
- Broadcaster thread `sub_2ac54` builds the 0x118 datagram from these fields (`+0x14`, `+0x18`, `+0x1a`, `+0x2a`).
- 4697 server object (0x40 bytes): vtable `0x9a1e0`; `+0x08` thread; `+0x10` byte run flag; `+0x12` u16 arg; `+0x14` UID[16]; `+0x28` `std::string` name.

Audio object (0x168 bytes, vtable `0x9a220`): `+0x08` parent audio-callback pointer (main+0x4c9560); `+0x10` gain (int); `+0x20` byte running flag; `+0x148` ring buffer object; `+0x150` Oboe stream object pointer; `+0x158` shared control block; `+0x160` state (0 idle / 1 start / 2 running / 3 stop-pause).

---

## 10. Clean-room Android implementation checklist

Minimum phone-side behavior to be compatible with the desktop engine (and vice versa):

1. **Identity**: generate persistent 16-byte UID; advertise as 32 uppercase hex chars via DNS-SD `_iriunwebcam._tcp.` port 4699 and in 0x118 block.
2. **Listeners**: TCP listen on 4699 (dual-stack) and 4697; on 4697 accept → send 0x118 block → close after client/timeout.
3. **Advertise**: UDP multicast 0x118 block to `239.255.188.58:4698` and `[FF02::2:D644]:4698` per interface every ~2 s; stop while a PC connection is active; resume after disconnect.
4. **On 4699 accept**: optionally send 0x17 passcode challenge; send 0x01 device block, 0x0a format list, 0x18 camera list. Read framed messages:
   - 0x11 → store 12/17 host constants
   - 0x0c → log diagnostic
   - 0x17 → verify `reply == challenge ^ FNV1a64(passcode)`
   - 0x0b → if auth ok start video/audio with codec/width/height/fps and audio-enable flag; else report Access denied
   - 0x10/0x12/0x19 → apply buttons/focus/focus distance to phone camera
   - 0x09 → use echoed timestamp + PC intervals for pacing/stats
   - 0x1a → update multi-PC status icons
5. **Video**: configure MediaCodec encoder from 0x0b (H264 default; HEVC if codec 2), render camera/placeholder through EGL with rotation/mirror, send 0x08 `{header, float timestamp, access unit}`; pace via `nativeWaitForVideoAck` semantics.
6. **Audio**: when enabled and mic present, capture 48 kHz mono 16-bit PCM via Oboe/AAudio in 960-sample chunks, apply gain (0=unity), encode Opus `OPUS_APPLICATION_AUDIO` and send 0x07 `{header, u32 0, opus}`.
7. **Controls**: translate PC buttons as §7.2; report camera state/control ranges via 0x10/0x13–0x16/0x19 and camera list 0x18.

---

## 10.1 Phase 0 real-device observations (Redmi Note 9 Pro, Android v2.9.7)

Captured with `tools/wire-probe` over direct Wi-Fi TCP 4697/4699 (raw captures kept outside the repository):

- **TCP 4697 block**: 280-byte `0x01` block with `category=2`, `constant=2`, UID of 16 wire bytes, NUL-padded device name. Matches the spec.
- **TCP 4699 accept burst**: The observed session sent **only `0x01` then `0x0a`** before the host handshake; no `0x18` camera list and no initial `0x10`/`0x13`–`0x16`/`0x19` frames arrived in that installation (the phone's `MainActivity.F0`/camera-list path had not populated the native camera list, so the native `0x18` sender returned early). Hosts must treat `0x18`, button-state `0x10` bursts, and telemetry as **optional** on connect and continue when they are absent.
- **`0x0a` format list**: `flags=0x00000001` (audio available, HEVC advertised = 0), `count=5`: `640x480@30, 1920x1080@30, 1280x960@30, 1280x720@30, 640x360@30`. No portrait formats were advertised by this camera. Exact format list is hardware-dependent.
- **H.264 framing (1280x720@30)**:
  - All access units use **Annex B start codes** (`00 00 00 01`), not length-prefixed AVCC.
  - The first video frame is a **standalone codec-config `0x08` frame** containing SPS (NAL type 7) + PPS (NAL type 8) only — observed 31 bytes (`SPS 18 + PPS 5` plus 8-byte start codes) — with the **same `pts_seconds` as the immediately following IDR frame**.
  - The next `0x08` frame is a standalone IDR NAL (type 5); subsequent frames are standalone non-IDR P NALs (type 1). No SEI/AUD was observed in the capture.
  - The SPS/PPS config frame appeared **once at stream start**; the next IDR (observed ~450 frames / ~15.5 s stream PTS later, consistent with `i-frame-interval = 15`) contained only NAL type 5, with no repeated SPS/PPS. A decoder should retain SPS/PPS from the first config frame (or handle config frames generically) rather than expecting SPS/PPS before every IDR.
  - First video frame arrived ~0.85–0.92 s after the host `0x0b`; first audio `0x07` arrived ~0.19–0.28 s after handshake.
  - PTS deltas were nominally ~33 ms but occasional gaps up to ~220 ms occurred (camera/encoder scheduling stalls). The keyframe-to-keyframe span included those gaps (~15.5 s wall/stream PTS over 450 encoded frames).
- **Opus audio**: `0x07` with `+4` reserved dword `0`; most packets ~117–203 bytes, initial packets 3 bytes (comfort-noise/silence). Observed TOC `0xf8` (config 31: CELT-only, fullband, 20 ms, mono, code 0 one frame). Matches the spec's 48 kHz mono 20 ms Opus.
- **HEVC when requested (`0x0b codec=2`)**: Despite advertising HEVC unavailable (`0x0a` bit16=0), Android v2.9.7 accepted `codec=2` and streamed HEVC 1280x720@30. Observed Annex B access units:
  - First `0x08` is a standalone config frame containing VPS (HEVC NAL type 32), SPS (33), PPS (34): 84 bytes observed, same `pts_seconds` as the following IDR.
  - Next `0x08` is an IDR_W_RADL (type 19) access unit with two slice NALs; subsequent frames are TRAIL_R (type 1) access units with two slices each (e.g. ~8.5 KB/frame).
  - With `0x0b audio_enable=0`, no `0x07` frames were emitted during the session (initial enable state controls audio start; an existing audio object is not stopped by a later flag-0 frame).
- **Timing feedback**: Sending receive-time `0x09` echo acks (echo `pts`, interval since previous ack, render=0) kept 8 s, 18 s, and 5 s captures flowing at ~30 fps with no phone stall. This does **not** validate the official PC's decode-start ack timing vs stale-frame behavior; that comparison remains a Phase 0/2 experiment.

---

## 11. Corrections / confirmations relative to PC spec

1. **0x08 timestamp**: +4 float = phone frame presentation timestamp in seconds relative to `stream_base` (monotonic clock started when 0x0b was processed; EGL `eglPresentationTimeANDROID` set from `nativeGetTimeStamp`). PC echoes it in 0x09 +4; phone computes `network_delay = now - base - echoed_ts`.
2. **0x09 fields**:
   - +4 = echoed phone timestamp (float)
   - +8 = PC decode-wait interval (float, seconds; PC renderer `+0x138`)
   - +12 = PC render duration (float, seconds; PC renderer `+0x140`)
   Phone stores these in circular stats arrays (averaged by unused-by-default JNI getters) and uses +4 for ack/pacing. So the previous open question is resolved.
3. **0x0a flags**: +4 bit0 = audio object/mic present, bit16 = HEVC capability flag (`nativeSetSizes` bool). In v2.9.7 Java always calls `nativeSetSizes(false,...)`, so HEVC bit is 0 and PC negotiates H.264; phone still accepts codec=2 in 0x0b and uses `video/hevc`.
4. **0x0b fields**: +4 is boolean `audio_enable` (PC sends 1) which starts/enables the phone's Opus capture; +8 codec (1 H264, 2 HEVC); +12 width; +16 height; +20 fps (float). Phone passes int fps to Java `a(codec,width,height,fps,12,17)`.
5. **0x1a fields**: Phone consumes `{+4 totalCameras gate, +8 statusIconIndex, +12 colorState}`; requires +4 ≥ 2. +12 0 hides, 1 gray, 2 red; any other value is ignored (no color/visibility change). PC assembly confirms the three fields are `engine+0xb440` (EInitialize instance count), `engine+0x18` (0..3 instance index), and `engine+0xb4dc = (sub_10017550(renderCtx) & 0xff) + 1` (1 or 2); PC sends this on 0x0a handling and on tick-loop changes. It is a per-instance status indicator, not an active-camera selector; the PC spec has been updated accordingly.
6. **0x01 / UDP discovery block**: +0x14 u16 = `2` category; +0x16 u16 = `2` additional constant field (PC ignores it); name starts at +0x18.
7. **`0x0c`**: PC sends `{0x0c00010c, 12, 17, zero[0x100]}`; phone does not use it as capability negotiation — it checks length 0x10c and `u32@+8 >= 15`, formats `"perr-<u32@+4>@<u32@+8>:<chars@+0xc>"` (so `"perr-12@17:"`), and logs it via Java `c(String)` (Firebase `"craa"`). No state effect.
8. **Handshake**: phone never sends 0x03/0x05; it starts with optional 0x17 then 0x01+0x0a+0x18. PC's 0x04 reply is not emitted and phone ignores 0x04 except resetting `stream_base`.
9. **0x07 +4 dword**: phone always sends 0; PC ignores it.
10. **0x10 button conversion**: PC engine's buttons 7/8 convert int→float/10000; phone converts float bits back: button 7 ×1e9 (ns exposure time), button 8 ×1000 (milli-units then divided by AE compensation step). All other buttons pass raw int.
11. **Phone's incoming control updates**: phone sends camera control info only every 1 s while streaming (`v0 && F0`), including min/max/value/manual; PC UI uses this to show sliders and auto/lock icons.

---

## 12. Open questions / caveats

- **`0x1a` PC `sub_10017550` semantics**: confirmed from PC assembly that the PC sends `{0x1a000010, totalCameras=engine+0xb440, instanceIdx=engine+0x18, status=(sub_10017550(renderCtx)&0xff)+1}` from both the 0x0a handler and the 1 s tick loop when the status value changes. `sub_10017550` returns 1 when the render context has an object at `+0x2f7626c` with `*(u32*)(obj+0x2f8df84) >= 2 && *(u8*)(obj+8) == 2` (active consumer/streaming state), else 0. The phone maps status 1 → gray, 2 → red; the exact meaning (idle vs active client) is inferred from that color mapping rather than labeled.
- **HEVC**: Phone code supports HEVC encode if PC sends codec=2, but v2.9.7 Java passes `nativeSetSizes(false,...)` so HEVC flag bit16 is off in 0x0a. A clean-room phone can choose to advertise HEVC when the device supports it; a clean-room PC should follow the flag or allow forcing.
- **Signature checksum gate**: the native `0x823` check is an anti-tamper mechanism tied to `MainActivity.v()`; it is not part of the wire protocol and need not be replicated in a clean-room app.
- **Camera2 device-specific behavior** (physical multi-camera IDs, zoom range, available AE/AWB/focus ranges, even the list of supported resolutions) depends on the phone hardware and is orthogonal to the wire protocol; the wire formats above are fixed by the native implementation.
- **`nativeNetDelay/DecDelay/PpDelay`**: exported but not referenced in decompiled Java; assumed diagnostics/debug hooks.

---

## 13. Clean-room additive extension: local QR pairing (`FR-005`)

This is a **phone-as-webcam extension**, not reference v2.9.7 behavior. It adds no messages to the TCP 4699 session catalog above; reference desktop hosts are unaffected.

- **QR payload (shown by the clean-room desktop host):**
  `paw-pair:1:<host-ipv4>:<port>:<32-hex-token>:<expires-unix-seconds>`
  ASCII only, max 128 bytes; the phone rejects malformed/oversized/non-unicast offers and shows an error without contacting the host.
- **Flow on the clean-room Android sender:** the user taps **Scan QR to pair**, scans the desktop popup with Camera2 + ZXing (camera permission already required by sender; scanner releases the camera before streaming). The app starts its normal 4699 sender service if not already running, then connects to `host-ipv4:port` and sends one ASCII line: `PAWPAIR/1 <32-hex-token>\n`.
- **Reply:** `OK\n` (accepted) or `ERR <code>\n` (`token`, `expired`, `protocol`). On `OK` the desktop connects to the phone's normal session server on TCP **4699** from the phone's observed source IPv4 address; the standard `0x17`/`0x01`/`0x0a`/`0x18` session flow then runs unchanged. The pairing token is not a session passcode and does not bypass `0x17`.
- **Security/lifecycle:** the token is 128-bit random, compared in constant time, single-use and expires (host default 120 s). QR payloads/tokens are never logged. The phone must stay on the same trusted LAN as the desktop. Reference desktop peers and discovery/ADB paths keep working; a reference v2.9.7 phone cannot scan QR and continues via existing discovery.
- **Device name:** the clean-room app persists a user-editable device name and sends it in the normal `0x01`/UDP/4697 device block (control characters removed, trimmed, empty falls back to the model/`Android`, UTF-8-truncated to 255 bytes in the existing 0x100 field).

---

## Appendix - Key native addresses (Android `libnative-lib.so`)

| Address | Symbol/function | Role |
|---|---|---|
| 0x26a54 | `Java_..._nativeInitialize` | Create main object, UID/name, checksum init |
| 0x27000 / 0x271f0 / 0x26be0 | nativeStart / nativeStop / nativeDestroy | Service lifecycle, Java callback caching |
| 0x272d8 | nativeSend | 0x08 video frame build/send + stats/pacing |
| 0x272a8 | nativeWaitForVideoAck | 0x09 ack pacing wait |
| 0x27ae8 → 0x2d768 | nativeGetTimeStamp | `(float)(monotonic_now - stream_base)` |
| 0x26c18 / 0x287a4 / 0x28800 | nativeSetSizes / format setter / 0x0a builder+send | Format list update |
| 0x277bc / 0x2deac / 0x2c94c | nativeSetCameraList / setter / 0x18 builder+send | Camera list update |
| 0x27530 / 0x2756c / 0x27598 / 0x275bc / 0x275f8 | nativeIsoInfo/ExpTimeInfo/ExpBiasInfo/WBInfo/FocusDistance | 0x13/0x14/0x15/0x16/0x19 senders |
| 0x27424 / 0x2d9a8 | nativeCamButton | 0x10 button sender |
| 0x27638 / 0x2de2c | nativeSetPasscode / FNV-1a64 | Passcode hash store |
| 0x27620 / 0x28c48 / 0x296f8 / 0x29ac4 / 0x2d34c | nativeSetMic / audio object create-destroy / Oboe setup / capture thread / Opus encode+0x07 send | Audio pipeline |
| 0x26ef8 / 0x26fc0 / 0x27aa0 / 0x27ab8 / 0x27ad0 | MainActivity nativeCreate/Destroy/NetDelay/DecDelay/PpDelay | MainActivity bridge + delay getters |
| 0x284fc | main object constructor (derived) | Allocates 0x4c95b0 object, installs vtables 0x9a0a8/0x9a180/0x9a1b8 |
| 0x2c1f0 | base object constructor | UID/name/constants, base vtables 0x9a328/0x9a3f8 |
| 0x2c580 | connection-established handler | localhost check, stop discovery, 0x17 challenge, 0x01/0x0a/0x18 send |
| 0x2cb48 | incoming frame parser | Type switch 0x04/0x06/0x07/0x08/0x09/0x0b/0x0c/0x10/0x11/0x12/0x17/0x19/0x1a |
| 0x2ca94 | disconnect cleanup | Clear host ints, wake ack wait, audio disable, Java b(), restart discovery |
| 0x28ae4 | onDisconnect bridge | Audio state 3, Java b() |
| 0x2897c | 0x0b stream start handler | Audio enable/gain, call Java a() |
| 0x289e0 | 0x10 button converter | 0x10→Java d() |
| 0x28a30 | 0x12 focus point validator | → Java e() |
| 0x28ab4 | 0x19 focus distance | → Java g() |
| 0x28acc | 0x1a status | → MainActivity.a() |
| 0x28b0c | 0x01 + 0x0a sender | Device block + format list |
| 0x2aac0 / 0x2ac54 / 0x2b0d4 / 0x2b0d4 | discovery object/thread/interface enumeration | UDP multicast 0x118 advertisements |
| 0x2a59c / 0x2a370 | Android netlink/interface filters | Eligible adapter selection |
| 0x2e72c / 0x2e940 / 0x2e9e8 / 0x2f2d4 / 0x2f0a8 | connection object/listener thread/frame reader/sender | TCP 4699/4697 implementation |
| 0x290d4 / 0x291d0 / 0x2944c | 4697 info server / thread / block sender | Device block over port 4697 |
| 0x27b00..0x280b0 | bridge vtable 0x99fd8 slots | Native→Java callbacks |
| 0x2df84 / 0x2e13c | MT19937-64 uniform_u64 | Passcode challenge |
