//! DNS-SD discovery of the compatibility service type
//! `_iriunwebcam._tcp.local.` via `mdns-sd`.
//!
//! Compatible phones advertise their 16-byte UID as 32 uppercase hex characters
//! in the service instance name, with the real session port in the SRV record
//! (normally 4699). Resolved services are converted into [`DnsSdEvent`] values
//! and merged into a [`PeerTable`] with [`apply_dns_sd_event`], which preserves
//! the DNS-SD-resolved port/address against later UDP datagrams.
//!
//! The DNS-SD service name is a fixed wire identifier required for compatibility
//! with existing peers; the rest of this project is independent clean-room code.
//!
//! # Example
//!
//! ```no_run
//! use std::time::{Duration, Instant};
//! use phone_as_webcam_transport::{DnsSdBrowser, PeerTable};
//!
//! # fn main() -> Result<(), phone_as_webcam_transport::TransportError> {
//! let mut browser = DnsSdBrowser::start()?;
//! let mut peers = PeerTable::new();
//! // Poll until stopped: each call waits up to the timeout for one event.
//! if browser.recv_timeout(Duration::from_millis(250))?.is_some() {
//!     // Use poll_into in a loop to merge directly; shown here for brevity.
//! }
//! let _ = browser.poll_into(&mut peers, Duration::from_millis(250), Instant::now())?;
//! browser.shutdown()?;
//! # Ok(())
//! # }
//! ```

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

use mdns_sd::{
    Receiver,
    RecvTimeoutError,
    ResolvedService,
    ScopedIp,
    ServiceDaemon,
    ServiceEvent,
    TryRecvError,
};
use phone_as_webcam_proto::ProtoError;

use crate::{
    error::{
        TransportError,
        TransportResult,
    },
    peer::{
        PeerTable,
        Uid,
    },
};

/// Fixed DNS-SD service type used for wire compatibility with compatible peers.
pub const SERVICE_TYPE: &str = "_iriunwebcam._tcp.local.";
/// Upper bound for waiting on the mdns-sd daemon shutdown confirmation.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);

/// Parse the device UID from a DNS-SD service fullname or instance name.
///
/// The first 32 characters must be ASCII hexadecimal (case-insensitive); any
/// suffix (for example `._iriunwebcam._tcp.local.`) is ignored.
///
/// # Errors
///
/// Returns [`ProtoError::InvalidUidHex`] when the fullname is shorter than 32
/// characters or its first 32 bytes are not hexadecimal characters.
pub fn uid_from_service_fullname(fullname: &str) -> Result<Uid, ProtoError> {
    Uid::from_dns_sd_fullname(fullname)
}

/// A DNS-SD update that can be merged into a [`PeerTable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsSdEvent {
    /// A service was resolved (or updated) with a port and one or more
    /// addresses. IPv6 link-local addresses carry their interface scope id.
    Resolved {
        /// Device UID parsed from the first 32 hex characters of the name.
        uid: Uid,
        /// Resolved service port (normally 4699).
        port: u16,
        /// Resolved socket addresses, deduplicated and sorted.
        addresses: Vec<SocketAddr>,
    },
    /// A service instance was removed from the browse results.
    Removed {
        /// Device UID parsed from the first 32 hex characters of the name.
        uid: Uid,
    },
}

fn scoped_ip_to_socket_addr(ip: &ScopedIp, port: u16) -> Option<SocketAddr> {
    match ip {
        ScopedIp::V4(v4) => Some(SocketAddr::V4(SocketAddrV4::new(*v4.addr(), port))),
        ScopedIp::V6(v6) => Some(SocketAddr::V6(SocketAddrV6::new(
            *v6.addr(),
            port,
            0,
            v6.scope_id().index,
        ))),
        _ => None,
    }
}

fn resolve_event(
    fullname: &str,
    port: u16,
    addresses: impl IntoIterator<Item = SocketAddr>,
) -> Option<DnsSdEvent> {
    if port == 0 {
        return None;
    }
    let uid = uid_from_service_fullname(fullname).ok()?;
    let mut addresses: Vec<SocketAddr> = addresses.into_iter().collect();
    addresses.sort_unstable();
    addresses.dedup();
    if addresses.is_empty() {
        return None;
    }
    Some(DnsSdEvent::Resolved {
        uid,
        port,
        addresses,
    })
}

fn resolved_to_event(resolved: &ResolvedService) -> Option<DnsSdEvent> {
    let addresses = resolved
        .addresses
        .iter()
        .filter_map(|ip| scoped_ip_to_socket_addr(ip, resolved.port));
    resolve_event(&resolved.fullname, resolved.port, addresses)
}

/// Convert an `mdns-sd` service event into a [`DnsSdEvent`].
///
/// Non-service events (`SearchStarted`, `SearchStopped`, `ServiceFound`) and
/// resolved services with a non-conforming name, a zero port, or no usable
/// addresses yield `None`. Service removals with a non-conforming name are
/// ignored.
#[must_use]
pub fn convert_service_event(event: ServiceEvent) -> Option<DnsSdEvent> {
    match event {
        ServiceEvent::ServiceResolved(resolved) => resolved_to_event(&resolved),
        ServiceEvent::ServiceRemoved(_service_type, fullname) => {
            uid_from_service_fullname(&fullname)
                .ok()
                .map(|uid| DnsSdEvent::Removed { uid })
        }
        _ => None,
    }
}

fn canonical_family_addr(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::V4(SocketAddrV4::new(v4, addr.port())),
            None => addr,
        },
        SocketAddr::V4(_) => addr,
    }
}

fn address_preference(addr: &SocketAddr) -> u8 {
    match addr.ip() {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                4
            } else if v4.is_link_local() {
                3
            } else {
                0
            }
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                4
            } else if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                3
            } else {
                1
            }
        }
    }
}

/// Merge a DNS-SD event into a peer table.
///
/// - `Resolved`: addresses are normalized (IPv4-mapped IPv6 becomes IPv4) and
///   every address is merged with [`PeerTable::merge_dns_sd`], storing the
///   resolved port and marking the endpoint as authoritative against later UDP
///   datagrams. When a family has several addresses, the preferred one is
///   applied last so it becomes the stored endpoint: non-link-local over
///   link-local over loopback, ties broken by the lowest socket address. Only
///   after merging are address families absent from the latest resolution
///   cleared, so a family switch (for example IPv6-only to IPv4-only) never
///   evicts the peer or its metadata mid-update.
/// - `Removed`: clears DNS-SD-resolved endpoints for that UID (and removes the
///   peer if no other source references it).
pub fn apply_dns_sd_event(peers: &mut PeerTable, event: &DnsSdEvent, now: Instant) {
    match event {
        DnsSdEvent::Resolved {
            uid,
            port,
            addresses,
        } => {
            let normalized: Vec<SocketAddr> = addresses
                .iter()
                .map(|addr| canonical_family_addr(*addr))
                .collect();
            let mut ordered = normalized.clone();
            ordered.sort_by_key(|addr| (address_preference(addr), *addr));
            ordered.dedup();
            for addr in ordered.iter().rev() {
                peers.merge_dns_sd(*uid, *addr, *port, now);
            }
            let has_v4 = normalized.iter().any(SocketAddr::is_ipv4);
            let has_v6 = normalized.iter().any(SocketAddr::is_ipv6);
            if !has_v4 {
                peers.remove_dns_sd(uid, Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
            }
            if !has_v6 {
                peers.remove_dns_sd(uid, Some(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
            }
        }
        DnsSdEvent::Removed { uid } => {
            peers.remove_dns_sd(uid, None);
        }
    }
}

/// Running `mdns-sd` browser for `_iriunwebcam._tcp.local.`.
///
/// `mdns-sd` runs its own background thread; this wrapper only exposes a
/// bounded poll API and clean shutdown. Dropping the browser requests daemon
/// shutdown without blocking; call [`DnsSdBrowser::shutdown`] when a bounded
/// wait for shutdown confirmation is desired.
pub struct DnsSdBrowser {
    daemon: ServiceDaemon,
    receiver: Receiver<ServiceEvent>,
    stopped: bool,
}

impl std::fmt::Debug for DnsSdBrowser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DnsSdBrowser")
            .field("service_type", &SERVICE_TYPE)
            .finish()
    }
}

impl DnsSdBrowser {
    /// Create an mDNS daemon and start browsing for `_iriunwebcam._tcp.local.`.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::DnsSd`] when the daemon cannot be created or
    /// the browse request cannot be registered.
    pub fn start() -> TransportResult<Self> {
        let daemon = ServiceDaemon::new()
            .map_err(|err| TransportError::DnsSd(format!("create daemon: {err}")))?;
        let receiver = match daemon.browse(SERVICE_TYPE) {
            Ok(receiver) => receiver,
            Err(err) => {
                let _ = daemon.shutdown();
                return Err(TransportError::DnsSd(format!(
                    "browse {SERVICE_TYPE}: {err}"
                )));
            }
        };
        Ok(Self {
            daemon,
            receiver,
            stopped: false,
        })
    }

    /// Return the next converted event without blocking, or `Ok(None)` when
    /// the channel is currently empty.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::ChannelClosed`] if the browser was shut down
    /// or the mDNS daemon stopped.
    pub fn try_recv(&self) -> TransportResult<Option<DnsSdEvent>> {
        if self.stopped {
            return Err(TransportError::ChannelClosed("dns-sd browser"));
        }
        match self.receiver.try_recv() {
            Ok(event) => Ok(convert_service_event(event)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(TransportError::ChannelClosed("dns-sd browse")),
        }
    }

    /// Wait up to `timeout` for the next converted event.
    ///
    /// Returns `Ok(None)` on timeout or when the received `mdns-sd` event does
    /// not map to a peer event.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::ChannelClosed`] if the browser was shut down
    /// or the mDNS daemon stopped.
    pub fn recv_timeout(&self, timeout: Duration) -> TransportResult<Option<DnsSdEvent>> {
        if self.stopped {
            return Err(TransportError::ChannelClosed("dns-sd browser"));
        }
        match self.receiver.recv_timeout(timeout) {
            Ok(event) => Ok(convert_service_event(event)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                Err(TransportError::ChannelClosed("dns-sd browse"))
            }
        }
    }

    /// Wait up to `timeout` for one event and merge it into `peers` when it is
    /// a peer update.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::ChannelClosed`] if the browser was shut down
    /// or the mDNS daemon stopped.
    pub fn poll_into(
        &self,
        peers: &mut PeerTable,
        timeout: Duration,
        now: Instant,
    ) -> TransportResult<Option<DnsSdEvent>> {
        let event = self.recv_timeout(timeout)?;
        if let Some(update) = &event {
            apply_dns_sd_event(peers, update, now);
        }
        Ok(event)
    }

    /// Stop browsing and shut down the mDNS daemon, waiting at most one second
    /// for the shutdown confirmation.
    ///
    /// Idempotent: once shutdown has been initiated, later calls return
    /// `Ok(())` without waiting again. After shutdown, polling methods return
    /// [`TransportError::ChannelClosed`].
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::DnsSd`] when the shutdown request cannot be
    /// delivered, or [`TransportError::Timeout`] when the daemon does not
    /// confirm shutdown within one second.
    pub fn shutdown(&mut self) -> TransportResult<()> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;
        let status = self
            .daemon
            .shutdown()
            .map_err(|err| TransportError::DnsSd(format!("shutdown daemon: {err}")))?;
        match status.recv_timeout(SHUTDOWN_WAIT) {
            Ok(_) | Err(RecvTimeoutError::Disconnected) => Ok(()),
            Err(RecvTimeoutError::Timeout) => Err(TransportError::Timeout {
                operation: "dns-sd shutdown",
            }),
        }
    }
}

impl Drop for DnsSdBrowser {
    fn drop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            let _ = self.daemon.shutdown();
        }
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
        time::Instant,
    };

    use mdns_sd::{
        InterfaceId,
        ScopedIp,
        ScopedIpV4,
        ServiceEvent,
    };
    use phone_as_webcam_proto::ProtoError;

    use super::{
        apply_dns_sd_event,
        convert_service_event,
        resolve_event,
        scoped_ip_to_socket_addr,
        uid_from_service_fullname,
        DnsSdEvent,
    };
    use crate::peer::{
        PeerSource,
        PeerTable,
        Uid,
    };

    fn fullname(uid_hex: &str) -> String {
        format!("{uid_hex}._iriunwebcam._tcp.local.")
    }

    #[test]
    fn fullname_parsing_accepts_case_and_requires_32_hex_chars() {
        let upper = "0123456789ABCDEF0123456789ABCDEF";
        let lower = upper.to_ascii_lowercase();
        let uid = uid_from_service_fullname(&fullname(upper)).expect("parse upper");
        assert_eq!(uid, Uid::from_hex(upper).unwrap());
        assert_eq!(uid.to_hex(), upper);
        assert_eq!(uid_from_service_fullname(&fullname(&lower)).unwrap(), uid);
        // Bare 32-character instance names work as well.
        assert_eq!(uid_from_service_fullname(upper).unwrap(), uid);

        assert_eq!(
            uid_from_service_fullname(&fullname("0123456789ABCDEF0123456789ABCDE")).unwrap_err(),
            ProtoError::InvalidUidHex
        );
        assert_eq!(
            uid_from_service_fullname(&fullname("0123456789ABCDEF0123456789ABCDEZ")).unwrap_err(),
            ProtoError::InvalidUidHex
        );
        assert_eq!(
            uid_from_service_fullname("").unwrap_err(),
            ProtoError::InvalidUidHex
        );
        // A valid 32-hex prefix followed by a non-matching suffix still parses;
        // the protocol only inspects the first 32 characters.
        assert_eq!(
            uid_from_service_fullname(&format!("{upper}._other._tcp.local.")).unwrap(),
            uid
        );
    }

    #[test]
    fn resolve_event_parses_uid_sorts_dedups_and_rejects_empty_or_zero_port() {
        let uid_hex = "AABBCCDDEEFF00112233445566778899";
        let v4: SocketAddr = "192.168.1.5:4710".parse().unwrap();
        let v6 = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1),
            4710,
            0,
            5,
        ));
        let event = resolve_event(
            &fullname(&uid_hex.to_ascii_lowercase()),
            4710,
            vec![v6, v4, v4],
        )
        .expect("resolved event");
        let DnsSdEvent::Resolved {
            uid,
            port,
            addresses,
        } = event
        else {
            panic!("expected Resolved event");
        };
        assert_eq!(uid.to_hex(), uid_hex);
        assert_eq!(port, 4710);
        assert_eq!(addresses, vec![v4, v6]);

        assert!(resolve_event(&fullname(uid_hex), 0, vec![v4]).is_none());
        assert!(resolve_event(&fullname(uid_hex), 4699, Vec::new()).is_none());
        assert!(resolve_event("not-a-uid._iriunwebcam._tcp.local.", 4699, vec![v4]).is_none());
    }

    #[test]
    fn scoped_ip_conversion_keeps_port_and_ipv6_scope() {
        let v4 = ScopedIp::V4(ScopedIpV4::new(
            Ipv4Addr::new(10, 1, 2, 3),
            InterfaceId {
                name: "eth0".to_string(),
                index: 7,
            },
        ));
        assert_eq!(
            scoped_ip_to_socket_addr(&v4, 4699),
            Some(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(10, 1, 2, 3),
                4699
            )))
        );

        let v6_addr = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x99);
        let v6: ScopedIp = IpAddr::V6(v6_addr).into();
        let converted = scoped_ip_to_socket_addr(&v6, 4711).expect("v6 converts");
        match converted {
            SocketAddr::V6(addr) => {
                assert_eq!(*addr.ip(), v6_addr);
                assert_eq!(addr.port(), 4711);
                assert_eq!(addr.scope_id(), 0);
            }
            SocketAddr::V4(_) => panic!("expected IPv6 socket address"),
        }
    }

    #[test]
    fn service_event_conversion_ignores_non_service_and_removed_events_parse() {
        let uid_hex = "00112233445566778899AABBCCDDEEFF";
        let removed = convert_service_event(ServiceEvent::ServiceRemoved(
            "_iriunwebcam._tcp.local.".to_string(),
            fullname(&uid_hex.to_ascii_lowercase()),
        ));
        assert_eq!(
            removed,
            Some(DnsSdEvent::Removed {
                uid: Uid::from_hex(uid_hex).unwrap()
            })
        );
        assert_eq!(
            convert_service_event(ServiceEvent::ServiceRemoved(
                "_iriunwebcam._tcp.local.".to_string(),
                "not-a-peer._iriunwebcam._tcp.local.".to_string(),
            )),
            None
        );
        assert_eq!(
            convert_service_event(ServiceEvent::SearchStarted(
                "_iriunwebcam._tcp.local.".to_string()
            )),
            None
        );
        assert_eq!(
            convert_service_event(ServiceEvent::SearchStopped(
                "_iriunwebcam._tcp.local.".to_string()
            )),
            None
        );
        assert_eq!(
            convert_service_event(ServiceEvent::ServiceFound(
                "_iriunwebcam._tcp.local.".to_string(),
                fullname(uid_hex),
            )),
            None
        );
    }

    #[test]
    fn apply_resolved_preserves_port_against_udp_and_removed_clears_it() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let uid = Uid::new([0x5c; 16]);
        let v4 = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(192, 168, 50, 2), 4710));
        let v6 = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x50),
            4710,
            0,
            12,
        ));
        let resolved = DnsSdEvent::Resolved {
            uid,
            port: 4710,
            addresses: vec![v4, v6],
        };
        apply_dns_sd_event(&mut table, &resolved, now);
        let peer = table.get(&uid).unwrap();
        assert_eq!(peer.category, 7);
        assert_eq!(peer.name, "");
        assert_eq!(peer.source, PeerSource::DNS_SD);
        let endpoint4 = peer.ipv4.unwrap();
        assert_eq!(*endpoint4.ip(), Ipv4Addr::new(192, 168, 50, 2));
        assert_eq!(endpoint4.port(), 4710);
        let endpoint6 = peer.ipv6.unwrap();
        assert_eq!(endpoint6.port(), 4710);
        assert_eq!(endpoint6.scope_id(), 12);

        // A UDP device block updates name/category but not the resolved ports.
        let block = phone_as_webcam_proto::DeviceBlock::android(uid.0, "mDNS Phone");
        table.upsert_device_block(
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(192, 168, 50, 2), 42000)),
            &block,
            now,
        );
        let peer = table.get(&uid).unwrap();
        assert_eq!(peer.name, "mDNS Phone");
        assert_eq!(peer.category, 2);
        assert_eq!(peer.ipv4.unwrap().port(), 4710);
        assert_eq!(peer.ipv6.unwrap().port(), 4710);
        assert_eq!(peer.source, PeerSource::UDP.union(PeerSource::DNS_SD));

        // Service removal clears DNS-SD endpoints but keeps the UDP peer.
        apply_dns_sd_event(&mut table, &DnsSdEvent::Removed { uid }, now);
        let peer = table.get(&uid).unwrap();
        assert!(peer.ipv4.is_none());
        assert!(peer.ipv6.is_none());
        assert_eq!(peer.source, PeerSource::UDP);
        assert_eq!(peer.name, "mDNS Phone");
    }

    #[test]
    fn refreshed_resolution_clears_family_no_longer_advertised() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let uid = Uid::new([0x5e; 16]);
        let v4 = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(10, 5, 5, 5), 4712));
        let v6 = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x55),
            4712,
            0,
            4,
        ));
        apply_dns_sd_event(
            &mut table,
            &DnsSdEvent::Resolved {
                uid,
                port: 4712,
                addresses: vec![v4, v6],
            },
            now,
        );
        let peer = table.get(&uid).unwrap();
        assert!(peer.ipv4_from_dns_sd && peer.ipv6_from_dns_sd);

        // The phone now advertises only IPv4: the stale IPv6 endpoint is gone.
        apply_dns_sd_event(
            &mut table,
            &DnsSdEvent::Resolved {
                uid,
                port: 4712,
                addresses: vec![v4],
            },
            now,
        );
        let peer = table.get(&uid).unwrap();
        assert_eq!(peer.ipv4.unwrap().port(), 4712);
        assert!(peer.ipv6.is_none());
        assert!(peer.ipv4_from_dns_sd);
        assert!(!peer.ipv6_from_dns_sd);
        assert_eq!(peer.source, PeerSource::DNS_SD);
    }

    #[test]
    fn apply_removed_prunes_dns_sd_only_peer() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let uid = Uid::new([0x5d; 16]);
        let resolved = DnsSdEvent::Resolved {
            uid,
            port: 4699,
            addresses: vec![SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(10, 9, 8, 7),
                4699,
            ))],
        };
        apply_dns_sd_event(&mut table, &resolved, now);
        assert_eq!(table.len(), 1);
        apply_dns_sd_event(&mut table, &DnsSdEvent::Removed { uid }, now);
        assert!(table.is_empty());
    }

    #[test]
    fn family_switch_preserves_peer_metadata() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let uid = Uid::new([0x5f; 16]);
        let v4 = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(10, 6, 6, 6), 4713));
        let v6 = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x66),
            4713,
            0,
            6,
        ));
        apply_dns_sd_event(
            &mut table,
            &DnsSdEvent::Resolved {
                uid,
                port: 4713,
                addresses: vec![v6],
            },
            now,
        );
        {
            let peer = table.get_mut(&uid).unwrap();
            peer.name = "Keep Metadata".to_string();
            peer.category = 2;
            peer.stage = 3;
            peer.failure_count = 4;
        }

        // IPv6-only refresh switches to IPv4-only: metadata must survive.
        apply_dns_sd_event(
            &mut table,
            &DnsSdEvent::Resolved {
                uid,
                port: 4713,
                addresses: vec![v4],
            },
            now,
        );
        let peer = table
            .get(&uid)
            .expect("peer must not be evicted mid-update");
        assert_eq!(peer.name, "Keep Metadata");
        assert_eq!(peer.category, 2);
        assert_eq!(peer.stage, 3);
        assert_eq!(peer.failure_count, 4);
        assert_eq!(peer.ipv4.unwrap().port(), 4713);
        assert!(peer.ipv6.is_none());
        assert!(peer.ipv4_from_dns_sd);
        assert!(!peer.ipv6_from_dns_sd);
        assert_eq!(peer.source, PeerSource::DNS_SD);
    }

    #[test]
    fn multi_address_resolution_prefers_non_link_local_and_lowest_address() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let uid = Uid::new([0x60; 16]);
        let v4_link_local = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(169, 254, 1, 2), 4714));
        let v4_high = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 9), 4714));
        let v4_low = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 5), 4714));
        let v6_link_local = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1),
            4714,
            0,
            3,
        ));
        let v6_global = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1),
            4714,
            0,
            0,
        ));
        let resolved = DnsSdEvent::Resolved {
            uid,
            port: 4714,
            addresses: vec![v4_high, v4_link_local, v6_link_local, v4_low, v6_global],
        };
        apply_dns_sd_event(&mut table, &resolved, now);
        let peer = table.get(&uid).unwrap();
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 5), 4714))
        );
        let endpoint6 = peer.ipv6.unwrap();
        assert_eq!(
            *endpoint6.ip(),
            Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)
        );
        assert_eq!(endpoint6.port(), 4714);
    }

    #[test]
    fn apply_resolved_normalizes_ipv4_mapped_ipv6_before_family_cleanup() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let uid = Uid::new([0x61; 16]);
        let mapped = SocketAddr::V6(SocketAddrV6::new(
            Ipv4Addr::new(192, 168, 70, 5).to_ipv6_mapped(),
            4715,
            0,
            0,
        ));
        apply_dns_sd_event(
            &mut table,
            &DnsSdEvent::Resolved {
                uid,
                port: 4715,
                addresses: vec![mapped],
            },
            now,
        );
        let peer = table
            .get(&uid)
            .expect("mapped address must be normalized to IPv4, not evicted");
        assert_eq!(
            peer.ipv4,
            Some(SocketAddrV4::new(Ipv4Addr::new(192, 168, 70, 5), 4715))
        );
        assert!(peer.ipv6.is_none());
        assert!(peer.ipv4_from_dns_sd);
        assert!(!peer.ipv6_from_dns_sd);
        assert_eq!(peer.source, PeerSource::DNS_SD);
    }

    #[test]
    fn scoped_ip_conversion_preserves_nonzero_ipv6_scope_id() {
        use if_addrs::{
            IfAddr,
            IfOperStatus,
            Ifv6Addr,
            Interface,
        };
        let iface = Interface {
            name: "synthetic0".to_string(),
            addr: IfAddr::V6(Ifv6Addr {
                ip: Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x44),
                netmask: Ipv6Addr::UNSPECIFIED,
                prefixlen: 64,
                broadcast: None,
            }),
            index: Some(9),
            oper_status: IfOperStatus::Up,
            is_p2p: false,
            #[cfg(windows)]
            adapter_name: "{00000000-0000-0000-0000-000000000000}".to_string(),
        };
        let scoped: ScopedIp = (&iface).into();
        let converted = scoped_ip_to_socket_addr(&scoped, 4699).expect("converts");
        match converted {
            SocketAddr::V6(addr) => {
                assert_eq!(*addr.ip(), Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0x44));
                assert_eq!(addr.port(), 4699);
                assert_eq!(addr.scope_id(), 9);
            }
            SocketAddr::V4(_) => panic!("expected IPv6 socket address"),
        }
    }
}
