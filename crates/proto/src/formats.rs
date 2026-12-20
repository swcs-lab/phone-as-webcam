//! Format negotiation frames: `0x0a` format list and `0x0b` format select.
//!
//! `0x0a` (phone -> host), payload `>= 8 + 12 * count`, total
//! `>= 12 + 12 * count`:
//!
//! | Payload offset | Size | Field |
//! |----------------|------|-------|
//! | +0             | 4    | `flags` u32 (bit0 audio available, bit16 HEVC advertised) |
//! | +4             | 4    | `count` u32 |
//! | +8             | 12*n | `{ u32 width, u32 height, f32 fps } * count` |
//!
//! `0x0b` (host -> phone), payload exactly 20 bytes (total 24):
//!
//! | Payload offset | Size | Field |
//! |----------------|------|-------|
//! | +0             | 4    | `audio_enable` u32 (`!= 0` enables capture) |
//! | +4             | 4    | `codec` u32 (1 = H.264, 2 = HEVC) |
//! | +8             | 4    | `width` u32 |
//! | +12            | 4    | `height` u32 |
//! | +16            | 4    | `fps` f32 |

use crate::{
    error::ProtoError,
    frame::{
        HEADER_LEN,
        MAX_FRAME_PAYLOAD_LEN,
    },
    impl_frame_codec,
    util::{
        ensure_payload_within_limit,
        read_f32,
        read_u32,
        u64_to_usize,
        usize_to_u64,
    },
    MSG_FORMAT_LIST,
    MSG_FORMAT_SELECT,
};

/// `0x0a` flags bit 0: phone has an audio/microphone capture object.
pub const FLAG_AUDIO_AVAILABLE: u32 = 1 << 0;

/// `0x0a` flags bit 16: phone advertises HEVC capability.
pub const FLAG_HEVC_ADVERTISED: u32 = 1 << 16;

/// Fixed part of a `0x0a` payload: flags + count (8 bytes; frame total 12).
pub const FORMAT_LIST_HEADER_LEN: usize = 8;

/// Size of one `0x0a` format entry: `{u32 width, u32 height, f32 fps}`.
pub const FORMAT_ENTRY_LEN: usize = 12;

/// Maximum number of format entries that fit in one valid frame.
pub const MAX_FORMAT_COUNT: usize =
    (MAX_FRAME_PAYLOAD_LEN - FORMAT_LIST_HEADER_LEN) / FORMAT_ENTRY_LEN;

/// One entry of a `0x0a` format list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FormatEntry {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Frame rate in frames per second (IEEE-754 f32).
    pub fps: f32,
}

impl FormatEntry {
    /// Construct a format entry.
    #[must_use]
    pub const fn new(width: u32, height: u32, fps: f32) -> Self {
        Self { width, height, fps }
    }
}

/// `0x0a` format list sent by the phone on connect and whenever its supported
/// sizes change.
///
/// Unknown flag bits are preserved and never rejected. The payload must
/// contain at least flags + count (8 bytes, total frame 12 bytes; so
/// `count == 0` is valid with total 12); trailing bytes beyond the declared
/// entries are tolerated and ignored on decode, matching the documented
/// `total_len >= 12 + 12 * count`.
#[derive(Debug, Clone, PartialEq)]
pub struct FormatList {
    /// Raw flags dword. Use [`FormatList::audio_available`] and
    /// [`FormatList::hevc_advertised`] for the documented bits.
    pub flags: u32,
    /// Advertised formats in wire order.
    pub formats: Vec<FormatEntry>,
}

impl FormatList {
    /// Construct a format list from raw flags and entries.
    #[must_use]
    pub fn new(flags: u32, formats: Vec<FormatEntry>) -> Self {
        Self { flags, formats }
    }

    /// Whether bit 0 (audio/microphone available) is set.
    #[must_use]
    pub const fn audio_available(&self) -> bool {
        self.flags & FLAG_AUDIO_AVAILABLE != 0
    }

    /// Whether bit 16 (HEVC advertised) is set.
    #[must_use]
    pub const fn hevc_advertised(&self) -> bool {
        self.flags & FLAG_HEVC_ADVERTISED != 0
    }

    /// Set or clear bit 0, leaving all other flag bits untouched.
    pub fn set_audio_available(&mut self, available: bool) {
        if available {
            self.flags |= FLAG_AUDIO_AVAILABLE;
        } else {
            self.flags &= !FLAG_AUDIO_AVAILABLE;
        }
    }

    /// Set or clear bit 16, leaving all other flag bits untouched.
    pub fn set_hevc_advertised(&mut self, advertised: bool) {
        if advertised {
            self.flags |= FLAG_HEVC_ADVERTISED;
        } else {
            self.flags &= !FLAG_HEVC_ADVERTISED;
        }
    }

    /// Encode the payload (exact `8 + 12 * formats.len()` bytes).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] when the entry count cannot be
    /// represented as a `u32` or when the frame would exceed
    /// [`crate::MAX_FRAME_LEN`] (`MAX_FORMAT_COUNT` entries fit).
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let count_usize = self.formats.len();
        let count =
            u32::try_from(count_usize).map_err(|_| ProtoError::FrameTooLong { len: usize::MAX })?;
        let entries_len = count_usize
            .checked_mul(FORMAT_ENTRY_LEN)
            .ok_or(ProtoError::FrameTooLong { len: usize::MAX })?;
        let payload_len = FORMAT_LIST_HEADER_LEN
            .checked_add(entries_len)
            .ok_or(ProtoError::FrameTooLong { len: usize::MAX })?;
        if payload_len > MAX_FRAME_PAYLOAD_LEN {
            return Err(ProtoError::FrameTooLong {
                len: payload_len.saturating_add(HEADER_LEN),
            });
        }
        let mut out = Vec::with_capacity(payload_len);
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        for entry in &self.formats {
            out.extend_from_slice(&entry.width.to_le_bytes());
            out.extend_from_slice(&entry.height.to_le_bytes());
            out.extend_from_slice(&entry.fps.to_bits().to_le_bytes());
        }
        Ok(out)
    }

    /// Decode a `0x0a` payload.
    ///
    /// # Errors
    ///
    /// - [`ProtoError::FrameTooLong`] for payloads above [`MAX_FRAME_PAYLOAD_LEN`].
    /// - [`ProtoError::PayloadTooShort`] for payloads below 8 bytes (frame
    ///   total below 12, the documented minimum `12 + 12 * 0`).
    /// - [`ProtoError::CountOutOfRange`] when `8 + 12 * count` does not fit in
    ///   the payload; the count is checked with `checked_mul` before any
    ///   allocation.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() < FORMAT_LIST_HEADER_LEN {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_FORMAT_LIST,
                min: FORMAT_LIST_HEADER_LEN,
                actual: payload.len(),
            });
        }
        let Some(flags) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_FORMAT_LIST,
                min: FORMAT_LIST_HEADER_LEN,
                actual: payload.len(),
            });
        };
        let Some(count) = read_u32(payload, 4) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_FORMAT_LIST,
                min: FORMAT_LIST_HEADER_LEN,
                actual: payload.len(),
            });
        };
        let available = payload.len() - FORMAT_LIST_HEADER_LEN;
        let available_u64 = usize_to_u64(available);
        let count_u64 = u64::from(count);
        let entry_stride = usize_to_u64(FORMAT_ENTRY_LEN);
        let required = count_u64
            .checked_mul(entry_stride)
            .ok_or(ProtoError::CountOutOfRange {
                msg_type: MSG_FORMAT_LIST,
                count: count_u64,
                required: u64::MAX,
                available: available_u64,
            })?;
        if required > available_u64 {
            return Err(ProtoError::CountOutOfRange {
                msg_type: MSG_FORMAT_LIST,
                count: count_u64,
                required,
                available: available_u64,
            });
        }
        let Some(count_usize) = u64_to_usize(count_u64) else {
            return Err(ProtoError::CountOutOfRange {
                msg_type: MSG_FORMAT_LIST,
                count: count_u64,
                required,
                available: available_u64,
            });
        };
        // `required <= available` bounds `count_usize` to at most
        // `available / 12`, so this allocation is bounded by the payload size.
        let mut formats = Vec::with_capacity(count_usize);
        for index in 0..count_usize {
            let Some(base) = index
                .checked_mul(FORMAT_ENTRY_LEN)
                .and_then(|offset| offset.checked_add(FORMAT_LIST_HEADER_LEN))
            else {
                return Err(ProtoError::CountOutOfRange {
                    msg_type: MSG_FORMAT_LIST,
                    count: count_u64,
                    required,
                    available: available_u64,
                });
            };
            let Some(width) = read_u32(payload, base) else {
                return Err(ProtoError::CountOutOfRange {
                    msg_type: MSG_FORMAT_LIST,
                    count: count_u64,
                    required,
                    available: available_u64,
                });
            };
            let Some(height) = base
                .checked_add(4)
                .and_then(|offset| read_u32(payload, offset))
            else {
                return Err(ProtoError::CountOutOfRange {
                    msg_type: MSG_FORMAT_LIST,
                    count: count_u64,
                    required,
                    available: available_u64,
                });
            };
            let Some(fps) = base
                .checked_add(8)
                .and_then(|offset| read_f32(payload, offset))
            else {
                return Err(ProtoError::CountOutOfRange {
                    msg_type: MSG_FORMAT_LIST,
                    count: count_u64,
                    required,
                    available: available_u64,
                });
            };
            formats.push(FormatEntry { width, height, fps });
        }
        Ok(Self { flags, formats })
    }
}

impl_frame_codec!(FormatList, MSG_FORMAT_LIST);

/// Video codec identifiers carried in `0x0b`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Codec {
    /// H.264 / AVC (`codec = 1`, the default for Android v2.9.7).
    H264 = 1,
    /// H.265 / HEVC (`codec = 2`).
    Hevc = 2,
}

impl Codec {
    /// Wire value (`1` or `2`).
    #[must_use]
    pub const fn to_raw(self) -> u32 {
        match self {
            Self::H264 => 1,
            Self::Hevc => 2,
        }
    }

    /// Parse a wire codec value; anything other than `1` or `2` is rejected.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            1 => Some(Self::H264),
            2 => Some(Self::Hevc),
            _ => None,
        }
    }
}

/// Fixed payload length of a `0x0b` format selection (total frame 24 bytes).
pub const FORMAT_SELECT_PAYLOAD_LEN: usize = 20;

/// `0x0b` format selection sent by the host to start or reconfigure streaming.
///
/// `audio_enable` is a `u32` on the wire (Android checks `!= 0`); it is modeled
/// as a `bool` and encoded as `1` or `0`. `codec` is modeled as [`Codec`], so
/// `codec == 0` and unknown codec values are rejected on both decode and
/// encode rather than being emitted to the phone. `fps` must be finite and
/// strictly positive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FormatSelect {
    /// Whether the phone should enable audio capture (`audio_enable != 0`).
    pub audio_enable: bool,
    /// Selected video codec (`1` = H.264, `2` = HEVC).
    pub codec: Codec,
    /// Selected width in pixels.
    pub width: u32,
    /// Selected height in pixels.
    pub height: u32,
    /// Selected frame rate in frames per second (finite, `> 0`).
    pub fps: f32,
}

impl FormatSelect {
    /// Construct and validate a format selection.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFps`] when `fps` is NaN, infinite, or
    /// `<= 0.0`.
    pub fn new(
        audio_enable: bool,
        codec: Codec,
        width: u32,
        height: u32,
        fps: f32,
    ) -> Result<Self, ProtoError> {
        let select = Self {
            audio_enable,
            codec,
            width,
            height,
            fps,
        };
        select.validate()?;
        Ok(select)
    }

    /// Validate the frame rate.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFps`] when `fps` is non-finite or `<= 0.0`.
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.fps.is_finite() && self.fps > 0.0 {
            Ok(())
        } else {
            Err(ProtoError::InvalidFps {
                fps_bits: self.fps.to_bits(),
            })
        }
    }

    /// Encode the exact 20-byte payload.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFps`] when `self.fps` is non-finite or
    /// `<= 0.0`.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        self.validate()?;
        let mut out = Vec::with_capacity(FORMAT_SELECT_PAYLOAD_LEN);
        out.extend_from_slice(&u32::from(self.audio_enable).to_le_bytes());
        out.extend_from_slice(&self.codec.to_raw().to_le_bytes());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&self.fps.to_bits().to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x0b` payload (exactly 20 bytes).
    ///
    /// # Errors
    ///
    /// - [`ProtoError::PayloadLength`] when the payload is not exactly 20 bytes.
    /// - [`ProtoError::InvalidCodec`] when codec is not 1 or 2.
    /// - [`ProtoError::InvalidFps`] when fps is non-finite or `<= 0.0`.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() != FORMAT_SELECT_PAYLOAD_LEN {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FORMAT_SELECT,
                expected: FORMAT_SELECT_PAYLOAD_LEN,
                actual: payload.len(),
            });
        }
        let Some(audio_raw) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FORMAT_SELECT,
                expected: FORMAT_SELECT_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(codec_raw) = read_u32(payload, 4) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FORMAT_SELECT,
                expected: FORMAT_SELECT_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(codec) = Codec::from_raw(codec_raw) else {
            return Err(ProtoError::InvalidCodec { codec: codec_raw });
        };
        let Some(width) = read_u32(payload, 8) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FORMAT_SELECT,
                expected: FORMAT_SELECT_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(height) = read_u32(payload, 12) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FORMAT_SELECT,
                expected: FORMAT_SELECT_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(fps) = read_f32(payload, 16) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FORMAT_SELECT,
                expected: FORMAT_SELECT_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Self::new(audio_raw != 0, codec, width, height, fps)
    }
}

impl_frame_codec!(FormatSelect, MSG_FORMAT_SELECT);
