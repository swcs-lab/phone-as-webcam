//! Media and timing frames: `0x07` audio, `0x08` video, `0x09` timing ack.
//!
//! Wire layouts (payload offsets, header excluded):
//!
//! - `0x07` audio (`total_len >= 8`): `+0 u32 reserved` (always 0 from
//!   Android), `+4..` raw Opus packet.
//! - `0x08` video (`total_len >= 8`): `+0 f32 pts_seconds`, `+4..` encoded
//!   H.264/HEVC access unit (at most [`MAX_VIDEO_PAYLOAD`] = `0x4c4b38` bytes).
//! - `0x09` timing ack (`total_len == 16`): `+0 f32 echo_ts`, `+4 f32
//!   interval`, `+8 f32 render_duration`.

use crate::{
    error::ProtoError,
    frame::{
        HEADER_LEN,
        MAX_FRAME_PAYLOAD_LEN,
    },
    impl_frame_codec,
    util::{
        array_at,
        ensure_payload_within_limit,
        read_u32,
    },
    MSG_AUDIO,
    MSG_TIMING_ACK,
    MSG_VIDEO,
};

/// Maximum size in bytes of an encoded video access unit (the bytes following
/// the 4-byte `pts_seconds` field), `0x4c4b38`.
///
/// With the 4-byte frame header and the 4-byte timestamp field this gives a
/// maximum total video frame length of `8 + 0x4c4b38 = 0x4c4b40` =
/// [`crate::MAX_FRAME_LEN`].
pub const MAX_VIDEO_PAYLOAD: usize = 0x4c_4b38;

/// Size of the `0x08` timestamp field preceding the access unit.
pub const VIDEO_TIMESTAMP_LEN: usize = 4;

/// Size of the `0x07` reserved dword preceding the Opus packet.
pub const AUDIO_RESERVED_LEN: usize = 4;

/// Maximum Opus packet size produced by the Android v2.9.7 encoder
/// (`opus_encode(..., 0x1380)`).
///
/// This is informational: decoders accept any Opus packet that fits in a valid
/// frame (`payload >= 4`), and the protocol layer forwards the bytes untouched.
pub const MAX_OPUS_PACKET_LEN: usize = 0x1380;

/// `0x07` audio frame: reserved dword plus a raw Opus packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFrame {
    /// Reserved dword at payload offset `+0`; always 0 from Android, skipped by
    /// the host. Preserved verbatim on decode/encode.
    pub reserved: u32,
    /// Raw Opus packet bytes (`payload[4..]`).
    pub opus: Vec<u8>,
}

impl AudioFrame {
    /// Create an audio frame with the reserved dword set to 0.
    pub fn new(opus: impl Into<Vec<u8>>) -> Self {
        Self {
            reserved: 0,
            opus: opus.into(),
        }
    }

    /// Create an audio frame preserving an explicit reserved dword.
    #[must_use]
    pub fn with_reserved(reserved: u32, opus: Vec<u8>) -> Self {
        Self { reserved, opus }
    }

    /// Encode the payload (`reserved` dword + Opus packet).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] when the resulting frame would
    /// exceed [`crate::MAX_FRAME_LEN`].
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let payload_len = AUDIO_RESERVED_LEN
            .checked_add(self.opus.len())
            .ok_or(ProtoError::FrameTooLong { len: usize::MAX })?;
        if payload_len > MAX_FRAME_PAYLOAD_LEN {
            return Err(ProtoError::FrameTooLong {
                len: payload_len.saturating_add(HEADER_LEN),
            });
        }
        let mut out = Vec::with_capacity(payload_len);
        out.extend_from_slice(&self.reserved.to_le_bytes());
        out.extend_from_slice(&self.opus);
        Ok(out)
    }

    /// Decode a `0x07` payload.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadTooShort`] for payloads below 4 bytes (frame
    /// total below 8) or [`ProtoError::FrameTooLong`] for oversized payloads.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() < AUDIO_RESERVED_LEN {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_AUDIO,
                min: AUDIO_RESERVED_LEN,
                actual: payload.len(),
            });
        }
        let Some(reserved) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_AUDIO,
                min: AUDIO_RESERVED_LEN,
                actual: payload.len(),
            });
        };
        let Some(opus) = payload.get(AUDIO_RESERVED_LEN..) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_AUDIO,
                min: AUDIO_RESERVED_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self {
            reserved,
            opus: opus.to_vec(),
        })
    }
}

impl_frame_codec!(AudioFrame, MSG_AUDIO);

/// `0x08` video frame: presentation timestamp plus an encoded access unit.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoFrame {
    /// Phone presentation timestamp in seconds (relative to `stream_base`).
    pub pts_seconds: f32,
    /// Encoded H.264/HEVC access unit (`payload[4..]`), at most
    /// [`MAX_VIDEO_PAYLOAD`] bytes.
    pub data: Vec<u8>,
}

impl VideoFrame {
    /// Create a video frame, enforcing the maximum access-unit size.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::VideoPayloadTooLarge`] when `data.len()` exceeds
    /// [`MAX_VIDEO_PAYLOAD`] (`0x4c4b38`).
    pub fn new(pts_seconds: f32, data: impl Into<Vec<u8>>) -> Result<Self, ProtoError> {
        let data = data.into();
        if data.len() > MAX_VIDEO_PAYLOAD {
            return Err(ProtoError::VideoPayloadTooLarge { len: data.len() });
        }
        Ok(Self { pts_seconds, data })
    }

    /// Encode the payload: `pts_seconds` as little-endian IEEE-754 f32 bits
    /// followed by the access unit.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::VideoPayloadTooLarge`] when `data.len()` exceeds
    /// [`MAX_VIDEO_PAYLOAD`].
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        if self.data.len() > MAX_VIDEO_PAYLOAD {
            return Err(ProtoError::VideoPayloadTooLarge {
                len: self.data.len(),
            });
        }
        let total = VIDEO_TIMESTAMP_LEN + self.data.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&self.pts_seconds.to_bits().to_le_bytes());
        out.extend_from_slice(&self.data);
        Ok(out)
    }

    /// Decode a `0x08` payload.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadTooShort`] for payloads below 4 bytes (frame
    /// total below 8) or [`ProtoError::VideoPayloadTooLarge`] when the access
    /// unit exceeds [`MAX_VIDEO_PAYLOAD`] (which also covers frame payloads
    /// above `0x4c4b3c`, i.e. total frames above `0x4c4b40`).
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        if payload.len() < VIDEO_TIMESTAMP_LEN {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_VIDEO,
                min: VIDEO_TIMESTAMP_LEN,
                actual: payload.len(),
            });
        }
        let data_len = payload.len() - VIDEO_TIMESTAMP_LEN;
        if data_len > MAX_VIDEO_PAYLOAD {
            return Err(ProtoError::VideoPayloadTooLarge { len: data_len });
        }
        let Some(pts_bits) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_VIDEO,
                min: VIDEO_TIMESTAMP_LEN,
                actual: payload.len(),
            });
        };
        let Some(data) = payload.get(VIDEO_TIMESTAMP_LEN..) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_VIDEO,
                min: VIDEO_TIMESTAMP_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self {
            pts_seconds: f32::from_bits(pts_bits),
            data: data.to_vec(),
        })
    }
}

impl_frame_codec!(VideoFrame, MSG_VIDEO);

/// Fixed payload length of `0x09` (total frame 16 bytes).
pub const TIMING_ACK_PAYLOAD_LEN: usize = 12;

/// `0x09` timing feedback sent by the host for every `0x08` video frame.
///
/// Payload is exactly 12 bytes (total frame 16). Android v2.9.7 tolerates a
/// shorter frame carrying only `echo_ts`, but the canonical host packet always
/// carries all three fields and this codec enforces the full 16-byte frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimingAck {
    /// Echo of the incoming `0x08` frame's `pts_seconds`.
    pub echo_ts: f32,
    /// Previous frame's decode/transfer wait interval in seconds.
    pub interval: f32,
    /// Previous frame's render duration in seconds.
    pub render_duration: f32,
}

impl TimingAck {
    /// Construct a timing ack.
    #[must_use]
    pub const fn new(echo_ts: f32, interval: f32, render_duration: f32) -> Self {
        Self {
            echo_ts,
            interval,
            render_duration,
        }
    }

    /// Encode the exact 12-byte payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`TimingAck`]; the `Result` matches the common
    /// message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(TIMING_ACK_PAYLOAD_LEN);
        out.extend_from_slice(&self.echo_ts.to_bits().to_le_bytes());
        out.extend_from_slice(&self.interval.to_bits().to_le_bytes());
        out.extend_from_slice(&self.render_duration.to_bits().to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x09` payload (exactly 12 bytes).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 12 bytes
    /// and [`ProtoError::FrameTooLong`] when it exceeds frame limits.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        let Some(bytes) = array_at::<TIMING_ACK_PAYLOAD_LEN>(payload, 0)
            .filter(|_| payload.len() == TIMING_ACK_PAYLOAD_LEN)
        else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_TIMING_ACK,
                expected: TIMING_ACK_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self {
            echo_ts: f32::from_bits(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            interval: f32::from_bits(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]])),
            render_duration: f32::from_bits(u32::from_le_bytes([
                bytes[8], bytes[9], bytes[10], bytes[11],
            ])),
        })
    }
}

impl_frame_codec!(TimingAck, MSG_TIMING_ACK);
