//! Clean-room discovery and transport helpers for phone-as-webcam.
//!
//! This crate complements [`phone_as_webcam_proto`] with bounded, timeout-driven
//! network I/O and a pure peer merge model. It performs no async runtime setup
//! and uses only a small set of synchronous dependencies (`socket2`, `if-addrs`,
//! and `mdns-sd`).
//!
//! # Modules
//!
//! - [`peer`]: [`Uid`], [`Peer`], [`PeerSource`], [`SessionTarget`], and the
//!   [`PeerTable`] merge rules (DNS-SD port preservation, device-block
//!   name/category updates, ADB/USB merging, pruning).
//! - [`udp`]: UDP multicast discovery on port 4698 (IPv4 `239.255.188.58`,
//!   IPv6 `[FF02::2:D644]` with per-interface scope ids), bounded datagram
//!   validation, and poll/run helpers.
//! - [`dns_sd`]: browsing the fixed compatibility service type
//!   `_iriunwebcam._tcp.local.` via `mdns-sd`, UID parsing from the first 32
//!   hex characters of the service fullname, and event merging.
//! - [`adb`]: testable `adb` command builders, `adb devices` parsing,
//!   deterministic port-pair allocation from 4600, device-block fetch over
//!   forwarded TCP 4697, peer exposure at `127.0.0.1:<p2>`, and cleanup that
//!   removes only this watcher's own forwards (never `adb kill-server`).
//! - [`tcp`]: connect timeout + `TCP_NODELAY` helper, TCP 4697 device-block
//!   fetch with an overall deadline, and [`FramedStream`] bounded frame
//!   reading/writing over [`phone_as_webcam_proto::FrameBuffer`].
//!
//! # Endpoints
//!
//! | Port | Protocol | Use |
//! |------|----------|-----|
//! | 4697 ([`INFO_PORT`]) | TCP | Device-info service: one 0x118 device block |
//! | 4698 ([`DISCOVERY_PORT`]) | UDP | Multicast discovery listener |
//! | 4699 ([`SESSION_PORT`]) | TCP | Main framed session/streaming connection |
//!
//! # Safety
//!
//! `unsafe` is forbidden crate-wide. All blocking operations use explicit
//! timeouts and bounded buffers, and every parser validates untrusted lengths
//! through [`phone_as_webcam_proto`] instead of trusting wire counts.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod adb;
pub mod dns_sd;
pub mod error;
pub mod peer;
pub mod tcp;
pub mod udp;

/// TCP port of the phone-side device-info service.
pub const INFO_PORT: u16 = 4697;
/// UDP port used for multicast discovery.
pub const DISCOVERY_PORT: u16 = 4698;
/// TCP port of the phone-side main session/streaming service.
pub const SESSION_PORT: u16 = 4699;

pub use adb::{
    locate_adb,
    parse_adb_devices,
    ready_adb_serials,
    run_adb_command,
    AdbCommand,
    AdbConfig,
    AdbDevice,
    AdbDeviceState,
    AdbPollReport,
    AdbRunner,
    AdbWatcher,
    DeviceInfoFetcher,
    PortAllocator,
    SystemAdbRunner,
    TcpDeviceInfoFetcher,
    TrackedAdbDevice,
    DEFAULT_ADB_COMMAND_TIMEOUT,
    DEFAULT_ADB_FETCH_TIMEOUT,
    DEFAULT_ADB_POLL_INTERVAL,
    DEFAULT_FIRST_FORWARD_PORT,
};
pub use dns_sd::{
    apply_dns_sd_event,
    convert_service_event,
    uid_from_service_fullname,
    DnsSdBrowser,
    DnsSdEvent,
    SERVICE_TYPE,
};
pub use error::{
    TransportError,
    TransportResult,
};
pub use peer::{
    Peer,
    PeerSource,
    PeerTable,
    SessionTarget,
    Uid,
};
pub use tcp::{
    connect_addr,
    connect_addr_with_timeouts,
    fetch_device_block,
    FramedStream,
    TcpTimeouts,
    DEFAULT_CONNECT_TIMEOUT,
    DEFAULT_IO_TIMEOUT,
    MAX_READ_CHUNK,
};
pub use udp::{
    decode_discovery_datagram,
    run_udp_discovery,
    DiscoveryWarning,
    IpFamily,
    JoinedInterface,
    UdpDiscovery,
    UdpDiscoveryConfig,
    UdpDiscoveryReport,
    UdpDiscoveryStats,
    UdpPeerEvent,
    DEFAULT_MAX_DATAGRAMS_PER_POLL,
    DEFAULT_SOCKET_TIMEOUT,
    IPV4_MULTICAST_GROUP,
    IPV6_MULTICAST_GROUP,
    RECV_BUFFER_LEN,
};
