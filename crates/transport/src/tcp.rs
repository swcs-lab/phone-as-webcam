//! TCP helpers for direct sessions, device-info fetches, and framed streams.
//!
//! Every blocking operation runs against an explicit timeout:
//!
//! - [`connect_addr`] / [`connect_addr_with_timeouts`] use `socket2`'s portable
//!   connect timeout, enable `TCP_NODELAY`, and install read/write timeouts.
//! - [`fetch_device_block`] reads exactly the 0x118-byte device-info block from
//!   TCP 4697 within a single deadline.
//! - [`FramedStream`] wraps a [`TcpStream`] with a bounded [`FrameBuffer`]
//!   reassembler. Each read pulls at most 64 KiB, drains complete frames right
//!   after every push, and reports timeouts/EOF explicitly instead of blocking
//!   forever.

use std::{
    io::{
        self,
        ErrorKind,
        Read,
        Write,
    },
    net::{
        SocketAddr,
        TcpStream,
        ToSocketAddrs,
    },
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_proto::{
    DeviceBlock,
    Frame,
    FrameBuffer,
    FrameHeader,
    ProtoError,
    DEVICE_BLOCK_LEN,
};
use socket2::{
    Domain,
    Protocol,
    SockAddr,
    Socket,
    Type,
};

use crate::error::{
    TransportError,
    TransportResult,
};

/// Default timeout for establishing a TCP connection (10 seconds).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default timeout for socket reads/writes (2 seconds). This is long enough
/// for handshake probing loops that treat timeouts as "no data yet" and short
/// enough that a stalled peer cannot hold a worker forever.
pub const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(2);
/// Largest single read chunk accepted by [`FramedStream::read_frames`] (64 KiB).
pub const MAX_READ_CHUNK: usize = 64 * 1024;

/// Connect, read, and write timeouts for [`connect_addr_with_timeouts`] and
/// [`FramedStream::connect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpTimeouts {
    /// Timeout for the TCP handshake.
    pub connect: Duration,
    /// Timeout for each read from the socket.
    pub read: Duration,
    /// Timeout for each write to the socket.
    pub write: Duration,
}

impl Default for TcpTimeouts {
    fn default() -> Self {
        Self {
            connect: DEFAULT_CONNECT_TIMEOUT,
            read: DEFAULT_IO_TIMEOUT,
            write: DEFAULT_IO_TIMEOUT,
        }
    }
}

fn ensure_nonzero(timeouts: &TcpTimeouts) -> TransportResult<()> {
    if timeouts.connect.is_zero() || timeouts.read.is_zero() || timeouts.write.is_zero() {
        return Err(TransportError::InvalidConfig(
            "TCP connect/read/write timeouts must all be greater than zero".to_string(),
        ));
    }
    Ok(())
}

/// Connect to `addr` with a connect timeout, enable `TCP_NODELAY`, and apply
/// the default 2-second read/write timeouts.
///
/// # Errors
///
/// Returns [`TransportError::Timeout`] if the connection attempt times out,
/// [`TransportError::InvalidConfig`] if `timeout` is zero, or
/// [`TransportError::Io`] for other socket errors.
pub fn connect_addr(addr: SocketAddr, timeout: Duration) -> TransportResult<TcpStream> {
    connect_addr_with_timeouts(
        addr,
        TcpTimeouts {
            connect: timeout,
            ..TcpTimeouts::default()
        },
    )
}

/// Connect to `addr` using explicit connect/read/write timeouts.
///
/// `TCP_NODELAY` is enabled and the supplied read/write timeouts remain set on
/// the returned stream.
///
/// # Errors
///
/// Returns [`TransportError::Timeout`] if the connection attempt times out,
/// [`TransportError::InvalidConfig`] if any timeout is zero, or
/// [`TransportError::Io`] for other socket errors.
pub fn connect_addr_with_timeouts(
    addr: SocketAddr,
    timeouts: TcpTimeouts,
) -> TransportResult<TcpStream> {
    ensure_nonzero(&timeouts)?;
    let domain = match addr {
        SocketAddr::V4(_) => Domain::IPV4,
        SocketAddr::V6(_) => Domain::IPV6,
    };
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_tcp_nodelay(true)?;
    let target = SockAddr::from(addr);
    match socket.connect_timeout(&target, timeouts.connect) {
        Ok(()) => {}
        Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
            return Err(TransportError::Timeout {
                operation: "tcp connect",
            });
        }
        Err(err) => {
            if !is_spurious_connect_hangup(&socket, &err) {
                return Err(TransportError::Io(err));
            }
            // On Windows, socket2's WSAPoll-based connect timeout reports
            // POLLHUP without an SO_ERROR value when the peer accepts and
            // closes very quickly. A clear SO_ERROR plus a successful peer
            // lookup means the connection was actually established; restore
            // blocking mode defensively before using the socket.
            socket.set_nonblocking(false)?;
        }
    }
    socket.set_read_timeout(Some(timeouts.read))?;
    socket.set_write_timeout(Some(timeouts.write))?;
    Ok(TcpStream::from(socket))
}

fn is_spurious_connect_hangup(socket: &Socket, err: &io::Error) -> bool {
    #[cfg(windows)]
    {
        err.raw_os_error().is_none()
            && err.kind() == ErrorKind::Other
            && err.to_string().contains("POLLHUP")
            && matches!(socket.take_error(), Ok(None))
            && socket.peer_addr().is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (socket, err);
        false
    }
}

fn connect_until(addrs: &[SocketAddr], deadline: Instant) -> TransportResult<TcpStream> {
    let mut last_error: Option<TransportError> = None;
    for &addr in addrs {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(TransportError::Timeout {
                operation: "tcp connect",
            });
        }
        let timeouts = TcpTimeouts {
            connect: remaining,
            ..TcpTimeouts::default()
        };
        match connect_addr_with_timeouts(addr, timeouts) {
            Ok(stream) => return Ok(stream),
            Err(err @ TransportError::Timeout { .. }) => {
                last_error = Some(err);
                if deadline.saturating_duration_since(Instant::now()).is_zero() {
                    break;
                }
            }
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        TransportError::Io(io::Error::new(
            ErrorKind::NotFound,
            "address resolved to no socket addresses",
        ))
    }))
}

/// Connect to a peer device-info endpoint (TCP 4697), read exactly the
/// 0x118-byte device block within `timeout`, validate it, and decode it.
///
/// `addr` accepts anything implementing [`ToSocketAddrs`] (for example a
/// [`SocketAddr`] or `"127.0.0.1:4600"`). When resolution yields several
/// addresses, each is tried in order while the single overall deadline allows.
/// Hostname resolution itself is performed by the OS resolver through
/// [`ToSocketAddrs`] and is not interruptible, but it counts against the same
/// deadline, so no connection is attempted after the timeout has elapsed.
///
/// Exactly 0x118 bytes are read. The block must decode via
/// [`DeviceBlock::from_block`] and its header must not declare a total length
/// larger than the 0x118-byte reply (which would mean the block is truncated).
///
/// # Errors
///
/// Returns [`TransportError::Timeout`] when resolution, connection, or reading
/// exceeds `timeout`, [`TransportError::UnexpectedEof`] when the peer closes
/// before 0x118 bytes arrive, [`TransportError::Proto`] when the block is
/// invalid or its declared length exceeds 0x118, [`TransportError::InvalidConfig`]
/// when `timeout` is zero or too large, or [`TransportError::Io`] for
/// socket/resolution errors.
pub fn fetch_device_block<A: ToSocketAddrs>(
    addr: A,
    timeout: Duration,
) -> TransportResult<DeviceBlock> {
    if timeout.is_zero() {
        return Err(TransportError::InvalidConfig(
            "device block timeout must be greater than zero".to_string(),
        ));
    }
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| TransportError::InvalidConfig("timeout is too large".to_string()))?;
    let addrs: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
    if addrs.is_empty() {
        return Err(TransportError::Io(io::Error::new(
            ErrorKind::NotFound,
            "address resolved to no socket addresses",
        )));
    }
    let mut stream = connect_until(&addrs, deadline)?;
    let mut block = [0u8; DEVICE_BLOCK_LEN];
    let mut filled = 0usize;
    while filled < DEVICE_BLOCK_LEN {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(TransportError::Timeout {
                operation: "read device block",
            });
        }
        stream.set_read_timeout(Some(remaining))?;
        match stream.read(&mut block[filled..]) {
            Ok(0) => {
                return Err(TransportError::UnexpectedEof {
                    expected: DEVICE_BLOCK_LEN,
                    actual: filled,
                });
            }
            Ok(n) => filled += n,
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(TransportError::Timeout {
                    operation: "read device block",
                });
            }
            Err(err) => return Err(TransportError::Io(err)),
        }
    }
    let decoded = DeviceBlock::from_block(&block).map_err(TransportError::Proto)?;
    let header = FrameHeader::parse([block[0], block[1], block[2], block[3]])
        .map_err(TransportError::Proto)?;
    if header.total_len() > DEVICE_BLOCK_LEN {
        return Err(TransportError::Proto(ProtoError::Truncated {
            expected: header.total_len(),
            actual: DEVICE_BLOCK_LEN,
        }));
    }
    Ok(decoded)
}

fn add_count(counter: &mut u64, amount: usize) {
    *counter = counter.saturating_add(u64::try_from(amount).unwrap_or(u64::MAX));
}

/// Incremental framed I/O over a [`TcpStream`].
///
/// The wrapper owns a [`FrameBuffer`] reassembler and a fixed 64 KiB scratch
/// buffer. Reads are bounded per call (at most `max_chunk` socket bytes, with
/// `max_chunk <= 64 KiB`), and complete frames are drained immediately after
/// each push, so buffered data never exceeds what a single validated frame
/// plus one bounded chunk requires. Invalid headers poison the buffer and are
/// reported as [`TransportError::Proto`].
///
/// The stream is intended for one reader and one writer at a time (for example
/// a single RX thread and a separate TX thread using two cloned `TcpStream`
/// handles, each with its own `FramedStream` for writes).
#[derive(Debug)]
pub struct FramedStream {
    stream: TcpStream,
    buffer: FrameBuffer,
    scratch: Vec<u8>,
    bytes_read: u64,
    bytes_written: u64,
    eof: bool,
    poisoned: Option<ProtoError>,
    write_tainted: bool,
}

impl FramedStream {
    /// Wrap a connected stream with `TCP_NODELAY` and the default 2-second
    /// read/write timeouts.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Io`] if socket options cannot be applied.
    pub fn new(stream: TcpStream) -> TransportResult<Self> {
        Self::with_timeouts(stream, DEFAULT_IO_TIMEOUT, DEFAULT_IO_TIMEOUT)
    }

    /// Wrap a connected stream with explicit non-zero read/write timeouts and
    /// `TCP_NODELAY`.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::InvalidConfig`] when either timeout is zero,
    /// or [`TransportError::Io`] if socket options cannot be applied.
    pub fn with_timeouts(
        stream: TcpStream,
        read_timeout: Duration,
        write_timeout: Duration,
    ) -> TransportResult<Self> {
        if read_timeout.is_zero() || write_timeout.is_zero() {
            return Err(TransportError::InvalidConfig(
                "TCP read/write timeouts must be greater than zero".to_string(),
            ));
        }
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(read_timeout))?;
        stream.set_write_timeout(Some(write_timeout))?;
        Ok(Self {
            stream,
            buffer: FrameBuffer::new(),
            scratch: vec![0u8; MAX_READ_CHUNK],
            bytes_read: 0,
            bytes_written: 0,
            eof: false,
            poisoned: None,
            write_tainted: false,
        })
    }

    /// Connect to `addr` and wrap the resulting stream using `timeouts`.
    ///
    /// # Errors
    ///
    /// Propagates the errors of [`connect_addr_with_timeouts`] and
    /// [`FramedStream::with_timeouts`].
    pub fn connect(addr: SocketAddr, timeouts: TcpTimeouts) -> TransportResult<Self> {
        let stream = connect_addr_with_timeouts(addr, timeouts)?;
        Self::with_timeouts(stream, timeouts.read, timeouts.write)
    }

    /// Replace the read timeout used by subsequent reads.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::InvalidConfig`] for a zero timeout, or
    /// [`TransportError::Io`] if the socket option cannot be applied.
    pub fn set_read_timeout(&self, timeout: Duration) -> TransportResult<()> {
        if timeout.is_zero() {
            return Err(TransportError::InvalidConfig(
                "TCP read timeout must be greater than zero".to_string(),
            ));
        }
        self.stream
            .set_read_timeout(Some(timeout))
            .map_err(TransportError::Io)
    }

    /// Replace the write timeout used by subsequent writes.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::InvalidConfig`] for a zero timeout, or
    /// [`TransportError::Io`] if the socket option cannot be applied.
    pub fn set_write_timeout(&self, timeout: Duration) -> TransportResult<()> {
        if timeout.is_zero() {
            return Err(TransportError::InvalidConfig(
                "TCP write timeout must be greater than zero".to_string(),
            ));
        }
        self.stream
            .set_write_timeout(Some(timeout))
            .map_err(TransportError::Io)
    }

    /// Borrow the underlying TCP stream.
    #[must_use]
    pub fn get_ref(&self) -> &TcpStream {
        &self.stream
    }

    /// Consume the wrapper and return the underlying TCP stream.
    #[must_use]
    pub fn into_inner(self) -> TcpStream {
        self.stream
    }

    /// Total payload/header bytes read from the socket so far.
    #[must_use]
    pub const fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// Total bytes written to the socket so far.
    #[must_use]
    pub const fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Number of bytes currently buffered for an incomplete frame.
    #[must_use]
    pub fn buffered_len(&self) -> usize {
        self.buffer.buffered_len()
    }

    /// Whether a framing error has poisoned the reassembly buffer.
    #[must_use]
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.is_some() || self.buffer.is_failed()
    }

    /// Whether the peer has closed the stream.
    #[must_use]
    pub const fn is_eof(&self) -> bool {
        self.eof
    }

    /// Whether an earlier [`FramedStream::write_frame`] failed after partially
    /// writing a frame. A tainted stream refuses further frame writes with
    /// [`TransportError::WriteTainted`] and should be discarded.
    #[must_use]
    pub const fn is_write_tainted(&self) -> bool {
        self.write_tainted
    }

    /// Read one bounded chunk from the socket and return every complete frame
    /// it completed.
    ///
    /// At most `max_chunk` bytes are read (1..=[`MAX_READ_CHUNK`]); the chunk
    /// is pushed into the [`FrameBuffer`] and all complete frames are drained
    /// before returning. An empty vector means a partial frame is buffered and
    /// the caller should call again.
    ///
    /// # Errors
    ///
    /// - [`TransportError::InvalidChunkSize`] when `max_chunk` is zero or
    ///   exceeds 64 KiB.
    /// - [`TransportError::Timeout`] when the socket read times out (no data
    ///   arrived within the read timeout).
    /// - [`TransportError::ConnectionClosed`] on a clean EOF between frames.
    /// - [`TransportError::Proto`] on an invalid frame header or a truncated
    ///   frame at EOF; the buffer stays poisoned until the stream is replaced.
    /// - [`TransportError::Io`] for other socket errors.
    pub fn read_frames(&mut self, max_chunk: usize) -> TransportResult<Vec<Frame>> {
        if max_chunk == 0 || max_chunk > MAX_READ_CHUNK {
            return Err(TransportError::InvalidChunkSize {
                requested: max_chunk,
                max: MAX_READ_CHUNK,
            });
        }
        if let Some(err) = &self.poisoned {
            return Err(TransportError::Proto(err.clone()));
        }
        if self.eof {
            return Err(TransportError::ConnectionClosed);
        }
        let n = loop {
            let Some(dst) = self.scratch.get_mut(..max_chunk) else {
                return Err(TransportError::InvalidChunkSize {
                    requested: max_chunk,
                    max: MAX_READ_CHUNK,
                });
            };
            match self.stream.read(dst) {
                Ok(0) => break 0,
                Ok(n) => break n,
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Err(TransportError::Timeout {
                        operation: "tcp read",
                    });
                }
                Err(err) => return Err(TransportError::Io(err)),
            }
        };
        if n == 0 {
            self.eof = true;
            let finished = std::mem::take(&mut self.buffer).finish();
            return match finished {
                Ok(()) => Err(TransportError::ConnectionClosed),
                Err(err) => {
                    self.poisoned = Some(err.clone());
                    Err(TransportError::Proto(err))
                }
            };
        }
        add_count(&mut self.bytes_read, n);
        let Some(chunk) = self.scratch.get(..n) else {
            return Err(TransportError::Io(io::Error::new(
                ErrorKind::InvalidData,
                "read length exceeded scratch buffer",
            )));
        };
        if let Err(err) = self.buffer.push(chunk) {
            self.poisoned = Some(err.clone());
            return Err(TransportError::Proto(err));
        }
        let mut frames = Vec::new();
        loop {
            match self.buffer.pop_frame() {
                Ok(Some(frame)) => frames.push(frame),
                Ok(None) => break,
                Err(err) => {
                    self.poisoned = Some(err.clone());
                    return Err(TransportError::Proto(err));
                }
            }
        }
        Ok(frames)
    }

    /// Write a complete frame (header + payload), retrying partial writes and
    /// `EINTR` until every byte is sent or the write timeout expires.
    ///
    /// The frame header/payload length is validated before any byte is
    /// written, so an oversized frame never leaves a partial header on the
    /// stream. Bytes successfully written before a timeout are still counted
    /// in [`FramedStream::bytes_written`].
    ///
    /// If a timeout or I/O error happens after at least one byte of this frame
    /// was written, the stream is left mid-frame: it is marked write-tainted
    /// ([`FramedStream::is_write_tainted`]) and all later `write_frame` calls
    /// fail with [`TransportError::WriteTainted`]. The caller must discard the
    /// stream. An error before any byte of the frame was written does not
    /// taint the stream.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::WriteTainted`] if an earlier write left a
    /// partial frame, [`TransportError::Proto`] when the frame exceeds the
    /// maximum frame length (nothing is written), [`TransportError::Timeout`]
    /// when a write times out, [`TransportError::Io`] for other socket errors
    /// (including a zero-byte write).
    pub fn write_frame(&mut self, frame: &Frame) -> TransportResult<()> {
        write_frame_to(
            &mut self.stream,
            &mut self.bytes_written,
            &mut self.write_tainted,
            frame,
        )
    }
}

fn write_all_counted<W: Write>(
    writer: &mut W,
    mut bytes: &[u8],
    bytes_written: &mut u64,
) -> TransportResult<()> {
    while !bytes.is_empty() {
        match writer.write(bytes) {
            Ok(0) => {
                return Err(TransportError::Io(io::Error::new(
                    ErrorKind::WriteZero,
                    "stream accepted zero bytes while writing frame",
                )));
            }
            Ok(n) => {
                add_count(bytes_written, n);
                bytes = bytes.get(n..).unwrap_or(&[]);
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(TransportError::Timeout {
                    operation: "tcp write",
                });
            }
            Err(err) => return Err(TransportError::Io(err)),
        }
    }
    Ok(())
}

fn write_frame_to<W: Write>(
    writer: &mut W,
    bytes_written: &mut u64,
    write_tainted: &mut bool,
    frame: &Frame,
) -> TransportResult<()> {
    if *write_tainted {
        return Err(TransportError::WriteTainted);
    }
    let header = frame.header().map_err(TransportError::Proto)?;
    let before = *bytes_written;
    let header_bytes = header.encode();
    let result = write_all_counted(writer, &header_bytes, bytes_written)
        .and_then(|()| write_all_counted(writer, &frame.payload, bytes_written));
    if let Err(err) = result {
        if *bytes_written != before {
            *write_tainted = true;
        }
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::too_many_lines)]

    use std::{
        io::{
            self,
            ErrorKind,
            Read,
            Write,
        },
        net::{
            SocketAddr,
            TcpListener,
            TcpStream,
        },
        thread,
        time::Duration,
    };

    use phone_as_webcam_proto::{
        DeviceBlock,
        Frame,
        ProtoError,
    };

    use super::{
        connect_addr,
        connect_addr_with_timeouts,
        fetch_device_block,
        write_frame_to,
        FramedStream,
        TcpTimeouts,
        MAX_READ_CHUNK,
    };
    use crate::error::TransportError;

    fn loopback_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let addr = listener.local_addr().expect("listener address");
        let client = TcpStream::connect(addr).expect("connect loopback client");
        let (server, _) = listener.accept().expect("accept loopback client");
        (client, server)
    }

    fn frame(msg_type: u8, payload: &[u8]) -> Frame {
        Frame::new(msg_type, payload.to_vec()).expect("valid frame")
    }

    #[test]
    fn connect_addr_connects_and_sets_options() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let addr = listener.local_addr().expect("listener address");
        let handle = thread::spawn(move || listener.accept().map(|(stream, _)| stream));
        let stream = connect_addr(addr, Duration::from_secs(2)).expect("connect");
        assert!(stream.nodelay().expect("nodelay query"));
        let peer = stream.peer_addr().expect("peer address");
        assert_eq!(peer, addr);
        let accepted = handle
            .join()
            .expect("accept thread")
            .expect("accepted stream");
        drop(accepted);
    }

    #[test]
    fn connect_rejects_zero_timeouts() {
        let addr: SocketAddr = "127.0.0.1:9".parse().expect("addr");
        let zero = TcpTimeouts {
            connect: Duration::ZERO,
            ..TcpTimeouts::default()
        };
        let err = connect_addr_with_timeouts(addr, zero).unwrap_err();
        assert!(matches!(err, TransportError::InvalidConfig(_)));
        assert!(matches!(
            connect_addr(addr, Duration::ZERO).unwrap_err(),
            TransportError::InvalidConfig(_)
        ));
    }

    #[test]
    fn fetch_device_block_reads_fragmented_block() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("address");
        let uid = [0x5a; 16];
        let expected = DeviceBlock::android(uid, "Block Phone");
        let bytes = expected.to_block();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            // Deliberately split the block into several writes.
            stream.write_all(&bytes[..7]).expect("write part 1");
            stream.write_all(&bytes[7..0x118]).expect("write part 2");
        });
        let fetched = fetch_device_block(addr, Duration::from_secs(2)).expect("fetch block");
        server.join().expect("server thread");
        assert_eq!(fetched, expected);
    }

    #[test]
    fn fetch_device_block_reports_eof_invalid_block_and_oversize_header() {
        // Truncated EOF.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream.write_all(&[0u8; 16]).expect("write short data");
        });
        let err = fetch_device_block(addr, Duration::from_secs(2)).unwrap_err();
        assert!(
            matches!(
                err,
                TransportError::UnexpectedEof {
                    expected: 0x118,
                    actual: 16
                }
            ),
            "unexpected error: {err:?}"
        );
        server.join().expect("server thread");

        // Invalid header type.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut bad = DeviceBlock::android([1u8; 16], "Bad").to_block();
            bad[3] = 0x02;
            stream.write_all(&bad).expect("write bad block");
        });
        let err = fetch_device_block(addr, Duration::from_secs(2)).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Proto(ProtoError::UnexpectedMessageType {
                expected: 1,
                actual: 2
            })
        ));
        server.join().expect("server thread");

        // A header that declares a total length below 0x118 is rejected.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut bad = DeviceBlock::android([1u8; 16], "Bad").to_block();
            bad[..4].copy_from_slice(&0x0100_0117u32.to_le_bytes());
            stream.write_all(&bad).expect("write bad block");
        });
        let err = fetch_device_block(addr, Duration::from_secs(2)).unwrap_err();
        assert!(
            matches!(
                err,
                TransportError::Proto(ProtoError::PayloadTooShort {
                    msg_type: 1,
                    min: 0x114,
                    actual: 0x113
                })
            ),
            "unexpected error: {err:?}"
        );
        server.join().expect("server thread");

        // Zero timeout is rejected before touching the network.
        let err = fetch_device_block("127.0.0.1:1", Duration::ZERO).unwrap_err();
        assert!(matches!(err, TransportError::InvalidConfig(_)));
    }

    #[test]
    fn connect_and_fetch_survive_immediate_peer_close() {
        // Windows socket2 connect_timeout can report POLLHUP when the peer
        // accepts, writes, and closes before WSAPoll runs; connect must still
        // be treated as established and the read must yield EOF/truncation.
        for _ in 0..80 {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
            let addr = listener.local_addr().expect("address");
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accept");
                stream.write_all(&[0u8; 16]).expect("write short data");
            });
            let err = fetch_device_block(addr, Duration::from_secs(2)).unwrap_err();
            assert!(
                matches!(
                    err,
                    TransportError::UnexpectedEof {
                        expected: 0x118,
                        actual: 16
                    }
                ),
                "unexpected error: {err:?}"
            );
            server.join().expect("server thread");
        }
    }

    #[test]
    fn fetch_device_block_rejects_header_declaring_more_than_118_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut block = DeviceBlock::android([3u8; 16], "Overlong Header").to_block();
            block[..4].copy_from_slice(&0x0100_0119u32.to_le_bytes());
            stream.write_all(&block).expect("write block");
        });
        let err = fetch_device_block(addr, Duration::from_secs(2)).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Proto(ProtoError::Truncated {
                expected: 0x119,
                actual: 0x118
            })
        ));
        server.join().expect("server thread");
    }

    #[test]
    fn fetch_device_block_times_out_without_data() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("set read timeout");
            let mut byte = [0u8; 1];
            // Blocks until the client times out and drops its stream.
            let _ = stream.read(&mut byte);
        });
        let err = fetch_device_block(addr, Duration::from_millis(80)).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Timeout {
                operation: "read device block"
            }
        ));
        server.join().expect("server thread");
    }

    #[test]
    fn framed_stream_reassembles_fragmented_and_multiple_frames() {
        let (client, server) = loopback_pair();
        let mut reader = FramedStream::new(client).expect("wrap client");
        let first = frame(0x01, b"device-block");
        let second = frame(0x10, &[0xaa; 5000]);
        let third = frame(0x04, &[]);
        let mut wire = Vec::new();
        first.encode_into(&mut wire).expect("encode first");
        second.encode_into(&mut wire).expect("encode second");
        third.encode_into(&mut wire).expect("encode third");
        let wire_len = u64::try_from(wire.len()).expect("wire length fits u64");
        let writer = thread::spawn(move || {
            let mut server = server;
            // Fragmented header/payload, then two frames in one write.
            for chunk in wire[..3].chunks(1) {
                server.write_all(chunk).expect("write header fragment");
            }
            server
                .write_all(&wire[3..wire.len() - 4])
                .expect("write rest");
            server
                .write_all(wire[wire.len() - 4..].as_ref())
                .expect("write trailing frame");
        });

        let mut frames = Vec::new();
        let mut attempts = 0;
        while frames.len() < 3 {
            attempts += 1;
            assert!(attempts < 500, "too many read attempts");
            match reader.read_frames(64) {
                Ok(mut batch) => frames.append(&mut batch),
                Err(TransportError::Timeout { .. }) => {}
                Err(other) => panic!("unexpected read error: {other:?}"),
            }
        }
        writer.join().expect("writer thread");
        assert_eq!(frames, vec![first, second, third]);
        assert!(reader.bytes_read() > 0);
        assert_eq!(reader.bytes_read(), wire_len);
        assert_eq!(reader.buffered_len(), 0);
        assert!(!reader.is_poisoned());

        // Clean EOF after all frames were consumed.
        let eof = reader.read_frames(64).unwrap_err();
        assert!(matches!(eof, TransportError::ConnectionClosed));
        assert!(reader.is_eof());
    }

    #[test]
    fn framed_stream_rejects_bad_chunk_sizes_oversized_frame_and_poisons() {
        let (client, server) = loopback_pair();
        let mut reader = FramedStream::new(client).expect("wrap client");
        assert!(matches!(
            reader.read_frames(0).unwrap_err(),
            TransportError::InvalidChunkSize { requested: 0, .. }
        ));
        assert!(matches!(
            reader.read_frames(MAX_READ_CHUNK + 1).unwrap_err(),
            TransportError::InvalidChunkSize { max, .. } if max == MAX_READ_CHUNK
        ));

        let mut server = server;
        // 0x4c4b41 total length with type 0x08 is one byte over the limit.
        let header: [u8; 4] = [0x41, 0x4b, 0x4c, 0x08];
        server.write_all(&header).expect("write oversized header");
        let err = reader.read_frames(64).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Proto(ProtoError::FrameTooLong { len }) if len == 0x4c_4b41
        ));
        assert!(reader.is_poisoned());
        let repeat = reader.read_frames(64).unwrap_err();
        assert!(matches!(
            repeat,
            TransportError::Proto(ProtoError::FrameTooLong { .. })
        ));
    }

    #[test]
    fn framed_stream_truncated_frame_at_eof_reports_proto_truncated() {
        let (client, server) = loopback_pair();
        let mut reader = FramedStream::new(client).expect("wrap client");
        let mut server = server;
        let wire = frame(0x08, &[1, 2, 3, 4, 5]).encode().expect("encode");
        server.write_all(&wire[..6]).expect("write partial frame");
        drop(server);
        let mut attempts = 0;
        loop {
            attempts += 1;
            assert!(attempts < 50);
            match reader.read_frames(64) {
                Ok(frames) => assert_eq!(frames, [] as [phone_as_webcam_proto::Frame; 0]),
                Err(TransportError::Proto(ProtoError::Truncated { actual, .. })) => {
                    assert_eq!(actual, 6);
                    break;
                }
                Err(other) => panic!("unexpected error: {other:?}"),
            }
        }
        assert!(reader.is_eof());
        assert!(reader.is_poisoned());
        // The truncation error stays sticky, as documented.
        let repeat = reader.read_frames(64).unwrap_err();
        assert!(matches!(
            repeat,
            TransportError::Proto(ProtoError::Truncated { actual: 6, .. })
        ));
    }

    #[test]
    fn framed_stream_times_out_when_no_data_arrives() {
        let (client, server) = loopback_pair();
        let mut reader = FramedStream::with_timeouts(
            client,
            Duration::from_millis(60),
            Duration::from_millis(200),
        )
        .expect("wrap client");
        let err = reader.read_frames(128).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Timeout {
                operation: "tcp read"
            }
        ));
        assert!(!reader.is_eof());
        drop(server);
    }

    #[test]
    fn framed_stream_writes_frames_with_partial_writes_and_tracks_counters() {
        let (client, server) = loopback_pair();
        let mut writer =
            FramedStream::with_timeouts(client, Duration::from_secs(2), Duration::from_secs(2))
                .expect("wrap client");
        let small = frame(0x11, &[1, 2, 3, 4, 5, 6, 7, 8]);
        let large = frame(0x08, &vec![0x5a; 300_000]);
        let expected_small = small.encode().expect("encode small");
        let expected_large = large.encode().expect("encode large");
        let total_len = expected_small.len() + expected_large.len();
        let reader = thread::spawn(move || {
            let mut server = server;
            let mut received = vec![0u8; total_len];
            server.read_exact(&mut received).expect("server read all");
            received
        });
        writer.write_frame(&small).expect("write small frame");
        writer.write_frame(&large).expect("write large frame");
        let received = reader.join().expect("reader thread");
        assert!(received.starts_with(&expected_small));
        assert_eq!(&received[expected_small.len()..], expected_large.as_slice());
        assert_eq!(
            writer.bytes_written(),
            u64::try_from(total_len).expect("total length fits u64")
        );
        assert_eq!(writer.bytes_read(), 0);
    }

    #[test]
    fn write_frame_rejects_oversized_frame_before_writing() {
        let (client, server) = loopback_pair();
        let mut writer = FramedStream::new(client).expect("wrap client");
        let valid_large = Frame {
            msg_type: 0x08,
            payload: vec![0u8; MAX_READ_CHUNK],
        };
        // This frame is valid (64 KiB); build an invalid one directly.
        writer
            .write_frame(&valid_large)
            .expect("64 KiB payload is valid");
        assert_eq!(
            writer.bytes_written(),
            u64::try_from(valid_large.total_len()).expect("frame length fits u64")
        );
        drop(server);

        let (client, _server) = loopback_pair();
        let mut writer = FramedStream::new(client).expect("wrap client");
        let too_big = Frame {
            msg_type: 0x08,
            payload: vec![0u8; 5_000_000],
        };
        let err = writer.write_frame(&too_big).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Proto(ProtoError::FrameTooLong { .. })
        ));
        assert_eq!(writer.bytes_written(), 0);
        assert!(!writer.is_write_tainted());
    }

    /// Test writer that accepts at most `budget` total bytes in tiny partial
    /// writes, then fails with a configured error kind.
    struct BudgetWriter {
        budget: usize,
        fail_kind: ErrorKind,
        written: Vec<u8>,
    }

    impl Write for BudgetWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.budget == 0 {
                return Err(io::Error::new(self.fail_kind, "injected write failure"));
            }
            let n = buf.len().min(self.budget).min(3);
            self.budget -= n;
            self.written.extend_from_slice(&buf[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_frame_handles_partial_writes_and_counts_bytes() {
        let small = frame(0x11, b"partial-write-test");
        let expected = small.encode().expect("encode frame");
        let mut writer = BudgetWriter {
            budget: usize::MAX,
            fail_kind: ErrorKind::WouldBlock,
            written: Vec::new(),
        };
        let mut bytes_written = 0u64;
        let mut tainted = false;
        write_frame_to(&mut writer, &mut bytes_written, &mut tainted, &small)
            .expect("partial writes complete");
        assert!(!tainted);
        assert_eq!(writer.written, expected);
        assert_eq!(bytes_written, u64::try_from(expected.len()).unwrap());
    }

    #[test]
    fn write_timeout_after_partial_frame_taints_stream() {
        let frame = frame(0x08, b"0123456789");
        // Total frame is 4-byte header + 10-byte payload; budget 7 means the
        // header and 3 payload bytes are written before the timeout.
        let mut writer = BudgetWriter {
            budget: 7,
            fail_kind: ErrorKind::WouldBlock,
            written: Vec::new(),
        };
        let mut bytes_written = 0u64;
        let mut tainted = false;
        let err =
            write_frame_to(&mut writer, &mut bytes_written, &mut tainted, &frame).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Timeout {
                operation: "tcp write"
            }
        ));
        assert_eq!(bytes_written, 7);
        assert_eq!(writer.written.len(), 7);
        assert!(tainted);
        let retry =
            write_frame_to(&mut writer, &mut bytes_written, &mut tainted, &frame).unwrap_err();
        assert!(matches!(retry, TransportError::WriteTainted));
        assert_eq!(bytes_written, 7);

        // An error before any byte of the frame was written does not taint.
        let mut empty_writer = BudgetWriter {
            budget: 0,
            fail_kind: ErrorKind::TimedOut,
            written: Vec::new(),
        };
        let mut zero = 0u64;
        let mut clean = false;
        let err = write_frame_to(&mut empty_writer, &mut zero, &mut clean, &frame).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Timeout {
                operation: "tcp write"
            }
        ));
        assert_eq!(zero, 0);
        assert!(!clean);

        // Validation failures never write or taint.
        let too_big = Frame {
            msg_type: 0x08,
            payload: vec![0u8; 5_000_000],
        };
        let mut writer = BudgetWriter {
            budget: 100,
            fail_kind: ErrorKind::WouldBlock,
            written: Vec::new(),
        };
        let mut written = 0u64;
        let mut tainted = false;
        let err = write_frame_to(&mut writer, &mut written, &mut tainted, &too_big).unwrap_err();
        assert!(matches!(
            err,
            TransportError::Proto(ProtoError::FrameTooLong { .. })
        ));
        assert_eq!(written, 0);
        assert_eq!(writer.written, [] as [u8; 0]);
        assert!(!tainted);
    }
}
