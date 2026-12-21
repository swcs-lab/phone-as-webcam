//! UDP multicast discovery on port 4698.
//!
//! Compatible phones periodically multicast the canonical 0x118-byte device
//! block to `239.255.188.58:4698` (IPv4) and `[FF02::2:D644]:4698` (IPv6). This
//! module binds one IPv4 socket on `0.0.0.0:4698` and one IPv6-only socket on
//! `[::]:4698`, both with `SO_REUSEADDR` and 500 ms read/write timeouts, joins
//! the multicast groups on each active non-loopback interface (passing the
//! interface index as the IPv6 scope id), and decodes incoming datagrams with
//! [`phone_as_webcam_proto::DeviceBlock`].
//!
//! No broadcast socket is created. Join failures are recorded per interface in
//! [`UdpDiscoveryReport::warnings`] and never abort discovery for other
//! interfaces or families. If both bind attempts fail, [`UdpDiscovery::bind`]
//! returns an error.

use std::{
    collections::BTreeSet,
    io::{
        self,
        ErrorKind,
    },
    net::{
        IpAddr,
        Ipv4Addr,
        Ipv6Addr,
        SocketAddr,
        SocketAddrV4,
        SocketAddrV6,
        UdpSocket,
    },
    sync::atomic::{
        AtomicBool,
        Ordering,
    },
    time::Instant,
};

use phone_as_webcam_proto::{
    DeviceBlock,
    FrameHeader,
    ProtoError,
    DEVICE_BLOCK_LEN,
    DEVICE_BLOCK_PAYLOAD_LEN,
    MSG_DEVICE_BLOCK,
};
use socket2::{
    Domain,
    Protocol,
    SockAddr,
    Socket,
    Type,
};

use crate::{
    error::{
        TransportError,
        TransportResult,
    },
    peer::PeerTable,
    DISCOVERY_PORT,
};

/// IPv4 multicast group used by the compatible discovery protocol (`239.255.188.58`).
pub const IPV4_MULTICAST_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 188, 58);
/// IPv6 multicast group used by the compatible discovery protocol (`FF02::2:D644`).
pub const IPV6_MULTICAST_GROUP: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0x0002, 0xd644);
/// Default socket read/write timeout (500 ms).
pub const DEFAULT_SOCKET_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);
/// Default maximum datagrams drained per socket per poll pass.
pub const DEFAULT_MAX_DATAGRAMS_PER_POLL: usize = 20;
/// Receive buffer size matching the reference discovery loop (0x230 bytes).
pub const RECV_BUFFER_LEN: usize = 0x230;

/// IP address family of a discovery socket or join target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IpFamily {
    /// IPv4.
    V4,
    /// IPv6.
    V6,
}

/// A multicast group join that succeeded on an interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinedInterface {
    /// Address family of the socket/group.
    pub family: IpFamily,
    /// Operating-system interface name.
    pub interface: String,
    /// Interface index used as the IPv6 scope id (`None` for IPv4 joins).
    pub scope_id: Option<u32>,
    /// IPv4 interface address used for the join (`None` for IPv6 joins).
    pub addr: Option<IpAddr>,
}

/// A non-fatal binding, interface-enumeration, or multicast-join problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryWarning {
    /// Address family involved, when applicable.
    pub family: Option<IpFamily>,
    /// Interface name involved, when applicable.
    pub interface: Option<String>,
    /// Human-readable description of the failure.
    pub message: String,
}

/// Result of setting up UDP discovery sockets and multicast joins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UdpDiscoveryReport {
    /// Whether the IPv4 socket was bound.
    pub bound_v4: bool,
    /// Whether the IPv6 socket was bound.
    pub bound_v6: bool,
    /// Multicast joins that succeeded.
    pub joined: Vec<JoinedInterface>,
    /// Non-fatal bind, interface-enumeration, and join failures.
    pub warnings: Vec<DiscoveryWarning>,
}

/// Counters for received discovery datagrams.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UdpDiscoveryStats {
    /// Datagrams received from the OS (valid and invalid).
    pub datagrams_received: u64,
    /// Datagrams accepted and decoded as a device block.
    pub datagrams_accepted: u64,
    /// Datagrams rejected by [`decode_discovery_datagram`].
    pub datagrams_invalid: u64,
    /// Socket receive errors other than timeout/would-block.
    pub socket_errors: u64,
}

/// Configuration for [`UdpDiscovery`].
#[derive(Debug, Clone)]
pub struct UdpDiscoveryConfig {
    /// UDP port to bind (default 4698; tests may use `0` for an ephemeral port).
    pub port: u16,
    /// Read/write timeout installed on both sockets (default 500 ms).
    pub timeout: std::time::Duration,
    /// Maximum datagrams drained per socket in one [`UdpDiscovery::poll`] call.
    pub max_datagrams_per_poll: usize,
    /// Whether to enumerate interfaces and join the multicast groups.
    pub join_multicast: bool,
    /// Whether loopback interfaces are eligible for multicast joins.
    pub include_loopback: bool,
}

impl Default for UdpDiscoveryConfig {
    fn default() -> Self {
        Self {
            port: DISCOVERY_PORT,
            timeout: DEFAULT_SOCKET_TIMEOUT,
            max_datagrams_per_poll: DEFAULT_MAX_DATAGRAMS_PER_POLL,
            join_multicast: true,
            include_loopback: false,
        }
    }
}

impl UdpDiscoveryConfig {
    fn validate(&self) -> TransportResult<()> {
        if self.timeout.is_zero() {
            return Err(TransportError::InvalidConfig(
                "UDP discovery timeout must be greater than zero".to_string(),
            ));
        }
        if self.max_datagrams_per_poll == 0 {
            return Err(TransportError::InvalidConfig(
                "max_datagrams_per_poll must be greater than zero".to_string(),
            ));
        }
        Ok(())
    }
}

/// One decoded device block and the UDP source address it arrived from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UdpPeerEvent {
    /// Source socket address of the datagram (port is the sender's ephemeral
    /// port; the peer session port is always [`crate::SESSION_PORT`] = 4699).
    pub source: SocketAddr,
    /// Decoded `0x01` device block.
    pub block: DeviceBlock,
}

/// Validate and decode a UDP 4698 discovery datagram as a device block.
///
/// Checks, in order:
///
/// 1. Datagram length is at least `0x118` bytes.
/// 2. The 4-byte header has a valid frame length (`4..=0x4c4b40`).
/// 3. Header message type is `0x01`.
/// 4. `total_len` is at least `0x118` and at most the datagram length.
/// 5. [`DeviceBlock::from_block`] decodes the first `0x118` bytes.
///
/// Trailing bytes beyond the header's declared `total_len` (and beyond
/// `0x118`) are ignored, matching the reference receiver's 0x230-byte buffer.
///
/// # Errors
///
/// Returns a [`ProtoError`] describing which validation step failed.
pub fn decode_discovery_datagram(datagram: &[u8]) -> Result<DeviceBlock, ProtoError> {
    if datagram.len() < DEVICE_BLOCK_LEN {
        return Err(ProtoError::Truncated {
            expected: DEVICE_BLOCK_LEN,
            actual: datagram.len(),
        });
    }
    let Some(header_bytes) = datagram.get(..4).and_then(|s| <[u8; 4]>::try_from(s).ok()) else {
        return Err(ProtoError::Truncated {
            expected: DEVICE_BLOCK_LEN,
            actual: datagram.len(),
        });
    };
    let header = FrameHeader::parse(header_bytes)?;
    if header.msg_type() != MSG_DEVICE_BLOCK {
        return Err(ProtoError::UnexpectedMessageType {
            expected: MSG_DEVICE_BLOCK,
            actual: header.msg_type(),
        });
    }
    if header.total_len() < DEVICE_BLOCK_LEN {
        return Err(ProtoError::PayloadTooShort {
            msg_type: MSG_DEVICE_BLOCK,
            min: DEVICE_BLOCK_PAYLOAD_LEN,
            actual: header.payload_len(),
        });
    }
    if header.total_len() > datagram.len() {
        return Err(ProtoError::Truncated {
            expected: header.total_len(),
            actual: datagram.len(),
        });
    }
    DeviceBlock::from_block(datagram)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AdapterAddr {
    name: String,
    index: Option<u32>,
    ip: IpAddr,
    is_loopback: bool,
    is_up: bool,
}

impl From<if_addrs::Interface> for AdapterAddr {
    fn from(iface: if_addrs::Interface) -> Self {
        let ip = iface.ip();
        let is_loopback = iface.is_loopback();
        let is_up = iface.is_oper_up();
        Self {
            name: iface.name,
            index: iface.index,
            ip,
            is_loopback,
            is_up,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum JoinTarget {
    V4 { interface: String, addr: Ipv4Addr },
    V6 { interface: String, index: u32 },
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MACOS_REJECT_INTERFACE: &[&str] = &[
    "ipsec", "tun", "utun", "tap", "vgate", "xfrm", "pdp_ip", "nan", "awdl", "rmnet", "p2p",
    "dummy", "ifb", "epdg", "anpi", "lo",
];
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MACOS_ACCEPT_INTERFACE: &[&str] = &[
    "en", "llw", "ccmni", "ap0", "ap1", "bridge", "wlan", "radio", "eth", "rndis",
];

/// macOS virtual/tunnel/peer-to-peer interface filter used before joining
/// multicast groups. Matches the observed behavior of compatible macOS hosts:
/// reject tunnel/loopback/P2P style interfaces, accept Ethernet/Wi-Fi/bridge
/// style interfaces. Names are compared case-insensitively by substring.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_interface_eligible(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if MACOS_REJECT_INTERFACE
        .iter()
        .any(|needle| lower.contains(needle))
    {
        return false;
    }
    MACOS_ACCEPT_INTERFACE
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Plan multicast joins from adapter addresses.
///
/// Loopback and down interfaces are skipped (unless `include_loopback`),
/// unspecified/multicast addresses are ignored, and joins are deduplicated per
/// interface and family: one IPv4 join per interface (first IPv4 address) and
/// one IPv6 join per interface index (which becomes the scope id).
fn plan_joins(adapters: &[AdapterAddr], include_loopback: bool) -> Vec<JoinTarget> {
    let mut joins = Vec::new();
    let mut seen_v4: BTreeSet<(Option<u32>, String)> = BTreeSet::new();
    let mut seen_v6: BTreeSet<u32> = BTreeSet::new();
    for adapter in adapters {
        if !adapter.is_up || adapter.ip.is_unspecified() || adapter.ip.is_multicast() {
            continue;
        }
        if adapter.is_loopback && !include_loopback {
            continue;
        }
        #[cfg(target_os = "macos")]
        if !macos_interface_eligible(&adapter.name) {
            continue;
        }
        match adapter.ip {
            IpAddr::V4(addr) => {
                let key = (
                    adapter.index,
                    if adapter.index.is_some() {
                        String::new()
                    } else {
                        adapter.name.clone()
                    },
                );
                if seen_v4.insert(key) {
                    joins.push(JoinTarget::V4 {
                        interface: adapter.name.clone(),
                        addr,
                    });
                }
            }
            IpAddr::V6(_) => {
                if let Some(index) = adapter.index {
                    if index != 0 && seen_v6.insert(index) {
                        joins.push(JoinTarget::V6 {
                            interface: adapter.name.clone(),
                            index,
                        });
                    }
                }
            }
        }
    }
    joins
}

fn bind_udp_socket(
    domain: Domain,
    bind_addr: SocketAddr,
    only_v6: bool,
    timeout: std::time::Duration,
) -> io::Result<Socket> {
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    if only_v6 {
        socket.set_only_v6(true)?;
    }
    socket.set_reuse_address(true)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    socket.bind(&SockAddr::from(bind_addr))?;
    Ok(socket)
}

fn bind_socket_pair(
    config: &UdpDiscoveryConfig,
    report: &mut UdpDiscoveryReport,
) -> TransportResult<(Option<Socket>, Option<Socket>)> {
    let mut v4_sock = None;
    let mut v6_sock = None;
    let mut last_bind_error = None;

    let v4_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, config.port));
    match bind_udp_socket(Domain::IPV4, v4_addr, false, config.timeout) {
        Ok(sock) => {
            report.bound_v4 = true;
            v4_sock = Some(sock);
        }
        Err(err) => {
            report.warnings.push(DiscoveryWarning {
                family: Some(IpFamily::V4),
                interface: None,
                message: format!("bind IPv4 UDP :{} failed: {err}", config.port),
            });
            last_bind_error = Some(err);
        }
    }

    let v6_addr = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, config.port, 0, 0));
    match bind_udp_socket(Domain::IPV6, v6_addr, true, config.timeout) {
        Ok(sock) => {
            report.bound_v6 = true;
            v6_sock = Some(sock);
        }
        Err(err) => {
            report.warnings.push(DiscoveryWarning {
                family: Some(IpFamily::V6),
                interface: None,
                message: format!("bind IPv6 UDP :{} failed: {err}", config.port),
            });
            if last_bind_error.is_none() {
                last_bind_error = Some(err);
            }
        }
    }

    if v4_sock.is_none() && v6_sock.is_none() {
        return Err(TransportError::Io(last_bind_error.unwrap_or_else(|| {
            io::Error::new(
                ErrorKind::AddrNotAvailable,
                "no UDP discovery socket could be bound",
            )
        })));
    }
    Ok((v4_sock, v6_sock))
}

fn join_multicast_groups(
    v4_sock: Option<&Socket>,
    v6_sock: Option<&Socket>,
    config: &UdpDiscoveryConfig,
    report: &mut UdpDiscoveryReport,
) {
    let interfaces = match if_addrs::get_if_addrs() {
        Ok(interfaces) => interfaces,
        Err(err) => {
            report.warnings.push(DiscoveryWarning {
                family: None,
                interface: None,
                message: format!("enumerate network interfaces failed: {err}"),
            });
            return;
        }
    };
    let adapters: Vec<AdapterAddr> = interfaces.into_iter().map(AdapterAddr::from).collect();
    for target in plan_joins(&adapters, config.include_loopback) {
        match target {
            JoinTarget::V4 { interface, addr } => {
                try_join_v4(v4_sock, interface, addr, report);
            }
            JoinTarget::V6 { interface, index } => {
                try_join_v6(v6_sock, interface, index, report);
            }
        }
    }
}

fn try_join_v4(
    socket: Option<&Socket>,
    interface: String,
    addr: Ipv4Addr,
    report: &mut UdpDiscoveryReport,
) {
    let Some(socket) = socket else {
        return;
    };
    match socket.join_multicast_v4(&IPV4_MULTICAST_GROUP, &addr) {
        Ok(()) => report.joined.push(JoinedInterface {
            family: IpFamily::V4,
            interface,
            scope_id: None,
            addr: Some(IpAddr::V4(addr)),
        }),
        Err(err) => report.warnings.push(DiscoveryWarning {
            family: Some(IpFamily::V4),
            interface: Some(interface),
            message: format!("join {IPV4_MULTICAST_GROUP} via {addr} failed: {err}"),
        }),
    }
}

fn try_join_v6(
    socket: Option<&Socket>,
    interface: String,
    index: u32,
    report: &mut UdpDiscoveryReport,
) {
    let Some(socket) = socket else {
        return;
    };
    match socket.join_multicast_v6(&IPV6_MULTICAST_GROUP, index) {
        Ok(()) => report.joined.push(JoinedInterface {
            family: IpFamily::V6,
            interface,
            scope_id: Some(index),
            addr: None,
        }),
        Err(err) => report.warnings.push(DiscoveryWarning {
            family: Some(IpFamily::V6),
            interface: Some(interface),
            message: format!("join {IPV6_MULTICAST_GROUP} on scope {index} failed: {err}"),
        }),
    }
}

/// Bound UDP discovery sockets and interface joins.
#[derive(Debug)]
pub struct UdpDiscovery {
    config: UdpDiscoveryConfig,
    v4: Option<UdpSocket>,
    v6: Option<UdpSocket>,
    report: UdpDiscoveryReport,
    stats: UdpDiscoveryStats,
}

impl UdpDiscovery {
    /// Bind UDP discovery sockets and join multicast groups.
    ///
    /// IPv4 (`0.0.0.0:<port>`) and IPv6-only (`[::]:<port>`) sockets are
    /// attempted independently. Join failures are recorded in the returned
    /// report's `warnings`; binding succeeds as long as at least one socket
    /// bound.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::InvalidConfig`] for a zero timeout or zero
    /// `max_datagrams_per_poll`, or [`TransportError::Io`] when neither the
    /// IPv4 nor the IPv6 socket could be created and bound.
    pub fn bind(config: UdpDiscoveryConfig) -> TransportResult<Self> {
        config.validate()?;
        let mut report = UdpDiscoveryReport::default();
        let (v4_sock, v6_sock) = bind_socket_pair(&config, &mut report)?;
        if config.join_multicast {
            join_multicast_groups(v4_sock.as_ref(), v6_sock.as_ref(), &config, &mut report);
        }
        let v4 = v4_sock.map(UdpSocket::from);
        let v6 = v6_sock.map(UdpSocket::from);
        Ok(Self {
            config,
            v4,
            v6,
            report,
            stats: UdpDiscoveryStats::default(),
        })
    }

    /// Report from socket setup and multicast joins.
    #[must_use]
    pub const fn report(&self) -> &UdpDiscoveryReport {
        &self.report
    }

    /// Datagram counters accumulated by [`UdpDiscovery::poll`].
    #[must_use]
    pub const fn stats(&self) -> UdpDiscoveryStats {
        self.stats
    }

    /// Local addresses of the bound sockets (for diagnostics and tests).
    #[must_use]
    pub fn local_addrs(&self) -> Vec<SocketAddr> {
        [self.v4.as_ref(), self.v6.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|socket| socket.local_addr().ok())
            .collect()
    }

    /// Poll both sockets once and return every valid peer event.
    ///
    /// Each socket is drained for at most `max_datagrams_per_poll` datagrams;
    /// draining stops as soon as a read times out (the 500 ms socket timeout)
    /// or returns `WouldBlock`/`TimedOut`, so an idle call blocks for roughly
    /// one timeout per bound socket. Invalid datagrams (including oversized
    /// datagrams rejected by the OS) are counted in
    /// [`UdpDiscoveryStats::datagrams_invalid`] and skipped.
    pub fn poll(&mut self) -> Vec<UdpPeerEvent> {
        self.poll_inner(None)
    }

    /// Like [`UdpDiscovery::poll`], but checks `stop` between sockets so a
    /// stop request during an idle pass is observed after at most one socket
    /// timeout instead of one timeout per bound socket.
    pub fn poll_interruptible(&mut self, stop: &AtomicBool) -> Vec<UdpPeerEvent> {
        self.poll_inner(Some(stop))
    }

    fn poll_inner(&mut self, stop: Option<&AtomicBool>) -> Vec<UdpPeerEvent> {
        let max_datagrams = self.config.max_datagrams_per_poll;
        let mut events = Vec::new();
        let mut stats = self.stats;
        let mut buffer = [0u8; RECV_BUFFER_LEN];
        for socket in [self.v4.as_ref(), self.v6.as_ref()].into_iter().flatten() {
            if stop.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                break;
            }
            for _ in 0..max_datagrams {
                match socket.recv_from(&mut buffer) {
                    Ok((len, source)) => {
                        stats.datagrams_received = stats.datagrams_received.saturating_add(1);
                        let Some(datagram) = buffer.get(..len) else {
                            stats.datagrams_invalid = stats.datagrams_invalid.saturating_add(1);
                            continue;
                        };
                        match decode_discovery_datagram(datagram) {
                            Ok(block) => {
                                stats.datagrams_accepted =
                                    stats.datagrams_accepted.saturating_add(1);
                                events.push(UdpPeerEvent { source, block });
                            }
                            Err(_) => {
                                stats.datagrams_invalid = stats.datagrams_invalid.saturating_add(1);
                            }
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::Interrupted => {}
                    Err(err)
                        if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                    {
                        break;
                    }
                    Err(err) if is_oversized_datagram_error(&err) => {
                        // Too large for the 0x230 buffer; the OS dropped it, so
                        // count it as invalid and keep draining this socket.
                        stats.datagrams_received = stats.datagrams_received.saturating_add(1);
                        stats.datagrams_invalid = stats.datagrams_invalid.saturating_add(1);
                    }
                    Err(_) => {
                        stats.socket_errors = stats.socket_errors.saturating_add(1);
                        break;
                    }
                }
            }
        }
        self.stats = stats;
        events
    }

    /// Poll once and merge every decoded device block into `peers`.
    ///
    /// Returns the valid events observed during this poll pass. Each event is
    /// applied with [`PeerTable::upsert_device_block`], which forces the UDP
    /// session port to 4699 while preserving any DNS-SD-resolved address/port.
    pub fn poll_into(&mut self, peers: &mut PeerTable, now: Instant) -> Vec<UdpPeerEvent> {
        let events = self.poll();
        for event in &events {
            peers.upsert_device_block(event.source, &event.block, now);
        }
        events
    }
}

/// Backoff applied when a poll pass produces only socket errors, so a
/// persistent error cannot spin the loop at 100% CPU.
const SOCKET_ERROR_BACKOFF: std::time::Duration = std::time::Duration::from_millis(50);

fn stop_sleep(stop: &AtomicBool, duration: std::time::Duration) {
    let mut remaining = duration;
    while !remaining.is_zero() && !stop.load(Ordering::Relaxed) {
        let slice = remaining.min(std::time::Duration::from_millis(10));
        std::thread::sleep(slice);
        remaining = remaining.saturating_sub(slice);
    }
}

fn is_oversized_datagram_error(err: &io::Error) -> bool {
    // Windows returns WSAEMSGSIZE when a datagram is larger than the receive
    // buffer; the datagram is consumed and only an error is reported. Some
    // platforms map the same condition to `InvalidData`.
    #[cfg(windows)]
    if err.raw_os_error() == Some(10_040) {
        return true;
    }
    err.kind() == ErrorKind::InvalidData
}

/// Run UDP discovery on the current thread until `stop` becomes `true`.
///
/// Binds the sockets (returning an error if binding fails completely), polls
/// repeatedly, invokes `on_event` for each valid device block, and returns the
/// setup report when stopped. Socket reads use the configured timeout and
/// `stop` is checked between sockets, so a stop request is observed within
/// roughly one socket timeout. If a pass yields only socket errors, a short
/// interruptible backoff prevents a persistent error from spinning the loop.
///
/// # Errors
///
/// Returns the same setup errors as [`UdpDiscovery::bind`].
pub fn run_udp_discovery<F>(
    config: UdpDiscoveryConfig,
    stop: &AtomicBool,
    mut on_event: F,
) -> TransportResult<UdpDiscoveryReport>
where
    F: FnMut(UdpPeerEvent),
{
    let mut discovery = UdpDiscovery::bind(config)?;
    while !stop.load(Ordering::Relaxed) {
        let errors_before = discovery.stats().socket_errors;
        let events = discovery.poll_interruptible(stop);
        let had_events = !events.is_empty();
        for event in events {
            on_event(event);
        }
        if !had_events && discovery.stats().socket_errors > errors_before {
            stop_sleep(stop, SOCKET_ERROR_BACKOFF);
        }
    }
    Ok(discovery.report().clone())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::too_many_lines)]

    #[test]
    fn macos_interface_filter_matches_reference_groups() {
        for accepted in ["en0", "en1", "llw0", "bridge0", "ap0", "ap1", "wlan0"] {
            assert!(
                super::macos_interface_eligible(accepted),
                "{accepted} should be eligible"
            );
        }
        for rejected in [
            "lo0", "utun0", "utun3", "awdl0", "anpi0", "llw0-tun", "tap0", "p2p0", "nan0",
            "ipsec0", "dummy0",
        ] {
            assert!(
                !super::macos_interface_eligible(rejected),
                "{rejected} should be rejected"
            );
        }
    }

    use std::{
        net::{
            IpAddr,
            Ipv4Addr,
            Ipv6Addr,
            SocketAddr,
            SocketAddrV4,
            SocketAddrV6,
            UdpSocket,
        },
        sync::atomic::AtomicBool,
        time::{
            Duration,
            Instant,
        },
    };

    use phone_as_webcam_proto::{
        DeviceBlock,
        ProtoError,
        DEVICE_BLOCK_HEADER,
        DEVICE_BLOCK_LEN,
    };

    use super::{
        decode_discovery_datagram,
        plan_joins,
        AdapterAddr,
        JoinTarget,
        UdpDiscovery,
        UdpDiscoveryConfig,
        IPV4_MULTICAST_GROUP,
        IPV6_MULTICAST_GROUP,
        RECV_BUFFER_LEN,
    };
    use crate::peer::{
        PeerSource,
        PeerTable,
    };

    fn sample_block(seed: u8, name: &str) -> DeviceBlock {
        DeviceBlock::android([seed; 16], name)
    }

    #[test]
    fn constants_match_protocol() {
        assert_eq!(IPV4_MULTICAST_GROUP, Ipv4Addr::new(239, 255, 188, 58));
        assert_eq!(
            IPV6_MULTICAST_GROUP,
            Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 2, 0xd644)
        );
        assert_eq!(RECV_BUFFER_LEN, 0x230);
    }

    #[test]
    fn decode_accepts_valid_block_with_and_without_trailing_bytes() {
        let block = sample_block(0x42, "Datagram Phone");
        let wire = block.to_block();
        assert_eq!(decode_discovery_datagram(&wire).unwrap(), block);

        let mut padded = [0u8; RECV_BUFFER_LEN];
        padded[..DEVICE_BLOCK_LEN].copy_from_slice(&wire);
        assert_eq!(decode_discovery_datagram(&padded).unwrap(), block);

        // Header total_len may cover an extended datagram as long as it fits.
        let mut extended = vec![0u8; 0x200];
        extended[..DEVICE_BLOCK_LEN].copy_from_slice(&wire);
        let extended_header = 0x0100_0200u32.to_le_bytes();
        extended[..4].copy_from_slice(&extended_header);
        assert_eq!(decode_discovery_datagram(&extended).unwrap(), block);
    }

    #[test]
    fn decode_rejects_short_bad_type_bad_length_and_oversized_headers() {
        let block = sample_block(0x43, "Bad Datagram");
        let wire = block.to_block();
        assert_eq!(wire[..4], DEVICE_BLOCK_HEADER.to_le_bytes());

        let err = decode_discovery_datagram(&wire[..0x100]).unwrap_err();
        assert_eq!(
            err,
            ProtoError::Truncated {
                expected: DEVICE_BLOCK_LEN,
                actual: 0x100
            }
        );

        let mut wrong_type = wire;
        wrong_type[3] = 0x02;
        assert_eq!(
            decode_discovery_datagram(&wrong_type).unwrap_err(),
            ProtoError::UnexpectedMessageType {
                expected: 1,
                actual: 2
            }
        );

        let mut short_declared = wire;
        short_declared[..4].copy_from_slice(&0x0100_0117u32.to_le_bytes());
        assert_eq!(
            decode_discovery_datagram(&short_declared).unwrap_err(),
            ProtoError::PayloadTooShort {
                msg_type: 1,
                min: 0x114,
                actual: 0x113
            }
        );

        let mut too_long_for_datagram = wire;
        too_long_for_datagram[..4].copy_from_slice(&0x0100_0120u32.to_le_bytes());
        assert_eq!(
            decode_discovery_datagram(&too_long_for_datagram).unwrap_err(),
            ProtoError::Truncated {
                expected: 0x120,
                actual: 0x118
            }
        );

        let mut zero_length = wire;
        // Type 0x01 with total_len 0 is below the minimum frame length.
        zero_length[..4].copy_from_slice(&0x0100_0000u32.to_le_bytes());
        assert!(matches!(
            decode_discovery_datagram(&zero_length).unwrap_err(),
            ProtoError::FrameTooShort { len: 0 }
        ));
        let mut max_plus_one = wire;
        // total_len 0x4c4b41 with type 0x01.
        max_plus_one[..4].copy_from_slice(&0x014c_4b41u32.to_le_bytes());
        assert!(matches!(
            decode_discovery_datagram(&max_plus_one).unwrap_err(),
            ProtoError::FrameTooLong { .. }
        ));
    }

    #[test]
    fn plan_joins_skips_loopback_and_down_and_dedups_interfaces() {
        let adapters = vec![
            AdapterAddr {
                name: "lo".to_string(),
                index: Some(1),
                ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
                is_loopback: true,
                is_up: true,
            },
            AdapterAddr {
                name: "lo".to_string(),
                index: Some(1),
                ip: IpAddr::V6(Ipv6Addr::LOCALHOST),
                is_loopback: true,
                is_up: true,
            },
            AdapterAddr {
                name: "down0".to_string(),
                index: Some(2),
                ip: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)),
                is_loopback: false,
                is_up: false,
            },
            AdapterAddr {
                name: "eth0".to_string(),
                index: Some(3),
                ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
                is_loopback: false,
                is_up: true,
            },
            AdapterAddr {
                name: "eth0".to_string(),
                index: Some(3),
                ip: IpAddr::V4(Ipv4Addr::new(169, 254, 1, 10)),
                is_loopback: false,
                is_up: true,
            },
            AdapterAddr {
                name: "eth0".to_string(),
                index: Some(3),
                ip: IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
                is_loopback: false,
                is_up: true,
            },
            AdapterAddr {
                name: "wlan0".to_string(),
                index: Some(4),
                ip: IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 2)),
                is_loopback: false,
                is_up: true,
            },
            AdapterAddr {
                name: "noindex0".to_string(),
                index: None,
                ip: IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
                is_loopback: false,
                is_up: true,
            },
            AdapterAddr {
                name: "noindex6".to_string(),
                index: None,
                ip: IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 3)),
                is_loopback: false,
                is_up: true,
            },
        ];
        let joins = plan_joins(&adapters, false);
        assert_eq!(
            joins,
            vec![
                JoinTarget::V4 {
                    interface: "eth0".to_string(),
                    addr: Ipv4Addr::new(192, 168, 1, 10)
                },
                JoinTarget::V6 {
                    interface: "eth0".to_string(),
                    index: 3
                },
                JoinTarget::V6 {
                    interface: "wlan0".to_string(),
                    index: 4
                },
                JoinTarget::V4 {
                    interface: "noindex0".to_string(),
                    addr: Ipv4Addr::new(172, 16, 0, 1)
                },
            ]
        );

        let with_loopback = plan_joins(&adapters[..2], true);
        assert_eq!(
            with_loopback,
            vec![
                JoinTarget::V4 {
                    interface: "lo".to_string(),
                    addr: Ipv4Addr::LOCALHOST
                },
                JoinTarget::V6 {
                    interface: "lo".to_string(),
                    index: 1
                },
            ]
        );
    }

    #[test]
    fn bind_rejects_invalid_config() {
        let config = UdpDiscoveryConfig {
            timeout: Duration::ZERO,
            ..UdpDiscoveryConfig::default()
        };
        assert!(UdpDiscovery::bind(config).is_err());
        let config = UdpDiscoveryConfig {
            max_datagrams_per_poll: 0,
            ..UdpDiscoveryConfig::default()
        };
        assert!(UdpDiscovery::bind(config).is_err());
    }

    #[test]
    fn udp_poll_decodes_valid_datagram_and_skips_invalid() {
        // Ephemeral loopback-only sockets: no multicast joins, no fixed port.
        let config = UdpDiscoveryConfig {
            port: 0,
            timeout: Duration::from_millis(50),
            max_datagrams_per_poll: 8,
            join_multicast: false,
            include_loopback: true,
        };
        let mut discovery = UdpDiscovery::bind(config).expect("bind discovery sockets");
        assert!(discovery.report().bound_v4);
        let addrs = discovery.local_addrs();
        let Some(v4_local) = addrs.iter().find(|addr| addr.is_ipv4()).copied() else {
            panic!("IPv4 discovery socket was not bound");
        };
        let target = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, v4_local.port()));

        let block = sample_block(0x77, "Loopback Phone");
        let wire = block.to_block();
        let sender = UdpSocket::bind("127.0.0.1:0").expect("bind sender");
        sender
            .set_write_timeout(Some(Duration::from_millis(500)))
            .expect("set write timeout");
        sender
            .send_to(&[0u8; 12], target)
            .expect("send invalid datagram");
        sender.send_to(&wire, target).expect("send valid datagram");
        let sender_addr = sender.local_addr().expect("sender address");

        let mut peers = PeerTable::new();
        let now = Instant::now();
        let mut events = Vec::new();
        // The datagram may be processed in one poll pass; allow retries in
        // case a datagram split across passes or the first poll races delivery.
        for _ in 0..5 {
            let batch = discovery.poll_into(&mut peers, now);
            if !batch.is_empty() {
                events = batch;
                break;
            }
        }
        assert_eq!(events.len(), 1, "expected exactly one valid event");
        let event = &events[0];
        assert_eq!(event.block, block);
        assert_eq!(event.source, sender_addr);
        assert_eq!(discovery.stats().datagrams_received, 2);
        assert_eq!(discovery.stats().datagrams_accepted, 1);
        assert_eq!(discovery.stats().datagrams_invalid, 1);

        let peer = peers
            .get(&crate::peer::Uid::new([0x77; 16]))
            .expect("peer merged");
        assert_eq!(peer.name, "Loopback Phone");
        assert_eq!(peer.category, 2);
        assert_eq!(peer.source, PeerSource::UDP);
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4699))
        );
    }

    #[test]
    fn run_udp_discovery_returns_immediately_when_pre_stopped() {
        let config = UdpDiscoveryConfig {
            port: 0,
            timeout: Duration::from_millis(50),
            max_datagrams_per_poll: 4,
            join_multicast: false,
            include_loopback: true,
        };
        let stop = AtomicBool::new(true);
        let mut called = false;
        let report = super::run_udp_discovery(config, &stop, |_event| {
            called = true;
        })
        .expect("bind discovery sockets");
        assert!(!called);
        assert!(report.bound_v4 || report.bound_v6);
        assert_eq!(report.joined, [] as [super::JoinedInterface; 0]);
    }

    #[test]
    fn udp_poll_receives_ipv6_loopback_datagram_when_available() {
        let config = UdpDiscoveryConfig {
            port: 0,
            timeout: Duration::from_millis(50),
            max_datagrams_per_poll: 4,
            join_multicast: false,
            include_loopback: true,
        };
        let mut discovery = UdpDiscovery::bind(config).expect("bind discovery sockets");
        let addrs = discovery.local_addrs();
        let Some(v6_local) = addrs.iter().find(|addr| addr.is_ipv6()).copied() else {
            return;
        };
        let target = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::LOCALHOST,
            v6_local.port(),
            0,
            0,
        ));
        let Ok(sender) = UdpSocket::bind("[::1]:0") else {
            return;
        };
        sender
            .set_write_timeout(Some(Duration::from_millis(500)))
            .expect("set write timeout");
        let block = sample_block(0x78, "IPv6 Loopback Phone");
        if sender.send_to(&block.to_block(), target).is_err() {
            return;
        }
        let sender_addr = sender.local_addr().expect("sender address");

        let mut peers = PeerTable::new();
        let now = Instant::now();
        let mut events = Vec::new();
        for _ in 0..5 {
            let batch = discovery.poll_into(&mut peers, now);
            if !batch.is_empty() {
                events = batch;
                break;
            }
        }
        assert_eq!(events.len(), 1, "expected one IPv6 event");
        assert_eq!(events[0].block, block);
        assert_eq!(events[0].source, sender_addr);
        let peer = peers
            .get(&crate::peer::Uid::new([0x78; 16]))
            .expect("IPv6 peer merged");
        let endpoint = peer.ipv6.expect("IPv6 endpoint stored");
        assert_eq!(*endpoint.ip(), Ipv6Addr::LOCALHOST);
        assert_eq!(endpoint.port(), 4699);
    }
}
