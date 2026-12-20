//! `wire-probe block`: read one raw 0x118-byte device block from TCP 4697.

use std::{
    fmt,
    fs,
    io::{
        self,
        Read,
    },
    net::{
        SocketAddr,
        TcpStream,
        ToSocketAddrs,
    },
    path::Path,
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_proto::{
    DeviceBlock,
    FrameHeader,
    ProtoError,
    DEVICE_BLOCK_LEN,
    HEADER_LEN,
};

use crate::args::BlockArgs;

/// File name used under `--out` for the raw 0x118-byte block.
pub const BLOCK_FILE_NAME: &str = "device_block_4697.bin";

/// Failure modes of the `block` probe.
#[derive(Debug)]
pub enum BlockError {
    /// Socket I/O failure.
    Io(io::Error),
    /// Fewer than 0x118 bytes arrived before timeout or peer close.
    Truncated {
        /// Bytes actually received.
        got: usize,
        /// Why reading stopped.
        reason: &'static str,
    },
    /// Header or device block failed phone-as-webcam-proto validation.
    Protocol(ProtoError),
}

impl fmt::Display for BlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::Truncated { got, reason } => write!(
                f,
                "truncated device block: received {got} of {DEVICE_BLOCK_LEN} bytes ({reason})"
            ),
            Self::Protocol(err) => write!(f, "invalid device block: {err}"),
        }
    }
}

impl std::error::Error for BlockError {}

/// Read exactly one 0x118-byte device block, bounded by an overall `timeout`
/// from the start of the first read. Stops as soon as 0x118 bytes are read.
///
/// # Errors
///
/// Returns [`BlockError::Truncated`] on timeout, peer close, or short read,
/// and [`BlockError::Io`] on other socket errors.
pub fn read_device_block(stream: &mut TcpStream, timeout: Duration) -> Result<Vec<u8>, BlockError> {
    let started = Instant::now();
    let mut buf = [0u8; DEVICE_BLOCK_LEN];
    let mut filled = 0usize;
    while filled < DEVICE_BLOCK_LEN {
        let elapsed = started.elapsed();
        if elapsed >= timeout {
            return Err(BlockError::Truncated {
                got: filled,
                reason: "timeout",
            });
        }
        let remaining = timeout
            .saturating_sub(elapsed)
            .max(Duration::from_millis(1));
        stream
            .set_read_timeout(Some(remaining))
            .map_err(BlockError::Io)?;
        match stream.read(&mut buf[filled..]) {
            Ok(0) => {
                return Err(BlockError::Truncated {
                    got: filled,
                    reason: "peer closed connection",
                });
            }
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(BlockError::Truncated {
                    got: filled,
                    reason: "timeout",
                });
            }
            Err(err) => return Err(BlockError::Io(err)),
        }
    }
    Ok(buf.to_vec())
}

/// Validate and decode a raw 0x118-byte block using phone-as-webcam-proto raw block
/// APIs, returning the decoded block and parsed header.
///
/// # Errors
///
/// Returns [`BlockError::Truncated`] for fewer than 4 bytes and
/// [`BlockError::Protocol`] when the header or block fails validation.
pub fn parse_device_block(bytes: &[u8]) -> Result<(DeviceBlock, FrameHeader), BlockError> {
    let Some(header_slice) = bytes.get(..HEADER_LEN) else {
        return Err(BlockError::Truncated {
            got: bytes.len(),
            reason: "short header",
        });
    };
    let header_array: [u8; HEADER_LEN] =
        header_slice.try_into().map_err(|_| BlockError::Truncated {
            got: bytes.len(),
            reason: "short header",
        })?;
    let header = FrameHeader::parse(header_array).map_err(BlockError::Protocol)?;
    let block = DeviceBlock::from_block(bytes).map_err(BlockError::Protocol)?;
    Ok((block, header))
}

/// Human-readable summary of a validated block.
#[must_use]
pub fn format_block_summary(
    block: &DeviceBlock,
    header: &FrameHeader,
    bytes_read: usize,
    saved_path: Option<&Path>,
) -> String {
    let saved = match saved_path {
        Some(path) => format!("\nsaved: {}", path.display()),
        None => String::new(),
    };
    format!(
        "block: type=0x{:02x} header_total_len={} bytes_read={bytes_read}\nuid={}\ncategory={} constant={}\nname={:?}{saved}",
        header.msg_type(),
        header.total_len(),
        block.uid_hex(),
        block.category,
        block.constant,
        block.name
    )
}

/// Connect to `host:port` bounded by an overall `timeout` from now. Each
/// resolved address shares the remaining budget via `connect_timeout`.
///
/// # Errors
///
/// Returns a clear error string on resolution failure, timeout, or connect
/// failure.
pub fn connect_with_timeout(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    // Start the budget before resolution so DNS time counts against the
    // overall timeout (std DNS resolution itself cannot be cancelled).
    let started = Instant::now();
    let addresses: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|err| format!("failed to resolve {host}:{port}: {err}"))?
        .collect();
    if addresses.is_empty() {
        return Err(format!("{host}:{port} resolved to no addresses"));
    }
    let mut last_error: Option<io::Error> = None;
    for address in addresses {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(format!(
                "timed out after {} ms connecting to {host}:{port}",
                timeout.as_millis()
            ));
        }
        match TcpStream::connect_timeout(&address, remaining) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_error = Some(err),
        }
    }
    let detail = last_error.map_or_else(|| "unknown error".to_owned(), |err| err.to_string());
    Err(format!(
        "failed to connect to {host}:{port} within {} ms: {detail}",
        timeout.as_millis()
    ))
}

/// Execute `wire-probe block`.
///
/// `--timeout-ms` is an overall budget covering TCP connect plus reading the
/// 0x118-byte device block.
///
/// # Errors
///
/// Returns a clear error string on connect, timeout/truncation, validation,
/// or output failures.
pub fn run_block(args: &BlockArgs) -> Result<(), String> {
    let timeout = Duration::from_millis(args.timeout_ms);
    let started = Instant::now();
    let mut stream = connect_with_timeout(&args.host, args.port, timeout)?;
    let _ = stream.set_nodelay(true);
    let remaining = timeout.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(format!(
            "timed out after {} ms connecting to {}:{} before the device block could be read",
            args.timeout_ms, args.host, args.port
        ));
    }
    let bytes = read_device_block(&mut stream, remaining).map_err(|err| {
        format!(
            "failed to read device block from {}:{}: {err}",
            args.host, args.port
        )
    })?;
    let (block, header) = parse_device_block(&bytes).map_err(|err| {
        format!(
            "invalid device block from {}:{}: {err}",
            args.host, args.port
        )
    })?;
    let saved_path = match &args.out {
        Some(dir) => {
            fs::create_dir_all(dir).map_err(|err| {
                format!(
                    "failed to create output directory '{}': {err}",
                    dir.display()
                )
            })?;
            let path = dir.join(BLOCK_FILE_NAME);
            fs::write(&path, &bytes)
                .map_err(|err| format!("failed to write '{}': {err}", path.display()))?;
            Some(path)
        }
        None => None,
    };
    println!(
        "{}",
        format_block_summary(&block, &header, bytes.len(), saved_path.as_deref())
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        net::{
            TcpListener,
            TcpStream,
        },
        sync::mpsc,
        thread,
    };

    use super::*;

    fn connected_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let client = TcpStream::connect(addr).expect("connect loopback");
        let (server, _) = listener.accept().expect("accept loopback");
        (client, server)
    }

    #[test]
    fn parses_valid_android_block() {
        let block = DeviceBlock::android([0xab; 16], "Probe Phone");
        let bytes = block.to_block();
        assert_eq!(bytes.len(), DEVICE_BLOCK_LEN);
        let (decoded, header) = parse_device_block(&bytes).expect("valid block");
        assert_eq!(decoded, block);
        assert_eq!(header.msg_type(), 0x01);
        assert_eq!(header.total_len(), 0x118);
        assert_eq!(decoded.uid_hex(), "AB".repeat(16));
        assert_eq!(decoded.category, 2);
        assert_eq!(decoded.constant, 2);
        assert_eq!(decoded.name, "Probe Phone");
        let saved = Path::new("out/device_block_4697.bin");
        let summary = format_block_summary(&decoded, &header, bytes.len(), Some(saved));
        assert!(
            summary.contains("type=0x01 header_total_len=280 bytes_read=280"),
            "{summary}"
        );
        assert!(
            summary.contains(&format!("uid={}", "AB".repeat(16))),
            "{summary}"
        );
        assert!(summary.contains("category=2 constant=2"), "{summary}");
        assert!(summary.contains("name=\"Probe Phone\""), "{summary}");
        assert!(
            summary.contains("saved: out/device_block_4697.bin"),
            "{summary}"
        );
    }

    #[test]
    fn rejects_truncated_and_invalid_blocks() {
        let valid = DeviceBlock::android([1; 16], "X").to_block();

        match parse_device_block(&valid[..50]) {
            Err(BlockError::Protocol(ProtoError::Truncated {
                expected: 280,
                actual: 50,
            })) => {}
            other => panic!("expected protocol truncation, got {other:?}"),
        }
        match parse_device_block(&valid[..2]) {
            Err(BlockError::Truncated { got: 2, .. }) => {}
            other => panic!("expected truncated header, got {other:?}"),
        }

        let mut wrong_type = valid;
        wrong_type[3] = 0x02;
        match parse_device_block(&wrong_type) {
            Err(BlockError::Protocol(ProtoError::UnexpectedMessageType { .. })) => {}
            other => panic!("expected unexpected message type, got {other:?}"),
        }

        let mut short_declared = valid;
        short_declared[..4].copy_from_slice(&0x0100_0004u32.to_le_bytes());
        match parse_device_block(&short_declared) {
            Err(BlockError::Protocol(ProtoError::PayloadTooShort { .. })) => {}
            other => panic!("expected payload too short, got {other:?}"),
        }

        let mut too_long = valid;
        too_long[..4].copy_from_slice(&0x014c_4b41u32.to_le_bytes());
        match parse_device_block(&too_long) {
            Err(BlockError::Protocol(ProtoError::FrameTooLong { .. })) => {}
            other => panic!("expected frame too long, got {other:?}"),
        }

        // Error text is clear and non-empty.
        let text = BlockError::Truncated {
            got: 12,
            reason: "timeout",
        }
        .to_string();
        assert!(
            text.contains("received 12 of 280 bytes (timeout)"),
            "{text}"
        );
    }

    #[test]
    fn reads_block_split_across_many_tcp_segments() {
        let (mut client, mut server) = connected_pair();
        let block = DeviceBlock::android([0x5a; 16], "Split Phone");
        let bytes = block.to_block();
        let (tx, rx) = mpsc::channel();
        let writer = thread::spawn(move || {
            for chunk in bytes.chunks(37) {
                server.write_all(chunk).expect("server write");
                thread::sleep(Duration::from_millis(5));
            }
            tx.send(()).expect("signal writer done");
            // Keep the connection open; the probe must stop at 0x118 bytes.
            thread::sleep(Duration::from_millis(50));
        });
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("client timeout");
        let received = read_device_block(&mut client, Duration::from_secs(2)).expect("read block");
        assert_eq!(received, bytes);
        rx.recv_timeout(Duration::from_secs(2))
            .expect("writer finished");
        writer.join().expect("join writer");
        let (decoded, _) = parse_device_block(&received).expect("valid");
        assert_eq!(decoded.name, "Split Phone");
    }

    #[test]
    fn reports_truncation_on_peer_close() {
        let (mut client, mut server) = connected_pair();
        let writer = thread::spawn(move || {
            server.write_all(&[0u8; 10]).expect("server write");
            drop(server);
        });
        let err = read_device_block(&mut client, Duration::from_secs(2)).expect_err("must fail");
        writer.join().expect("join writer");
        match err {
            BlockError::Truncated { got: 10, reason } => {
                assert_eq!(reason, "peer closed connection");
            }
            other => panic!("expected truncated on close, got {other:?}"),
        }
    }

    #[test]
    fn connect_with_timeout_connects_and_honors_zero_budget() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        let client =
            connect_with_timeout("127.0.0.1", port, Duration::from_secs(1)).expect("connect");
        let (server, _) = listener.accept().expect("accept loopback");
        assert_eq!(client.peer_addr().expect("peer addr").port(), port);
        assert_eq!(server.local_addr().expect("local addr").port(), port);

        let started = Instant::now();
        let err = connect_with_timeout("127.0.0.1", port, Duration::ZERO)
            .expect_err("zero budget must fail");
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn reports_timeout_when_peer_sends_nothing() {
        let (mut client, _server) = connected_pair();
        let started = Instant::now();
        let err = read_device_block(&mut client, Duration::from_millis(80)).expect_err("must fail");
        assert!(started.elapsed() >= Duration::from_millis(60));
        match err {
            BlockError::Truncated { got: 0, reason } => assert_eq!(reason, "timeout"),
            other => panic!("expected timeout truncation, got {other:?}"),
        }
    }
}
