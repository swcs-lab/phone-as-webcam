//! Wire framing shared by every TCP session stream.
//!
//! Every frame starts with a 4-byte little-endian header word:
//!
//! ```text
//! bits  0..23 : total frame length in bytes, INCLUDING this 4-byte header
//! bits 24..31 : message type
//! +4          : payload (total_len - 4 bytes)
//! ```
//!
//! There is no checksum, sequence number, compression, or encryption.
//! Accepted total lengths are `4..=0x4c4b40` (5,000,000 bytes inclusive); both
//! reference receive loops accept `0x4c4b40` and reject `0x4c4b41` and above.
//!
//! Note on phone-side readers: the Android v2.9.7 session frame reader
//! allocates a 4,000,000-byte (`0x3d0900`) receive buffer and validates
//! PC -> phone frame lengths against that smaller limit. The host only sends
//! small control frames, so this crate keeps the documented protocol-wide
//! maximum of `0x4c4b40` (required for phone -> host video frames); a
//! clean-room phone server may additionally cap *incoming* PC -> phone frames
//! at 4,000,000 bytes.

use crate::{
    error::ProtoError,
    util::array_at,
};

/// Size of the little-endian frame header in bytes.
pub const HEADER_LEN: usize = 4;

/// Minimum accepted total frame length (header only).
pub const MIN_FRAME_LEN: usize = 4;

/// Maximum accepted total frame length, inclusive (`0x4c4b40` = 5,000,000).
pub const MAX_FRAME_LEN: usize = 0x4c_4b40;

/// Maximum payload length for any frame (`MAX_FRAME_LEN - HEADER_LEN` =
/// `0x4c4b3c`).
pub const MAX_FRAME_PAYLOAD_LEN: usize = MAX_FRAME_LEN - HEADER_LEN;

/// Parsed 4-byte frame header.
///
/// Values can only be produced through [`FrameHeader::new`],
/// [`FrameHeader::from_u32`], or [`FrameHeader::parse`], so an instance always
/// satisfies `MIN_FRAME_LEN <= total_len <= MAX_FRAME_LEN`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameHeader {
    msg_type: u8,
    total_len: usize,
}

impl FrameHeader {
    /// Build a header from a message type and a payload length, enforcing the
    /// accepted frame length range.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] when `payload_len + HEADER_LEN`
    /// exceeds [`MAX_FRAME_LEN`] (or overflows `usize`).
    pub fn new(msg_type: u8, payload_len: usize) -> Result<Self, ProtoError> {
        let total_len = payload_len
            .checked_add(HEADER_LEN)
            .ok_or(ProtoError::FrameTooLong { len: usize::MAX })?;
        Self::from_parts(msg_type, total_len)
    }

    /// Parse the raw little-endian header word.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooShort`] when the low 24 bits are below 4,
    /// or [`ProtoError::FrameTooLong`] when they exceed [`MAX_FRAME_LEN`].
    pub fn from_u32(word: u32) -> Result<Self, ProtoError> {
        let bytes = word.to_le_bytes();
        let msg_type = bytes[3];
        let raw_len = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]);
        let total_len =
            usize::try_from(raw_len).map_err(|_| ProtoError::FrameTooLong { len: usize::MAX })?;
        Self::from_parts(msg_type, total_len)
    }

    /// Parse a 4-byte little-endian header.
    ///
    /// # Errors
    ///
    /// Same conditions as [`FrameHeader::from_u32`].
    pub fn parse(bytes: [u8; HEADER_LEN]) -> Result<Self, ProtoError> {
        Self::from_u32(u32::from_le_bytes(bytes))
    }

    fn from_parts(msg_type: u8, total_len: usize) -> Result<Self, ProtoError> {
        if total_len < MIN_FRAME_LEN {
            return Err(ProtoError::FrameTooShort { len: total_len });
        }
        if total_len > MAX_FRAME_LEN {
            return Err(ProtoError::FrameTooLong { len: total_len });
        }
        Ok(Self {
            msg_type,
            total_len,
        })
    }

    /// Message type byte (header bits 24..31).
    #[must_use]
    pub const fn msg_type(self) -> u8 {
        self.msg_type
    }

    /// Total frame length including the 4-byte header.
    #[must_use]
    pub const fn total_len(self) -> usize {
        self.total_len
    }

    /// Payload length (`total_len - 4`).
    #[must_use]
    pub const fn payload_len(self) -> usize {
        self.total_len - HEADER_LEN
    }

    /// Encode the header as its little-endian `u32` word.
    #[must_use]
    pub fn to_u32(self) -> u32 {
        // `total_len` is validated at construction to be <= MAX_FRAME_LEN
        // (0x4c4b40 < 2^24), so the cast cannot truncate and never touches the
        // type byte in bits 24..31.
        #[allow(clippy::cast_possible_truncation)]
        let len_bits = self.total_len as u32;
        (u32::from(self.msg_type) << 24) | len_bits
    }

    /// Encode the header as 4 little-endian bytes.
    #[must_use]
    pub fn encode(self) -> [u8; HEADER_LEN] {
        self.to_u32().to_le_bytes()
    }
}

/// A single framed protocol message.
///
/// `payload` excludes the 4-byte header. Direct construction is allowed for
/// ergonomics; [`Frame::encode`], [`Frame::encode_into`], and
/// [`Frame::header`] re-validate the length so an oversized frame is rejected
/// rather than silently truncated or wrapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Message type byte (header bits 24..31).
    pub msg_type: u8,
    /// Payload bytes following the 4-byte header.
    pub payload: Vec<u8>,
}

impl Frame {
    /// Create a frame, validating that the payload fits within
    /// [`MAX_FRAME_PAYLOAD_LEN`].
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] when `payload.len() + 4` exceeds
    /// [`MAX_FRAME_LEN`].
    pub fn new(msg_type: u8, payload: Vec<u8>) -> Result<Self, ProtoError> {
        FrameHeader::new(msg_type, payload.len())?;
        Ok(Self { msg_type, payload })
    }

    /// Compute the validated header for this frame.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] if the payload was mutated or
    /// constructed directly beyond [`MAX_FRAME_PAYLOAD_LEN`].
    pub fn header(&self) -> Result<FrameHeader, ProtoError> {
        FrameHeader::new(self.msg_type, self.payload.len())
    }

    /// Total frame length including the header, saturating on impossible
    /// overflow.
    #[must_use]
    pub fn total_len(&self) -> usize {
        self.payload.len().saturating_add(HEADER_LEN)
    }

    /// Encode this frame (header + payload) into `out`, leaving existing bytes
    /// intact.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] when the frame exceeds
    /// [`MAX_FRAME_LEN`]; nothing is appended in that case.
    pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<(), ProtoError> {
        let header = self.header()?;
        out.reserve(header.total_len());
        out.extend_from_slice(&header.encode());
        out.extend_from_slice(&self.payload);
        Ok(())
    }

    /// Encode this frame into a new byte vector.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] when the frame exceeds
    /// [`MAX_FRAME_LEN`].
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        let header = self.header()?;
        let mut out = Vec::with_capacity(header.total_len());
        out.extend_from_slice(&header.encode());
        out.extend_from_slice(&self.payload);
        Ok(out)
    }
}

/// Streaming frame reassembler.
///
/// Feed arbitrary chunks with [`FrameBuffer::push`] and drain complete frames
/// with [`FrameBuffer::pop_frame`]. Multiple frames may arrive in one chunk and
/// one frame may span any number of chunks. No allocation is ever sized from a
/// header before that header has been validated against [`MAX_FRAME_LEN`] and
/// the bytes have actually arrived.
///
/// An invalid header (length `< 4` or `> 0x4c4b40`) poisons the buffer: the
/// stream cannot be resynchronised safely, so subsequent calls keep returning
/// the same error until [`FrameBuffer::clear`] is called for a new stream.
///
/// # Caller contract
///
/// `push` appends the chunk it is given and does not cap the buffer's total
/// size, because one chunk may legitimately contain several complete frames.
/// Callers should pass bounded socket-read chunks (for example 4-64 KiB) and
/// drain complete frames with [`FrameBuffer::pop_frame`] after each `push`,
/// stopping if a stream tries to buffer unreasonably without completing a
/// frame.
#[derive(Debug, Clone)]
pub struct FrameBuffer {
    buf: Vec<u8>,
    pos: usize,
    failed: Option<ProtoError>,
}

impl Default for FrameBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameBuffer {
    /// Create an empty reassembly buffer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: Vec::new(),
            pos: 0,
            failed: None,
        }
    }

    /// Reset the buffer for a new stream, clearing any poisoned state.
    pub fn clear(&mut self) {
        self.buf.clear();
        self.pos = 0;
        self.failed = None;
    }

    /// Number of unconsumed bytes currently buffered (partial or complete
    /// frames not yet popped).
    #[must_use]
    pub fn buffered_len(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Whether the buffer currently holds no unconsumed bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pos == self.buf.len()
    }

    /// Whether the buffer has been poisoned by a framing error.
    #[must_use]
    pub fn is_failed(&self) -> bool {
        self.failed.is_some()
    }

    /// Append a chunk of bytes from the stream.
    ///
    /// The header of the next frame is validated as soon as 4 bytes of it are
    /// available, even if those bytes span the existing buffer and `chunk`.
    /// Invalid headers fail immediately without appending `chunk`.
    ///
    /// Only the next frame's header is checked here; complete the chunk by
    /// draining [`FrameBuffer::pop_frame`] (pass bounded chunks, as described
    /// in the type-level caller contract).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooShort`] or [`ProtoError::FrameTooLong`]
    /// for an invalid header (poisoning the buffer), or repeats the stored
    /// error if the buffer is already poisoned.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), ProtoError> {
        if let Some(err) = &self.failed {
            return Err(err.clone());
        }
        if chunk.is_empty() {
            return Ok(());
        }
        if let Some(err) = self.check_next_header(chunk) {
            self.fail(err.clone());
            return Err(err);
        }
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        } else if self.pos > 0 {
            self.compact();
        }
        self.buf.extend_from_slice(chunk);
        Ok(())
    }

    /// Pop the next complete frame, if one is buffered.
    ///
    /// A frame's payload is allocated only after its validated declared length
    /// is fully present in the buffer (and therefore at most
    /// [`MAX_FRAME_PAYLOAD_LEN`] bytes).
    ///
    /// # Errors
    ///
    /// Returns a framing error if the buffered header is invalid (poisoning the
    /// buffer), or repeats the stored error if the buffer is already poisoned.
    pub fn pop_frame(&mut self) -> Result<Option<Frame>, ProtoError> {
        if let Some(err) = &self.failed {
            return Err(err.clone());
        }
        let available = self.buffered_len();
        if available < HEADER_LEN {
            return Ok(None);
        }
        let Some(header_bytes) = array_at::<HEADER_LEN>(&self.buf[self.pos..], 0) else {
            return Ok(None);
        };
        let header = match FrameHeader::parse(header_bytes) {
            Ok(header) => header,
            Err(err) => {
                self.fail(err.clone());
                return Err(err);
            }
        };
        let total = header.total_len();
        if available < total {
            return Ok(None);
        }
        let Some(payload_start) = self.pos.checked_add(HEADER_LEN) else {
            return Ok(None);
        };
        let Some(payload_end) = self.pos.checked_add(total) else {
            return Ok(None);
        };
        let Some(payload_slice) = self.buf.get(payload_start..payload_end) else {
            return Ok(None);
        };
        let payload = payload_slice.to_vec();
        self.pos = payload_end;
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        } else if self.pos >= 64 * 1024 && self.pos >= self.buf.len() - self.pos {
            self.compact();
        }
        Ok(Some(Frame {
            msg_type: header.msg_type(),
            payload,
        }))
    }

    /// Assert that the stream ended cleanly: all buffered bytes must have been
    /// consumed into complete frames.
    ///
    /// # Errors
    ///
    /// Returns the stored error if the buffer was poisoned, or
    /// [`ProtoError::Truncated`] if an incomplete header or frame remains.
    pub fn finish(self) -> Result<(), ProtoError> {
        if let Some(err) = self.failed {
            return Err(err);
        }
        let available = &self.buf[self.pos..];
        if available.is_empty() {
            return Ok(());
        }
        let expected = if let Some(header_bytes) = array_at::<HEADER_LEN>(available, 0) {
            FrameHeader::parse(header_bytes)?.total_len()
        } else {
            HEADER_LEN
        };
        Err(ProtoError::Truncated {
            expected,
            actual: available.len(),
        })
    }

    fn fail(&mut self, err: ProtoError) {
        self.buf.clear();
        self.pos = 0;
        self.failed = Some(err);
    }

    fn compact(&mut self) {
        if self.pos > 0 {
            let remaining = self.buf.len() - self.pos;
            self.buf.copy_within(self.pos.., 0);
            self.buf.truncate(remaining);
            self.pos = 0;
        }
    }

    /// Validate the next frame header using buffered bytes plus the prefix of
    /// `chunk` needed to complete 4 header bytes.
    fn check_next_header(&self, chunk: &[u8]) -> Option<ProtoError> {
        let available = &self.buf[self.pos..];
        if available.len() >= HEADER_LEN {
            let header_bytes = array_at::<HEADER_LEN>(available, 0)?;
            return FrameHeader::parse(header_bytes).err();
        }
        let need = HEADER_LEN - available.len();
        let prefix = chunk.get(..need)?;
        let mut header_bytes = [0u8; HEADER_LEN];
        header_bytes[..available.len()].copy_from_slice(available);
        header_bytes[available.len()..].copy_from_slice(prefix);
        FrameHeader::parse(header_bytes).err()
    }
}
