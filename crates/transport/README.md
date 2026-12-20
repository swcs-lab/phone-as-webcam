# phone-as-webcam-transport

Clean-room discovery and transport helpers for the phone-as-webcam wire
protocol. Behavior is derived only from `docs/DESKTOP_PROTOCOL_SPEC.md`,
`docs/ANDROID_PROTOCOL_SPEC.md`, and `docs/IMPLEMENTATION_PLAN.md`.

The crate is synchronous (no async runtime), forbids `unsafe`, and keeps
dependencies minimal:

- `phone-as-webcam-proto` (path dependency): `DeviceBlock`, `Frame`, `FrameBuffer`,
  frame/header validation, and UID helpers.
- `socket2`: multicast joins, socket timeouts, dual-stack controls, and
  portable TCP connect timeout with `TCP_NODELAY`.
- `if-addrs` (0.15): interface enumeration (address, index, operational state,
  loopback flag) for per-interface joins.
- `mdns-sd` (0.23, latest stable 0.23.1; default `async`/`logging` features
  disabled): `_iriunwebcam._tcp.local.` browsing (fixed compatibility wire
  identifier).

## Modules

| Module | Contents |
|---|---|
| `peer` | `Uid`, `PeerSource` flags (`UDP`, `DNS_SD`, `ADB`, `USBMUXD`), `Peer`, `SessionTarget`, and `PeerTable` with deterministic `Instant`-based merges, removals, and pruning. |
| `udp` | IPv4 (`239.255.188.58`) and IPv6 (`FF02::2:D644`) multicast joins on port 4698 per active non-loopback interface, 500 ms socket timeouts, 0x230-byte receive buffer, `decode_discovery_datagram`, `UdpDiscovery::bind/poll/poll_into`, and `run_udp_discovery`. |
| `dns_sd` | `uid_from_service_fullname`, `convert_service_event`, `DnsSdBrowser` (start/poll/shutdown), and `apply_dns_sd_event` merging resolved addresses/ports and removals. |
| `adb` | `locate_adb`, `AdbCommand` builders, `parse_adb_devices`, `PortAllocator` (starts at 4600, skips used ports), `run_adb_command`, `AdbWatcher` (poll/run/spawn/shutdown) with injectable `AdbRunner` and `DeviceInfoFetcher`. |
| `tcp` | `connect_addr`, `connect_addr_with_timeouts`, `fetch_device_block` (TCP 4697, 0x118 bytes within one deadline), and `FramedStream` bounded frame reader/writer over `FrameBuffer`. |
| `error` | `TransportError` / `TransportResult`. |

## Behavior notes

- **Peer merge precedence.** UDP-sourced device blocks (`upsert_device_block`)
  update `category` and replace `name` only when the incoming name is non-empty,
  store the source address with the session port forced to 4699, and normalize
  IPv4-mapped IPv6 sources. Session `0x01`/4697 blocks use
  `PeerTable::update_device_metadata`, which updates only name/category/
  `last_seen` and never touches endpoints or source flags. DNS-SD resolves an
  endpoint and marks it authoritative: later UDP datagrams for the same UID
  never overwrite that address family's resolved address or port. DNS-SD
  contributes placeholder category 7 and an empty name; later device blocks fill
  in real values and later DNS-SD events never downgrade them. `Resolved`
  events merge before clearing families absent from the latest resolution (so a
  family switch never evicts metadata mid-update), and prefer non-link-local
  addresses over link-local over loopback. ADB adds
  `127.0.0.1:<session_port>` as the preferred local session target and marks
  the peer as USB while keeping direct endpoints.
- **UDP discovery.** One IPv4 socket (`0.0.0.0:4698`) and one IPv6-only socket
  (`[::]:4698`, `IPV6_V6ONLY`) use `SO_REUSEADDR` and 500 ms read/write
  timeouts via `socket2`. Joins are deduplicated per interface and family;
  IPv6 joins pass the interface index as scope id. Bind failures for one family
  and per-interface join failures are reported in `UdpDiscoveryReport` without
  aborting discovery on the other family/interfaces. `poll_interruptible` and
  `run_udp_discovery` check the stop flag between sockets, apply a short
  interruptible backoff if a pass produces only socket errors, and count
  oversized datagrams (including Windows `WSAEMSGSIZE`) as invalid without
  ending the drain pass.
- **Datagram validation.** `decode_discovery_datagram` requires length >=
  0x118, a valid frame header, type `0x01`, declared total length >= 0x118 and
  <= the datagram length, then decodes with `DeviceBlock::from_block`.
- **ADB safety and lifecycle.** Commands pass argv directly to
  `std::process::Command` (no shell). Removal/shutdown only runs
  `adb -s <serial> forward --remove tcp:<our_port>` for ports allocated by this
  watcher; nothing in the crate invokes `adb kill-server`. Missing `adb` is
  reported as `TransportError::AdbUnavailable`. Process invocation is bounded
  by a deadline, with concurrently drained 256 KiB stdout/stderr readers and a
  bounded post-exit collection grace period. Ports from a failed forward are
  quarantined for 30 seconds (still reserved in the allocator) so retries move
  to fresh ports, then become reusable. Tracked devices keep their peer's
  `last_seen` refreshed and are re-merged from the cached device block if the
  peer was pruned; removing one of two serials sharing a UID falls back to the
  other serial's session port instead of clearing ADB ownership. `run` performs
  all blocking `adb`/TCP I/O without holding the peer-table mutex.
- **Framed I/O.** `FramedStream::read_frames(max_chunk)` accepts 1..=64 KiB per
  call, reads one chunk, pushes it into `FrameBuffer`, and drains every complete
  frame. Invalid headers and truncated frames at EOF poison the stream and are
  reported as `TransportError::Proto` (sticky on later reads). Timeouts surface
  as `TransportError::Timeout`, clean EOF as `ConnectionClosed`. `write_frame`
  validates the frame length before writing and retries partial writes with the
  write timeout; a write failure after any byte of a frame was written marks the
  stream write-tainted (`WriteTainted` on further writes, discard it).

## Tests and checks

```powershell
cargo test -p phone-as-webcam-transport
cargo test --workspace
cargo clippy -p phone-as-webcam-transport --all-targets
cargo fmt -p phone-as-webcam-transport -- --check
```

Unit tests use synthetic UIDs/serials/device names only and never call real
`adb`. Loopback TCP/UDP tests bind ephemeral ports on `127.0.0.1`/`::1` (no
fixed port 4698, no multicast joins in tests, no external network).
