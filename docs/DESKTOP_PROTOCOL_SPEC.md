# phone-as-webcam — Clean-Room Desktop Protocol & Behavior Reference

> Branding note: this document is a clean-room behavioral/protocol reference kept for compatibility with the third-party reference desktop software and phone app. Third-party product names, executable names, package/class names, registry keys, broadcast actions, and wire identifiers (such as `_iriunwebcam._tcp.`) below are factual observations of the reference implementation, not branding for phone-as-webcam. phone-as-webcam is an independent clean-room project, not affiliated with or endorsed by the vendor of the reference app.

Scope: how the reference Iriun Webcam Windows host (`IriunWebcam.exe` + `engine.dll`, v1.1022-era build) discovers the reference Android phone app, connects to it, authenticates, negotiates formats, and receives video/audio and control data. This document is derived from static analysis of the shipped managed UI and native `engine.dll`. Native layouts and callback calls were cross-checked in assembly where the decompiler output was ambiguous.

> Clean-room note: everything below is behavioral/protocol-level. The appendix maps native addresses only to make future verification easy; an independent implementation should implement the wire protocol and host behavior, not copy internal structures.

> Companion document: `ANDROID_PROTOCOL_SPEC.md` documents the Android v2.9.7 phone implementation (pulled APK `com.jacksoftw.webcam`). Sections 8–9, 11–13, 16.2 and 17 below have been reconciled against the Android side; points confirmed only by the PC binary are marked as such.

---

## 1. High-level architecture

```
IriunWebcam.exe (WPF, .NET)
  └─ P/Invoke engine.dll
       └─ 4 engine instances (one per virtual camera / WPF CameraTab slot)
            ├─ shared discovery / usbmuxd / ADB subsystems (only instance index 0)
            ├─ shared global peer list (vector of 0x168-byte peer records)
            ├─ dispatcher object (10 callbacks + Passcode/Idle callback)
            ├─ video decoder object(s) + renderer/timing subobject
            ├─ Opus audio decoder + virtual audio driver I/O
            └─ active connection pointer (used by outbound controls/timing)
```

Key facts:

- The engine keeps up to 4 independent instances (`idx` 0..3). `EInitialize(count, statusCb)` registers them globally; `EOpen()` returns the next free index; `EUninitialize(idx)` destroys it.
- `SetCallback` registers 10 callbacks; a separate `SetIdleCallback` registers the passcode/idle callback. UI callbacks run on the WPF dispatcher thread via `BeginInvoke`; native callbacks are `stdcall`.
- Only engine instance 0 creates and runs the network-facing subsystems: DNS-SD + UDP discovery, usbmuxd watcher, and ADB watcher. Peers found by those subsystems are shared globally.
- A connection is established by the PC engine as a TCP client to the phone's port **4699** (`0x125b`), using direct TCP, ADB local port forwarding, or libusbmuxd. Port **4697** (`0x1259`) is used only to fetch the 0x118-byte device info block over usbmuxd/ADB.
- UDP discovery listens on **4698** (`0x125a`).

---

## 2. Ports and endpoints

| Port | Protocol | Direction / Use |
|---|---|---|
| 4697 (`0x1259`) | TCP | Phone-side device-info service. Used over usbmuxd / ADB to read the 0x118-byte device block. |
| 4698 (`0x125a`) | UDP | Discovery listener. IPv4 `0.0.0.0:4698`, IPv6 `[::]:4698`. |
| 4699 (`0x125b`) | TCP | Main session/streaming connection. PC connects to phone. Default for direct TCP, DNS-SD resolves to this port, ADB forwards to phone 4699, usbmuxd connects to device port 4699. |

Discovery multicast groups:

- IPv4: `239.255.188.58` (memory bytes `EF FF BC 3A`, immediate `0x3abcffef`), joined per active adapter via `IP_ADD_MEMBERSHIP`.
- IPv6: `FF02:0:0:0:0:0:2:d644`, joined per adapter via `IPV6_JOIN_GROUP` with `ipv6mr_interface = adapter index`.

---

## 3. Framing

All TCP session streams (direct TCP, ADB-local TCP, and usbmuxd connections) use the same framing:

```
+0  u32le header
      bits  0..23 : total frame length in bytes, INCLUDING this 4-byte header
      bits 24..31 : message type
+4  payload (length - 4 bytes)
```

- Maximum accepted/forwarded frame length: `0x4c4b40` bytes (5,000,000 decimal). Both receive loops compare with `CMP reg, 0x4c4b40; JA reject`, so `0x4c4b40` is accepted and `0x4c4b41` and above are rejected.
- Minimum frame length is 4 (header only). Several "empty" messages are 4 bytes: e.g. type `0x04` with header `0x04000004`.
- No checksum, no sequence number, no encryption, no compression.
- Little-endian throughout (x86 host and phone protocol fields).
- For many media frames the first payload dword is an extra semantic field (timestamp/flags), so actual codec bytes start at offset +8.
- Maximum payload accepted by Android's `nativeSend` video path is `0x4c4b38` bytes (`total_len = payload + 8`), i.e. exactly `0x4c4b40`, which is the maximum total frame length accepted by the PC receive loops.

Example: a 0x118-byte device block frame of type `0x01` has header `0x01000118` followed by 0x114 bytes:
- +0x04: UID[16]
- +0x14: u16 category (Android 2.9.7 sends `2`)
- +0x16: u16 constant `2` from Android 2.9.7 (engine ignores this field)
- +0x18: NUL-terminated name, 0x100-byte field (ends at +0x118)

---

## 4. Device info block (0x118 bytes)

This exact 0x118-byte block appears in three places:
1. UDP discovery datagram on port 4698 (whole datagram = the block, including its 4-byte header).
2. TCP frame type `0x01` sent over the session connection.
3. Device-info read from port 4697 after usbmuxd/ADB connection (0x118 bytes raw).

Layout:

| Offset | Size | Field |
|---|---|---|
| 0x00 | 4 | Header: `(type << 24) | total_len`, type must be `0x01`, total_len >= `0x118`. |
| 0x04 | 16 | UID (opaque 16-byte device identifier). |
| 0x14 | 2 | `category` (u16). DNS-SD-discovered devices are inserted with hardcoded value `7`; UDP/usbmuxd carry the phone-provided value. Android v2.9.7 sends `2`. |
| 0x16 | 2 | u16 constant: Android v2.9.7 sends `2` (built from `nativeInitialize` second constant); the PC engine ignores this field. |
| 0x18 | 0x100 | Device name, NUL-terminated UTF-8-style string (engine stores via `%s`; UI marshals peer names as UTF-8). |

The 16-byte UID is rendered as 32 hex characters for DNS-SD instance names and as the opaque string tag used by `PeerListCb`/`ESelectPhone`.

---

## 5. Discovery

Engine instance 0 runs one discovery thread, started lazily when the engine tick thread starts it (`sub_1000da20` → thread `sub_1000db20`), with a run flag at discovery object +8 and a refresh countdown at +0x124. `ERefresh()` sets that countdown to 10.

### 5.1 DNS-SD (Bonjour `dnssd.dll`, preferred)

- Dynamically resolves and calls `DNSServiceBrowse` for service type `_iriunwebcam._tcp.` with callback `sub_1000ce00`.
- Browse callback for each added instance calls `DNSServiceResolve` (callback `sub_1000cea0`).
- Resolve callback (on success) receives fullname, host target, port. Engine:
  - Requires fullname length >= 32 chars; parses the first 32 hex characters as 16 binary UID bytes. (The phone advertises its service instance name as 32 hex chars encoding the UID, followed by the service/domain suffix.)
  - Calls `DNSServiceGetAddrInfo` for the host target (callback `sub_1000ced0`).
  - Stores resolve state keyed by the address-info `DNSRecordRef` in an RB-tree.
- Address-info callback (no error) looks up the resolved entry and invokes the add/update-peer callback with:
  - `uid` = 16 bytes parsed from instance name
  - `category` = `7` (hardcoded)
  - `name` = `""` (empty; the real name is filled by the later 0x01 peer-info frame on the session connection)
  - `sockaddr` = address returned by GetAddrInfo
  - `port` = network-byte-order port from the resolve reply (the service's advertised port, normally 4699)
- After calling the peer callback, the RB-tree node is freed and the associated DNS-SD refs are deallocated.
- The discovery loop polls every DNS-SD ref via `DNSServiceRefSockFD` + `select` (10 ms timeout) + `DNSServiceProcessResult`.
- While the refresh countdown > 0 and 8 seconds have elapsed, it cancels and restarts the browse (to re-enumerate devices), decrementing the countdown. It stops periodic browse restarts when countdown hits 0 until `ERefresh()` resets it to 10.
- Every discovered DNS-SD address triggers the peer add/update callback separately (so IPv4 and IPv6 addresses update the same peer record by UID).

### 5.2 Windows DNS-SD fallback (`dnsapi.dll`)

If the Bonjour browse call fails or `dnssd.dll` is unavailable, the thread loads `dnsapi.dll` and resolves:

- `DnsFree`
- `DnsServiceBrowse`
- `DnsServiceBrowseCancel`
- `DnsServiceResolve`
- `DnsServiceResolveCancel`
- `DnsServiceFreeInstance`

The fallback resolves instances and feeds the same add/update-peer path (`sub_1000d310`) with category `7`, empty name, and the resolved IPv4/IPv6 sockaddr + port (converted to network order). It also uses the same global vector `dat_120189d4..d8` of pending DNS refs and the same process-wide callback object.

### 5.3 UDP multicast discovery

Only multicast group joins are used; there is no broadcast socket setup (`sub_1000c7e0`/`sub_1000ca00`).

A vector of UDP listener objects is built by enumerating adapters with `GetAdaptersAddresses`:

- Skip adapters with `IfType == 0x83` or `0x18`; require `OperStatus == 1` (up).
- For each unicast address:
  - **IPv4:** socket `AF_INET/SOCK_DGRAM`, `SO_RCVTIMEO`/`SO_SNDTIMEO = 500 ms` (optnames `0x1006`/`0x1005`; these are 500 ms timeouts, not socket buffer sizes), `SO_REUSEADDR = 1`, bind `0.0.0.0:4698`, join multicast group `239.255.188.58` on that adapter's IPv4 address.
  - **IPv6:** socket `AF_INET6/SOCK_DGRAM`, same 500 ms receive/send timeouts and reuseaddr, bind `[::]:4698`, join `FF02::2:D644` on that adapter index.
- The discovery thread runs a loop while instance-0 run flag is set:
  - Poll DNS-SD refs.
  - For each UDP socket: `recvfrom` up to 20 times per pass into a 0x230-byte buffer (sockaddr buffer 0x80 bytes).
  - On each datagram:
    - require received length >= `0x118`
    - require `(u32 & 0xffffff) >= 0x118`
    - require `(u32 & 0xff000000) == 0x01000000` (type 1)
    - name string copied from `datagram+0x18` (NUL-terminated)
    - call peer add/update callback with:
      - `uid` = `datagram+4` (16 bytes)
      - `category` = `*(u16*)(datagram+0x14)`
      - `name` = `datagram+0x18`
      - `sockaddr` = `recvfrom` source address
      - `port` = `htons(4699)` (always 4699, regardless of datagram content)
  - Sleep 5 × 100 ms (≈500 ms) between UDP passes.

### 5.4 Peer add/update/remove callbacks

All transports ultimately manage a global vector of 0x168-byte peer records (shared by all engine instances, protected by global lock `0x10073ad0`). Core peer record fields:

| Offset | Size | Field |
|---|---|---|
| 0x00 | 4 | `category` (u16 value stored as u32) |
| 0x04 | 16 | UID |
| 0x14 | 0x100 | Name (NUL-terminated) |
| 0x114 | 0x10 | IPv4 `sockaddr_in` (or family=0 if unset) |
| 0x124 | 0x1c | IPv6 `sockaddr_in6` |
| 0x140 | 4 | usbmuxd source device_id for Network connection type (`ConnectionType == 2`) |
| 0x144 | 4 | usbmuxd source device_id for USB connection type (`ConnectionType == 1`) |
| 0x148 | 1 | Flag: subnet-matched/USB-like direct peer (set by IPv4 adapter-subnet check or usbmuxd USB/ADB) |
| 0x14c | 0x10 | ADB local `sockaddr_in` (127.0.0.1:forwarded_port) |
| 0x15c | 4 | Connection stage/status (0 reset, 1 fail, 2 TCP connected, 3 authenticated, 4 passcode) |
| 0x160 | 4 | Failure/other counter |
| 0x164 | 4 | Source/priority counter (ADB=1, discovery/usbmuxd=5; adjusted on stage changes) |

Three add/update entry points (secondary vtables on engine+4, engine+8, engine+0xc):

- **Discovery / DNS-SD / UDP:** `sub_1000a440` (`engine+4` vtable slot 0): args `(uid[16], category, name*, sockaddr*, port_be)`. Finds existing peer by UID; copies sockaddr (IPv4 if family==2, else IPv6), sets port with the supplied network-order value, records `sub_10009160(sockaddr)` into +0x148 for IPv4, updates name if non-empty and category; creates peer if absent.
- **usbmuxd:** `sub_1000a980` (`engine+8` slot 0): args `(uid[16], category_u16, device_id, is_usb_bool, name*)`. Finds by UID; if `is_usb` (record connection type == 1), sets `+0x144 = device_id`, `+0x148 = 1`, `+0x164 = 5`; else sets `+0x140 = device_id`, `+0x164 = 5`. Creates with same fields if absent. (Name argument is empty in current code.)
- **ADB:** `sub_1000a6e0` (`engine+0xc` slot 0): args `(uid[16], category, local_port)`. Sets `+0x148 = 1`, `+0x164 = 1`, sockaddr_in at `+0x14c` = `127.0.0.1 : htons(local_port)` (family 2), name if supplied.
- Removal: `sub_1000abd0` clears source IDs +0x140/+0x144 and prunes; `sub_1000a8d0` clears ADB peer.

Adapter-subnet filter for direct TCP `+0x148` selection (`sub_10009160` via `sub_10008e90`): adapter friendly/description/name must contain `RNDIS`, `Remote NDIS`, `USB`+`Ethernet`, or `Mobile`; peer IPv4 must match that adapter's unicast address/subnet.

---

## 6. Transport selection and connection setup

When the UI selects a phone (or when the periodic loop decides to connect), engine message queue type 0 carries the selected 16-byte UID. The tick loop calls `sub_10009e20(engine, uid)`:

1. Lock peer list; find peer with matching UID (16 bytes at peer+4) and `peer+0x15c < 2`.
2. Choose target sockaddr:
   - if `*(u16*)(peer+0x114) != 0` (IPv4 family set) copy 16 bytes from peer+0x114
   - else copy sockaddr_in6 from peer+0x124 (+0x124..+0x13f)
3. Transport decision (in order):
   - **peer+0x144 != 0** → usbmuxd path with `device_id = peer+0x144`, set `engine+0xb424 = 1` (USB flag).
   - **else if peer+0x140 != 0** → usbmuxd path with `device_id = peer+0x140` (Network connection type; USB flag not set).
   - **else if `*(u16*)(peer+0x14c) != 0`** (ADB family=2) → copy 16-byte sockaddr from peer+0x14c; set `engine+0xb424 = 1`; direct TCP to 127.0.0.1:local_port.
   - **else** → direct TCP to discovered sockaddr; if `sub_10009160(&peer_sockaddr)` matches a USB/RNDIS/Mobile adapter subnet, set `engine+0xb424 = 1`.
4. Transport execution:
   - **Direct TCP:** allocate 0xf0-byte connection object (vtable `0x1006d468`), store engine pointer at +0xa0, copy UID at +8, sockaddr at +0x20, create socket (family from sockaddr), `TCP_NODELAY`, spawn connect/reader thread (`sub_10010920`). On success `sub_1000ad70(engine, conn, 2)`; on failure `sub_1000ad70(engine, conn, 1)`.
   - **usbmuxd:** destroy previous `engine+0xb430` wrapper; allocate 0xb8 wrapper (vtable `0x1006d4b0`):
     - +0x08..+0x17 UID copy
     - +0x18 = connection-type byte (set to 1 if matching usbmuxd record has `ConnectionType == 1` USB)
     - +0xa0 engine pointer, +0xa4 thread handle, +0xa8 run flag, +0xac socket fd, +0xb0 device_id
     - `usbmuxd_connect(device_id, 4699)`; on success spawn read thread `sub_10012a10`, set +0xa8=1, call `sub_1000ad70(engine, wrapper, 2)`.
     - On failure decrement `peer+0x164` for peers referencing that device_id; if peer had no valid sockaddr family, report failure stage 1; destroy wrapper.
5. While connecting, `engine+0xb49c` (active session connection pointer) is still NULL. It becomes non-NULL only when format negotiation `0x0a` arrives (handler sets active conn = incoming conn). Outbound controls/audio-timing use this pointer; on disconnect/reset (`0x02`) it is cleared.

Peer UI string (`sub_10005da0`): formats each eligible peer name plus `" [USB]"` if `engine+0xb424` else `" [WiFi]"` when connected. It passes a vector of 0x34-byte entries to dispatcher `PeerListCb(idx, nameIdx, tag, name, selected)`.

---

## 7. Connection lifecycle and status codes

`sub_1000ad70(engine, conn, stage)` records stage per peer UID (`peer+0x15c = stage`) and forwards the numeric stage to the host's main status callback (`EInitialize` status callback), which the WPF app routes to CameraTab/IdleTab:

| Status | Meaning observed in engine/UI |
|---|---|
| 0 | Disconnected / session reset. Set when type `0x02` arrives. |
| 1 | Connection failure (direct TCP connect fail, usbmuxd connect fail without valid target). |
| 2 | TCP connected, awaiting handshake/format negotiation. |
| 3 | Authenticated / streaming. Set by receipt of type `0x05` or video type `0x08`; makes camera tab visible; UI hides "disconnected". |
| 4 | Passcode challenge received (type `0x17`); IdleTab starts a 2 s timer then shows passcode panel. |
| < 0 | UI shows error code text (not generated by normal path). |

Additional effects on stage changes:

- Stage 3 increments `peer+0x164` if peer has a non-empty name or (category == 2 and peer+0x148), else increments `peer+0x160`.
- Stage 1 clears/ages compatible sockaddrs for category 2 peers.
- After updating stage, the engine calls `sub_1000ac80` (peer pruning/sorting) or triggers refresh messages; if stage changed, it calls engine slot 5 `sub_10006300` which posts a type-1 refresh message to all 4 engine instances' message queues.

---

## 8. Message catalog

### 8.1 Incoming messages (phone → PC, on TCP 4699 stream)

Handler is `sub_10009940(engine, conn, frame)`. Frame pointer points at the 4-byte header. `type = byte[3]`, `total_len = u32 & 0xffffff`.

| Type | Length | Layout (after 4-byte header) | Engine behavior |
|---|---|---|---|
| `0x01` | 0x118 | Device info block (identical offsets to §4: UID at +0, u16 category at +0x10, name[0x100] at +0x14 relative to payload = absolute +4/+0x14/+0x18) | Updates matching peer record(s) by UID with category/name; also updates peer matching current connection's UID (+8). Calls `sub_10006300` (refresh/notify all instances). No auth/stage change. |
| `0x02` | 4 (any≥4) | Header only (`0x02000004`) | Stage 0 reset: `sub_1000ad70(engine, conn, 0)` then `sub_10006360`: clears active conn (`engine+0xb49c=0`), zeroes renderer format/control cache, resets render frame buffers, posts refresh message. Treat as stream stop/disconnect/reset. |
| `0x03` | 4 | Header only (`0x03000004`) | Calls engine slot 8 (`sub_10004480`, a no-op stub), then `sub_1000a340(engine, conn)` (conditional 0x0c capabilities packet; see §8.2), then sends 4-byte reply `0x04000004`. Handshake/ping request. |
| `0x05` | 4+ | Header only in observed use (`0x05000004`); handler passes frame to slot 20 (no-op stub) | If `sub_1000b050(conn+8) != 3` (peer stage lookup by connection UID), calls `sub_1000ad70(engine, conn, 3)`. Effectively "authorized/ready" notification; establishes streaming status. |
| `0x07` | ≥8 (not enforced) | +0x00 (abs +4): unused/unknown dword (skipped); payload from absolute +8: raw Opus packet | Opus decode via `sub_10025ad0(engine[0x20], payload, len, &engine[0x24], 23040, 0)` (Opus decoder at engine+0x20, created with 48 kHz, 1 channel; `sub_10025ad0` decodes to a temporary float buffer then converts float→int16 into the `engine+0x24` int16 buffer). Returned frame count gives PCM bytes `frames * 2`; passes int16 PCM to audio output (`sub_10006ce0` → `DeviceIoControl` ioctl `0x222010`). No auth/stage check before processing. The handler does not guard `total_len < 8` before `SUB EAX, 0x8` and does not check the decoder return value before `ADD EAX, EAX` (`frames * 2`), so malformed/short frames are unchecked. |
| `0x08` | ≥8 | +0x00 (absolute +4): **float phone presentation timestamp in seconds** (Android: `CLOCK_MONOTONIC - stream_base`, set via EGL presentation time; carried through MediaCodec output); payload from absolute +8: encoded H.264/HEVC access unit | First, if peer stage != 3 (lookup `sub_1000b050(conn+8)`), calls `sub_1000ad70(engine, conn, 3)` (mark connected). Then calls engine slot 17 `sub_10006cb0(engine, data_ptr, data_len, timestamp_float)` which enqueues chunk into the video decoder ring buffer with the float timestamp. |
| `0x09` | 16 | Handler calls engine slot 19 (stub) | Inbound timing/status packet is ignored by current host build (outbound 0x09 is the meaningful direction). |
| `0x0a` | ≥12 + 12*count | +0x00 (abs +4): **flags dword** — bit0 = audio/mic available (set by Android when a capture object exists; current engine never reads bit0), bit16 (byte at abs +6, tested `& 1`) requests HEVC. +0x04 (abs+8): **count**. +0x08 (abs+12): array of `count` 12-byte entries `{u32 width, u32 height, float fps}`. | Format negotiation handler `sub_100067c0(engine, conn, frame)`; only bit16 of flags is tested for HEVC; see §9. |
| `0x0c` | 0x10c | (No incoming handler; outbound only) | — |
| `0x0d` | any | ignored | No-op. |
| `0x0e` | any | Header passed to engine slot 21 (no-op stub) | No-op. |
| `0x10` | 12 | abs+4: u32 `button`; abs+8: u32 `value_bits` (int or float raw bits depending on button) | Calls engine slot 11 → dispatcher slot 8 → managed `ButtonCb(idx, button, value)` (value passed as raw 32-bit int). |
| `0x11` | 12 | (No incoming handler; outbound only) | — |
| `0x12` | 16 | (No incoming handler; outbound only) | — |
| `0x13` | 20 | abs+4..+16: four u32 values | Calls engine slot 12 `sub_10006bc0` → dispatcher slot 3 → `IsoCb(idx, mini, maxi, value, manual)` (four raw dwords). |
| `0x14` | 20 | abs+4..+16: floats/dwords | Calls engine slot 13 `sub_10006bf0` → dispatcher slot 4 → `ExpTimeCb(idx, float mini, float maxi, float value, int manual)`. |
| `0x15` | 20 | abs+4..+16: floats | Calls engine slot 14 `sub_10006c30` → dispatcher slot 5 → `ExpBiasCb(idx, float mini, float maxi, float step, float value)`. |
| `0x16` | 20 | abs+4..+16: dwords | Calls engine slot 15 `sub_10006c50` → dispatcher slot 6 → `WBCb(idx, mini, maxi, value, manual)`. |
| `0x17` | 16 | abs+4: u32 reserved (0); abs+8: u64 challenge (low dword abs+8, high dword abs+12) | `sub_1000ad70(engine, conn, 4)` (passcode prompt). Calls engine slot 22 `sub_10013d90(engine, conn_uid)` → invokes registered Passcode callback `ulong PasscodeCb(idx, byte[16] uid, string name)`. If returned hash != 0, replies 16 bytes `{0x17000010, u32 0, u32 (hash_low ^ challenge_low), u32 (hash_high ^ challenge_high)}`. If hash == 0, sends nothing. Android sends this 16-byte frame first, only when a non-empty passcode is set, and still sends 0x01/0x0a/0x18 before auth completes; it validates the reply when 0x0b arrives (`reply == challenge ^ FNV1a64(passcode)`), otherwise answers Java "Access denied" and does not stream. |
| `0x18` | ≥0xc + count*0x100 | abs+4: u32 `count`; abs+8: u32 `currentIdx`; abs+12: `count` NUL-terminated camera names, each in fixed 0x100-byte slot | Handler `sub_10006a80(engine, frame)` joins names with `/`, calls dispatcher slot 9 → `CamListCb(idx, nameList, currentIdx)`. |
| `0x19` | 12 | abs+4: u32 flags; abs+8: float distance | Handler `sub_10006c80` → dispatcher slot 7 → FocusDistance callback (see §11.2; original engine checks wbCb slot but calls focusDistanceCb). |
| any other | — | — | Ignored. |

Notes:

- Type `0x05`, `0x08`, and `0x0a` all require an existing peer; type `0x08`/`0x05` check peer stage and mark stage 3 when not already.
- **Android v2.9.7 emits only `0x01`, `0x07`, `0x08`, `0x0a`, `0x10`, `0x13`, `0x14`, `0x15`, `0x16`, `0x17`, `0x18`, `0x19`** (see `ANDROID_PROTOCOL_SPEC.md` §4.1). It never sends `0x02`, `0x03`, `0x05`, `0x06`, `0x09`, `0x1a` or the other host-only types. Therefore with Android peers the practical stage transitions are: stage 2 on TCP connect, stage 4 when `0x17` arrives, stage 3 when the first `0x08` video frame arrives (or `0x05` if a legacy peer sends it). The `0x03 → 0x04` handshake path is legacy/for other peers; Android ignores incoming `0x04` except as a stream-clock reset.
- Frame dispatch occurs on the connection's reader thread (direct TCP: `sub_10010920` via `sub_1000f980` WSAPoll loop; usbmuxd: `sub_10012a10` loop with 5 s idle timeout — timeout calls engine slot 2 `sub_10009800`, which clears peer/subnet state and reports stage based on auth state; read errors also go through slot 2/1).

### 8.2 Outgoing messages (PC → phone)

Sent via the active connection object's vtable slot 1 send method (`conn->send(data, len)`), which is plain framed socket send (or usbmuxd send wrapper). No send queue/retry layer is visible beyond the thread-safe send.

| Type | Length | Layout | When sent |
|---|---|---|---|
| `0x04` | 4 | `{0x04000004}` | Reply to incoming `0x03` (always sent in `sub_10009940` type 3 handler). |
| `0x09` | 16 | `{0x09000010, float ts, float interval, float renderDuration}` | From video decoder worker `sub_10011990` before decoding each incoming `0x08` packet, via renderer slot 0 `sub_10006e30(renderer, ts)`. See §12. |
| `0x0b` | 24 | `{0x0b000018, u32 1, u32 codec, u32 width, u32 height, float fps}` — codec: `1 = H.264`, `2 = HEVC` | Sent by format negotiation handler after decoder creation; also sent by `ESetVideoFormat`/tick loop when selected format changes while connected. Codec field = `(decoder_codec_id != 0x1b) + 1` (AV_CODEC_ID_H264 = 0x1b/27 → 1; HEVC → 2). |
| `0x0c` | 0x10c | `{0x0c00010c, u32 12, u32 17, 0x100 zero bytes}` | Sent by `sub_1000a340` during incoming `0x03` and `0x0a` handling, but only if registry `HKCU\Software\Iriun\webcam` value `erd` can be read (see §13) — then value is deleted. On Android v2.9.7 this is **not** a capability negotiation: the phone checks length `0x10c` and `u32@+8 >= 15`, formats a diagnostic string `"perr-<u32@+4>@<u32@+8>:<chars@+0xc>"` (so `"perr-12@17:"`), and logs it via `LocalService.c(String)`; no protocol/state effect. The 12/17 constants are still useful as engine version/host constants. |
| `0x10` | 12 | `{0x1000000c, u32 button, u32 value_bits}` | From host UI button actions (`ButtonEvent(idx, button, int value)`), see §11.1. |
| `0x11` | 12 | `{0x1100000c, u32 12, u32 17}` | Sent immediately when incoming `0x0a` format negotiation is received, before 0x0c/0x0b. Android stores both dwords and passes them to its encoder-start callback `LocalService.a(codec,w,h,fps,12,17)`. |
| `0x12` | 16 | `{0x12000010, float x, float y, u32 af (zero-extended byte in low byte)}` — asm writes floats from args and zero-extends byte `af` into +12 dword | `EFocus(idx, float x, float y, uint8 af)` export; sent via active conn. Coordinates normalized 0..1 (UI uses x/width, y/height); Android requires `0 <= x <= 1` and `0 <= y <= 1` and reads `af = (dword@+12 == 1)` when frame length >= 13. Semantics on Android (confirmed): `af=0` (tap/short click) → tap-to-focus at (x,y), set AF mode AUTO (1), meter AF/AE regions, then lock AE/AWB; `af=1` (long press / "unlock") → set AF mode CONTINUOUS_VIDEO (3) and clear AE/AWB locks. |
| `0x19` | 12 | `{0x1900000c, u32 flags, float distance}` | `EFocusDistance(idx, flags, float distance)` export; sent via active conn. Android: if `(flags & 1)==0` it forces `distance=-1` (auto); else `distance >= 0` selects manual focus (`AF_MODE=0`, `LENS_FOCUS_DISTANCE=(1-distance)*minFocusDistance`), `distance < 0` selects continuous AF. |
| `0x1a` | 16 | `{0x1a000010, u32 totalCameras, u32 instanceIdx, u32 statusVal}` | Sent during incoming `0x0a` handling and by tick loop whenever `statusVal` (stored at `engine+0xb4dc`) changes: `totalCameras = engine+0xb440` (EInitialize camera/instance count), `instanceIdx = engine+0x18` (EOpen index 0..3), `statusVal = (sub_10017550(renderCtx) & 0xff) + 1` (1 or 2; `sub_10017550` returns 1 when the render context has an object at `+0x2f7626c` with `*(u32*)(obj+0x2f8df84) >= 2 && *(u8*)(obj+8) == 2`). **Android interprets this as a multi-instance status-indicator update, not a camera selector:** it ignores the frame when `totalCameras < 2`; otherwise `instanceIdx` selects status icon 0..3 and `statusVal` selects the icon color (1 = gray, 2 = red; 0 would hide). |
| — | — | Also outgoing control/audio? Audio is output locally to driver; no phone control packets besides above. | — |

---

## 9. Handshake, auth, and format negotiation

### 9.1 Connection and handshake sequence (confirmed against Android v2.9.7)

```
(PC connects TCP to phone:4699 / usbmuxd 4699 / adb-local)
  -> engine stage 2 (TCP connected)

Phone on accept (sub_2c580):
  - stops UDP discovery broadcaster
  - if passcode configured: auth_pending=1, sends 0x17 {0, u64 random challenge}
  - sends 0x01 device block {0x01000118, UID[16], category=2, const=2, name[0x100]}
  - sends 0x0a format list {flags bit0=audio available, bit16=HEVC advertised, count, {w,h,fps}...}
  - sends 0x18 camera list {count, currentIdx, names[count][0x100]}

PC on incoming 0x17 (first frame when passcode set): engine stage 4 (passcode prompt); PasscodeCb returns
  stored hash; if hash != 0 replies 0x17 {0, u64 (challenge ^ hash)}; if 0 sends nothing (connection later
  rejected on 0x0b; UI prompt/ESetPasscode triggers re-auth).
PC on incoming 0x01: updates peer name/category (no stage change).
PC on incoming 0x0a: parses formats, chooses format/codec, creates decoder, sets active connection:
  - sends 0x11 {12, 17}                     (host constants; phone stores and forwards to Java a())
  - sends 0x0c {12, 17, zero[0x100]}        (only if registry 'erd' readable; Android only logs it)
  - sends 0x0b {audio_enable=1, codec(1=H264/2=HEVC), width, height, fps}
  - sends 0x1a {totalCameras, instanceIdx, statusVal}

Phone on incoming 0x17: auth_pending = (reply != challenge ^ stored_hash).
Phone on incoming 0x0b:
  - clears pacing/stats, resets stream clock (stream_base = CLOCK_MONOTONIC)
  - if auth_pending != 0: calls Java LocalService.f() ("Access denied"), does NOT start streaming
  - else: starts/reconfigures camera+MediaCodec encoder (codec/width/height/fps passed to Java a()),
    enables Opus audio capture if +4 != 0, applies stored gain
Phone then sends:
  - 0x08 video frames {float pts_seconds, H264/HEVC access unit} -> PC marks stage 3 on first 0x08
  - 0x07 Opus audio packets {u32 0, opus packet} while audio enabled/mic present
  - 0x10 button state events (initial states + changes), 0x13/0x14/0x15/0x16/0x19 camera control/telemetry,
    0x18 camera list updates
PC replies to each 0x08 with 0x09 {echo_ts, pc_interval, pc_render_duration}; phone uses echo_ts as ack/pacing.
On disconnect / 10 s idle timeout: phone resets session state (host ints, audio off, Java b()), restarts UDP
discovery; PC read loop sees socket close/error and resets its connection state.
```

Legacy/other-peer note: the PC's `0x03 → 0x04` reply path and the phone's `0x05` "authorized" frame are not used by Android v2.9.7. Android never sends `0x02`, `0x03`, `0x04`, `0x05`, `0x06`, `0x09`; incoming `0x04` only resets its `stream_base` clock, and incoming `0x01`/`0x06`/`0x07`/`0x08` are ignored. The PC engine stays tolerant of these legacy messages because it handles every type independently.

### 9.2 Passcode hashing (`ESetPasscode`)

- Hash algorithm: **FNV-1a 64-bit** over the passcode string bytes (UTF-8/C string content):
  - offset basis: `0xCBF29CE484222325`
  - prime: `0x100000001B3`
  - for each byte: `hash ^= byte; hash *= prime` (using 64-bit multiply; decompiled as `sub_1005a920(lo ^ byte, hi ...)`).
- `ESetPasscode(uid, passcode)` hashes the passcode, searches peers by the 16-byte UID, clears `peer+0x15c` (connection stage) to force re-auth, and triggers engine status/refresh path (`sub_10006300` via peer slot? observed call to vfunc +0x14 on engine ret). Returns the 64-bit hash (0 if engine not initialized).
- Host registry persistence (UI): `HKCU\Software\Iriun\webcam`
  - `pu0..pu49` = REG_BINARY 16-byte UID
  - `ph0..ph49` = string decimal representation of the 64-bit hash
  - `pIdx` = next rotation index 0..49
  `PasscodeCb` returns `ulong.Parse(ph<N>)` for the matching UID, or 0 if unknown. The callback also sets UI prompt text `"<name> requires passcode."` and saves `passcodeUid`.
- Peer display name for the prompt comes from `sub_1000b100(uid)`: defaults to `"Phone"` if no peer name found, else the peer's current name from the global peer table.

---

## 10. Media pipelines

### 10.1 Video pipeline (host decode path)

1. Incoming `0x08` frame dispatch:
   - `data = frame + 8`, `size = total_len - 8`, `ts = *(float*)(frame + 4)`.
   - `sub_10006cb0(engine, data, size, ts)` → `sub_10011550(decoderObj, data, size)` with `XMM3 = ts`.
2. `sub_10011550`:
   - Appends bytes into a 0x6ad000-byte (7,000,064-byte) ring/accumulation buffer (fields: capacity at +0x0c? layout is internal; wraps).
   - Pushes an 8-byte metadata entry `{u32 chunkSize, float ts}` onto decoder queue at decoder+0xa0 (vector); signals decoder event.
   - If incoming chunk is bigger than remaining space, logs error string `"sd.L"` (format string `sd.L` with sizes) and drops.
3. Decoder worker thread `sub_10011990` (started by `sub_10011250` on decoder creation):
   - Pops `{size, ts}` entries; copies `min(available, size)` bytes from the accumulator into `AVPacket->data` (`av_new_packet` buffer max `0x6ad000` = 7,000,064 bytes, not 7,000,000), sets packet size; sets packet pts field to raw 32-bit ts bits.
   - Before `avcodec_send_packet`, calls `renderer->vtable[0](renderer, ts_float)` (`sub_10006e30`) — sends 0x09 timing packet (see §12).
   - Calls `avcodec_send_packet`, then `avcodec_receive_frame` loop.
   - Decoder setup:
     - H.264 (`flag=0`): `avcodec_find_decoder(0x1b)` (AV_CODEC_ID_H264), opens software decoder (no extradata; parameter sets expected in-band).
     - HEVC (`flag=1`): `avcodec_find_decoder(0xad)` (AV_CODEC_ID_HEVC), scans `avcodec_get_hw_config` for a config with `AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX` (bit 0 of method) and `device_type == 4` (DXVA2); sets `hw_device_ctx = av_hwdevice_ctx_create(..., AV_HWDEVICE_TYPE_DXVA2=4, ...)`, `get_format` callback, `AV_CODEC_FLAG_HW_ACCELERATED?` flag (field offset). If this fails, decoder creation fails and caller retries with flag 0 (H.264).
   - For decoded frames: hardware frames are transferred to system memory (`av_hwframe_transfer_data`); the resulting AVFrame* is matched against the two slots in engine+0xb454 ring object; matched slot gets state=2, ts, and `AVFrame*` stored. Then `renderer->vtable[1](renderer, failed?, ts_float)` (`sub_10006f00`) is called.
   - If no frame produced/error, renderer slot 1 is still called with `a1 = true`; `sub_10006f00` with true calls `sub_10016840(renderObj)` to flush/clear D3D render buffers and returns.
   - Decoder queue thread/event lifecycle: worker waits on event at decoder+0x38 with lock; exits when run byte at decoder+0x60 clears.
4. Renderer/timing subobject (engine+0xb438):
   - Fields:
     - +0x1c..+0x33: two 12-byte frame slots `{u32 state, float ts, AVFrame* frame}` (same as engine+0xb454 ring object); renderer picks a ready slot based on states:
       - if slot0 state != 2 and slot1 state == 2 → choose slot1 (EAX=1)
       - if both slot0 and slot1 are 2 → asm `MOVSS XMM0,[ESI+0x2c]` (slot1.ts); `XOR EAX,EAX`; `COMISS XMM0,[ESI+0x20]` (slot0.ts); `SETBE AL` → EAX=1 (slot1) iff `slot1.ts <= slot0.ts` or unordered/NaN, i.e. the **older/smaller** timestamp (FIFO order), not the newer one. If `slot1.ts > slot0.ts`, EAX=0 selects slot0 (also the older one).
       - if slot0 state == 2 only → choose slot0.
     - +0x34: lock wrapper; +0x60 lock status word.
     - +0x10: dispatcher pointer (engine+0xb448).
     - +0x14: pointer to D3D9/virtual-camera render context (engine+0xb44c), huge struct with frame buffers, mutex/event, audio/driver handles, etc. `sub_10006f00` converts/renders into this object; `sub_10016840(renderCtx)` clears frames or fills blank frame (blank flag at renderCtx+0x2f76251, set by `ESetBlank`).
     - +0x80/+0x84: swscale contexts for primary frame and preview/blank path (asm uses `[renderer+0x80]` and `[renderer+0x84]`; engine init/destroy zero and `sws_freeContext` `engine+0xb4b8`/`+0xb4bc`, which are `engine+0xb438+0x80`/`+0x84`). +0xa0 portrait flag (`engine+0xb4d8`, set by `ESetActiveIdx`).
     - +0x64: active session connection pointer.
     - +0x130: double last-timing timestamp (QPC/QPF seconds).
     - +0x138: double last decode/queue latency interval (seconds).
     - +0x140: float last render duration (seconds).
   - `sub_10006f00(renderer, flushFlag)`:
     - If flushFlag: call `sub_10016840(renderCtx)` and return.
     - Locks renderer; pops chosen frame slot (sets state=1); records performance-counter seconds and computes `+0x138 = now - +0x130` (time since the 0x09 send that preceded decoding this frame, i.e. decode/transfer wait time for this frame).
     - Snapshots frame properties (width, height, pixel format, linesize, pointers) and current format at engine+0xb4cc..b4d4; runs `sws_getCachedContext`/`sws_scale` to convert decoded AVFrame to the selected virtual-camera output size (also optional portrait/blank scaling).
     - Ports bitmap/orientation based on pixel format id into `renderObj` buffers; records frame metadata (`timestamp bits`, `frameAvailable=1`) and signals render event.
     - Calls dispatcher slot 2 (`sub_10013bf0(idx, width, height)`): caches width/height at dispatcher+0x30/+0x34 and invokes host `StatusCb(idx, w, h)` only when dimensions changed (CameraTab resizes preview).
     - On unlock updates renderer frame-slot state and computes `+0x140 = (float)(end_time - start_time)` = render/processing duration.
   - Host virtual camera output: `renderObj` is the Direct3D9/DirectShow-style frame source exposed to the virtual camera; UI `CameraTab` uses export hooks `_SetAdapter`, `_SetSize`, `_Render`, `_SetAlpha`, `_GetBackBufferNoRef`, `_Destroy`, `_SetNumDesiredSamples` around global engine instance state.

### 10.2 Audio pipeline

- Engine instance allocates Opus decoder at construction: `sub_100269c0(48000, 1, &error)` stored at engine+0x20 (48 kHz mono).
- Incoming `0x07` frame:
  - Frame layout: header (4), one skipped dword (frame+4), raw Opus packet from frame+8 of length `total_len - 8` (handler does not validate `total_len >= 8` before subtracting 8).
  - Handler calls `sub_10025ad0(engine+0x20, frame+8, total_len-8, engine+0x24, 0x5a00, 0)`:
    - `engine+0x20` is the Opus decoder handle; `engine+0x24` is a 0xb400-byte **int16** PCM output buffer (0x5a00 int16 samples = 23,040 samples); `0x5a00` is the max output sample count.
    - Inside `sub_10025ad0`, `sub_10026610` decodes Opus into a stack-allocated float buffer (`channels * samples * 4` bytes) and returns frame count; `sub_1002ae00` then converts float→int16 via `FISTP` (storing `word ptr [ESI+ECX*2]`) into the `engine+0x24` int16 buffer.
  - Handler computes `pcmBytes = returnedFrames * 2` via unchecked `ADD EAX, EAX` (no `< 0`/`<= 0` guard on the decoder return) and calls slot 18 `sub_10006ce0(engine, engine+0x24, pcmBytes)`.
- `sub_10006ce0`:
  - Uses renderObj (`engine+0xb44c`) audio device handle at +0x2f760b8; if valid:
    - Maintains ring of 100 latency/backlog samples at +0x2f760bc.. and index at +0x2f7624c.
    - Computes min/max of recent backlog, may drop every Nth sample to maintain latency (adaptive drop; skipping samples when backlog large relative to 800).
    - Copies up to 1920 int16 samples, calls `DeviceIoControl(audioHandle, 0x222010, pcmPtr, sampleCount*2, &out, 8, &bytesReturned, 0)` to feed the virtual audio driver.
    - Stores returned backlog (`out.high - samples*2`) into ring.
- `EAudioDisabled(idx)` returns render/state field (`engine+0xb44c` state) which indicates audio unavailable (e.g., driver issue), used by UI to show mic disabled tooltip.
- Engine does not send audio back to the phone; phone only streams Opus to PC.

---

## 11. Controls and callbacks

### 11.1 Host → Phone `ButtonEvent` (export `ButtonEvent(int idx, int button, int value)`)

- Valid `idx` 0..3 with initialized engine object.
- Accepted buttons and transformations:
  - `2` (flash), `3` (flip camera), `5` (camera menu), `10` (mic): `value` forced to `0.0f`/0.
  - `4` (zoom), `6` (ISO), `9` (white balance), `14` (camera selection): `value` passed as raw 32-bit.
  - `7` (exposure time): if signed int value `< 0` → float `-1.0f` (bits `0xbf800000`); else `(float)value / 10000.0f`.
  - `8` (exposure bias): `(float)value / 10000.0f`.
  - `11` (shutdown/close app request): `value` = `2` (raw dword).
  - All other button numbers are ignored.
- Sends 12-byte `0x10` frame `{0x1000000c, button, value_bits}` via active conn. `value_bits` for 7/8 is IEEE-754 float bits of the converted float; for 2/3/4/5/6/9/10/11/14 it is the raw integer dword (for 11 = 2). Host UI P/Invoke passes `int`, so for 7/8 UI computes `(int)(value * 10000f)` and engine converts back to float.
- Android v2.9.7 handling of these buttons (`LocalService.d`, confirmed from decompiled Java):
  - `1`: toggle AE/AWB lock and AF trigger (supported by phone; current PC UI/ButtonEvent does not send it)
  - `2`: toggle flash torch; `3`: toggle horizontal mirror; `4`: zoom 0..100
  - `5`: switch to next camera (if >= 2 cameras); `6`: ISO manual/auto (raw; `<0` = auto)
  - `7`: exposure time — phone multiplies float seconds by `1e9` to int nanoseconds (`<0` = auto)
  - `8`: exposure bias — phone multiplies float by `1000.0f` to int milli-units then divides by AE compensation step (`(int)((i/1000f)/step)`)
  - `9`: white balance Kelvin (raw; `<0` = auto AWB)
  - `10`: toggle mic (enabled/disabled); `11`: broadcast `com.iriun.webcam.close` (value ignored); `14`: select camera index
  - other button numbers ignored by phone

### 11.2 Phone → Host callbacks

Engine dispatch object (`engine+0xb580`, vtable 0x1006d5d0) holds the host callback pointers as dispatcher fields +0x04..+0x2c:

| Dispatcher field | Engine field | Host callback | Signature / meaning |
|---|---|---|---|
| +0x04 | engine+0xb584 | `ButtonCb` | `(int idx, int button, int value)` |
| +0x08 | engine+0xb588 | `StatusCb` | `(int idx, int w, int h)` called from renderer slot2 only when output size changes |
| +0x0c | engine+0xb58c | `PeerListCb` | `(int idx, int nameIdx, string tag, string name, int selected)` |
| +0x10 | engine+0xb590 | `IsoCb` | `(int idx, int mini, int maxi, int value, int manual)` |
| +0x14 | engine+0xb594 | `ExpTimeCb` | `(int idx, float mini, float maxi, float value, int manual)` |
| +0x18 | engine+0xb598 | `ExpBiasCb` | `(int idx, float mini, float maxi, float step, float value)` |
| +0x1c | engine+0xb59c | `WBCb` | `(int idx, int mini, int maxi, int value, int manual)` |
| +0x20 | engine+0xb5a0 | `FocusDistanceCb` | `(int idx, int flags, float distance)` (dispatcher slot 7 checks wbCb != 0 then calls focusDistanceCb; original bug worth replicating only if bug-compatibility desired) |
| +0x24 | engine+0xb5a4 | `PasscodeCb` | `ulong (int idx, byte[16] uid, string name)`; set by `SetIdleCallback`, not `SetCallback` |
| +0x28 | engine+0xb5a8 | `CamListCb` | `(int idx, string nameList, int currentIdx)` |
| +0x2c | engine+0xb5ac | `FormatListCb` | `(int idx, string formatList)` |

Corresponding dispatcher vtable slots: 0 PeerList iterator, 1 FormatList builder, 2 Status w/h cache, 3 Iso, 4 ExpTime, 5 ExpBias, 6 WB, 7 FocusDistance, 8 Button, 9 CamList, 10 Passcode thunk (`0x10013e9f` subtracts 0xb580 then jumps `sub_10013d90`). `SetCallback(idx, button, status, peerList, iso, expTime, expBias, wb, focusDist, camList, formatList)` writes the ten fields skipping +0xb5a4; `SetIdleCallback(idx, passcodeCb)` writes +0xb5a4.

- All `idx` passed to callbacks = `engine+0x18` (instance index assigned by `EOpen`).
- `PeerListCb` is driven from `sub_10005da0` which builds UI-ready list entries (0x34 bytes each) for peers matching criteria; tags/names are std::string objects; `nameIdx` counts entries; `selected` field indicates connected/selected state.
- `FormatListCb` default strings:
  - Base: `"Automatic/640 x 360/640 x 480/960 x 540/1280 x 720/1280 x 960/1920 x 1080/2560 x 1440/3840 x 2160"`
  - If negotiated format vector contains any portrait entry (width < height), appends `"/Portrait formats:/720 x 1280/1080 x 1920"`.
- `CamListCb` nameList built by joining the 0x100-byte camera names from incoming `0x18` with `/`.
- `ButtonCb` button IDs observed in managed handler:
  - 1 AE/AWB lock state (phone emits 0/1 after lock toggle; current PC UI does not handle it)
  - 2 flash (state 0=off,1=on,2=hide/unavailable,3=off icon,4=on icon)
  - 3 flip (0/1 visible, 3 hidden; Android sends it as initial `0` in its initial state burst)
  - 4 zoom slider value
  - 5 camera menu (0 hide, 1 show after ResetUI; Android sends 1 when camera switching available/<API30, else 0)
  - 10 mic (0 off,1 on)
  - 11 close-app panel (Android sends 1 in its initial state burst)
  - 12 focus enable (`state==1` if continuous-video AF supported)
  - 13 battery percentage (show if 0..100)
  - 14 camera selection (managed ignores; Android v2.9.7 does not emit button 14 — camera index changes arrive via `0x18` `currentIdx` and the phone-originated list update)
- Host UI `ESetVideoFormat(idx, formatIdx)`:
  - Stores selected preset index (`engine+0xb4cc`? actually engine+0xb4b4 / 0x2d2d) 0 = Automatic, 1..10 presets; `sub_10005030` selects actual negotiated format matching that preset or automatic best-match, updates `engine+0xb4cc..b4d4`, and if connected sends updated `0x0b`.
  - Preset table `0x1006cd18`: 10 entries indexed 0..9 with 8-byte stride (`{u32 width, u32 height}`); `ESetVideoFormat` validates with `CMP EAX, 0x9; JA` (1-based preset 1..10 → 0-based array index) and reads `table[index*8]`. Entries 1..8 correspond to the FormatList landscape order:
    1. 640x360
    2. 640x480
    3. 960x540
    4. 1280x720
    5. 1280x960
    6. 1920x1080
    7. 2560x1440
    8. 3840x2160
    Entries 9–10 (indices 8–9) are expected to be the portrait presets `720x1280` and `1080x1920` matching the FormatList additions, but the raw `.rdata` bytes at `0x1006cd18` were not verified because the extracted material contains only text dumps of `engine.dll` (`engine.kuna/`), not the PE binary itself.
- Format auto-selection (`sub_10006430`):
  - Determines preferred aspect ratio from render/capture source (or portrait flag: uses 1280x720? Actually `0x500 x 0x2d0` = 1280x720 when portrait flag set; else 640x360 default; if source active and `sub_10017550` returns nonzero, uses source width/height).
  - If selected preset valid, starts from preset dims.
  - Scans negotiated format vector for first entry with `w >= prefW && h >= prefH` and aspect ratio within tolerance (starting tolerance `dat_1006edc8`, stepping `dat_1006edd0` up to max `0.5`? constants: dat_1006edc8/edd0/ede0; dat_1006ede0=0.5 max? Actually sub_10006430 uses `v19 = dat_1006edc8`, `v19 += dat_1006edd0; while (v19 < dat_1006ede0)` where dat_1006ede0=0.5 — tolerance loop.
  - If none matches tolerance, picks largest fitting area among formats with aspect within tolerance; fallback picks closest width to preferred; default 640x480@30 if vector empty.
  - Selected actual format is stored at `engine+0xb4cc` (w), +0xb4d0 (h), +0xb4d4 (float fps).

---

## 12. Timing feedback (`0x09`) mechanics

`sub_10006e30(renderer, float ts)` (renderer vtable slot 0) is called by the video decoder worker **before** `avcodec_send_packet` for every incoming `0x08` chunk:

```c
struct {
    u32 header;       // 0x09000010 (type 9, len 16)
    float frame_ts;   // arg from incoming 0x08 frame+4 (passed through queue)
    float interval;   // (float)renderer->last_decode_interval (double at +0x138)
    float render_time;// renderer->last_render_duration (float at +0x140)
} pkt;
conn->send(&pkt, 16); // active connection object's vtable slot 1
// then renderer->last_send_time (double at +0x130) = QPC_now / QPF
```

Timeline explanation:

- On frame N, worker calls slot 0 with `ts_N`:
  - Sends 0x09 containing `ts_N` plus `interval` and `render_time` values computed during the **previous** rendered frame (N−1).
  - Sets `+0x130` to current time (after the packet was built/sent).
- Then decode proceeds; if a frame is produced, renderer slot 1 (`sub_10006f00`) runs:
  - At render start: `+0x138 = (double)(render_start_time - +0x130)` = time from the send of timing packet for frame N to render start of frame N (covers decode + transfer wait).
  - At render end: `+0x140 = (float)(render_end_time - render_start_time)` = local scaling/render/copy duration.
- Thus 0x09 carries: current incoming frame's float timestamp echoed back, plus previous frame's decode wait interval and render duration.

`sub_10006e30` writes only the +0x130 double after sending; +0x138 and +0x140 are updated later by `sub_10006f00`.

**Android v2.9.7 receiver semantics (confirmed in `sub_2cb48` case `9`):**

- Phone sets `stream_base` (double at main+0x138) to `CLOCK_MONOTONIC` when it receives `0x04` or `0x0b`; it sets each `0x08` frame's `+4` float to `CLOCK_MONOTONIC_now - stream_base` at EGL presentation time, carried through MediaCodec `presentationTimeUs / 1e6`.
- On incoming `0x09` (`total_len >= 16` uses optional fields):
  - stores `float(frame+4)` (echoed phone timestamp) as `last_ack_ts` at main+0x4074;
  - computes `(CLOCK_MONOTONIC_now - stream_base) - (double)echo_ts` and writes it into a 100-entry circular double array at main+0x4c8ed8 (network/ack delay);
  - if `total_len >= 16`, stores `float(frame+8)` into float array main+0x4c91f8 (PC decode/transfer interval) and `float(frame+12)` into float array main+0x4c9388 (PC render duration);
  - advances ring index 0..99 and notifies the ack condition variable at main+0x4014.
- `nativeWaitForVideoAck` (`sub_2d5c8`) uses `last_ack_ts` vs `prev_ts` (main+0x406c) as the pacing signal: when `last_ack_ts >= 0 && last_ack_ts < prev_ts` it waits up to 100 ms on the condition variable and returns true while PC is still behind, allowing the render thread to re-render the current camera texture without waiting for a new camera frame; otherwise it returns false and the thread waits for the next camera frame. Disconnect also notifies the condition variable.
- `nativeNetDelay`/`nativeDecDelay`/`nativePpDelay` average those three arrays (`+0x4c8ed8` doubles, `+0x4c91f8` floats, `+0x4c9388` floats). Android never sends `0x09` to the PC.

---

## 13. Registry and configuration

`HKCU\Software\Iriun\webcam`:

- `pu<N>` (REG_BINARY 16 bytes), `ph<N>` (string decimal u64 hash), `pIdx` (DWORD 0..49): passcode cache written by IdleTab UI.
- `blankVideo` (string/bool): blank virtual camera toggle, loaded/saved by IdleTab; calls `ESetBlank(bool)` which sets `+0x2f76251` byte in each initialized engine's render context.
- `Iriun webcam` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`: autostart command line.
- `erd`: value read/deleted by native `sub_1000a340` during `0x03`/`0x0a` handling. Details:
  - Opens `Software\Iriun\webcam` with `RegOpenKeyExW(HKEY_CURRENT_USER, ..., KEY_READ|..., &h)`.
  - `RegGetValueA(h, "", "erd", flags=1, type=NULL, buf[0xff], &len)` then `RegDeleteValueW(h, L"erd")`, closes key.
  - If return code == 0 (success) or `0x65e` (1630), sends `0x0c` packet `{0x0c00010c, 12, 17, zero padding to 0x10c}`. Otherwise sends nothing.
  - Android v2.9.7 confirms the receiver side: `0x0c` is only parsed as a diagnostic log line (`"perr-12@17:..."`) and has no capability/state effect. The registry gate is therefore a host quirk/legacy one-time trigger; a clean-room host can send 0x0c on 0x0a handling (or omit it) without affecting Android streaming.

---

## 14. ADB and usbmuxd subsystems (host-side transports)

### 14.1 ADB

- Instance 0 creates ADB watcher object at engine+0xb434 (vtable 0x1006ccb8, size 0x138) and runs thread `sub_10002f50`.
- Uses external `adb.exe` via `CreateProcessA` (function `sub_10003f10` builds `"adb.exe " + args`):
  - Runs `"devices"` to enumerate devices; parses `adb devices` output (handles `adb: not found`, `No such file or directory`).
  - For each device, adds a tracking entry (stride 0x138) with device serial/UID block.
  - Assigns two local TCP forward ports per device, starting at `4600` (`0x11f8`):
    - skips ports already used by existing entries' +0x18/+0x1a fields;
    - executes `adb -s <serial> forward tcp:<local1> tcp:4697` and `... tcp:<local2> tcp:4699` (strings `" forward tcp:"`, `" tcp:4697"`, `" tcp:4699"`).
    - Fields: entry+0x18 = local1 (for device info), entry+0x1a = local2 (for session).
  - Registers device notification window (`RegisterDeviceNotificationW`) to refresh on USB changes; on shutdown runs `adb kill-server`.
- Device info fetch loop:
  - Connects via `sub_1000f290`/`sub_1000f400` to `127.0.0.1 : htons(local1)`; waits up to 20×100 ms for data; reads 0x118-byte device block into ADB object+0x14.
  - If device present and fetched block: calls callback (`engine+0xc` slot 0 `sub_1000a6e0`) with UID, category, and local2 port; engine adds peer with ADB sockaddr 127.0.0.1:local2.
  - Removal calls engine+0xc slot1 `sub_1000a8d0` to clear peer status.
- Session connection to an ADB peer uses direct TCP to 127.0.0.1 at the forwarded local2 port (peer+0x14c ADB sockaddr), with `engine+0xb424=1` (USB flag) so UI labels it `[USB]`.

### 14.2 usbmuxd

- Bundled libusbmuxd exports are linked into engine.dll (`usbmuxd_connect`, `usbmuxd_recv_timeout`, `usbmuxd_events_subscribe`, etc.).
- Instance 0 creates usbmuxd context `{pointer to engine+8 secondary subobject, run flag}` and thread `sub_100124e0`:
  - Calls `usbmuxd_events_subscribe(&sub, sub_10012200, ctx)`.
  - `sub_10012200` callbacks:
    - event 1 (add): dedupe by `device_id`; copies 64 dwords from event+4 (the `usbmuxd_device_info` 0x100-byte struct) into record+0; initializes record+0x100 double last_attempt=0, +0x108 u16=0x125b, zeroes 0x118-byte device block at +0x10c. Record size 0x228.
    - event 2 (remove): compacts vector; appends removed device_id to removal queue.
  - `usbmuxd_device_info` fields parsed from libusbmuxd plist (`sub_10017860`):
    - +0x00 DeviceID (int)
    - +0x04 ProductID (int)
    - +0x08 SerialNumber/UDID string (41/42 chars, dashes inserted if 24 hex; fallback to 40-hex "ffffffff..." detection and `%08x` DeviceID suffix)
    - +0x34 ConnectionType int: 1 = USB, 2 = Network (plist `"ConnectionType"` `"USB"`/`"Network"`)
    - +0x38 NetworkAddress string (for Network type)
    - +0x100 bytes total.
  - Main usbmuxd loop (every 100 ms):
    - For each record where `*(u16*)(record+0x120) == 0` (device block+0x14 == 0, i.e., no device block yet) and elapsed since `record+0x100` >= 2.0 s:
      - `usbmuxd_connect(device_id, 4697)`; if fail retry `usbmuxd_connect(device_id, 4699)`.
      - On success: zero 0x118 buffer; `usbmuxd_recv_timeout(sock, buf, 0x118, &got, 200ms)`; if ok and got >= 0x118 copy into record+0x10c; close socket.
      - Check block UID (block+4): engine compares the first 12 UID bytes against zero (3 dwords); if nonzero:
        - call engine+8 slot 0 `sub_1000a980` with:
          - this = &engine+8 secondary subobject
          - uid = block+4
          - category = `*(u16*)(block+0x14)` (asm reads [EBP-0x124] = block+0x14)
          - device_id = record+0x00
          - is_usb = `(record+0x34 == 1)` (ConnectionType == USB)
          - name = empty std::string
        - Updates record+0x100 last attempt time after attempt regardless.
    - Process removal queue: call engine+8 slot 1 `sub_1000abd0(engine+8, device_id)` (clears source IDs in peers) and zero record+0x120 for matching device_id.
    - Sleep 100 ms.
  - Session connection for usbmuxd peers (selected by `sub_10009e20`):
    - Creates 0xb8 wrapper (vtable 0x1006d4b0), `usbmuxd_connect(device_id, 4699)`, thread `sub_10012a10`:
      - allocates 5,000,000-byte frame reassembly buffer
      - loop while wrapper+0xa8:
        - if elapsed > 5.0 s idle: call engine slot 2 `sub_10009800(engine, wrapper)` and exit
        - `usbmuxd_recv_timeout(sock, buf+have, ..., 100ms)`; on -108 timeout call engine slot 2 and exit
        - once full frame (low24 length) assembled: on first frame call engine slot 0 `sub_10002f00(engine, wrapper)` (stub); dispatch via engine slot 3 `sub_10009940(engine, wrapper, frame)`; reset buffer
      - on exit close socket, clear run, enqueue device_id for removal handling.
    - `usbmuxd_connect(device_id, 4697)` used for device block; `4699` for session.

---

## 15. Engine data structures (reference for host reimplementation)

### 15.1 Peer record (0x168 bytes)

- +0x00 u32 category (u16 value)
- +0x04 byte[16] UID
- +0x14 char[0x100] name
- +0x114 sockaddr_in (IPv4)
- +0x124 sockaddr_in6 (IPv6)
- +0x140 u32 usbmuxd source id (Network type)
- +0x144 u32 usbmuxd source id (USB type)
- +0x148 u8 subnet/USB flag
- +0x14c sockaddr_in ADB (127.0.0.1:local_port)
- +0x15c u32 stage (0..4)
- +0x160 u32 counter
- +0x164 u32 source/priority counter (ADB 1, discovery/usbmuxd 5)

### 15.2 Connection object common interface

Both TCP connection object (0xf0 bytes, vtable 0x1006d468) and usbmuxd wrapper (0xb8 bytes, vtable 0x1006d4b0) expose:

- +0x00 vptr
- +0x08 byte[16] UID (set on connection creation from peer UID)
- +0x18 (usbmuxd) u8 is_usb connection type flag
- +0xa0 engine pointer
- +0x20 sockaddr (TCP conn); wrapper has UID/source fields as described
- vtable slot 0: destructor (thunks `0x1000f360`/`0x10012920`, delete flag)
- vtable slot 1: send(data, len) (`0x1000f670` TCP; `0x100129d0` usbmuxd)
- vtable slot 2/3: worker/close handlers (`0x1000f920`/`0x1000f1f0` TCP; usbmuxd wrapper slot 2 = `0x10008e70` shared helper)
- vtable slot 4+: purecall for TCP; wrapper has only 3 real slots.

### 15.3 Engine object offsets (0xb5b8 bytes)

| Offset | Meaning |
|---|---|
| +0x00 | primary vptr (0x1006d55c) |
| +0x04 | engine+4 secondary subobject vptr slice (0x1006d60c; discovery add-peer / destructor) |
| +0x08 | engine+8 subobject vptr slice (0x1006d5c4; usbmuxd add/remove) |
| +0x0c | engine+0xc subobject vptr slice (0x1006d550; ADB add/remove) |
| +0x10 | constant 12 (advertised in 0x11/0x0c) |
| +0x14 | constant 17 (advertised in 0x11/0x0c) |
| +0x18 | engine instance index 0..3 |
| +0x20 | Opus decoder handle (48 kHz mono) |
| +0xb424 | u8 USB-link flag for UI `[USB]`/`[WiFi]` |
| +0xb428 | discovery object pointer (instance 0) |
| +0xb42c | usbmuxd thread context (instance 0) |
| +0xb430 | current usbmuxd connection wrapper pointer |
| +0xb434 | ADB subsystem object pointer (instance 0) |
| +0xb438 | renderer/timing subobject (vptr 0x1006d5b8, fields described §10.1) |
| +0xb43c | helper subobject (vptr 0x1006d600; ButtonEvent sender thunks at slots 1/2) |
| +0xb440 | total camera slots count passed to EInitialize (`engine[0x2d10]`) |
| +0xb444 | instance index 0..3 (same as +0x18; checked for instance-0-only subsystems) |
| +0xb448 | dispatcher object pointer (engine+0xb580) |
| +0xb44c | render/D3D/virtual-camera context pointer |
| +0xb450 | active video decoder pointer |
| +0xb454 | two-slot frame ring buffer shared with renderer (`{state, ts, AVFrame*} * 2`, lock at +0xb46c etc.) |
| +0xb49c | active session connection pointer (used for outbound packets) |
| +0xb4c0 | negotiated format vector (`{u32 w, u32 h, float fps}` array; begin/end/cap) |
| +0xb4cc | selected actual format width |
| +0xb4d0 | selected actual format height |
| +0xb4d4 | selected actual format fps (float) |
| +0xb4d8 | portrait flag (set by ESetActiveIdx) |
| +0xb4dc | 0x1a status value (1 or 2; `(sub_10017550(renderCtx) & 0xff) + 1`, cached change-detector for the 0x1a packet; also sent as 0x1a's third dword during 0x0a handling) |
| +0xb544 | engine message queue (mutex-protected ring) |
| +0xb580 | dispatcher vptr (0x1006d5d0); callbacks +0xb584..+0xb5ac, passcode +0xb5a4 |
| +0xb5b0 | ? (last fields) |

### 15.4 Dispatcher vtable 0x1006d5d0 slots (engine+0xb580)

The dispatcher vtable contains 12 entries (slots 0..11, 48 bytes; it ends at `0x1006d600`, where the next object's vtable begins):

0 `0x10013a40` PeerListCb iterator, 1 `0x10013ad0` FormatListCb builder, 2 `0x10013bf0` StatusCb w/h cache, 3 `0x10013c30` IsoCb, 4 `0x10013c60` ExpTimeCb, 5 `0x10013ca0` ExpBiasCb, 6 `0x10013cf0` WBCb, 7 `0x10013d20` FocusDistanceCb, 8 `0x10013d50` ButtonCb, 9 `0x10013d70` CamListCb, 10 thunk `0x10013e9f` → subtracts `0xb580` and jumps to `0x10013d90` PasscodeCb, 11 `0x10013e66` destructor thunk.

### 15.5 Engine vtables (distinct vptrs, not one merged table)

The engine object embeds multiple polymorphic subobjects, each with its own vptr. The engine constructor assigns (confirmed in assembly at `0x1001394c..0x1001397b` and `0x10013f5f..0x10013f8e`):

| Engine offset | vptr address | Object / role | Size (entries) |
|---|---|---|---|
| +0x00 | `0x1006d55c` | primary engine vtable | 23 (slots 0..22) |
| +0x04 | `0x1006d60c` | discovery/secondary subobject (+4 slice) | see below |
| +0x08 | `0x1006d5c4` | usbmuxd secondary subobject (+8 slice) | 3 (slots 0..2) |
| +0x0c | `0x1006d550` | ADB secondary subobject (+0xc slice) | 3 entries (slot0 = ADB add/update) |
| +0xb438 | `0x1006d5b8` | renderer/timing subobject | 3 (slots 0..2) |
| +0xb43c | `0x1006d600` | helper subobject (event sender/helper) | 3 (slots 0..2) |
| +0xb580 | `0x1006d5d0` | dispatcher object | 12 (slots 0..11) |

Because these vtables are laid out adjacently in `.rdata` right after `0x1006d55c`, a linear dump starting at `0x1006d55c` appears to continue past slot 22 into the next vtable's entries; earlier merged **slot numbers above 22 in this table were an artifact** of that contiguous layout. The real primary vtable (`0x1006d55c`) has slots 0..22:

| Slot | Offset | Function | Role |
|---|---|---|---|
| 0 | 0x00 | 0x10002f00 | no-op/ret stub |
| 1 | 0x04 | 0x100097e0 | connection failure: slot7 reset + `sub_1000ad70(...,1)` |
| 2 | 0x08 | 0x10009800 | connection timeout/error handling; clears peer flag, reports stage |
| 3 | 0x0c | 0x10009940 | frame dispatcher |
| 4 | 0x10 | 0x10013920 | destructor |
| 5 | 0x14 | 0x10006300 | post refresh message to all 4 instances |
| 6 | 0x18 | 0x10013ab0 | host status callback forwarder (`dat_120189b0(idx, status)`) |
| 7 | 0x1c | 0x10006360 | reset session/renderer, clear active conn |
| 8 | 0x20 | 0x10004480 | no-op stub (type 0x03) |
| 9 | 0x24 | 0x100067c0 | format negotiation handler (type 0x0a) |
| 10 | 0x28 | 0x10006a80 | camera list handler (type 0x18) |
| 11 | 0x2c | 0x10006bb0 | button forwarding (type 0x10) |
| 12 | 0x30 | 0x10006bc0 | ISO forwarding (type 0x13) |
| 13 | 0x34 | 0x10006bf0 | exp time forwarding (type 0x14) |
| 14 | 0x38 | 0x10006c30 | exp bias forwarding (type 0x15) |
| 15 | 0x3c | 0x10006c50 | WB forwarding (type 0x16) |
| 16 | 0x40 | 0x10006c80 | focus distance forwarding (type 0x19) |
| 17 | 0x44 | 0x10006cb0 | video frame enqueue (type 0x08) |
| 18 | 0x48 | 0x10006ce0 | PCM output to virtual audio driver (type 0x07) |
| 19–21 | 0x4c–0x54 | 0x10002f00 | no-op stubs (types 0x09, 0x05/20, 0x0e) |
| 22 | 0x58 | 0x10013d90 | PasscodeCb invocation (type 0x17) |

Other subobject vtables (slot numbering restarts at 0 for each):

- **`+0xb438` renderer/timing vtable `0x1006d5b8`** (3 entries):
  - 0 `0x10006e30` — send timing `0x09` packet
  - 1 `0x10006f00` — render frame / compute timing stats
  - 2 `0x10013e79` — renderer destructor thunk
- **`+0x08` usbmuxd subobject vtable `0x1006d5c4`** (3 entries):
  - 0 `0x1000a980` — usbmuxd peer add/update
  - 1 `0x1000abd0` — usbmuxd peer source clear/remove
  - 2 `0x10013e84` — engine+8 thunk/destructor
- **`+0x0c` ADB subobject vtable `0x1006d550`** (3 entries; raw entries not part of the earlier dump): slot 0 = `sub_1000a6e0` ADB peer add/update, slot 1 = `sub_1000a8d0` removal, slot 2 = destructor thunk (per §5.4 call sites).
- **`+0xb43c` helper vtable `0x1006d600`** (3 entries, at old merged slots 41–43):
  - 0 `0x10013e8c` — destructor/subobject thunk
  - 1 `0x10007800` — send ButtonEvent 4 (zoom) via active conn
  - 2 `0x10007850` — send ButtonEvent 2 (flash) via active conn
- **`+0x04` discovery subobject vtable `0x1006d60c`** (starts at old merged slot 44):
  - 0 `0x1000a440` — discovery peer add/update
  - 1 `0x10013e71` — engine+4 destructor thunk
  - entries +0x08..+0x30 (old merged slots 46–56) are `0x1003a76d` purecall; +0x34 (old slot 57) is `0x100138f0` (secondary destructor). Only slot 0 is used on the active protocol path.

---

## 16. Minimal clean-room implementation checklist

### 16.1 PC host side

1. **Discovery**
   - Bind UDP sockets on port 4698 (IPv4 0.0.0.0 + IPv6 [::]), set reuseaddr, join `239.255.188.58` and `FF02::2:D644` on every up non-loopback adapter.
   - Optionally browse DNS-SD `_iriunwebcam._tcp.`, parse 32-hex-char instance name → 16-byte UID, resolve host/port.
   - Accept packets/blocks of 0x118 bytes with header type 1; extract UID, category, name, source IP; insert/update peer table keyed by UID.
   - Also support ADB (`adb forward`) and usbmuxd device info (connect remote 4697, read 0x118 bytes) for USB transports.
2. **Connect**
   - For selected UID, choose transport (usbmuxd device_id if present, else ADB 127.0.0.1 local port, else direct TCP to discovered address) and connect to port 4699.
   - Use 4-byte framing for all sends/receives; enforce max accepted frame length `0x4c4b40` (reject `> 0x4c4b40`, e.g. `0x4c4b41`).
3. **Session**
   - Set status 2 on TCP connect.
   - Reply to incoming 0x03 with `{0x04000004}` (legacy; Android never sends 0x03); optionally send `0x0c`.
   - On incoming 0x01: update peer name/category from the device block.
   - On incoming 0x0a: parse format list (current engine reads only flags bit16 HEVC; bit0 audio-available is ignored), choose supported format/codec, create decoder; send `0x11`, optional `0x0c`, `0x0b` chosen format, `0x1a` status; set active connection.
   - On incoming 0x17: set status 4; get stored passcode hash for UID from UI/user; if nonzero reply `{0x17000010, 0, challenge_low^hash_low, challenge_high^hash_high}` (if zero send nothing).
   - On incoming 0x05 or 0x08: set status 3 (Android never sends 0x05; first 0x08 marks stage 3).
   - On incoming 0x02: clear active connection, reset decoder/render state, status 0 (Android never sends 0x02; phone close/idle appears as socket close/error/timeout).
4. **Media**
   - 0x08: enqueue `{data[+8..], float ts at +4}`; decode H.264 (or HEVC if hardware available); output frames to virtual camera; echo 0x09 timing with previous decode/render stats.
   - 0x07: decode raw Opus payload at +8 (48 kHz mono) and write int16 PCM to virtual audio device.
5. **Controls**
   - Forward 0x10/0x13/0x14/0x15/0x16/0x18/0x19/0x01 to UI/callbacks as documented; treat 0x1a as per-instance status indicator (`totalCameras` gate, `instanceIdx`, `statusVal`), not camera selection.
   - Host UI actions send 0x10 buttons (with 7/8 float conversion), 0x12 focus (`af=0` tap-lock, `af=1` unlock/continuous AF), 0x19 focus distance; format change sends 0x0b.

### 16.2 Phone side (minimum compatible server, Android v2.9.7-confirmed)

1. Advertise on UDP 4698 (multicast groups `239.255.188.58:4698` and `[FF02::2:D644]:4698` per interface) with the 0x118 device block (`0x01000118`, UID, category=2, const=2, name).
2. Advertise DNS-SD `_iriunwebcam._tcp.` with instance name `<32 uppercase hex UID>` on port 4699 (Android uses Java NsdManager).
3. For USB: expose the same 0x118 block on TCP 4697 (send once on accept, then close after ~1 s timeout); accept session on port 4699 (dual-stack IPv6 socket).
4. Accept TCP on 4699. On accept, stop UDP advertising; if a passcode is configured send `0x17 {0, u64 challenge}` first; then send `0x01`, `0x0a` (formats; flags bit0=mic available, bit16=HEVC), `0x18` (camera list). Do **not** send `0x03`/`0x05`/`0x02`/`0x09` (Android v2.9.7 never does).
5. Handle PC messages:
   - `0x11`: store the two constants (12, 17) for the encoder-start callback.
   - `0x0c`: diagnostic log only (ignore for protocol purposes).
   - `0x17`: set `auth_ok = (reply_u64 == (challenge ^ FNV1a64(passcode)))`.
   - `0x0b`: reset stream clock/stats; if auth failed report "Access denied" and do not start; else start/reconfigure video encoder with codec (1=H264, 2=HEVC), width, height, fps and enable Opus audio capture if `+4 != 0`.
   - `0x09`: echo timestamp at +4 = pacing ack; optional +8/+12 PC intervals stored as stats.
   - `0x10`: buttons (7 = float seconds → ns ×1e9, 8 = float → milli-units ×1000; others raw; 1 lock, 2 flash, 3 mirror, 4 zoom, 5 next camera, 6 ISO, 9 WB, 10 mic, 11 close, 14 camera index).
   - `0x12`: focus point (x,y in [0,1], af flag at +12; `af=0` tap/lock, `af=1` unlock continuous AF).
   - `0x19`: focus distance (flags bit0 manual; distance = -1 auto).
   - `0x1a`: status indicator (`+4` gate >= 2, `+8` icon index 0..3, `+12` color 1 gray / 2 red).
6. Outbound stream/control: `0x08` video `{float pts_seconds, access unit}` (pacing via 0x09 ack), `0x07` Opus `{u32 0, opus packet}` (48 kHz mono, 20 ms frames), `0x10` buttons, `0x13`–`0x16` camera telemetry, `0x18` camera list, `0x19` focus distance.
7. When supporting passcode: generate random 64-bit challenge, send `{0x17000010, 0, challenge}` before the info frames, store `auth_pending = ((challenge ^ FNV1a64(passcode)) != reply)` when 0x17 arrives, and reject 0x0b while auth_pending is nonzero.

---

## 17. Open questions / caveats

1. **Phone-side interpretation of `0x08` +4 float and `0x09` fields — resolved by Android v2.9.7.** `0x08` +4 is the phone frame presentation timestamp in seconds relative to `stream_base` (CLOCK_MONOTONIC captured when 0x0b arrives, set on the encoder input surface via `eglPresentationTimeANDROID`). PC echoes that timestamp in 0x09 +4; phone uses it as ack/pacing (`last_ack_ts` vs `prev_ts`, `nativeWaitForVideoAck` 100 ms wait). 0x09 +8 is the PC's previous decode/transfer wait and +12 the previous render duration; phone stores them in 100-entry stats arrays exposed by `nativeNetDelay/DecDelay/PpDelay`. See `ANDROID_PROTOCOL_SPEC.md` §6.2–6.3 and §12.
2. **Category enum values.** Android v2.9.7 sends `category = 2` and an additional constant u16 `2` at block+0x16 in all its 0x01/UDP/4697 blocks. DNS-SD discovery inserts hardcoded category 7 (engine's peer selection/UI filters reference 2 and 7). The mapping for iOS/other peers is not proven.
3. **Registry value `erd` behavior.** Exact reason for conditioning 0x0c on registry read/delete is unclear on the host; 0x0c packet format and constants (12, 17) are exact, and Android v2.9.7 only logs 0x0c as a diagnostic string (`perr-12@17:...`) with no protocol effect. A clean-room host may always send it, send it conditionally, or omit it.
4. **Windows DNS-SD fallback plumbing.** Only high-level flow and the `dnsapi.dll` entry points/arguments are mapped; the native Bonjour path is the primary and fully described one.
5. **ADB command/notification details.** Engine invokes external `adb.exe` with `devices`, `forward tcp:<p> tcp:4697`, `forward tcp:<p> tcp:4699`, and `kill-server`; exact parsing heuristics may matter for unusual adb output.
6. **Decompiler artifacts.** Several decompiled expressions around callback stack arguments were misleading; all wire layouts above were confirmed against assembly (e.g., 0x08 timestamp at +4, 0x0a entry stride 12 at +12, 0x0b fields, 0x17 layout, early callback offsets).

---

## 18. Clean-room additive extension: local QR pairing (`FR-005`)

This is a **phone-as-webcam extension**, not documented reference v2.9.7 behavior. It never changes TCP 4699 framing or any `0x01`-`0x1a` message; reference phones/hosts ignore it and keep using discovery, ADB or direct `--connect`.

- **Roles:** the phone remains the TCP **server** on 4699 for the session. For pairing only, the desktop host starts a short-lived TCP listener bound to one LAN IPv4 address and an **ephemeral** port while the "Pair phone (QR)" popup is open.
- **QR payload (UTF-8, ASCII only, max 128 bytes):**
  `paw-pair:1:<host-ipv4>:<port>:<32-hex-token>:<expires-unix-seconds>`
  - `host-ipv4`: dotted IPv4 unicast address (unspecified/broadcast/multicast rejected).
  - `port`: ephemeral TCP port of the host pairing listener (`1..65535`).
  - token: 128-bit random one-time token, 32 hex characters (case-insensitive input, lowercase output).
  - `expires-unix-seconds`: advisory absolute Unix expiry; the host enforces expiry with a monotonic deadline.
- **Pairing request:** the phone connects to `host-ipv4:port` and sends one ASCII line:
  `PAWPAIR/1 <32-hex-token>\n`
- **Pairing reply:** the host responds with one ASCII line and closes the connection:
  - `OK\n` — token valid, offer unused and unexpired; the offer is consumed and the listener stops.
  - `ERR <code>\n` — rejected (`token`, `expired`, `protocol`, ...). The offer remains available for a valid token unless it expires.
- **Hand-off:** after `OK`, the host connects to `<phone-source-ip>:4699` (the address observed on the accepted pairing TCP connection, standard session port 4699) using the normal session flow. The phone keeps its 4699 server listening. The `0x17` passcode gate is unchanged; a configured passcode is not carried in the QR payload.
- **Security/lifecycle:** the QR offer is local-only, short-lived (default 120 s), single-use, invalidated on Cancel/Regenerate/dialog close, and the token is compared in constant time. QR payloads and tokens must never be written to logs or crash reports. This protocol is unencrypted like the rest of the local wire; use a trusted LAN/USB.
- **Clean-room apps only:** the clean-room Android sender scans the QR with its own camera scanner and sends the request; reference Android v2.9.7 cannot scan QR and continues via existing discovery paths. Existing single-device session behavior is unchanged; multi-device sessions/endpoints remain a later FR-005 phase.

---

## Appendix A - Key native function map

| Function | Address | Purpose |
|---|---|---|
| `sub_10009940` | 0x10009940 | Frame dispatcher (session receive) |
| `sub_1000f980` | 0x1000f980 | TCP receive loop (WSAPoll) |
| `sub_1000f290`/`sub_1000f400` | 0x1000f290/0x1000f400 | TCP conn object init / connect |
| `sub_10009e20` | 0x10009e20 | Connect-to-peer selection & transport dispatch |
| `sub_1000ad70` | 0x1000ad70 | Set peer stage / status callback |
| `sub_10006360` | 0x10006360 | Session reset |
| `sub_1000a340` | 0x1000a340 | Registry `erd` check + conditional 0x0c |
| `sub_100067c0` | 0x100067c0 | 0x0a format negotiation |
| `sub_10005030` | 0x10005030 | ESetVideoFormat |
| `sub_10006430`/`sub_10006730` | 0x10006430/0x10006730 | Choose negotiated format / current format |
| `sub_10006a80` | 0x10006a80 | 0x18 camera list → CamListCb |
| `sub_10006cb0`/`sub_10011550` | 0x10006cb0/0x10011550 | 0x08 video enqueue |
| `sub_10011110`/`sub_10011250`/`sub_10011990` | 0x10011110/0x10011250/0x10011990 | Video decoder create/init/worker |
| `sub_10006e30`/`sub_10006f00` | 0x10006e30/0x10006f00 | Renderer timing send / render frame |
| `sub_10006ce0` | 0x10006ce0 | PCM → virtual audio driver |
| `sub_10025ad0` | 0x10025ad0 | Opus decode wrapper |
| `sub_10013d90` | 0x10013d90 | PasscodeCb invocation |
| `ESetPasscode` | 0x10014570 | FNV-1a hash + peer reset |
| `ButtonEvent`/`EFocus`/`EFocusDistance` | 0x10014190/0x100142e0/0x10014350 | Outbound controls |
| `sub_1000db20` | 0x1000db20 | Discovery thread |
| `sub_1000ce00`/`sub_1000cea0`/`sub_1000cef0`/`sub_1000ced0`/`sub_1000d150` | — | DNS-SD browse/resolve/addr info callbacks |
| `sub_1000cc60`/`sub_1000c7e0`/`sub_1000ca00` | 0x1000cc60/0x1000c7e0/0x1000ca00 | UDP 4698 listeners setup |
| `sub_1000d310`/`sub_1000d620`/`sub_1000d710` | — | Windows DNS-SD fallback callbacks |
| `sub_1000a440`/`sub_1000a980`/`sub_1000a6e0` | — | Peer add/update (discovery/usbmuxd/ADB) |
| `sub_100124e0`/`sub_10012200`/`sub_10012a10` | — | usbmuxd watcher/events/session reader |
| `sub_10002f50` | 0x10002f50 | ADB watcher |
| `sub_100053c0` | 0x100053c0 | Engine tick/loop (1 s) + message queue |
| `sub_10004510` | 0x10004510 | Engine instance constructor (base) |
| `EInitialize`/`EOpen`/`EUninitialize`/`SetCallback`/`SetIdleCallback` | — | Public exports |
