//! Discovery/USB integration for `phone-as-webcam discover`.
//!
//! Runs UDP multicast discovery, DNS-SD browsing, and the ADB watcher
//! concurrently, merges every source into one [`PeerTable`], waits for the
//! discovery timeout (or for `--connect-uid` to appear with a reachable session
//! target), prints the discovered peers, and optionally runs a session against
//! the selected peer. All background threads and DNS-SD resources are joined
//! or shut down on exit, and the ADB watcher removes only the forwards it
//! created itself (it never calls `adb kill-server`).

use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    sync::{
        atomic::{
            AtomicBool,
            Ordering,
        },
        Arc,
        Mutex,
        MutexGuard,
        PoisonError,
    },
    thread::JoinHandle,
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_transport::{
    adb::{
        AdbConfig,
        AdbPollReport,
        AdbWatcher,
    },
    dns_sd::{
        apply_dns_sd_event,
        DnsSdBrowser,
        DnsSdEvent,
    },
    peer::{
        Peer,
        PeerSource,
        PeerTable,
        SessionTarget,
        Uid,
    },
    udp::{
        UdpDiscovery,
        UdpDiscoveryConfig,
    },
    SERVICE_TYPE,
};

use crate::{
    args::{
        DiscoverConfig,
        HostConfig,
    },
    session::{
        run_session,
        HostError,
    },
};

/// Polling slice used while waiting for discovery events or the deadline.
const WAIT_SLICE: Duration = Duration::from_millis(25);
/// Interruptible backoff after a UDP poll pass that produced only socket errors.
const UDP_ERROR_BACKOFF: Duration = Duration::from_millis(50);
/// Sleep slice while the ADB watcher is paused or waiting for its next poll.
const ADB_IDLE_SLICE: Duration = Duration::from_millis(25);
/// Minimum ADB poll interval (matches the transport watcher's lower bound).
const ADB_MIN_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Upper bound on waiting for the ADB watcher's first poll to add a USB
/// endpoint when a direct target is already known. The discovery deadline also
/// caps this wait, and a completed first poll ends it immediately.
const ADB_PREFERENCE_SETTLE_MAX: Duration = Duration::from_millis(2_000);
/// Maximum DNS-SD events drained between deadline/liveness checks.
const DNS_DRAIN_BATCH_MAX: usize = 64;

/// Outcome of the discovery wait loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitOutcome {
    /// The requested `--connect-uid` acquired a reachable session target.
    TargetFound,
    /// The discovery deadline elapsed.
    TimedOut,
    /// Every enabled discovery source stopped before the wait completed.
    SourcesExhausted,
    /// Cooperative cancellation (Ctrl-C) was requested.
    Interrupted,
}

/// Snapshot of the peer table captured atomically with the wait outcome.
struct WaitResult {
    outcome: WaitOutcome,
    snapshot: PeerTable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetState {
    None,
    Direct,
    Adb,
}

fn lock_peers(peers: &Mutex<PeerTable>) -> MutexGuard<'_, PeerTable> {
    peers.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Preferred session target for a discovered peer.
///
/// When the peer has the ADB source flag and an ADB local forward, its
/// `127.0.0.1:<adb_port>` endpoint wins. Otherwise the direct IPv4 endpoint is
/// preferred over IPv6 (matching [`Peer::direct_addr`]).
#[must_use]
pub fn select_session_target(peer: &Peer) -> Option<SessionTarget> {
    if peer.source.contains(PeerSource::ADB) {
        if let Some(addr) = peer.adb_addr() {
            return Some(SessionTarget::Adb(addr));
        }
    }
    peer.direct_addr().map(SessionTarget::Direct)
}

fn format_session_target(target: Option<SessionTarget>) -> String {
    match target {
        Some(SessionTarget::Adb(addr)) => format!("adb {addr}"),
        Some(SessionTarget::Direct(addr)) => format!("direct {addr}"),
        None => "none".to_owned(),
    }
}

/// Render a peer table for the CLI.
///
/// An empty table renders `no peers found`. Each peer lists its 32-hex UID,
/// name, category, source flags, direct IPv4/IPv6 session endpoints, ADB local
/// port, USB flag, and selected session target.
#[must_use]
pub fn format_peers(peers: &PeerTable) -> String {
    if peers.is_empty() {
        return "no peers found\n".to_owned();
    }
    let mut out = format!("discovered {} peer(s):\n", peers.len());
    for (index, peer) in peers.iter().enumerate() {
        let ipv4 = peer
            .ipv4
            .map_or_else(|| "none".to_owned(), |addr| addr.to_string());
        let ipv6 = peer
            .ipv6
            .map_or_else(|| "none".to_owned(), |addr| addr.to_string());
        let adb_port = peer
            .adb_port
            .map_or_else(|| "none".to_owned(), |port| port.to_string());
        let target = format_session_target(select_session_target(peer));
        let source = peer.source;
        out.push_str(&format!(
            "  [{}] uid={} name={:?} category={} sources={:?} flags=0x{:02x}\n",
            index + 1,
            peer.uid,
            peer.name,
            peer.category,
            source,
            source.bits()
        ));
        out.push_str(&format!(
            "      ipv4={ipv4} ipv6={ipv6} adb_port={adb_port} usb={} session_target={target}\n",
            peer.usb
        ));
    }
    out
}

fn print_peers(peers: &PeerTable) {
    for line in format_peers(peers).lines() {
        println!("[discover] {line}");
    }
}

/// Build the session configuration for `--connect-uid`, replacing the direct
/// mode endpoint with the peer's selected session target.
///
/// # Errors
///
/// Returns [`HostError::Args`] when `cfg` has no session configuration (which
/// the CLI parser only produces when `--connect-uid` is absent).
pub fn session_config_for_target(
    cfg: &DiscoverConfig,
    target: SessionTarget,
) -> Result<HostConfig, HostError> {
    let mut session = cfg.session.clone().ok_or_else(|| {
        HostError::Args("internal error: discover session config is missing".to_owned())
    })?;
    session.connect = target.addr().to_string();
    Ok(session)
}

fn merge_dns_sd_event(peers: &Mutex<PeerTable>, event: &DnsSdEvent) {
    let mut table = lock_peers(peers);
    apply_dns_sd_event(&mut table, event, Instant::now());
}

fn drain_dns_sd(dns_sd: &mut Option<DnsSdBrowser>, peers: &Mutex<PeerTable>, deadline: Instant) {
    let mut failed = false;
    if let Some(browser) = dns_sd.as_ref() {
        for _ in 0..DNS_DRAIN_BATCH_MAX {
            if Instant::now() >= deadline {
                break;
            }
            match browser.try_recv() {
                Ok(Some(event)) => merge_dns_sd_event(peers, &event),
                Ok(None) => break,
                Err(err) => {
                    eprintln!("[discover] warning: DNS-SD event source stopped: {err}");
                    failed = true;
                    break;
                }
            }
        }
    }
    if failed {
        *dns_sd = None;
    }
}

fn target_state(table: &PeerTable, uid: Uid) -> TargetState {
    match table.get(&uid).and_then(select_session_target) {
        Some(SessionTarget::Adb(_)) => TargetState::Adb,
        Some(SessionTarget::Direct(_)) => TargetState::Direct,
        None => TargetState::None,
    }
}

/// Wait until `deadline` (or until `target_uid` has a reachable session target),
/// draining DNS-SD events into `peers` along the way.
///
/// When the target has only a direct endpoint and `adb_settle` is `Some`, the
/// wait continues until the ADB watcher's first poll has completed (so an ADB
/// endpoint merged by that poll wins), until the bounded settle window expires,
/// or until the discovery deadline, whichever comes first. `sources_alive`
/// reports whether non-DNS-SD background discovery threads are still running;
/// when DNS-SD is also gone, the wait ends immediately instead of sleeping to
/// the deadline.
fn wait_for_peers<F>(
    peers: &Mutex<PeerTable>,
    dns_sd: &mut Option<DnsSdBrowser>,
    deadline: Instant,
    target_uid: Option<Uid>,
    adb_settle: Option<(&AtomicBool, Duration)>,
    sources_alive: F,
) -> WaitResult
where
    F: Fn() -> bool,
{
    let mut direct_seen_at: Option<Instant> = None;
    loop {
        if crate::interrupt::interrupt_requested() {
            return WaitResult {
                outcome: WaitOutcome::Interrupted,
                snapshot: lock_peers(peers).clone(),
            };
        }
        drain_dns_sd(dns_sd, peers, deadline);
        let now = Instant::now();
        {
            let table = lock_peers(peers);
            if let Some(uid) = target_uid {
                match target_state(&table, uid) {
                    TargetState::Adb => {
                        return WaitResult {
                            outcome: WaitOutcome::TargetFound,
                            snapshot: table.clone(),
                        };
                    }
                    TargetState::Direct => {
                        let waiting_for_adb = adb_settle.is_some_and(|(done, max_wait)| {
                            !done.load(Ordering::Acquire) && !max_wait.is_zero()
                        });
                        if !waiting_for_adb || now >= deadline {
                            return WaitResult {
                                outcome: WaitOutcome::TargetFound,
                                snapshot: table.clone(),
                            };
                        }
                        let seen = *direct_seen_at.get_or_insert(now);
                        let max_wait = adb_settle.map_or(Duration::ZERO, |(_, max)| max);
                        let settle_deadline = seen.checked_add(max_wait).unwrap_or(deadline);
                        if now >= settle_deadline {
                            return WaitResult {
                                outcome: WaitOutcome::TargetFound,
                                snapshot: table.clone(),
                            };
                        }
                    }
                    TargetState::None => {
                        direct_seen_at = None;
                    }
                }
            }
            if now >= deadline {
                return WaitResult {
                    outcome: WaitOutcome::TimedOut,
                    snapshot: table.clone(),
                };
            }
        }
        if dns_sd.is_none() && !sources_alive() {
            return WaitResult {
                outcome: WaitOutcome::SourcesExhausted,
                snapshot: lock_peers(peers).clone(),
            };
        }
        let now = Instant::now();
        if now >= deadline {
            return WaitResult {
                outcome: WaitOutcome::TimedOut,
                snapshot: lock_peers(peers).clone(),
            };
        }
        let slice = deadline.saturating_duration_since(now).min(WAIT_SLICE);
        let mut failed = false;
        if let Some(browser) = dns_sd.as_ref() {
            match browser.recv_timeout(slice) {
                Ok(Some(event)) => merge_dns_sd_event(peers, &event),
                Ok(None) => {}
                Err(err) => {
                    eprintln!("[discover] warning: DNS-SD polling stopped: {err}");
                    failed = true;
                }
            }
        } else {
            std::thread::sleep(slice);
        }
        if failed {
            *dns_sd = None;
        }
    }
}

fn sleep_interruptible(stop: &AtomicBool, duration: Duration) {
    let mut remaining = duration;
    while !remaining.is_zero() && !stop.load(Ordering::Relaxed) {
        let slice = remaining.min(Duration::from_millis(10));
        std::thread::sleep(slice);
        remaining = remaining.saturating_sub(slice);
    }
}

fn spawn_udp_discovery(
    mut discovery: UdpDiscovery,
    peers: Arc<Mutex<PeerTable>>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("phone-webcam-udp-discovery".to_owned())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let errors_before = discovery.stats().socket_errors;
                let events = discovery.poll_interruptible(&stop);
                let had_events = !events.is_empty();
                if had_events {
                    let now = Instant::now();
                    let mut table = lock_peers(&peers);
                    for event in &events {
                        table.upsert_device_block(event.source, &event.block, now);
                    }
                }
                if !had_events && discovery.stats().socket_errors > errors_before {
                    sleep_interruptible(&stop, UDP_ERROR_BACKOFF);
                }
            }
        })
}

/// Copy the ADB-owned peer state into the shared peer table and clear ADB
/// endpoints that are no longer present.
///
/// For a peer that already has an ADB endpoint, only the endpoint, USB flag,
/// source priority, and `last_seen` are refreshed so UDP/DNS-SD metadata
/// updates are not overwritten by the watcher's cached device block. New or
/// previously non-ADB peers are merged with the device-block metadata.
fn sync_adb_peers(adb_peers: &PeerTable, shared: &Mutex<PeerTable>) {
    let now = Instant::now();
    let mut ports: BTreeMap<Uid, u16> = BTreeMap::new();
    let mut table = lock_peers(shared);
    for peer in adb_peers.iter() {
        let Some(port) = peer.adb_port else {
            continue;
        };
        ports.insert(peer.uid, port);
        let already_adb = table
            .get(&peer.uid)
            .is_some_and(|existing| existing.source.contains(PeerSource::ADB));
        if already_adb {
            if let Some(existing) = table.get_mut(&peer.uid) {
                existing.adb_port = Some(port);
                existing.usb = true;
                existing.source.insert(PeerSource::ADB);
                existing.priority = peer.priority;
                existing.last_seen = Some(now);
            }
        } else {
            table.merge_adb(peer.uid, peer.category, Some(&peer.name), port, now);
        }
    }
    let stale: Vec<Uid> = table
        .iter()
        .filter(|peer| peer.source.contains(PeerSource::ADB) && !ports.contains_key(&peer.uid))
        .map(|peer| peer.uid)
        .collect();
    for uid in stale {
        table.remove_adb(&uid);
    }
}

fn sleep_until_poll(duration: Duration, stop: &AtomicBool, pause: &AtomicBool) {
    let mut remaining = duration;
    while !remaining.is_zero() && !stop.load(Ordering::Relaxed) && !pause.load(Ordering::Relaxed) {
        let slice = remaining.min(ADB_IDLE_SLICE);
        std::thread::sleep(slice);
        remaining = remaining.saturating_sub(slice);
    }
}

/// Run the ADB watcher on the current thread.
///
/// Blocking `adb` commands and TCP device-info fetches run against a private
/// [`PeerTable`]; the shared peer table is locked only briefly to copy the
/// resulting ADB endpoints. While `pause` is set (during an ADB-backed
/// session), polling stops but the watcher keeps ownership of its forwards so
/// they stay active; setting `stop` runs shutdown cleanup and removes only the
/// forwards this watcher created.
fn run_adb_watcher(
    mut watcher: AdbWatcher,
    poll_interval: Duration,
    peers: &Mutex<PeerTable>,
    stop: &AtomicBool,
    pause: &AtomicBool,
    first_poll_done: &AtomicBool,
) -> AdbPollReport {
    let interval = poll_interval.max(ADB_MIN_POLL_INTERVAL);
    let mut adb_peers = PeerTable::new();
    let mut reported_errors: BTreeSet<String> = BTreeSet::new();
    let mut first_poll_pending = true;
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if pause.load(Ordering::Relaxed) {
            std::thread::sleep(ADB_IDLE_SLICE);
            continue;
        }
        let report = watcher.poll(&mut adb_peers, Instant::now());
        sync_adb_peers(&adb_peers, peers);
        let current_errors: BTreeSet<String> = report.errors.iter().cloned().collect();
        for err in &current_errors {
            if !reported_errors.contains(err) {
                eprintln!("[discover] warning: ADB: {err}");
            }
        }
        reported_errors = current_errors;
        if first_poll_pending {
            first_poll_pending = false;
            first_poll_done.store(true, Ordering::Release);
        }
        sleep_until_poll(interval, stop, pause);
    }
    if first_poll_pending {
        first_poll_done.store(true, Ordering::Release);
    }
    let report = watcher.shutdown(&mut adb_peers);
    sync_adb_peers(&adb_peers, peers);
    report
}

fn spawn_adb_watcher(
    watcher: AdbWatcher,
    poll_interval: Duration,
    peers: Arc<Mutex<PeerTable>>,
    stop: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    first_poll_done: Arc<AtomicBool>,
) -> std::io::Result<JoinHandle<AdbPollReport>> {
    std::thread::Builder::new()
        .name("phone-webcam-adb".to_owned())
        .spawn(move || {
            run_adb_watcher(
                watcher,
                poll_interval,
                &peers,
                &stop,
                &pause,
                &first_poll_done,
            )
        })
}

/// Owned background discovery sources plus their shared peer table.
struct DiscoveryRuntime {
    peers: Arc<Mutex<PeerTable>>,
    udp_stop: Arc<AtomicBool>,
    udp_join: Option<JoinHandle<()>>,
    dns_sd: Option<DnsSdBrowser>,
    adb_stop: Arc<AtomicBool>,
    adb_pause: Arc<AtomicBool>,
    adb_first_poll_done: Arc<AtomicBool>,
    adb_join: Option<JoinHandle<AdbPollReport>>,
}

impl DiscoveryRuntime {
    /// Initialize every enabled source.
    ///
    /// Per-source setup failures (missing `adb`, UDP bind/join warnings,
    /// DNS-SD start failures, thread spawn failures) are reported as warnings
    /// and disable only that source. Returns an error only when all enabled
    /// sources fail to initialize.
    fn start(cfg: &DiscoverConfig) -> Result<Self, HostError> {
        let enabled = cfg.sources.count_enabled();
        if enabled == 0 {
            return Err(HostError::Discovery(
                "no discovery sources are enabled".to_owned(),
            ));
        }
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        let udp_stop = Arc::new(AtomicBool::new(false));
        let adb_stop = Arc::new(AtomicBool::new(false));
        let adb_pause = Arc::new(AtomicBool::new(false));
        let adb_first_poll_done = Arc::new(AtomicBool::new(false));
        let mut initialized = 0usize;
        let mut udp_join = None;
        let mut dns_sd = None;
        let mut adb_join = None;

        if cfg.sources.udp {
            match UdpDiscovery::bind(UdpDiscoveryConfig::default()) {
                Ok(discovery) => {
                    let report = discovery.report().clone();
                    for warning in &report.warnings {
                        eprintln!("[discover] warning: UDP: {}", warning.message);
                    }
                    match spawn_udp_discovery(discovery, Arc::clone(&peers), Arc::clone(&udp_stop))
                    {
                        Ok(handle) => {
                            initialized += 1;
                            udp_join = Some(handle);
                            println!(
                                "[discover] UDP multicast ready (ipv4_bound={}, ipv6_bound={}, interface_joins={})",
                                report.bound_v4,
                                report.bound_v6,
                                report.joined.len()
                            );
                        }
                        Err(err) => {
                            eprintln!(
                                "[discover] warning: UDP discovery disabled: failed to spawn thread: {err}"
                            );
                        }
                    }
                }
                Err(err) => {
                    eprintln!("[discover] warning: UDP discovery disabled: {err}");
                }
            }
        }

        if cfg.sources.dns_sd {
            match DnsSdBrowser::start() {
                Ok(browser) => {
                    initialized += 1;
                    dns_sd = Some(browser);
                    println!("[discover] DNS-SD browsing {SERVICE_TYPE}");
                }
                Err(err) => {
                    eprintln!("[discover] warning: DNS-SD discovery disabled: {err}");
                }
            }
        }

        if cfg.sources.adb {
            let adb_config = AdbConfig {
                adb_path: cfg.adb_path.clone(),
                ..AdbConfig::default()
            };
            let poll_interval = adb_config.poll_interval;
            match AdbWatcher::new(adb_config) {
                Ok(watcher) => match spawn_adb_watcher(
                    watcher,
                    poll_interval,
                    Arc::clone(&peers),
                    Arc::clone(&adb_stop),
                    Arc::clone(&adb_pause),
                    Arc::clone(&adb_first_poll_done),
                ) {
                    Ok(handle) => {
                        initialized += 1;
                        adb_join = Some(handle);
                        println!("[discover] ADB watcher started");
                    }
                    Err(err) => {
                        eprintln!(
                            "[discover] warning: ADB discovery disabled: failed to spawn watcher: {err}"
                        );
                    }
                },
                Err(err) => {
                    eprintln!(
                        "[discover] warning: ADB discovery disabled: {err} (continuing with remaining sources)"
                    );
                }
            }
        }

        if initialized == 0 {
            return Err(HostError::Discovery(format!(
                "all {enabled} enabled discovery source(s) failed to initialize"
            )));
        }

        Ok(Self {
            peers,
            udp_stop,
            udp_join,
            dns_sd,
            adb_stop,
            adb_pause,
            adb_first_poll_done,
            adb_join,
        })
    }

    fn wait(&mut self, deadline: Instant, target_uid: Option<Uid>) -> WaitResult {
        let adb_settle = if self.adb_join.is_some() {
            Some((&*self.adb_first_poll_done, ADB_PREFERENCE_SETTLE_MAX))
        } else {
            None
        };
        let udp_join = &self.udp_join;
        let adb_join = &self.adb_join;
        let sources_alive = || {
            udp_join
                .as_ref()
                .is_some_and(|handle| !handle.is_finished())
                || adb_join
                    .as_ref()
                    .is_some_and(|handle| !handle.is_finished())
        };
        wait_for_peers(
            &self.peers,
            &mut self.dns_sd,
            deadline,
            target_uid,
            adb_settle,
            sources_alive,
        )
    }

    /// Stop active ADB polling while keeping this run's forwards alive for the
    /// upcoming ADB-backed session.
    fn pause_adb(&mut self) {
        self.adb_pause.store(true, Ordering::Relaxed);
    }

    /// Stop the UDP discovery thread and the DNS-SD browser.
    fn stop_udp_and_dns_sd(&mut self) {
        self.udp_stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.udp_join.take() {
            if join.join().is_err() {
                eprintln!("[discover] warning: UDP discovery thread panicked");
            }
        }
        if let Some(mut browser) = self.dns_sd.take() {
            if let Err(err) = browser.shutdown() {
                eprintln!("[discover] warning: DNS-SD shutdown: {err}");
            }
        }
    }

    /// Stop the ADB watcher, waiting for it to remove its own forwards.
    fn stop_adb(&mut self) {
        self.adb_stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.adb_join.take() {
            match join.join() {
                Ok(report) => {
                    for err in &report.errors {
                        eprintln!("[discover] warning: ADB cleanup: {err}");
                    }
                    if !report.removed.is_empty() {
                        println!(
                            "[discover] ADB cleanup removed own forwards for {} device(s)",
                            report.removed.len()
                        );
                    }
                }
                Err(_) => eprintln!("[discover] warning: ADB watcher thread panicked"),
            }
        }
    }

    fn stop_all(&mut self) {
        // Signal both background threads before any joining/shutdown wait so
        // the ADB watcher cannot start another poll while DNS-SD shuts down.
        self.adb_stop.store(true, Ordering::Relaxed);
        self.stop_udp_and_dns_sd();
        self.stop_adb();
    }

    /// Prepare discovery resources for a session.
    ///
    /// UDP and DNS-SD always stop. For a direct target the ADB watcher also
    /// stops (removing its own forwards) before connecting. For an ADB target
    /// the watcher is paused so its session forward stays active until the
    /// session finishes.
    fn prepare_for_session(&mut self, keep_adb_forwards: bool) {
        if keep_adb_forwards {
            self.pause_adb();
        } else {
            self.adb_stop.store(true, Ordering::Relaxed);
        }
        self.stop_udp_and_dns_sd();
        if !keep_adb_forwards {
            self.stop_adb();
        }
    }
}

impl Drop for DiscoveryRuntime {
    fn drop(&mut self) {
        self.stop_all();
    }
}

fn parse_deadline(seconds: u64) -> Result<Instant, HostError> {
    let now = Instant::now();
    now.checked_add(Duration::from_secs(seconds))
        .ok_or_else(|| HostError::Discovery(format!("discovery timeout {seconds}s is too large")))
}

/// Run the `discover` subcommand.
///
/// Prints all discovered peers. Without `--connect-uid` it stops discovery
/// cleanly and returns. With `--connect-uid` it exits nonzero when the UID is
/// not found within the discovery timeout; otherwise it stops UDP/DNS-SD,
/// keeps the ADB forward alive (without further ADB polling) only when the
/// selected target is ADB, runs the existing session runner, and then shuts
/// down all remaining resources.
///
/// # Errors
///
/// Returns [`HostError::Discovery`] when discovery cannot start, the requested
/// UID is not found within the timeout, or all enabled sources fail to
/// initialize or stop unexpectedly. Session failures are returned unchanged
/// from [`run_session`].
pub fn run_discover(cfg: &DiscoverConfig) -> Result<(), HostError> {
    let deadline = parse_deadline(cfg.discover_seconds)?;
    let mut runtime = DiscoveryRuntime::start(cfg)?;
    let wait_result = runtime.wait(deadline, cfg.connect_uid);
    let snapshot = wait_result.snapshot;
    let target = cfg
        .connect_uid
        .and_then(|uid| snapshot.get(&uid).and_then(select_session_target));
    if target.is_some_and(SessionTarget::is_adb) {
        runtime.pause_adb();
    }
    print_peers(&snapshot);

    if wait_result.outcome == WaitOutcome::Interrupted {
        runtime.stop_all();
        return Err(HostError::Interrupted);
    }

    let Some(uid) = cfg.connect_uid else {
        runtime.stop_all();
        return match wait_result.outcome {
            WaitOutcome::SourcesExhausted => Err(HostError::Discovery(
                "all discovery sources stopped unexpectedly before the timeout".to_owned(),
            )),
            _ => Ok(()),
        };
    };

    let Some(target) = target else {
        runtime.stop_all();
        return match wait_result.outcome {
            WaitOutcome::SourcesExhausted => Err(HostError::Discovery(format!(
                "all discovery sources stopped before peer UID {uid} was found"
            ))),
            _ if snapshot.contains(&uid) => Err(HostError::Discovery(format!(
                "peer UID {uid} was discovered but has no reachable session target"
            ))),
            _ => Err(HostError::Discovery(format!(
                "peer UID {uid} was not discovered within {}s; use --discover-seconds to extend the timeout",
                cfg.discover_seconds
            ))),
        };
    };

    if wait_result.outcome == WaitOutcome::TargetFound {
        println!("[discover] target UID {uid} found");
    }
    let session_cfg = session_config_for_target(cfg, target)?;
    println!(
        "[discover] selected peer uid={uid} target={} ({})",
        format_session_target(Some(target)),
        if target.is_adb() {
            "ADB USB forward"
        } else {
            "direct TCP"
        }
    );

    runtime.prepare_for_session(target.is_adb());
    let session_result = run_session(&session_cfg);
    runtime.stop_adb();
    session_result.map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::{
        net::{
            Ipv4Addr,
            Ipv6Addr,
            SocketAddr,
            SocketAddrV4,
            SocketAddrV6,
        },
        path::PathBuf,
        sync::mpsc,
        thread,
        time::Duration,
    };

    use phone_as_webcam_proto::DeviceBlock;
    use phone_as_webcam_transport::{
        adb::{
            AdbCommand,
            AdbRunner,
            DeviceInfoFetcher,
        },
        peer::PeerTable,
        TransportError,
        TransportResult,
    };

    use super::*;
    use crate::args::{
        parse_cli,
        CliCommand,
        DiscoverSources,
    };

    fn uid(seed: u8) -> Uid {
        Uid::new([seed; 16])
    }

    fn discover_cfg_with_session(
        session: Option<HostConfig>,
        connect_uid: Option<Uid>,
    ) -> DiscoverConfig {
        DiscoverConfig {
            discover_seconds: 1,
            sources: DiscoverSources::ALL,
            adb_path: None,
            connect_uid,
            session,
        }
    }

    fn wait_plain(
        peers: &Mutex<PeerTable>,
        dns_sd: &mut Option<DnsSdBrowser>,
        deadline: Instant,
        target_uid: Option<Uid>,
    ) -> WaitResult {
        wait_for_peers(peers, dns_sd, deadline, target_uid, None, || true)
    }

    #[test]
    fn format_peers_empty_and_populated_reports_all_fields() {
        assert_eq!(format_peers(&PeerTable::new()), "no peers found\n");

        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x12);
        let block = DeviceBlock::android(id.0, "Synthetic USB Phone");
        table.upsert_device_block("192.0.2.10:40000".parse().unwrap(), &block, now);
        // DNS-SD resolves a different port; later UDP must not overwrite it.
        table.merge_dns_sd(id, "192.0.2.10:5353".parse().unwrap(), 4710, now);
        table.merge_adb(id, 2, Some("Synthetic USB Phone"), 4601, now);
        table.upsert_device_block("192.0.2.10:40001".parse().unwrap(), &block, now);

        let text = format_peers(&table);
        assert!(text.starts_with("discovered 1 peer(s):\n"), "{text}");
        assert!(text.contains(&format!("uid={}", id.to_hex())), "{text}");
        assert!(text.contains("name=\"Synthetic USB Phone\""), "{text}");
        assert!(text.contains("category=2"), "{text}");
        assert!(
            text.contains("sources=[UDP, DNS_SD, ADB] flags=0x07"),
            "{text}"
        );
        assert!(text.contains("ipv4=192.0.2.10:4710"), "{text}");
        assert!(text.contains("ipv6=none"), "{text}");
        assert!(text.contains("adb_port=4601"), "{text}");
        assert!(text.contains("usb=true"), "{text}");
        assert!(text.contains("session_target=adb 127.0.0.1:4601"), "{text}");

        // A DNS-SD-only IPv6 peer shows the placeholder category/name,
        // link-local scope id, and direct target.
        let id6 = uid(0x34);
        let v6: SocketAddr = "[fe80::1234:5678%7]:4699"
            .parse()
            .expect("scoped ipv6 addr");
        table.merge_dns_sd(id6, v6, 4702, now);
        let text = format_peers(&table);
        assert!(text.starts_with("discovered 2 peer(s):\n"), "{text}");
        assert!(text.contains(&format!("uid={}", id6.to_hex())), "{text}");
        assert!(text.contains("name=\"\" category=7"), "{text}");
        assert!(text.contains("sources=[DNS_SD] flags=0x02"), "{text}");
        assert!(
            text.contains("ipv4=none ipv6=[fe80::1234:5678%7]:4702"),
            "{text}"
        );
        assert!(
            text.contains("session_target=direct [fe80::1234:5678%7]:4702"),
            "{text}"
        );
    }

    #[test]
    fn target_selection_prefers_adb_source_then_direct_and_falls_back() {
        let mut table = PeerTable::new();
        let now = Instant::now();
        let id = uid(0x56);
        let direct = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 20), 4710));
        table.merge_dns_sd(id, direct, 4710, now);
        assert_eq!(
            select_session_target(table.get(&id).unwrap()),
            Some(SessionTarget::Direct(direct))
        );

        table.merge_adb(id, 2, Some("Synthetic Phone"), 4603, now);
        let adb = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4603));
        assert_eq!(
            select_session_target(table.get(&id).unwrap()),
            Some(SessionTarget::Adb(adb))
        );

        // Removing ADB falls back to the direct endpoint.
        assert!(table.remove_adb(&id).is_none());
        assert_eq!(
            select_session_target(table.get(&id).unwrap()),
            Some(SessionTarget::Direct(direct))
        );

        // An ADB port only wins when the ADB source flag is present.
        let mut peer = Peer::new(id);
        peer.adb_port = Some(4603);
        assert_eq!(select_session_target(&peer), None);
        peer.ipv4 = Some(SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 21), 4699));
        assert_eq!(
            select_session_target(&peer),
            Some(SessionTarget::Direct(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(192, 0, 2, 21),
                4699
            ))))
        );
        peer.source.insert(PeerSource::ADB);
        assert_eq!(select_session_target(&peer), Some(SessionTarget::Adb(adb)));

        // IPv6 fallback works for a direct-only peer.
        let id6 = uid(0x57);
        let v6 = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1),
            4699,
            0,
            0,
        ));
        table.merge_dns_sd(id6, v6, 4699, now);
        assert_eq!(
            select_session_target(table.get(&id6).unwrap()),
            Some(SessionTarget::Direct(v6))
        );
    }

    #[test]
    fn session_config_sets_connect_from_selected_target() {
        let id = uid(0x58);
        let session = HostConfig {
            width: Some(1280),
            height: Some(720),
            seconds: Some(25),
            ..HostConfig::default()
        };
        let cfg = discover_cfg_with_session(Some(session), Some(id));

        let adb_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4601));
        let session_cfg = session_config_for_target(&cfg, SessionTarget::Adb(adb_addr)).unwrap();
        assert_eq!(session_cfg.connect, "127.0.0.1:4601");
        assert_eq!(session_cfg.width, Some(1280));
        assert_eq!(session_cfg.height, Some(720));
        assert_eq!(session_cfg.seconds, Some(25));
        assert_eq!(session_cfg.codec_raw, 1);
        assert!(session_cfg.audio);

        let v6 = SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 2),
            4699,
            0,
            0,
        ));
        let session_cfg = session_config_for_target(&cfg, SessionTarget::Direct(v6)).unwrap();
        assert_eq!(session_cfg.connect, "[2001:db8::2]:4699");

        let no_session = discover_cfg_with_session(None, Some(id));
        assert!(matches!(
            session_config_for_target(&no_session, SessionTarget::Direct(v6)),
            Err(HostError::Args(_))
        ));
    }

    #[test]
    fn fake_peer_discovery_wait_returns_as_soon_as_target_appears() {
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        let id = uid(0x67);
        let (ready_tx, ready_rx) = mpsc::channel();
        let fake = Arc::clone(&peers);
        let fake_thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(40));
            {
                let mut table = lock_peers(&fake);
                let block = DeviceBlock::android(id.0, "Fake UDP Peer");
                table.upsert_device_block(
                    "192.0.2.77:40000".parse().unwrap(),
                    &block,
                    Instant::now(),
                );
            }
            ready_tx.send(()).unwrap();
        });

        let mut dns_sd = None;
        let started = Instant::now();
        let result = wait_plain(
            &peers,
            &mut dns_sd,
            Instant::now() + Duration::from_secs(5),
            Some(id),
        );
        let elapsed = started.elapsed();
        ready_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        fake_thread.join().unwrap();

        assert_eq!(result.outcome, WaitOutcome::TargetFound);
        assert!(
            elapsed < Duration::from_secs(2),
            "target wait should exit early, took {elapsed:?}"
        );
        let target = select_session_target(result.snapshot.get(&id).unwrap()).unwrap();
        assert_eq!(
            target,
            SessionTarget::Direct("192.0.2.77:4699".parse().unwrap())
        );
    }

    #[test]
    fn fake_peer_discovery_wait_times_out_for_missing_uid() {
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        let present = uid(0x71);
        let missing = uid(0x72);
        {
            let mut table = lock_peers(&peers);
            let block = DeviceBlock::android(present.0, "Fake DNS-SD Peer");
            table.upsert_device_block("192.0.2.88:40000".parse().unwrap(), &block, Instant::now());
        }

        let mut dns_sd = None;
        let started = Instant::now();
        let result = wait_plain(
            &peers,
            &mut dns_sd,
            Instant::now() + Duration::from_millis(80),
            Some(missing),
        );
        assert_eq!(result.outcome, WaitOutcome::TimedOut);
        assert!(started.elapsed() >= Duration::from_millis(50));
        assert!(result.snapshot.contains(&present));

        // Without --connect-uid, wait always runs to the deadline.
        let started = Instant::now();
        let result = wait_plain(
            &peers,
            &mut dns_sd,
            Instant::now() + Duration::from_millis(40),
            None,
        );
        assert_eq!(result.outcome, WaitOutcome::TimedOut);
        assert!(started.elapsed() >= Duration::from_millis(25));
    }

    #[test]
    fn wait_for_peers_waits_for_adb_first_poll_and_prefers_adb_target() {
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        let id = uid(0x73);
        {
            let mut table = lock_peers(&peers);
            let block = DeviceBlock::android(id.0, "Dual Link Synthetic Phone");
            table.upsert_device_block("192.0.2.73:40000".parse().unwrap(), &block, Instant::now());
        }
        let first_poll_done = Arc::new(AtomicBool::new(false));
        let done_setter = Arc::clone(&first_poll_done);
        let adb_peers = Arc::clone(&peers);
        let adb_thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(40));
            {
                let mut table = lock_peers(&adb_peers);
                table.merge_adb(
                    id,
                    2,
                    Some("Dual Link Synthetic Phone"),
                    4607,
                    Instant::now(),
                );
            }
            done_setter.store(true, Ordering::Release);
        });

        let mut dns_sd = None;
        let started = Instant::now();
        let result = wait_for_peers(
            &peers,
            &mut dns_sd,
            Instant::now() + Duration::from_secs(5),
            Some(id),
            Some((&first_poll_done, Duration::from_secs(2))),
            || true,
        );
        let elapsed = started.elapsed();
        adb_thread.join().unwrap();
        assert_eq!(result.outcome, WaitOutcome::TargetFound);
        assert!(
            elapsed < Duration::from_secs(2),
            "ADB merge should end the settle wait early, took {elapsed:?}"
        );
        assert_eq!(
            select_session_target(result.snapshot.get(&id).unwrap()),
            Some(SessionTarget::Adb(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::LOCALHOST,
                4607
            ))))
        );
    }

    #[test]
    fn wait_for_peers_falls_back_to_direct_after_adb_settle_window() {
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        let id = uid(0x74);
        {
            let mut table = lock_peers(&peers);
            let block = DeviceBlock::android(id.0, "Wi-Fi Only Synthetic Phone");
            table.upsert_device_block("192.0.2.74:40000".parse().unwrap(), &block, Instant::now());
        }
        let first_poll_done = AtomicBool::new(false);
        let mut dns_sd = None;
        let started = Instant::now();
        let result = wait_for_peers(
            &peers,
            &mut dns_sd,
            Instant::now() + Duration::from_secs(5),
            Some(id),
            Some((&first_poll_done, Duration::from_millis(60))),
            || true,
        );
        let elapsed = started.elapsed();
        assert_eq!(result.outcome, WaitOutcome::TargetFound);
        assert!(elapsed >= Duration::from_millis(40), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
        assert_eq!(
            select_session_target(result.snapshot.get(&id).unwrap()),
            Some(SessionTarget::Direct("192.0.2.74:4699".parse().unwrap()))
        );

        // A completed first poll ends the settle wait immediately for a
        // direct-only peer.
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        {
            let mut table = lock_peers(&peers);
            let block = DeviceBlock::android(id.0, "Wi-Fi Only Synthetic Phone");
            table.upsert_device_block("192.0.2.74:40000".parse().unwrap(), &block, Instant::now());
        }
        let first_poll_done = AtomicBool::new(true);
        let started = Instant::now();
        let result = wait_for_peers(
            &peers,
            &mut dns_sd,
            Instant::now() + Duration::from_secs(5),
            Some(id),
            Some((&first_poll_done, Duration::from_secs(2))),
            || true,
        );
        assert_eq!(result.outcome, WaitOutcome::TargetFound);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn wait_for_peers_reports_exhausted_sources_immediately() {
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        let id = uid(0x75);
        {
            let mut table = lock_peers(&peers);
            let block = DeviceBlock::android(id.0, "Fake Peer");
            table.upsert_device_block("192.0.2.75:40000".parse().unwrap(), &block, Instant::now());
        }
        let mut dns_sd = None;
        let started = Instant::now();
        let result = wait_for_peers(
            &peers,
            &mut dns_sd,
            Instant::now() + Duration::from_secs(5),
            Some(uid(0x76)),
            None,
            || false,
        );
        assert_eq!(result.outcome, WaitOutcome::SourcesExhausted);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(result.snapshot.contains(&id));
    }

    #[test]
    fn dns_sd_resolution_merges_with_udp_and_preserves_port() {
        let peers = Mutex::new(PeerTable::new());
        let id = uid(0x81);
        let now = Instant::now();
        let block = DeviceBlock::android(id.0, "Merged Synthetic Phone");
        {
            let mut table = lock_peers(&peers);
            table.upsert_device_block("192.0.2.90:40000".parse().unwrap(), &block, now);
        }
        merge_dns_sd_event(
            &peers,
            &DnsSdEvent::Resolved {
                uid: id,
                port: 4712,
                addresses: vec!["192.0.2.90:4712".parse().unwrap()],
            },
        );
        {
            let mut table = lock_peers(&peers);
            // A later UDP block must keep the DNS-SD-resolved port.
            table.upsert_device_block("192.0.2.90:40001".parse().unwrap(), &block, Instant::now());
            let peer = table.get(&id).unwrap();
            assert_eq!(peer.ipv4.unwrap().port(), 4712);
            assert_eq!(peer.name, "Merged Synthetic Phone");
            assert_eq!(peer.category, 2);
            assert_eq!(peer.source, PeerSource::UDP.union(PeerSource::DNS_SD));
        }

        // Removed clears only the DNS-SD endpoint; the UDP peer remains.
        merge_dns_sd_event(&peers, &DnsSdEvent::Removed { uid: id });
        {
            let table = lock_peers(&peers);
            let peer = table.get(&id).unwrap();
            assert_eq!(peer.source, PeerSource::UDP);
        }
    }

    #[test]
    fn parsed_connect_uid_drives_target_selection_end_to_end() {
        let uid_hex = "A1B2C3D4E5F60718293A4B5C6D7E8F90";
        let cmd = parse_cli(
            [
                "discover",
                "--connect-uid",
                uid_hex,
                "--discover-seconds",
                "2",
                "--run-seconds",
                "4",
                "--codec",
                "2",
            ]
            .iter()
            .map(|s| (*s).to_owned()),
        )
        .unwrap();
        let CliCommand::Discover(cfg) = cmd else {
            panic!("expected discover command");
        };
        let id = Uid::from_hex(uid_hex).unwrap();
        assert_eq!(cfg.connect_uid, Some(id));
        let mut table = PeerTable::new();
        let now = Instant::now();
        let block = DeviceBlock::android(id.0, "Parsed Synthetic Phone");
        table.upsert_device_block("192.0.2.30:40000".parse().unwrap(), &block, now);
        table.merge_adb(id, 2, Some("Parsed Synthetic Phone"), 4610, now);
        let target = select_session_target(table.get(&id).unwrap()).unwrap();
        assert!(target.is_adb());
        let session = session_config_for_target(&cfg, target).unwrap();
        assert_eq!(session.connect, "127.0.0.1:4610");
        assert_eq!(session.seconds, Some(4));
        assert_eq!(session.codec_raw, 2);
    }

    #[derive(Default)]
    struct FakeAdb {
        devices: Mutex<String>,
        block: Mutex<Option<DeviceBlock>>,
        commands: Mutex<Vec<AdbCommand>>,
    }

    impl FakeAdb {
        fn commands(&self) -> Vec<AdbCommand> {
            self.commands.lock().unwrap().clone()
        }

        fn devices_count(&self) -> usize {
            self.commands
                .lock()
                .unwrap()
                .iter()
                .filter(|command| matches!(command, AdbCommand::Devices))
                .count()
        }
    }

    struct FakeAdbRunner(Arc<FakeAdb>);

    impl AdbRunner for FakeAdbRunner {
        fn run(&self, command: &AdbCommand) -> TransportResult<String> {
            self.0.commands.lock().unwrap().push(command.clone());
            match command {
                AdbCommand::Devices => Ok(self.0.devices.lock().unwrap().clone()),
                AdbCommand::Forward { .. } | AdbCommand::RemoveForward { .. } => Ok(String::new()),
            }
        }
    }

    struct FakeDeviceFetcher(Arc<FakeAdb>);

    impl DeviceInfoFetcher for FakeDeviceFetcher {
        fn fetch(&self, _addr: SocketAddr, _timeout: Duration) -> TransportResult<DeviceBlock> {
            self.0
                .block
                .lock()
                .unwrap()
                .clone()
                .ok_or(TransportError::Timeout {
                    operation: "fake device info fetch",
                })
        }
    }

    #[test]
    fn adb_watcher_loop_pauses_without_polling_and_cleans_own_forwards() {
        let fake = Arc::new(FakeAdb::default());
        let id = uid(0x91);
        *fake.devices.lock().unwrap() = "List of devices attached\nSER-SYNTH\tdevice\n".to_owned();
        *fake.block.lock().unwrap() = Some(DeviceBlock::android(id.0, "Fake USB Phone"));
        let config = AdbConfig {
            adb_path: None,
            first_port: 4610,
            poll_interval: Duration::from_millis(60),
            command_timeout: Duration::from_millis(200),
            fetch_timeout: Duration::from_millis(200),
        };
        let watcher = AdbWatcher::with_parts(
            config,
            Box::new(FakeAdbRunner(Arc::clone(&fake))),
            Box::new(FakeDeviceFetcher(Arc::clone(&fake))),
        );
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let pause = Arc::new(AtomicBool::new(false));
        let first_poll_done = Arc::new(AtomicBool::new(false));
        let handle = spawn_adb_watcher(
            watcher,
            Duration::from_millis(60),
            Arc::clone(&peers),
            Arc::clone(&stop),
            Arc::clone(&pause),
            Arc::clone(&first_poll_done),
        )
        .expect("spawn fake ADB watcher");

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_adb_peer = false;
        while Instant::now() < deadline {
            let has_adb_target = lock_peers(&peers)
                .get(&id)
                .and_then(select_session_target)
                .is_some_and(SessionTarget::is_adb);
            if has_adb_target {
                saw_adb_peer = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_adb_peer, "fake ADB peer should be merged");
        assert!(first_poll_done.load(Ordering::Acquire));
        {
            let table = lock_peers(&peers);
            let peer = table.get(&id).unwrap();
            assert_eq!(peer.adb_port, Some(4611));
            assert!(peer.usb);
            assert!(peer.source.contains(PeerSource::ADB));
            assert_eq!(peer.name, "Fake USB Phone");
        }
        let commands = fake.commands();
        assert!(commands.contains(&AdbCommand::forward("SER-SYNTH", 4610, 4697)));
        assert!(commands.contains(&AdbCommand::forward("SER-SYNTH", 4611, 4699)));
        assert!(!commands
            .iter()
            .any(|command| command.args().iter().any(|arg| arg.contains("kill-server"))));

        // Pause during a session: no further polls, forward state retained.
        pause.store(true, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(100));
        let polls_while_paused = fake.devices_count();
        thread::sleep(Duration::from_millis(220));
        assert_eq!(fake.devices_count(), polls_while_paused);
        {
            let table = lock_peers(&peers);
            let peer = table.get(&id).unwrap();
            assert_eq!(peer.adb_port, Some(4611));
            assert!(peer.source.contains(PeerSource::ADB));
        }

        // Stop: own forwards are removed and the ADB endpoint is cleared.
        stop.store(true, Ordering::Relaxed);
        let report = handle.join().expect("ADB watcher thread joins");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.removed.len(), 1);
        let commands = fake.commands();
        assert!(commands.contains(&AdbCommand::remove_forward("SER-SYNTH", 4610)));
        assert!(commands.contains(&AdbCommand::remove_forward("SER-SYNTH", 4611)));
        assert!(!commands
            .iter()
            .any(|command| command.args().iter().any(|arg| arg.contains("kill-server"))));
        assert!(lock_peers(&peers).is_empty());
    }

    #[test]
    fn runtime_start_errors_when_all_enabled_sources_fail_to_initialize() {
        let cfg = DiscoverConfig {
            discover_seconds: 1,
            sources: DiscoverSources {
                adb: true,
                udp: false,
                dns_sd: false,
            },
            adb_path: Some(PathBuf::from(
                "phone-as-webcam-host-missing-adb-dir/adb.exe",
            )),
            connect_uid: None,
            session: None,
        };
        match DiscoveryRuntime::start(&cfg) {
            Ok(_) => panic!("missing adb as the sole source must fail initialization"),
            Err(err) => {
                let message = err.to_string();
                assert!(message.contains("failed to initialize"), "{message}");
            }
        }
    }
}
