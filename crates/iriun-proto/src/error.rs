//! Error type shared by every codec in this crate.

use core::fmt;

/// Every failure mode of framing, typed message codecs, and UID parsing.
///
/// All variants are plain data so callers can log, compare, or map them without
/// touching I/O or allocating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    /// A frame header declared a total length (including the 4-byte header)
    /// below [`crate::MIN_FRAME_LEN`] (4).
    FrameTooShort {
        /// Declared total frame length in bytes.
        len: usize,
    },
    /// A frame would be, or claims to be, longer than [`crate::MAX_FRAME_LEN`]
    /// (`0x4c4b40`, 5,000,000 bytes inclusive).
    FrameTooLong {
        /// Total frame length in bytes.
        len: usize,
    },
    /// A stream ended with an incomplete frame, or fewer bytes than a complete
    /// block were supplied.
    Truncated {
        /// Number of bytes required for the header or frame.
        expected: usize,
        /// Number of bytes actually available.
        actual: usize,
    },
    /// A variable-length payload is shorter than the minimum documented length
    /// for its message type.
    PayloadTooShort {
        /// Message type byte.
        msg_type: u8,
        /// Minimum payload length in bytes.
        min: usize,
        /// Actual payload length in bytes.
        actual: usize,
    },
    /// A fixed-length payload does not have the documented byte length.
    ///
    /// For `0x12` focus points, payloads of 8 bytes (no optional `af` field) and
    /// 12 bytes are accepted; any other length reports `expected: 12`.
    PayloadLength {
        /// Message type byte.
        msg_type: u8,
        /// Expected payload length in bytes.
        expected: usize,
        /// Actual payload length in bytes.
        actual: usize,
    },
    /// A typed `from_frame` call received a frame with a different type byte.
    UnexpectedMessageType {
        /// Message type the codec expects.
        expected: u8,
        /// Message type present in the frame header.
        actual: u8,
    },
    /// A count field cannot fit in the remaining payload bytes (or its stride
    /// multiplication overflowed).
    CountOutOfRange {
        /// Message type byte.
        msg_type: u8,
        /// Count value read from the payload.
        count: u64,
        /// Bytes required for the declared count (`count * entry_size`).
        required: u64,
        /// Bytes actually remaining after the fixed header.
        available: u64,
    },
    /// An encoded video access unit (the bytes after the `pts_seconds` field)
    /// exceeds [`crate::MAX_VIDEO_PAYLOAD`] (`0x4c4b38`).
    VideoPayloadTooLarge {
        /// Access-unit size in bytes.
        len: usize,
    },
    /// Focus point coordinates are non-finite (NaN/infinity) or outside
    /// `0.0..=1.0`.
    InvalidFocusPoint {
        /// Raw IEEE-754 bits of the rejected `x` coordinate.
        x_bits: u32,
        /// Raw IEEE-754 bits of the rejected `y` coordinate.
        y_bits: u32,
    },
    /// The `0x12` autofocus dword is neither `0` (tap/lock) nor `1`
    /// (unlock/continuous).
    InvalidFocusAction {
        /// Raw `af` dword from the wire.
        af: u32,
    },
    /// A `0x19` focus distance is NaN or infinite.
    InvalidFocusDistance {
        /// Raw IEEE-754 bits of the rejected distance.
        distance_bits: u32,
    },
    /// A `0x0c` diagnostic frame has `b < 15`, which the phone ignores.
    DiagnosticVersionTooLow {
        /// The rejected `b` field (absolute offset `+0x08`).
        b: u32,
    },
    /// A `0x0b` format selection uses a codec other than `1` (H.264) or
    /// `2` (HEVC).
    InvalidCodec {
        /// Raw codec dword from the wire.
        codec: u32,
    },
    /// A `0x0b` format selection has a non-finite or non-positive frame rate.
    InvalidFps {
        /// Raw IEEE-754 bits of the rejected frame rate.
        fps_bits: u32,
    },
    /// A string passed to [`crate::uid_from_hex`] is not exactly 32 ASCII hex
    /// characters.
    InvalidUidHex,
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameTooShort { len } => {
                write!(f, "frame length {len} is below the minimum of 4 bytes")
            }
            Self::FrameTooLong { len } => write!(
                f,
                "frame length {len} exceeds the maximum of {} bytes",
                crate::MAX_FRAME_LEN
            ),
            Self::Truncated { expected, actual } => {
                write!(f, "truncated data: expected {expected} bytes, got {actual}")
            }
            Self::PayloadTooShort {
                msg_type,
                min,
                actual,
            } => write!(
                f,
                "message 0x{msg_type:02x}: payload too short (minimum {min} bytes, got {actual})"
            ),
            Self::PayloadLength {
                msg_type,
                expected,
                actual,
            } => write!(
                f,
                "message 0x{msg_type:02x}: expected payload length {expected} bytes, got {actual}"
            ),
            Self::UnexpectedMessageType { expected, actual } => write!(
                f,
                "unexpected message type 0x{actual:02x} (expected 0x{expected:02x})"
            ),
            Self::CountOutOfRange {
                msg_type,
                count,
                required,
                available,
            } => write!(
                f,
                "message 0x{msg_type:02x}: count {count} requires {required} bytes but only {available} are available"
            ),
            Self::VideoPayloadTooLarge { len } => write!(
                f,
                "video access unit of {len} bytes exceeds the maximum of {} bytes",
                crate::MAX_VIDEO_PAYLOAD
            ),
            Self::InvalidFocusPoint { x_bits, y_bits } => write!(
                f,
                "invalid focus point (x bits 0x{x_bits:08x}, y bits 0x{y_bits:08x}); coordinates must be finite and within 0.0..=1.0"
            ),
            Self::InvalidFocusAction { af } => {
                write!(f, "invalid focus action af={af}; expected 0 or 1")
            }
            Self::InvalidFocusDistance { distance_bits } => write!(
                f,
                "invalid focus distance (bits 0x{distance_bits:08x}); distance must be finite"
            ),
            Self::DiagnosticVersionTooLow { b } => {
                write!(f, "diagnostic field b={b} is below the minimum of 15")
            }
            Self::InvalidCodec { codec } => {
                write!(f, "invalid video codec {codec}; expected 1 (H.264) or 2 (HEVC)")
            }
            Self::InvalidFps { fps_bits } => write!(
                f,
                "invalid frame rate (bits 0x{fps_bits:08x}); fps must be finite and greater than 0"
            ),
            Self::InvalidUidHex => {
                write!(f, "UID hex string must contain exactly 32 hexadecimal characters")
            }
        }
    }
}

impl std::error::Error for ProtoError {}
