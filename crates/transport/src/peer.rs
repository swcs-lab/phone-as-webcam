//! Peer model and merge table for devices discovered over UDP, DNS-SD, or ADB.
//!
//! All discovery paths merge into a single [`Peer`] per 16-byte [`Uid`]. The
//! table is pure and synchronous: callers pass `now` explicitly so merge,
//! pruning, and removal behavior is deterministic and easy to test without
//! sockets or wall-clock access.
//!
//! # Merge precedence
//!
//! - **Device blocks** (UDP datagram, TCP 4697, session `0x01`) update
//!   `category` and replace `name` only when the incoming name is non-empty.
//!   A UDP source address is stored with the session port forced to `4699`.
//! - **DNS-SD** resolves an address and port for a UID. A resolved endpoint is
//!   authoritative: later UDP datagrams for the same UID (which hardcode port
//!   `4699`) never overwrite the DNS-SD address or port for that address
//!   family. DNS-SD supplies the placeholder category `7` and an empty name;
//!   later device blocks fill in the real name/category, and later DNS-SD
//!   events never downgrade an already-known name or real category.
//! - **ADB** adds `127.0.0.1:<local_port>` as the preferred local session
//!   endpoint and marks the peer as USB without dropping any direct endpoints
//!   or names learned from other sources.

use std::{
    collections::BTreeMap,
    fmt,
    net::{
        IpAddr,
        Ipv4Addr,
        Ipv6Addr,
        SocketAddr,
        SocketAddrV4,
        SocketAddrV6,
    },
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_proto::{
    uid_from_hex,
    uid_to_hex,
    DeviceBlock,
    ProtoError,
    DNSSD_CATEGORY,
    UID_LEN,
};

use crate::SESSION_PORT;

/// Number of ASCII hex characters in a rendered UID.
const UID_HEX_LEN: usize = UID_LEN * 2;
/// Source/priority counter value used for discovery-sourced peers.
const DISCOVERY_PRIORITY: u32 = 5;
/// Source/priority counter value used for ADB-sourced peers.
const ADB_PRIORITY: u32 = 1;

/// A 16-byte device identifier in raw wire byte order.
///
/// The wire bytes are kept exactly as received; DNS-SD instance names and the
/// UI-facing tag are the 32 uppercase hexadecimal characters produced by
/// [`Uid::to_hex`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Uid(pub [u8; UID_LEN]);

impl Uid {
    /// Wrap raw wire bytes.
    #[must_use]
    pub const fn new(bytes: [u8; UID_LEN]) -> Self {
        Self(bytes)
    }

    /// Borrow the raw wire bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; UID_LEN] {
        &self.0
    }

    /// Consume the wrapper and return the raw wire bytes.
    #[must_use]
    pub const fn into_bytes(self) -> [u8; UID_LEN] {
        self.0
    }

    /// Render the UID as 32 uppercase hexadecimal characters.
    #[must_use]
    pub fn to_hex(self) -> String {
        uid_to_hex(&self.0)
    }

    /// Parse exactly 32 ASCII hexadecimal characters (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidUidHex`] when the text is not exactly 32
    /// hexadecimal characters.
    pub fn from_hex(text: &str) -> Result<Self, ProtoError> {
        uid_from_hex(text).map(Self)
    }

    /// Parse the UID from the first 32 characters of a DNS-SD instance name or
    /// full service name (for example `0123...CDEF._iriunwebcam._tcp.local.`).
    ///
    /// Both uppercase and lowercase hex are accepted; the stored bytes are
    /// canonical regardless of case.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidUidHex`] when fewer than 32 characters are
    /// present or the first 32 bytes are not ASCII hexadecimal characters.
    pub fn from_dns_sd_fullname(fullname: &str) -> Result<Self, ProtoError> {
        let prefix = fullname
            .as_bytes()
            .get(..UID_HEX_LEN)
            .ok_or(ProtoError::InvalidUidHex)?;
        let text = std::str::from_utf8(prefix).map_err(|_| ProtoError::InvalidUidHex)?;
        Self::from_hex(text)
    }
}

impl From<[u8; UID_LEN]> for Uid {
    fn from(bytes: [u8; UID_LEN]) -> Self {
        Self(bytes)
    }
}

impl From<Uid> for [u8; UID_LEN] {
    fn from(uid: Uid) -> Self {
        uid.0
    }
}

impl fmt::Display for Uid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for Uid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Uid").field(&self.to_hex()).finish()
    }
}

/// Set of sources that have contributed information about a peer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PeerSource(u8);

impl PeerSource {
    /// No sources.
    pub const NONE: Self = Self(0);
    /// UDP multicast discovery on port 4698.
    pub const UDP: Self = Self(1 << 0);
    /// DNS-SD (`_iriunwebcam._tcp.local.`) resolution.
    pub const DNS_SD: Self = Self(1 << 1);
    /// ADB port-forwarded device discovery.
    pub const ADB: Self = Self(1 << 2);
    /// usbmuxd discovery (reserved for a later feature; no transport here).
    pub const USBMUXD: Self = Self(1 << 3);
    /// Every defined source bit.
    pub const ALL: Self = Self(0x0f);

    /// Raw bit representation.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Build a flag set from raw bits, ignoring undefined bits.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & Self::ALL.0)
    }

    /// Whether no source flag is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether every flag in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Whether any flag in `other` is set in `self`.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// Return the union of two flag sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Return the flags in `self` that are not in `other`.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Add all flags from `other`.
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Remove all flags in `other`.
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }
}

impl fmt::Debug for PeerSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names = Vec::new();
        if self.contains(Self::UDP) {
            names.push("UDP");
        }
        if self.contains(Self::DNS_SD) {
            names.push("DNS_SD");
        }
        if self.contains(Self::ADB) {
            names.push("ADB");
        }
        if self.contains(Self::USBMUXD) {
            names.push("USBMUXD");
        }
        f.write_str("[")?;
        for (index, name) in names.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            f.write_str(name)?;
        }
        f.write_str("]")
    }
}

/// Preferred session target for a [`Peer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionTarget {
    /// Direct TCP to the phone's session port (normally 4699).
    Direct(SocketAddr),
    /// ADB local port forward on `127.0.0.1`.
    Adb(SocketAddr),
}

impl SessionTarget {
    /// The socket address to connect to.
    #[must_use]
    pub const fn addr(self) -> SocketAddr {
        match self {
            Self::Direct(addr) | Self::Adb(addr) => addr,
        }
    }

    /// Whether this target uses an ADB local forward.
    #[must_use]
    pub const fn is_adb(self) -> bool {
        matches!(self, Self::Adb(_))
    }
}

/// A discovered peer device merged from all discovery sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// 16-byte device identifier.
    pub uid: Uid,
    /// Device name; empty until a device block supplies one.
    pub name: String,
    /// Device category (Android v2.9.7 reports `2`; DNS-SD placeholder is `7`).
    pub category: u16,
    /// Direct IPv4 session endpoint (address and resolved port).
    pub ipv4: Option<SocketAddrV4>,
    /// Direct IPv6 session endpoint (address and resolved port). Link-local
    /// endpoints keep their interface scope id.
    pub ipv6: Option<SocketAddrV6>,
    /// Whether [`Peer::ipv4`] came from DNS-SD resolution and must not be
    /// overwritten by UDP discovery.
    pub ipv4_from_dns_sd: bool,
    /// Whether [`Peer::ipv6`] came from DNS-SD resolution and must not be
    /// overwritten by UDP discovery.
    pub ipv6_from_dns_sd: bool,
    /// Local ADB forwarded session port on `127.0.0.1` (forwarded to phone 4699).
    pub adb_port: Option<u16>,
    /// usbmuxd device id for a Network connection (reserved; not used here).
    pub usbmuxd_device_id: Option<u32>,
    /// usbmuxd device id for a USB connection (reserved; not used here).
    pub usbmuxd_usb_device_id: Option<u32>,
    /// USB-like direct flag (set by ADB and preserved for usbmuxd USB peers).
    pub usb: bool,
    /// Sources that contributed to this peer.
    pub source: PeerSource,
    /// Connection stage/status (0 reset, 1 failure, 2 TCP connected,
    /// 3 authenticated/streaming, 4 passcode required).
    pub stage: u8,
    /// Failure/other counter (informational engine-compatible field).
    pub failure_count: u32,
    /// Source/priority counter (ADB = 1, discovery/usbmuxd = 5).
    pub priority: u32,
    /// Time of the most recent merge, when supplied by the caller.
    pub last_seen: Option<Instant>,
}

impl Peer {
    /// Create an empty peer record for `uid`.
    #[must_use]
    pub fn new(uid: Uid) -> Self {
        Self {
            uid,
            name: String::new(),
            category: 0,
            ipv4: None,
            ipv6: None,
            ipv4_from_dns_sd: false,
            ipv6_from_dns_sd: false,
            adb_port: None,
            usbmuxd_device_id: None,
            usbmuxd_usb_device_id: None,
            usb: false,
            source: PeerSource::NONE,
            stage: 0,
            failure_count: 0,
            priority: 0,
            last_seen: None,
        }
    }

    /// Iterate direct endpoints in preference order: IPv4, then IPv6.
    pub fn direct_addrs(&self) -> impl Iterator<Item = SocketAddr> + '_ {
        self.ipv4
            .map(SocketAddr::V4)
            .into_iter()
            .chain(self.ipv6.map(SocketAddr::V6))
    }

    /// Preferred direct endpoint: IPv4 when present, otherwise IPv6.
    #[must_use]
    pub fn direct_addr(&self) -> Option<SocketAddr> {
        self.ipv4
            .map(SocketAddr::V4)
            .or_else(|| self.ipv6.map(SocketAddr::V6))
    }

    /// ADB local session endpoint `127.0.0.1:<adb_port>`, when present.
    #[must_use]
    pub fn adb_addr(&self) -> Option<SocketAddr> {
        self.adb_port
            .map(|port| SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)))
    }

    /// Preferred session target.
    ///
    /// Follows the documented transport order minus usbmuxd (which this crate
    /// does not implement): an ADB local forward wins over direct TCP. A peer
    /// that only carries usbmuxd ids and no direct endpoint returns `None`.
    #[must_use]
    pub fn session_target(&self) -> Option<SessionTarget> {
        self.adb_addr()
            .map(SessionTarget::Adb)
            .or_else(|| self.direct_addr().map(SessionTarget::Direct))
    }

    /// Convenience wrapper around [`Peer::session_target`] returning only the
    /// socket address.
    #[must_use]
    pub fn session_addr(&self) -> Option<SocketAddr> {
        self.session_target().map(SessionTarget::addr)
    }

    /// Whether the peer should be treated as a USB link (ADB forward or
    /// usbmuxd USB device).
    #[must_use]
    pub fn is_usb_link(&self) -> bool {
        self.adb_port.is_some() || self.usbmuxd_usb_device_id.is_some() || self.usb
    }

    fn has_other_references(&self) -> bool {
        !self.source.is_empty()
            || self.adb_port.is_some()
            || self.usbmuxd_device_id.is_some()
            || self.usbmuxd_usb_device_id.is_some()
    }
}

/// Direct endpoint address with IPv4-mapped IPv6 normalized to IPv4.
enum EndpointAddr {
    V4(Ipv4Addr),
    V6 {
        ip: Ipv6Addr,
        flowinfo: u32,
        scope_id: u32,
    },
}

fn canonical_endpoint(addr: SocketAddr) -> EndpointAddr {
    match addr {
        SocketAddr::V4(v4) => EndpointAddr::V4(*v4.ip()),
        SocketAddr::V6(v6) => {
            if let Some(mapped) = v6.ip().to_ipv4_mapped() {
                EndpointAddr::V4(mapped)
            } else {
                EndpointAddr::V6 {
                    ip: *v6.ip(),
                    flowinfo: v6.flowinfo(),
                    scope_id: v6.scope_id(),
                }
            }
        }
    }
}

/// Merge table of discovered peers keyed by [`Uid`], ordered by UID.
#[derive(Debug, Clone, Default)]
pub struct PeerTable {
    peers: BTreeMap<Uid, Peer>,
}

impl PeerTable {
    /// Create an empty peer table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of peers in the table.
    #[must_use]
    pub fn len(&self) -> usize {
        self.peers.len()
    }

    /// Whether the table holds no peers.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }

    /// Look up a peer by UID.
    #[must_use]
    pub fn get(&self, uid: &Uid) -> Option<&Peer> {
        self.peers.get(uid)
    }

    /// Mutably look up a peer by UID.
    #[must_use]
    pub fn get_mut(&mut self, uid: &Uid) -> Option<&mut Peer> {
        self.peers.get_mut(uid)
    }

    /// Whether a peer with this UID exists.
    #[must_use]
    pub fn contains(&self, uid: &Uid) -> bool {
        self.peers.contains_key(uid)
    }

    /// Iterate peers in ascending UID order.
    pub fn iter(&self) -> impl Iterator<Item = &Peer> {
        self.peers.values()
    }

    /// Remove every peer.
    pub fn clear(&mut self) {
        self.peers.clear();
    }

    /// Insert or update a peer from a UDP discovery device block.
    ///
    /// This is for blocks received from the port-4698 multicast socket.
    /// `source_addr` is the datagram's source address; its port is ignored and
    /// the direct session port is forced to `4699` (IPv4-mapped IPv6 sources
    /// are normalized to IPv4). For IPv6 sources the flow info and scope id are
    /// preserved. If the matching address family endpoint was already resolved
    /// via DNS-SD, it is left untouched so the DNS-SD address/port is never
    /// clobbered.
    ///
    /// For session `0x01` frames or raw TCP 4697 blocks (metadata updates for
    /// an already discovered peer, with no UDP source address), use
    /// [`PeerTable::update_device_metadata`] instead.
    pub fn upsert_device_block(
        &mut self,
        source_addr: SocketAddr,
        block: &DeviceBlock,
        now: Instant,
    ) -> &Peer {
        let uid = Uid::new(block.uid);
        let peer = self.peers.entry(uid).or_insert_with(|| {
            let mut fresh = Peer::new(uid);
            fresh.priority = DISCOVERY_PRIORITY;
            fresh
        });
        peer.category = block.category;
        if !block.name.is_empty() {
            peer.name.clone_from(&block.name);
        }
        match canonical_endpoint(source_addr) {
            EndpointAddr::V4(ip) => {
                if !peer.ipv4_from_dns_sd {
                    peer.ipv4 = Some(SocketAddrV4::new(ip, SESSION_PORT));
                }
            }
            EndpointAddr::V6 {
                ip,
                flowinfo,
                scope_id,
            } => {
                if !peer.ipv6_from_dns_sd {
                    peer.ipv6 = Some(SocketAddrV6::new(ip, SESSION_PORT, flowinfo, scope_id));
                }
            }
        }
        peer.source.insert(PeerSource::UDP);
        if !peer.source.contains(PeerSource::ADB) {
            peer.priority = DISCOVERY_PRIORITY;
        }
        peer.last_seen = Some(now);
        peer
    }

    /// Insert or update a peer from a DNS-SD resolution.
    ///
    /// `addr` supplies the address family (and, for IPv6, the scope id); the
    /// endpoint is stored as `addr.ip():port` with the DNS-SD-resolved `port`
    /// (callers must supply a non-zero port; the `dns_sd` module filters zero
    /// ports). IPv4-mapped IPv6 addresses are normalized to IPv4. The resolved
    /// endpoint is marked as authoritative so later UDP datagrams cannot
    /// overwrite its port or address. New peers get the placeholder category
    /// `7` and an empty name; existing names and real categories are preserved.
    pub fn merge_dns_sd(&mut self, uid: Uid, addr: SocketAddr, port: u16, now: Instant) -> &Peer {
        let existed = self.peers.contains_key(&uid);
        let peer = self.peers.entry(uid).or_insert_with(|| {
            let mut fresh = Peer::new(uid);
            fresh.category = DNSSD_CATEGORY;
            fresh.priority = DISCOVERY_PRIORITY;
            fresh
        });
        if existed && (peer.category == 0 || peer.category == DNSSD_CATEGORY) {
            peer.category = DNSSD_CATEGORY;
        }
        match canonical_endpoint(addr) {
            EndpointAddr::V4(ip) => {
                peer.ipv4 = Some(SocketAddrV4::new(ip, port));
                peer.ipv4_from_dns_sd = true;
            }
            EndpointAddr::V6 {
                ip,
                flowinfo,
                scope_id,
            } => {
                peer.ipv6 = Some(SocketAddrV6::new(ip, port, flowinfo, scope_id));
                peer.ipv6_from_dns_sd = true;
            }
        }
        peer.source.insert(PeerSource::DNS_SD);
        if !peer.source.contains(PeerSource::ADB) {
            peer.priority = DISCOVERY_PRIORITY;
        }
        peer.last_seen = Some(now);
        peer
    }

    /// Update name/category metadata for an existing peer without touching its
    /// endpoints, ports, stage, or source flags.
    ///
    /// Intended for session `0x01` frames (and raw 0x118 blocks fetched over
    /// ADB/usbmuxd 4697) after discovery has created the peer. `category` is
    /// always applied; `name` replaces the stored name only when non-empty.
    /// `last_seen` is refreshed to `now`. Returns `None` when no peer with
    /// `uid` exists.
    pub fn update_device_metadata(
        &mut self,
        uid: Uid,
        category: u16,
        name: &str,
        now: Instant,
    ) -> Option<&Peer> {
        let peer = self.peers.get_mut(&uid)?;
        peer.category = category;
        if !name.is_empty() {
            peer.name.clear();
            peer.name.push_str(name);
        }
        peer.last_seen = Some(now);
        Some(peer)
    }

    /// Insert or update a peer from the ADB watcher.
    ///
    /// Sets `127.0.0.1:<local_port>` as the ADB session endpoint, marks the
    /// peer as USB, and records the ADB source. `category` is applied; `name`
    /// replaces the stored name only when it is `Some` and non-empty.
    pub fn merge_adb(
        &mut self,
        uid: Uid,
        category: u16,
        name: Option<&str>,
        local_port: u16,
        now: Instant,
    ) -> &Peer {
        let peer = self.peers.entry(uid).or_insert_with(|| Peer::new(uid));
        peer.category = category;
        if let Some(new_name) = name {
            if !new_name.is_empty() {
                peer.name.clear();
                peer.name.push_str(new_name);
            }
        }
        peer.adb_port = Some(local_port);
        peer.usb = true;
        peer.source.insert(PeerSource::ADB);
        peer.priority = ADB_PRIORITY;
        peer.last_seen = Some(now);
        peer
    }

    /// Update the connection stage (conventionally 0..=4) of an existing peer.
    pub fn set_stage(&mut self, uid: &Uid, stage: u8) -> Option<&Peer> {
        let peer = self.peers.get_mut(uid)?;
        peer.stage = stage;
        Some(peer)
    }

    /// Remove a peer unconditionally.
    pub fn remove(&mut self, uid: &Uid) -> Option<Peer> {
        self.peers.remove(uid)
    }

    /// Clear DNS-SD-resolved endpoints.
    ///
    /// When `addr` is `Some`, only the address family of `addr` is cleared (if
    /// that family's endpoint was DNS-SD-resolved). When `None`, every
    /// DNS-SD-resolved endpoint is cleared. The `DNS_SD` source flag is dropped
    /// once no resolved endpoint remains, and the whole peer is removed and
    /// returned when nothing else references it.
    pub fn remove_dns_sd(&mut self, uid: &Uid, addr: Option<IpAddr>) -> Option<Peer> {
        let peer = self.peers.get_mut(uid)?;
        let clear_v4 = addr.is_none_or(|ip| ip.is_ipv4());
        let clear_v6 = addr.is_none_or(|ip| ip.is_ipv6());
        if clear_v4 && peer.ipv4_from_dns_sd {
            peer.ipv4 = None;
            peer.ipv4_from_dns_sd = false;
        }
        if clear_v6 && peer.ipv6_from_dns_sd {
            peer.ipv6 = None;
            peer.ipv6_from_dns_sd = false;
        }
        if !peer.ipv4_from_dns_sd && !peer.ipv6_from_dns_sd {
            peer.source.remove(PeerSource::DNS_SD);
        }
        if peer.has_other_references() {
            None
        } else {
            self.peers.remove(uid)
        }
    }

    /// Clear a peer's ADB local endpoint and USB flag.
    ///
    /// Other discovery data (direct endpoints, name, category) is preserved.
    /// The whole peer is removed and returned when no other source references
    /// it.
    pub fn remove_adb(&mut self, uid: &Uid) -> Option<Peer> {
        let peer = self.peers.get_mut(uid)?;
        peer.adb_port = None;
        peer.source.remove(PeerSource::ADB);
        peer.usb = peer.usbmuxd_usb_device_id.is_some();
        if peer.has_other_references() {
            if peer.priority == ADB_PRIORITY && !peer.source.is_empty() {
                peer.priority = DISCOVERY_PRIORITY;
            }
            None
        } else {
            self.peers.remove(uid)
        }
    }

    /// Remove peers whose `last_seen` is older than `max_age` relative to
    /// `now`, returning them in UID order.
    ///
    /// Peers with no recorded `last_seen` are never pruned.
    pub fn prune(&mut self, now: Instant, max_age: Duration) -> Vec<Peer> {
        let stale: Vec<Uid> = self
            .peers
            .iter()
            .filter(|(_, peer)| {
                peer.last_seen
                    .is_some_and(|seen| now.saturating_duration_since(seen) > max_age)
            })
            .map(|(uid, _)| *uid)
            .collect();
        stale
            .into_iter()
            .filter_map(|uid| self.peers.remove(&uid))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::assert_is_empty)]

    use std::{
        net::{
            IpAddr,
            Ipv4Addr,
            Ipv6Addr,
            SocketAddr,
            SocketAddrV4,
            SocketAddrV6,
        },
        time::{
            Duration,
            Instant,
        },
    };

    use phone_as_webcam_proto::{
        DeviceBlock,
        ProtoError,
        DNSSD_CATEGORY,
    };

    use super::{
        PeerSource,
        PeerTable,
        SessionTarget,
        Uid,
    };

    fn uid(seed: u8) -> Uid {
        Uid([seed; 16])
    }

    fn udp_v4(ip: [u8; 4], port: u16) -> SocketAddr {
        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip), port))
    }

    fn v6(ip: Ipv6Addr, port: u16, scope_id: u32) -> SocketAddr {
        SocketAddr::V6(SocketAddrV6::new(ip, port, 0, scope_id))
    }

    #[test]
    fn uid_hex_and_dns_sd_fullname_roundtrip() {
        let raw = [
            0x00, 0x01, 0x0f, 0x10, 0x7f, 0x80, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76,
            0x54, 0x32,
        ];
        let parsed = Uid::new(raw);
        let hex = parsed.to_hex();
        assert_eq!(hex, "00010F107F80ABCDEFFEDCBA98765432");
        assert_eq!(Uid::from_hex(&hex).unwrap(), parsed);
        assert_eq!(Uid::from_hex(&hex.to_ascii_lowercase()).unwrap(), parsed);
        assert_eq!(format!("{parsed}"), hex);

        let fullname = format!("{hex}._iriunwebcam._tcp.local.");
        assert_eq!(Uid::from_dns_sd_fullname(&fullname).unwrap(), parsed);
        let lower = format!("{}._iriunwebcam._tcp.local.", hex.to_ascii_lowercase());
        assert_eq!(Uid::from_dns_sd_fullname(&lower).unwrap(), parsed);
        assert_eq!(Uid::from_dns_sd_fullname(&lower).unwrap().to_hex(), hex);
        assert_eq!(Uid::from_dns_sd_fullname(&hex).unwrap(), parsed);
    }

    #[test]
    fn uid_hex_rejects_invalid_input() {
        let short = "00010F107F80ABCDEFFEDCBA9876543";
        assert_eq!(
            Uid::from_dns_sd_fullname(short).unwrap_err(),
            ProtoError::InvalidUidHex
        );
        let non_hex = "00010F107F80ABCDEFFEDCBA9876543G._iriunwebcam._tcp.local.";
        assert_eq!(
            Uid::from_dns_sd_fullname(non_hex).unwrap_err(),
            ProtoError::InvalidUidHex
        );
        assert_eq!(Uid::from_hex("").unwrap_err(), ProtoError::InvalidUidHex);
        assert_eq!(
            Uid::from_hex("00010F107F80ABCDEFFEDCBA987654321").unwrap_err(),
            ProtoError::InvalidUidHex
        );
        // Non-ASCII prefix is rejected without panicking on UTF-8 boundaries.
        let unicode = "é0123456789ABCDEF0123456789ABCDEF";
        assert_eq!(
            Uid::from_dns_sd_fullname(unicode).unwrap_err(),
            ProtoError::InvalidUidHex
        );
    }

    #[test]
    fn peer_source_flags_behave_as_bitset() {
        let mut flags = PeerSource::UDP;
        assert!(flags.contains(PeerSource::UDP));
        assert!(!flags.contains(PeerSource::ADB));
        flags.insert(PeerSource::ADB);
        assert!(flags.contains(PeerSource::UDP.union(PeerSource::ADB)));
        assert!(flags.intersects(PeerSource::ADB.union(PeerSource::DNS_SD)));
        assert_eq!(flags.difference(PeerSource::ADB), PeerSource::UDP);
        flags.remove(PeerSource::UDP);
        assert_eq!(flags, PeerSource::ADB);
        assert!(PeerSource::from_bits(0xff).contains(PeerSource::ALL));
        assert!(PeerSource::NONE.is_empty());
        assert_eq!(PeerSource::UDP.bits(), 1);
        assert_eq!(
            format!("{:?}", PeerSource::UDP.union(PeerSource::DNS_SD)),
            "[UDP, DNS_SD]"
        );
    }

    #[test]
    fn udp_device_block_populates_peer_and_forces_port_4699() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x11);
        let block = DeviceBlock::android(id.0, "Synthetic Phone");
        let peer = table
            .upsert_device_block(udp_v4([192, 168, 1, 20], 55555), &block, now)
            .clone();
        assert_eq!(peer.uid, id);
        assert_eq!(peer.name, "Synthetic Phone");
        assert_eq!(peer.category, 2);
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), 4699))
        );
        assert!(peer.ipv6.is_none());
        assert_eq!(peer.source, PeerSource::UDP);
        assert!(!peer.usb);
        assert_eq!(peer.last_seen, Some(now));
        assert_eq!(peer.stage, 0);
        assert_eq!(
            peer.session_target(),
            Some(SessionTarget::Direct(udp_v4([192, 168, 1, 20], 4699)))
        );
        assert_eq!(table.len(), 1);
        assert_eq!(table.get(&id), Some(&peer));
    }

    #[test]
    fn udp_ipv6_source_preserves_scope_id_and_forces_port() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x22);
        let block = DeviceBlock::android(id.0, "IPv6 Phone");
        let link_local = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x1234);
        table.upsert_device_block(v6(link_local, 60000, 7), &block, now);
        let peer = table.get(&id).unwrap();
        let endpoint = peer.ipv6.unwrap();
        assert_eq!(*endpoint.ip(), link_local);
        assert_eq!(endpoint.port(), 4699);
        assert_eq!(endpoint.scope_id(), 7);
        assert!(peer.ipv4.is_none());
        assert_eq!(
            peer.session_target(),
            Some(SessionTarget::Direct(SocketAddr::V6(endpoint)))
        );
    }

    #[test]
    fn device_block_updates_category_and_keeps_name_when_new_name_empty() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x33);
        let first = DeviceBlock::new(id.0, 2, 2, "Original Phone");
        table.upsert_device_block(udp_v4([10, 0, 0, 5], 1000), &first, now);

        let second = DeviceBlock::new(id.0, 3, 2, "");
        table.upsert_device_block(udp_v4([10, 0, 0, 6], 2000), &second, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(peer.name, "Original Phone");
        assert_eq!(peer.category, 3);
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 6), 4699))
        );

        let third = DeviceBlock::new(id.0, 2, 2, "Renamed Phone");
        table.upsert_device_block(udp_v4([10, 0, 0, 7], 3000), &third, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(peer.name, "Renamed Phone");
        assert_eq!(peer.category, 2);
        assert_eq!(peer.source, PeerSource::UDP);
    }

    #[test]
    fn metadata_update_changes_name_and_category_without_touching_endpoints() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x3a);
        table.merge_dns_sd(id, udp_v4([10, 10, 0, 4], 5353), 4711, now);
        table.update_device_metadata(id, 2, "Session Name", now);
        let peer = table.get(&id).unwrap();
        assert_eq!(peer.name, "Session Name");
        assert_eq!(peer.category, 2);
        assert_eq!(peer.ipv4.unwrap().port(), 4711);
        assert_eq!(peer.source, PeerSource::DNS_SD);

        // Empty name keeps the previous non-empty name; category still updates.
        table.update_device_metadata(id, 5, "", now);
        let peer = table.get(&id).unwrap();
        assert_eq!(peer.name, "Session Name");
        assert_eq!(peer.category, 5);
        assert_eq!(peer.ipv4.unwrap().port(), 4711);
        assert!(table
            .update_device_metadata(uid(0xfe), 2, "Nope", now)
            .is_none());

        // A UDP block from an IPv4-mapped IPv6 source is normalized to IPv4.
        let id2 = uid(0x3b);
        let block2 = DeviceBlock::android(id2.0, "Mapped");
        let mapped = SocketAddr::V6(SocketAddrV6::new(
            Ipv4Addr::new(192, 168, 10, 7).to_ipv6_mapped(),
            44444,
            0,
            0,
        ));
        table.upsert_device_block(mapped, &block2, now);
        let peer2 = table.get(&id2).unwrap();
        assert_eq!(
            peer2.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(192, 168, 10, 7), 4699))
        );
        assert!(peer2.ipv6.is_none());
    }

    #[test]
    fn dns_sd_new_peer_uses_placeholder_category_and_resolved_port() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x44);
        let peer = table.merge_dns_sd(id, udp_v4([10, 0, 0, 9], 5353), 4710, now);
        assert_eq!(peer.category, DNSSD_CATEGORY);
        assert_eq!(peer.category, 7);
        assert_eq!(peer.name, "");
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 9), 4710))
        );
        assert!(peer.ipv4_from_dns_sd);
        assert!(!peer.ipv6_from_dns_sd);
        assert_eq!(peer.source, PeerSource::DNS_SD);
        assert_eq!(peer.last_seen, Some(now));
        assert_eq!(peer.session_addr(), Some(udp_v4([10, 0, 0, 9], 4710)));
    }

    #[test]
    fn dns_sd_port_and_address_are_not_clobbered_by_later_udp_datagrams() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x55);
        table.merge_dns_sd(id, udp_v4([192, 168, 5, 10], 5353), 4710, now);

        let block = DeviceBlock::android(id.0, "Phone");
        // UDP forces 4699, but the DNS-SD endpoint must stay authoritative.
        table.upsert_device_block(udp_v4([192, 168, 5, 10], 40000), &block, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(192, 168, 5, 10), 4710))
        );
        assert!(peer.ipv4_from_dns_sd);
        assert_eq!(peer.name, "Phone");
        assert_eq!(peer.category, 2);
        assert_eq!(peer.source, PeerSource::UDP.union(PeerSource::DNS_SD));

        // A UDP datagram from another address still must not replace it.
        table.upsert_device_block(udp_v4([192, 168, 5, 77], 40001), &block, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(192, 168, 5, 10), 4710))
        );
    }

    #[test]
    fn dns_sd_keeps_existing_name_and_real_category_and_preserves_per_family_ports() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x66);
        let block = DeviceBlock::android(id.0, "Real Name");
        table.upsert_device_block(udp_v4([10, 1, 1, 2], 1234), &block, now);

        table.merge_dns_sd(id, udp_v4([10, 1, 1, 2], 0), 4720, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(peer.name, "Real Name");
        assert_eq!(peer.category, 2);
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(10, 1, 1, 2), 4720))
        );

        let link_local = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x0042);
        table.merge_dns_sd(id, v6(link_local, 0, 9), 4721, now);
        // A later UDP IPv4 datagram must leave both resolved endpoints alone.
        table.upsert_device_block(udp_v4([10, 1, 1, 2], 9999), &block, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(10, 1, 1, 2), 4720))
        );
        let endpoint6 = peer.ipv6.unwrap();
        assert_eq!(*endpoint6.ip(), link_local);
        assert_eq!(endpoint6.port(), 4721);
        assert_eq!(endpoint6.scope_id(), 9);
        assert!(peer.ipv4_from_dns_sd && peer.ipv6_from_dns_sd);
    }

    #[test]
    fn dns_sd_only_peer_is_removed_when_service_removed() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x77);
        let addr = udp_v4([10, 2, 2, 2], 5353);
        table.merge_dns_sd(id, addr, 4699, now);
        assert!(table.remove_dns_sd(&id, Some(addr.ip())).is_some());
        assert!(table.is_empty());

        // Removing a family that is not resolved leaves the DNS-SD entry intact.
        table.merge_dns_sd(id, addr, 4699, now);
        assert!(table
            .remove_dns_sd(&id, Some(IpAddr::V6(Ipv6Addr::LOCALHOST)))
            .is_none());
        assert!(table.get(&id).is_some());
        assert_eq!(table.get(&id).unwrap().source, PeerSource::DNS_SD);
    }

    #[test]
    fn merged_udp_and_dns_sd_peer_survives_dns_sd_removal_and_falls_back_to_udp() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x88);
        let addr = udp_v4([10, 3, 3, 3], 5353);
        let block = DeviceBlock::android(id.0, "Both");
        table.merge_dns_sd(id, addr, 4701, now);
        table.upsert_device_block(udp_v4([10, 3, 3, 3], 55555), &block, now);
        assert!(table.remove_dns_sd(&id, None).is_none());
        let peer = table.get(&id).unwrap();
        assert!(peer.ipv4.is_none());
        assert!(!peer.ipv4_from_dns_sd);
        assert_eq!(peer.source, PeerSource::UDP);
        assert_eq!(peer.name, "Both");

        // The next UDP advertisement re-populates the direct endpoint at 4699.
        table.upsert_device_block(udp_v4([10, 3, 3, 3], 55556), &block, now);
        assert_eq!(
            table.get(&id).unwrap().ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(10, 3, 3, 3), 4699))
        );
    }

    #[test]
    fn adb_merge_sets_usb_and_session_target_without_losing_direct_data() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x99);
        let block = DeviceBlock::android(id.0, "USB Phone");
        table.upsert_device_block(udp_v4([192, 168, 0, 8], 44444), &block, now);

        table.merge_adb(id, 2, Some("USB Phone Renamed"), 4601, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(peer.adb_port, Some(4601));
        assert_eq!(
            peer.adb_addr(),
            Some(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4601)))
        );
        assert!(peer.usb);
        assert!(peer.is_usb_link());
        assert_eq!(peer.name, "USB Phone Renamed");
        assert_eq!(peer.category, 2);
        assert_eq!(peer.source, PeerSource::UDP.union(PeerSource::ADB));
        assert_eq!(
            peer.session_target(),
            Some(SessionTarget::Adb(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::LOCALHOST,
                4601
            ))))
        );
        assert_eq!(peer.direct_addr(), Some(udp_v4([192, 168, 0, 8], 4699)));

        // Empty/absent name must not wipe a known name.
        table.merge_adb(id, 2, Some(""), 4603, now);
        table.merge_adb(id, 2, None, 4605, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(peer.name, "USB Phone Renamed");
        assert_eq!(peer.adb_port, Some(4605));

        // Removing ADB keeps the UDP-discovered peer and clears the USB flag.
        assert!(table.remove_adb(&id).is_none());
        let peer = table.get(&id).unwrap();
        assert!(peer.adb_port.is_none());
        assert!(!peer.usb);
        assert!(!peer.is_usb_link());
        assert_eq!(peer.source, PeerSource::UDP);
        assert_eq!(
            peer.session_target(),
            Some(SessionTarget::Direct(udp_v4([192, 168, 0, 8], 4699)))
        );
    }

    #[test]
    fn adb_only_peer_is_removed_on_adb_removal() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0xaa);
        table.merge_adb(id, 2, Some("Only USB"), 4601, now);
        assert_eq!(table.len(), 1);
        let removed = table.remove_adb(&id).expect("ADB-only peer removed");
        assert_eq!(removed.name, "Only USB");
        assert!(removed.adb_port.is_none());
        assert!(removed.source.is_empty());
        assert!(table.is_empty());
        assert!(table.remove_adb(&id).is_none());
    }

    #[test]
    fn session_target_prefers_adb_then_ipv4_then_ipv6() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0xbb);
        let link_local = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x00aa);
        let addr6 = v6(link_local, 4699, 3);
        table.merge_dns_sd(id, addr6, 4699, now);
        let peer = table.get(&id).unwrap();
        assert_eq!(peer.session_target(), Some(SessionTarget::Direct(addr6)));

        table.merge_dns_sd(id, udp_v4([10, 4, 4, 4], 5353), 4700, now);
        let peer = table.get(&id).unwrap();
        let direct = peer.direct_addr().unwrap();
        assert_eq!(direct, udp_v4([10, 4, 4, 4], 4700));
        let collected: Vec<SocketAddr> = peer.direct_addrs().collect();
        assert_eq!(collected, vec![direct, addr6]);

        table.merge_adb(id, 2, None, 4601, now);
        assert_eq!(
            table.get(&id).unwrap().session_target(),
            Some(SessionTarget::Adb(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::LOCALHOST,
                4601
            ))))
        );

        let um = uid(0xcc);
        let mut peer = super::Peer::new(um);
        peer.usbmuxd_device_id = Some(4);
        peer.source.insert(PeerSource::USBMUXD);
        assert!(peer.session_target().is_none());

        let mut peer2 = super::Peer::new(um);
        peer2.usbmuxd_usb_device_id = Some(5);
        peer2.source.insert(PeerSource::USBMUXD);
        assert!(peer2.is_usb_link());
        assert!(peer2.session_target().is_none());
    }

    #[test]
    fn set_stage_and_remove_and_prune_behave_deterministically() {
        let mut table = PeerTable::new();
        let base = Instant::now();
        let older = uid(0x01);
        let newer = uid(0x02);
        let never_seen = uid(0x03);
        let block_older = DeviceBlock::android(older.0, "Older");
        let block_newer = DeviceBlock::android(newer.0, "Newer");
        table.upsert_device_block(udp_v4([10, 0, 0, 1], 1), &block_older, base);
        table.upsert_device_block(
            udp_v4([10, 0, 0, 2], 1),
            &block_newer,
            base + Duration::from_secs(8),
        );
        table.peers.insert(never_seen, super::Peer::new(never_seen));

        let stages: Vec<Uid> = table.iter().map(|p| p.uid).collect();
        assert_eq!(stages, vec![older, newer, never_seen]);
        assert_eq!(table.set_stage(&newer, 2).unwrap().stage, 2);
        assert!(table.set_stage(&uid(0xff), 2).is_none());

        let removed = table.prune(base + Duration::from_secs(10), Duration::from_secs(5));
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].uid, older);
        assert_eq!(table.len(), 2);
        assert!(table.contains(&newer));
        assert!(table.contains(&never_seen));

        let removed_newer = table.remove(&newer).unwrap();
        assert_eq!(removed_newer.name, "Newer");
        assert!(!table.contains(&newer));
        table.clear();
        assert!(table.is_empty());
        assert_eq!(table.iter().count(), 0);
    }
}
