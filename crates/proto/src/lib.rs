//! Clean-room `phone-as-webcam` wire protocol: pure framing, typed codecs,
//! passcode math, and a session state machine.
//!
//! This crate performs **no I/O**, has **no external dependencies**, and never
//! uses `unsafe`. It is usable from both endpoints: the desktop host
//! (PC -> phone commands, phone -> PC telemetry/media) and a clean-room phone
//! server (phone -> PC media/telemetry, PC -> phone commands).
//!
//! # Wire framing
//!
//! Every TCP session stream (direct TCP 4699, ADB local forwarding, usbmuxd)
//! uses a 4-byte little-endian header:
//!
//! ```text
//! bits  0..23 : total frame length in bytes, INCLUDING the 4-byte header
//! bits 24..31 : message type
//! ```
//!
//! Accepted total lengths are `4..=0x4c4b40` (5,000,000 bytes **inclusive**).
//! `0x4c4b40` is accepted and `0x4c4b41` (and above) is rejected. The maximum
//! payload is therefore `0x4c4b3c`. No checksum, sequence number, compression,
//! or encryption is present.
//!
//! [`Frame`] encodes/decodes one frame, [`FrameHeader`] handles the 4-byte
//! header, and [`FrameBuffer`] is a streaming reassembler that validates
//! declared lengths before allocating and handles multiple frames per chunk.
//!
//! # Message catalog
//!
//! | Type | Codec | Direction | Payload (header excluded) |
//! |------|-------|-----------|---------------------------|
//! | `0x01` | [`DeviceBlock`] | phone -> host (also UDP 4698 / TCP 4697) | 0x114 bytes: UID (16), category u16, constant u16, name (0x100) |
//! | `0x02` | [`Message::Reset`] | phone -> host (legacy) | empty (header-only) |
//! | `0x03` | [`Message::HandshakeRequest`] | phone -> host (legacy) | empty; host replies `0x04` |
//! | `0x04` | [`Message::HandshakeReply`] | host -> phone (legacy) | empty; resets phone stream clock |
//! | `0x05` | [`Message::Authorized`] | phone -> host (legacy) | empty; marks streaming |
//! | `0x06` | [`Message::Legacy06`] | legacy | empty (no-op on Android) |
//! | `0x07` | [`AudioFrame`] | phone -> host | `u32 reserved` (0) + Opus packet (payload >= 4) |
//! | `0x08` | [`VideoFrame`] | phone -> host | `f32 pts_seconds` + access unit (payload >= 4, unit <= 0x4c4b38) |
//! | `0x09` | [`TimingAck`] | host -> phone | `f32 echo_ts`, `f32 interval`, `f32 render_duration` (payload 12) |
//! | `0x0a` | [`FormatList`] | phone -> host | `u32 flags`, `u32 count`, count x `{u32 w, u32 h, f32 fps}` |
//! | `0x0b` | [`FormatSelect`] | host -> phone | `audio_enable`, `codec`, `width`, `height`, `fps` (payload 20) |
//! | `0x0c` | [`Diagnostic`] | host -> phone | `u32 a`, `u32 b`, text (0x100) (payload 0x108, total 0x10c exact) |
//! | `0x10` | [`Button`] | both | `u32 button`, `u32 value_bits` (payload 8) |
//! | `0x11` | [`HostConstants`] | host -> phone | `u32 12`, `u32 17` (payload 8) |
//! | `0x12` | [`FocusPoint`] | host -> phone | `f32 x`, `f32 y`, `u32 af` (payload 12; 8 accepted as af=0) |
//! | `0x13` | [`IsoInfo`] | phone -> host | `u32 min, max, value, manual` (payload 16) |
//! | `0x14` | [`ExpTimeInfo`] | phone -> host | `f32 min, max, value`, `u32 manual` (payload 16) |
//! | `0x15` | [`ExpBiasInfo`] | phone -> host | `f32 min, max, step, value` (payload 16) |
//! | `0x16` | [`WbInfo`] | phone -> host | `u32 min, max`, `i32 value`, `u32 manual` (payload 16) |
//! | `0x17` | [`Challenge`] | both | `u32 reserved` (0), `u64 challenge` (payload 12) |
//! | `0x18` | [`CameraList`] | phone -> host | `u32 count`, `u32 currentIdx`, count x `char[0x100]` |
//! | `0x19` | [`FocusDistance`] | both | `u32 flags`, `f32 distance` (payload 8) |
//! | `0x1a` | [`StatusIndicator`] | host -> phone | `u32 totalCameras`, `u32 instanceIdx`, `u32 statusVal` (payload 12) |
//! | other | [`Message::Unknown`] | - | ignored; preserved verbatim as a [`Frame`] |
//!
//! Use [`Message::from_frame`] / [`Message::to_frame`] for typed dispatch, or
//! call the per-type codecs directly. Every codec treats lengths and counts as
//! untrusted: fixed-size payloads require the exact documented length,
//! variable-size payloads check minimum lengths and use checked multiplication
//! before allocating, and string slots never assume a NUL terminator exists.
//!
//! # Passcode authentication
//!
//! Passcodes use FNV-1a 64-bit ([`fnv1a64`]) over UTF-8 bytes with
//! [`passcode_hash`] special-casing the empty string to `0`. The phone sends
//! `0x17` with an externally generated random `u64`; the host replies
//! `challenge ^ passcode_hash` only when the hash is nonzero
//! ([`Challenge::reply_for_hash`]); the phone verifies with
//! [`Challenge::verify_hash`]. Challenge generation needs an OS RNG and is
//! deliberately outside this pure crate.
//!
//! # Session state machine
//!
//! [`SessionState`] / [`SessionEvent`] / [`Session`] model the host connection
//! lifecycle (`Disconnected`, `TcpConnected`, `PasscodeRequired`, `Negotiating`,
//! `Streaming`). In particular `0x01`/`0x0a`/`0x18` frames that arrive while a
//! passcode challenge is outstanding never drop the
//! [`SessionState::PasscodeRequired`] state (and its stored challenge).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod button;
pub mod cameras;
pub mod challenge;
pub mod device;
pub mod error;
pub mod focus;
pub mod formats;
pub mod frame;
pub mod host;
pub mod media;
pub mod message;
pub mod pairing;
pub mod session;
pub mod telemetry;
mod util;

/// Generate the shared frame-level codec methods for a typed message struct.
///
/// Each type supplies `to_payload(&self) -> Result<Vec<u8>, ProtoError>` and
/// `from_payload(payload: &[u8]) -> Result<Self, ProtoError>`.
macro_rules! impl_frame_codec {
    ($ty:ty, $msg:expr) => {
        impl $ty {
            /// Message type byte for this frame kind.
            pub const MESSAGE_TYPE: u8 = $msg;

            /// Encode this message into a framed [`Frame`](crate::Frame).
            ///
            /// # Errors
            ///
            /// Returns a [`ProtoError`](crate::ProtoError) if the payload fails
            /// validation or the resulting frame exceeds the maximum length.
            pub fn to_frame(&self) -> Result<$crate::Frame, $crate::ProtoError> {
                let payload = self.to_payload()?;
                $crate::Frame::new(Self::MESSAGE_TYPE, payload)
            }

            /// Decode this message from a [`Frame`](crate::Frame), checking
            /// the frame's message type byte.
            ///
            /// # Errors
            ///
            /// Returns [`ProtoError::UnexpectedMessageType`](crate::ProtoError::UnexpectedMessageType)
            /// when the type byte differs, or any payload validation error from
            /// `from_payload`.
            pub fn from_frame(frame: &$crate::Frame) -> Result<Self, $crate::ProtoError> {
                if frame.msg_type != Self::MESSAGE_TYPE {
                    return Err($crate::ProtoError::UnexpectedMessageType {
                        expected: Self::MESSAGE_TYPE,
                        actual: frame.msg_type,
                    });
                }
                Self::from_payload(&frame.payload)
            }
        }
    };
}

pub use button::{
    Button,
    BUTTON_AE_AWB_LOCK,
    BUTTON_BATTERY,
    BUTTON_CLOSE,
    BUTTON_EXPOSURE_BIAS,
    BUTTON_EXPOSURE_TIME,
    BUTTON_FLASH,
    BUTTON_FOCUS_ENABLE,
    BUTTON_ISO,
    BUTTON_MIC,
    BUTTON_MIRROR,
    BUTTON_NEXT_CAMERA,
    BUTTON_PAYLOAD_LEN,
    BUTTON_SELECT_CAMERA,
    BUTTON_WHITE_BALANCE,
    BUTTON_ZOOM,
};
pub use cameras::{
    CameraList,
    CAMERA_LIST_HEADER_LEN,
    CAMERA_NAME_LEN,
    MAX_CAMERA_COUNT,
};
pub use challenge::{
    fnv1a64,
    passcode_hash,
    Challenge,
    CHALLENGE_PAYLOAD_LEN,
    FNV1A64_OFFSET_BASIS,
    FNV1A64_PRIME,
};
pub use device::{
    uid_from_hex,
    uid_to_hex,
    DeviceBlock,
    ANDROID_CATEGORY,
    ANDROID_CONSTANT,
    DEVICE_BLOCK_HEADER,
    DEVICE_BLOCK_LEN,
    DEVICE_BLOCK_PAYLOAD_LEN,
    DEVICE_NAME_LEN,
    DNSSD_CATEGORY,
    UID_LEN,
};
pub use error::ProtoError;
pub use focus::{
    FocusAction,
    FocusDistance,
    FocusPoint,
    FOCUS_AF_TAP_LOCK,
    FOCUS_AF_UNLOCK_CONTINUOUS,
    FOCUS_DISTANCE_AUTO,
    FOCUS_DISTANCE_FLAG_MANUAL,
    FOCUS_DISTANCE_PAYLOAD_LEN,
    FOCUS_POINT_PAYLOAD_LEN,
    FOCUS_POINT_SHORT_PAYLOAD_LEN,
};
pub use formats::{
    Codec,
    FormatEntry,
    FormatList,
    FormatSelect,
    FLAG_AUDIO_AVAILABLE,
    FLAG_HEVC_ADVERTISED,
    FORMAT_ENTRY_LEN,
    FORMAT_LIST_HEADER_LEN,
    FORMAT_SELECT_PAYLOAD_LEN,
    MAX_FORMAT_COUNT,
};
pub use frame::{
    Frame,
    FrameBuffer,
    FrameHeader,
    HEADER_LEN,
    MAX_FRAME_LEN,
    MAX_FRAME_PAYLOAD_LEN,
    MIN_FRAME_LEN,
};
pub use host::{
    Diagnostic,
    HostConstants,
    StatusColor,
    StatusIndicator,
    DIAGNOSTIC_FRAME_LEN,
    DIAGNOSTIC_MIN_B,
    DIAGNOSTIC_PAYLOAD_LEN,
    DIAGNOSTIC_TEXT_LEN,
    HOST_CONSTANTS_PAYLOAD_LEN,
    HOST_CONSTANT_A,
    HOST_CONSTANT_B,
    STATUS_GRAY,
    STATUS_HIDE,
    STATUS_INDICATOR_PAYLOAD_LEN,
    STATUS_RED,
};
pub(crate) use impl_frame_codec;
pub use media::{
    AudioFrame,
    TimingAck,
    VideoFrame,
    AUDIO_RESERVED_LEN,
    MAX_OPUS_PACKET_LEN,
    MAX_VIDEO_PAYLOAD,
    TIMING_ACK_PAYLOAD_LEN,
    VIDEO_TIMESTAMP_LEN,
};
pub use message::{
    Message,
    MSG_AUDIO,
    MSG_AUTHORIZED,
    MSG_BUTTON,
    MSG_CAMERA_LIST,
    MSG_CHALLENGE,
    MSG_DEVICE_BLOCK,
    MSG_DIAGNOSTIC,
    MSG_EXP_BIAS_INFO,
    MSG_EXP_TIME_INFO,
    MSG_FOCUS_DISTANCE,
    MSG_FOCUS_POINT,
    MSG_FORMAT_LIST,
    MSG_FORMAT_SELECT,
    MSG_HANDSHAKE_ACK,
    MSG_HANDSHAKE_REQUEST,
    MSG_HOST_CONSTANTS,
    MSG_IGNORED_0D,
    MSG_IGNORED_0E,
    MSG_ISO_INFO,
    MSG_LEGACY_06,
    MSG_RESET,
    MSG_STATUS_INDICATOR,
    MSG_TIMING_ACK,
    MSG_VIDEO,
    MSG_WB_INFO,
};
pub use pairing::{
    decode_token_hex,
    encode_pairing_error,
    encode_pairing_request,
    encode_token_hex,
    parse_pairing_reply,
    parse_pairing_request,
    PairingError,
    PairingOffer,
    PairingReply,
    PAIRING_ERROR_REPLY_PREFIX,
    PAIRING_MAX_LINE_LEN,
    PAIRING_MAX_QR_LEN,
    PAIRING_OK_REPLY,
    PAIRING_QR_PREFIX,
    PAIRING_REQUEST_PREFIX,
    PAIRING_TOKEN_LEN,
};
pub use session::{
    Session,
    SessionEvent,
    SessionState,
    Transition,
};
pub use telemetry::{
    ExpBiasInfo,
    ExpTimeInfo,
    IsoInfo,
    WbInfo,
    TELEMETRY_PAYLOAD_LEN,
};
