//! Error type shared by every transport helper in this crate.

use std::{
    fmt,
    io,
};

use phone_as_webcam_proto::ProtoError;

/// Convenience result alias for transport operations.
pub type TransportResult<T> = Result<T, TransportError>;

/// Every failure mode of the I/O helpers in this crate.
#[derive(Debug)]
pub enum TransportError {
    /// Socket, filesystem, or process I/O failure.
    Io(io::Error),
    /// Wire codec or device-block validation failure.
    Proto(ProtoError),
    /// An operation exceeded its configured timeout.
    Timeout {
        /// Short name of the operation that timed out.
        operation: &'static str,
    },
    /// The peer closed the TCP stream cleanly between frames.
    ConnectionClosed,
    /// An earlier [`FramedStream::write_frame`](crate::FramedStream::write_frame)
    /// failed after partially writing a frame, so the stream can no longer be
    /// used for framed writes.
    WriteTainted,
    /// A background mDNS channel disconnected unexpectedly.
    ChannelClosed(&'static str),
    /// A read chunk size was zero or exceeded the crate limit.
    InvalidChunkSize {
        /// Requested chunk size in bytes.
        requested: usize,
        /// Largest allowed chunk size in bytes.
        max: usize,
    },
    /// A configuration value is zero or otherwise unusable.
    InvalidConfig(String),
    /// A stream ended before the expected number of bytes arrived.
    UnexpectedEof {
        /// Number of bytes required.
        expected: usize,
        /// Number of bytes actually read.
        actual: usize,
    },
    /// A child process produced more output than the bounded reader accepts.
    OutputTooLarge {
        /// Limit in bytes.
        limit: usize,
    },
    /// The `adb` executable could not be located.
    AdbUnavailable(String),
    /// An `adb` command exited with a non-zero status.
    AdbCommandFailed {
        /// Arguments passed to `adb`, excluding the executable path.
        args: Vec<String>,
        /// Process exit code, if available.
        status: Option<i32>,
        /// Bounded, lossily decoded standard-error text.
        stderr: String,
    },
    /// The mDNS-SD browser could not be created or controlled.
    DnsSd(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::Proto(err) => write!(f, "protocol error: {err}"),
            Self::Timeout { operation } => write!(f, "timed out during {operation}"),
            Self::ConnectionClosed => write!(f, "connection closed by peer"),
            Self::WriteTainted => write!(
                f,
                "stream framing is tainted by an earlier partially written frame"
            ),
            Self::ChannelClosed(name) => write!(f, "{name} channel closed"),
            Self::InvalidChunkSize { requested, max } => {
                write!(f, "read chunk size {requested} is outside 1..={max}")
            }
            Self::InvalidConfig(message) => write!(f, "invalid configuration: {message}"),
            Self::UnexpectedEof { expected, actual } => {
                write!(
                    f,
                    "unexpected end of stream: expected {expected} bytes, got {actual}"
                )
            }
            Self::OutputTooLarge { limit } => {
                write!(f, "process output exceeded the {limit}-byte limit")
            }
            Self::AdbUnavailable(message) => write!(f, "adb unavailable: {message}"),
            Self::AdbCommandFailed {
                args,
                status,
                stderr,
            } => {
                let status_text =
                    status.map_or_else(|| "unknown".to_string(), |code| code.to_string());
                write!(f, "adb {args:?} failed with status {status_text}: {stderr}")
            }
            Self::DnsSd(message) => write!(f, "DNS-SD error: {message}"),
        }
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Proto(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for TransportError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<ProtoError> for TransportError {
    fn from(err: ProtoError) -> Self {
        Self::Proto(err)
    }
}
