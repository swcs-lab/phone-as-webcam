//! Local QR pairing listener (`FR-005`).
//!
//! The desktop displays a short-lived QR offer (see
//! [`phone_as_webcam_proto::PairingOffer`]) containing its LAN IPv4 address,
//! an ephemeral pairing port and a random 128-bit token. The phone scans the
//! QR, connects to that pairing port and sends the token; once accepted the
//! listener stops and reports the phone's session endpoint (`<phone-ip>:4699`).
//! The caller then uses the normal TCP 4699 session flow.
//!
//! Security properties:
//! - listener binds only the advertised local IPv4 address and an ephemeral
//!   port, and only while the offer is open;
//! - tokens come from the OS CSPRNG and are compared in constant time;
//! - the offer is single-use and has a bounded lifetime;
//! - QR payloads and tokens are never logged here.
//!
//! No `unsafe` is used.

use std::{
    fmt,
    io::{
        Read,
        Write,
    },
    net::{
        IpAddr,
        Ipv4Addr,
        SocketAddr,
        SocketAddrV4,
        TcpListener,
        TcpStream,
    },
    sync::{
        atomic::{
            AtomicBool,
            Ordering,
        },
        mpsc::{
            self,
            Receiver,
        },
        Arc,
    },
    thread::{
        self,
        JoinHandle,
    },
    time::{
        Duration,
        Instant,
        SystemTime,
        UNIX_EPOCH,
    },
};

use phone_as_webcam_proto::{
    encode_pairing_error,
    parse_pairing_request,
    PairingOffer,
    PAIRING_MAX_LINE_LEN,
    PAIRING_OK_REPLY,
    PAIRING_TOKEN_LEN,
};

/// Session port the phone listens on after pairing.
pub const PHONE_SESSION_PORT: u16 = 4699;
/// Default pairing offer lifetime.
pub const DEFAULT_PAIRING_TTL: Duration = Duration::from_secs(120);
/// Poll interval of the pairing accept loop.
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Total time allowed for one accepted pairing connection (local line exchange).
const CONNECTION_IO_TIMEOUT: Duration = Duration::from_millis(400);
/// Per-read timeout so connection handlers can observe cancel/expiry promptly.
const CONNECTION_READ_POLL: Duration = Duration::from_millis(25);

/// Failure to start a pairing listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingStartError {
    /// No suitable non-loopback IPv4 interface was found for the QR offer.
    NoLanInterface,
    /// OS random number generation failed.
    RandomUnavailable,
    /// The pairing TCP listener could not bind the selected address.
    Bind(String),
    /// A background thread could not be spawned.
    Thread(String),
}

impl fmt::Display for PairingStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLanInterface => f.write_str("no LAN IPv4 interface available"),
            Self::RandomUnavailable => f.write_str("OS random generator unavailable"),
            Self::Bind(message) => write!(f, "could not bind pairing port: {message}"),
            Self::Thread(message) => write!(f, "could not start pairing thread: {message}"),
        }
    }
}

impl std::error::Error for PairingStartError {}

/// Active local QR pairing offer.
///
/// Dropping this value (or calling [`PairingListener::cancel`]) stops the
/// listener and invalidates the QR offer immediately.
pub struct PairingListener {
    qr_string: String,
    deadline: Instant,
    result: Receiver<SocketAddr>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl fmt::Debug for PairingListener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never expose the QR payload/token in debug output.
        f.debug_struct("PairingListener")
            .field("expires_in", &self.expires_in())
            .finish_non_exhaustive()
    }
}

impl PairingListener {
    /// Starts a pairing listener on the selected LAN IPv4 address with the
    /// default offer lifetime.
    ///
    /// # Errors
    ///
    /// Returns [`PairingStartError`] when no LAN IPv4 interface exists, the OS
    /// RNG fails, the port cannot be bound or the accept thread cannot start.
    pub fn start() -> Result<Self, PairingStartError> {
        let host = pick_lan_ipv4().ok_or(PairingStartError::NoLanInterface)?;
        Self::start_with(host, DEFAULT_PAIRING_TTL)
    }

    /// Start on an explicit IPv4 address and lifetime (used by tests).
    fn start_with(host: Ipv4Addr, ttl: Duration) -> Result<Self, PairingStartError> {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let mut token = [0u8; PAIRING_TOKEN_LEN];
        getrandom::fill(&mut token).map_err(|_| PairingStartError::RandomUnavailable)?;
        let listener = TcpListener::bind(SocketAddrV4::new(host, 0))
            .map_err(|error| PairingStartError::Bind(error.to_string()))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| PairingStartError::Bind(error.to_string()))?;
        let port = listener
            .local_addr()
            .map_err(|error| PairingStartError::Bind(error.to_string()))?
            .port();
        let expires_unix = now_unix.saturating_add(ttl.as_secs().max(1));
        let offer = PairingOffer::new(host, port, token, expires_unix);
        let qr_string = offer.to_qr_string();
        let deadline = Instant::now() + ttl;
        let stop = Arc::new(AtomicBool::new(false));
        let (result_tx, result_rx) = mpsc::channel();
        let thread_stop = Arc::clone(&stop);
        let join = thread::Builder::new()
            .name("pw-pairing".to_owned())
            .spawn(move || {
                accept_loop(listener, token, deadline, thread_stop, result_tx);
            })
            .map_err(|error| PairingStartError::Thread(error.to_string()))?;
        Ok(Self {
            qr_string,
            deadline,
            result: result_rx,
            stop,
            join: Some(join),
        })
    }

    /// QR payload string to render as a QR code. Never log this value.
    #[must_use]
    pub fn qr_string(&self) -> &str {
        &self.qr_string
    }

    /// Remaining lifetime, clamped at zero.
    #[must_use]
    pub fn expires_in(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Whether the offer lifetime has elapsed.
    #[must_use]
    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    /// Non-blocking check for a successfully paired phone. Returns the normal
    /// session endpoint (`<phone-ip>:4699`) at most once.
    #[must_use]
    pub fn poll(&self) -> Option<SocketAddr> {
        self.result.try_recv().ok()
    }

    /// Stops the listener and waits for the accept thread to exit.
    pub fn cancel(mut self) {
        self.stop_listener();
    }

    fn stop_listener(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for PairingListener {
    fn drop(&mut self) {
        self.stop_listener();
    }
}

/// Constant-time comparison for fixed-size tokens.
fn tokens_equal(left: &[u8; PAIRING_TOKEN_LEN], right: &[u8; PAIRING_TOKEN_LEN]) -> bool {
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Picks a suitable LAN IPv4 address for the QR offer.
///
/// Prefers 192.168/16 home-LAN addresses, then other RFC 1918 private
/// addresses, then remaining non-loopback/non-link-local addresses; returns
/// `None` when only loopback/link-local interfaces exist.
fn pick_lan_ipv4() -> Option<Ipv4Addr> {
    let interfaces = if_addrs::get_if_addrs().ok()?;
    let mut candidates: Vec<Ipv4Addr> = interfaces
        .into_iter()
        .filter(|interface| !interface.is_loopback())
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(v4) => Some(v4.ip),
            if_addrs::IfAddr::V6(_) => None,
        })
        .filter(|ip| {
            !ip.is_unspecified()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !ip.is_multicast()
        })
        .collect();
    candidates.sort_unstable_by_key(|ip| (lan_ipv4_rank(*ip), *ip));
    candidates.dedup();
    candidates.into_iter().next()
}

fn lan_ipv4_rank(ip: Ipv4Addr) -> u8 {
    let octets = ip.octets();
    if octets[0] == 192 && octets[1] == 168 {
        0
    } else if ip.is_private() {
        1
    } else {
        2
    }
}

fn accept_loop(
    listener: TcpListener,
    token: [u8; PAIRING_TOKEN_LEN],
    deadline: Instant,
    stop: Arc<AtomicBool>,
    result: mpsc::Sender<SocketAddr>,
) {
    let claimed = Arc::new(AtomicBool::new(false));
    while !stop.load(Ordering::SeqCst) {
        if Instant::now() >= deadline {
            return;
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                let thread_stop = Arc::clone(&stop);
                let thread_claimed = Arc::clone(&claimed);
                let thread_result = result.clone();
                // Handle each connection on its own short-lived thread so a
                // slow/malicious client cannot block valid pairings or Cancel.
                let _ = thread::Builder::new()
                    .name("pw-pair-conn".to_owned())
                    .spawn(move || {
                        handle_connection(
                            stream,
                            peer,
                            &token,
                            deadline,
                            &thread_stop,
                            &thread_claimed,
                            &thread_result,
                        );
                    });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(_) => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
        }
    }
}

/// Handles one pairing connection with a total deadline and cancel checks.
fn handle_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    token: &[u8; PAIRING_TOKEN_LEN],
    deadline: Instant,
    stop: &AtomicBool,
    claimed: &AtomicBool,
    result: &mpsc::Sender<SocketAddr>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(CONNECTION_READ_POLL));
    let _ = stream.set_write_timeout(Some(CONNECTION_IO_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let connection_deadline = deadline.min(Instant::now() + CONNECTION_IO_TIMEOUT);

    let mut buffer = [0u8; PAIRING_MAX_LINE_LEN + 1];
    let mut filled = 0usize;
    while filled < buffer.len()
        && !stop.load(Ordering::SeqCst)
        && Instant::now() < connection_deadline
    {
        match stream.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => {
                filled += read;
                if buffer[..filled].contains(&b'\n') {
                    break;
                }
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }
    if stop.load(Ordering::SeqCst) {
        return;
    }
    let Ok(line) = core::str::from_utf8(&buffer[..filled]) else {
        let _ = stream.write_all(encode_pairing_error("protocol").as_bytes());
        return;
    };
    let Ok(request_token) = parse_pairing_request(line) else {
        let reply = if Instant::now() >= deadline {
            encode_pairing_error("expired")
        } else {
            encode_pairing_error("protocol")
        };
        let _ = stream.write_all(reply.as_bytes());
        return;
    };
    if Instant::now() >= deadline {
        let _ = stream.write_all(encode_pairing_error("expired").as_bytes());
        return;
    }
    if !tokens_equal(&request_token, token) {
        let _ = stream.write_all(encode_pairing_error("token").as_bytes());
        return;
    }
    if claimed
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        let _ = stream.write_all(encode_pairing_error("token").as_bytes());
        return;
    }
    if stream.write_all(PAIRING_OK_REPLY.as_bytes()).is_err() {
        return;
    }
    let _ = stream.flush();
    let endpoint = match peer.ip() {
        IpAddr::V4(ip) => SocketAddr::V4(SocketAddrV4::new(ip, PHONE_SESSION_PORT)),
        IpAddr::V6(ip) => SocketAddr::V6(std::net::SocketAddrV6::new(ip, PHONE_SESSION_PORT, 0, 0)),
    };
    let _ = result.send(endpoint);
    stop.store(true, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use phone_as_webcam_proto::{
        encode_pairing_request,
        parse_pairing_reply,
        PairingReply,
    };

    use super::*;

    fn token() -> [u8; 16] {
        [7u8; 16]
    }

    fn loopback_listener() -> PairingListener {
        PairingListener::start_with(Ipv4Addr::LOCALHOST, Duration::from_secs(5))
            .expect("listener starts on loopback")
    }

    fn offer_from(listener: &PairingListener) -> PairingOffer {
        PairingOffer::from_qr_string(listener.qr_string()).expect("valid QR payload")
    }

    fn request_reply(offer: &PairingOffer, timeout: Duration) -> Result<PairingReply, String> {
        let address = SocketAddrV4::new(offer.host, offer.port);
        let mut stream =
            TcpStream::connect_timeout(&address.into(), timeout).map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        stream
            .write_all(encode_pairing_request(&offer.token).as_bytes())
            .map_err(|e| e.to_string())?;
        stream.flush().map_err(|e| e.to_string())?;
        let mut buffer = [0u8; PAIRING_MAX_LINE_LEN + 1];
        let mut filled = 0usize;
        while filled < buffer.len() {
            match stream.read(&mut buffer[filled..]) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    filled += read;
                    if buffer[..filled].contains(&b'\n') {
                        break;
                    }
                }
            }
        }
        let line = core::str::from_utf8(&buffer[..filled]).map_err(|e| e.to_string())?;
        parse_pairing_reply(line).map_err(|e| e.to_string())
    }

    #[test]
    fn accepts_valid_request_once_and_reports_session_endpoint() {
        let listener = loopback_listener();
        let offer = offer_from(&listener);
        assert_eq!(offer.host, Ipv4Addr::LOCALHOST);
        assert_ne!(offer.port, 0);
        assert_ne!(offer.port, PHONE_SESSION_PORT);
        assert!(listener.expires_in() <= Duration::from_secs(5));
        assert!(!listener.is_expired());

        let reply = request_reply(&offer, Duration::from_secs(1)).expect("request sent");
        assert_eq!(reply, PairingReply::Ok);

        let deadline = Instant::now() + Duration::from_secs(1);
        let mut endpoint = None;
        while Instant::now() < deadline {
            if let Some(found) = listener.poll() {
                endpoint = Some(found);
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let endpoint = endpoint.expect("phone endpoint reported");
        assert_eq!(
            endpoint,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), PHONE_SESSION_PORT)
        );
        // Single-use: a second request is refused because the listener closed.
        assert!(request_reply(&offer, Duration::from_millis(300)).is_err());
    }

    #[test]
    fn rejects_wrong_token_but_stays_available() {
        let listener = loopback_listener();
        let offer = offer_from(&listener);
        let mut wrong = offer;
        wrong.token = token();
        assert_ne!(wrong.token, offer.token);
        assert_eq!(
            request_reply(&wrong, Duration::from_secs(1)).expect("reply"),
            PairingReply::Rejected("token".to_owned())
        );
        assert!(listener.poll().is_none());
        assert_eq!(
            request_reply(&offer, Duration::from_secs(1)).expect("reply"),
            PairingReply::Ok
        );
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && listener.poll().is_none() {
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn rejects_malformed_request_and_expires() {
        let listener = loopback_listener();
        let offer = offer_from(&listener);
        let mut stream = TcpStream::connect((offer.host, offer.port)).expect("connect");
        stream
            .write_all(b"PAWPAIR/1 nothex\n")
            .expect("write malformed");
        let mut buffer = [0u8; 64];
        let read = stream.read(&mut buffer).expect("read reply");
        assert_eq!(
            core::str::from_utf8(&buffer[..read]).unwrap_or(""),
            "ERR protocol\n"
        );
        assert!(listener.poll().is_none());

        // Expiry stops the accept loop and invalidates remaining requests.
        let short = PairingListener::start_with(Ipv4Addr::LOCALHOST, Duration::from_millis(80))
            .expect("short listener");
        let short_offer = offer_from(&short);
        thread::sleep(Duration::from_millis(140));
        assert!(short.is_expired());
        assert!(request_reply(&short_offer, Duration::from_millis(300)).is_err());
        assert!(short.poll().is_none());
    }

    #[test]
    fn cancel_stops_listener_and_drops_offer() {
        let listener = loopback_listener();
        let offer = offer_from(&listener);
        listener.cancel();
        assert!(request_reply(&offer, Duration::from_millis(300)).is_err());
    }

    #[test]
    fn slow_client_does_not_block_valid_pairing_or_cancel() {
        let listener = loopback_listener();
        let offer = offer_from(&listener);
        // Open a slow/non-completing connection (no newline).
        let mut slow = TcpStream::connect((offer.host, offer.port)).expect("connect slow");
        slow.write_all(b"PAWPAIR/1 ").expect("partial write");
        thread::sleep(Duration::from_millis(30));
        // A valid request is still served promptly while the slow one stalls.
        let started = Instant::now();
        assert_eq!(
            request_reply(&offer, Duration::from_secs(1)).expect("valid reply"),
            PairingReply::Ok
        );
        assert!(started.elapsed() < Duration::from_millis(300));
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && listener.poll().is_none() {
            thread::sleep(Duration::from_millis(5));
        }
        drop(slow);

        // Cancel must return promptly even with an active slow client.
        let second_listener = loopback_listener();
        let offer2 = offer_from(&second_listener);
        let mut slow2 = TcpStream::connect((offer2.host, offer2.port)).expect("connect slow2");
        slow2.write_all(b"PAWPAIR/1 ").expect("partial write");
        thread::sleep(Duration::from_millis(30));
        let started = Instant::now();
        second_listener.cancel();
        assert!(started.elapsed() < Duration::from_millis(250));
        drop(slow2);
    }

    #[test]
    fn qr_payload_has_expected_prefix_and_debug_does_not_leak_token() {
        let listener = loopback_listener();
        let text = listener.qr_string();
        assert!(text.starts_with(phone_as_webcam_proto::PAIRING_QR_PREFIX));
        assert_eq!(text.matches(':').count(), 5); // 2 in prefix + 3 separators
        let debug = format!("{listener:?}");
        assert!(!debug.contains(text));
        let token_hex = text.split(':').nth(4).unwrap();
        assert_eq!(token_hex.len(), 32);
        assert!(!debug.contains(token_hex));
        let offer = offer_from(&listener);
        let offer_debug = format!("{offer:?}");
        assert!(!offer_debug.contains(token_hex));
        assert!(offer_debug.contains("<redacted>"));
    }
}
