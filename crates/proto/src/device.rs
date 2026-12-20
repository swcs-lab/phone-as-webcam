//! `0x01` device info block and UID helpers.
//!
//! The same 0x118-byte block is used in three places:
//!
//! 1. UDP discovery datagrams on port 4698 (whole datagram = the block).
//! 2. TCP session frame type `0x01` on port 4699.
//! 3. Raw 0x118-byte device-info reply on TCP port 4697.
//!
//! Layout of the full block (header included):
//!
//! | Offset | Size  | Field |
//! |--------|-------|-------|
//! | 0x00   | 4     | Header `(0x01 << 24) | total_len`, total_len >= 0x118 |
//! | 0x04   | 16    | UID (opaque 16 wire bytes) |
//! | 0x14   | 2     | `category` (u16; Android v2.9.7 sends 2) |
//! | 0x16   | 2     | Second constant (u16; Android v2.9.7 sends 2; host ignores) |
//! | 0x18   | 0x100 | Device name, NUL-terminated UTF-8-style string |

use crate::{
    error::ProtoError,
    frame::{
        FrameHeader,
        HEADER_LEN,
    },
    impl_frame_codec,
    util::{
        array_at,
        ensure_payload_within_limit,
        read_string_slot,
        read_u16,
        write_string_slot,
    },
    MSG_DEVICE_BLOCK,
};

/// Length of the UID field in bytes.
pub const UID_LEN: usize = 16;

/// Length of the device name slot in bytes (`char name[0x100]`).
pub const DEVICE_NAME_LEN: usize = 0x100;

/// Payload length of a `0x01` session frame (`0x118 - 4`).
pub const DEVICE_BLOCK_PAYLOAD_LEN: usize = 0x114;

/// Total length of the full device block including its 4-byte header.
pub const DEVICE_BLOCK_LEN: usize = 0x118;

/// Raw header word of a canonical device block: type `0x01`, length `0x118`.
pub const DEVICE_BLOCK_HEADER: u32 = 0x0100_0118;

/// Category value sent by Android v2.9.7.
pub const ANDROID_CATEGORY: u16 = 2;

/// Second u16 constant sent by Android v2.9.7 (ignored by the host).
pub const ANDROID_CONSTANT: u16 = 2;

/// Category hardcoded for DNS-SD discovered devices.
pub const DNSSD_CATEGORY: u16 = 7;

/// Decoded `0x01` device info block.
///
/// Decoding accepts any frame payload of at least [`DEVICE_BLOCK_PAYLOAD_LEN`]
/// bytes (frame total `>= 0x118`), reading the documented fields from the
/// first 0x114 bytes and ignoring trailing bytes. Encoding always emits the
/// exact 0x114-byte payload (total 0x118).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceBlock {
    /// Opaque 16-byte device identifier (raw wire byte order).
    pub uid: [u8; UID_LEN],
    /// Device category (Android v2.9.7 sends [`ANDROID_CATEGORY`] = 2).
    pub category: u16,
    /// Second u16 field at payload offset `0x12` (absolute `+0x16`); Android
    /// sends [`ANDROID_CONSTANT`] = 2 and the host ignores it.
    pub constant: u16,
    /// Device name decoded lossily from the 0x100-byte slot (NUL-bounded, or
    /// the full slot when no NUL terminator is present).
    pub name: String,
}

impl DeviceBlock {
    /// Construct a device block with explicit category and second constant.
    pub fn new(uid: [u8; UID_LEN], category: u16, constant: u16, name: impl Into<String>) -> Self {
        Self {
            uid,
            category,
            constant,
            name: name.into(),
        }
    }

    /// Construct a block matching what Android v2.9.7 sends: category 2 and
    /// second constant 2.
    pub fn android(uid: [u8; UID_LEN], name: impl Into<String>) -> Self {
        Self::new(uid, ANDROID_CATEGORY, ANDROID_CONSTANT, name)
    }

    /// Render the UID as 32 uppercase hexadecimal characters (DNS-SD instance
    /// name form).
    #[must_use]
    pub fn uid_hex(&self) -> String {
        uid_to_hex(&self.uid)
    }

    fn write_payload(&self, out: &mut [u8]) {
        out[..UID_LEN].copy_from_slice(&self.uid);
        out[0x10..0x12].copy_from_slice(&self.category.to_le_bytes());
        out[0x12..0x14].copy_from_slice(&self.constant.to_le_bytes());
        write_string_slot(&mut out[0x14..0x14 + DEVICE_NAME_LEN], &self.name);
    }

    /// Encode the 0x114-byte `0x01` frame payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`DeviceBlock`]; the `Result` matches the common
    /// message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = vec![0u8; DEVICE_BLOCK_PAYLOAD_LEN];
        self.write_payload(&mut out);
        Ok(out)
    }

    /// Decode a `0x01` frame payload (at least 0x114 bytes; trailing bytes are
    /// ignored).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] for payloads that cannot belong to
    /// a valid frame, or [`ProtoError::PayloadTooShort`] below 0x114 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() < DEVICE_BLOCK_PAYLOAD_LEN {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_DEVICE_BLOCK,
                min: DEVICE_BLOCK_PAYLOAD_LEN,
                actual: payload.len(),
            });
        }
        let Some(uid_bytes) = array_at::<UID_LEN>(payload, 0) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_DEVICE_BLOCK,
                min: DEVICE_BLOCK_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(category) = read_u16(payload, 0x10) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_DEVICE_BLOCK,
                min: DEVICE_BLOCK_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(constant) = read_u16(payload, 0x12) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_DEVICE_BLOCK,
                min: DEVICE_BLOCK_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(name_bytes) = payload.get(0x14..0x14 + DEVICE_NAME_LEN) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_DEVICE_BLOCK,
                min: DEVICE_BLOCK_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self {
            uid: uid_bytes,
            category,
            constant,
            name: read_string_slot(name_bytes),
        })
    }

    /// Encode the canonical 0x118-byte block (header `0x01000118` + payload),
    /// suitable for UDP discovery or the port-4697 info response.
    #[must_use]
    pub fn to_block(&self) -> [u8; DEVICE_BLOCK_LEN] {
        let mut block = [0u8; DEVICE_BLOCK_LEN];
        block[..HEADER_LEN].copy_from_slice(&DEVICE_BLOCK_HEADER.to_le_bytes());
        self.write_payload(&mut block[HEADER_LEN..]);
        block
    }

    /// Decode a full device block as received on UDP 4698, port 4697, or as a
    /// `0x01` frame.
    ///
    /// Mirrors the documented receiver checks: at least 0x118 bytes must be
    /// present, the header type must be `0x01`, and the header's total length
    /// must be at least 0x118 (and at most [`crate::MAX_FRAME_LEN`]). Trailing
    /// bytes beyond the 0x118-byte block are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::Truncated`] when fewer than 0x118 bytes are
    /// supplied, [`ProtoError::UnexpectedMessageType`] for a non-`0x01` header,
    /// [`ProtoError::FrameTooLong`] for an oversized header length, or
    /// [`ProtoError::PayloadTooShort`] when the header declares a total length
    /// below 0x118.
    pub fn from_block(bytes: &[u8]) -> Result<Self, ProtoError> {
        if bytes.len() < DEVICE_BLOCK_LEN {
            return Err(ProtoError::Truncated {
                expected: DEVICE_BLOCK_LEN,
                actual: bytes.len(),
            });
        }
        let Some(header_bytes) = array_at::<HEADER_LEN>(bytes, 0) else {
            return Err(ProtoError::Truncated {
                expected: DEVICE_BLOCK_LEN,
                actual: bytes.len(),
            });
        };
        let header = FrameHeader::parse(header_bytes)?;
        if header.msg_type() != MSG_DEVICE_BLOCK {
            return Err(ProtoError::UnexpectedMessageType {
                expected: MSG_DEVICE_BLOCK,
                actual: header.msg_type(),
            });
        }
        if header.total_len() < DEVICE_BLOCK_LEN {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_DEVICE_BLOCK,
                min: DEVICE_BLOCK_PAYLOAD_LEN,
                actual: header.payload_len(),
            });
        }
        let Some(block_payload) = bytes.get(HEADER_LEN..DEVICE_BLOCK_LEN) else {
            return Err(ProtoError::Truncated {
                expected: DEVICE_BLOCK_LEN,
                actual: bytes.len(),
            });
        };
        Self::from_payload(block_payload)
    }
}

impl_frame_codec!(DeviceBlock, MSG_DEVICE_BLOCK);

/// Encode a 16-byte UID as 32 uppercase hexadecimal characters, matching the
/// DNS-SD instance name format.
#[must_use]
pub fn uid_to_hex(uid: &[u8; UID_LEN]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(UID_LEN * 2);
    for &byte in uid {
        let hi = usize::from(byte >> 4);
        let lo = usize::from(byte & 0x0f);
        out.push(char::from(HEX[hi]));
        out.push(char::from(HEX[lo]));
    }
    out
}

/// Parse exactly 32 ASCII hexadecimal characters (case-insensitive) into 16
/// UID bytes.
///
/// # Errors
///
/// Returns [`ProtoError::InvalidUidHex`] if `text` is not exactly 32 hex
/// characters.
pub fn uid_from_hex(text: &str) -> Result<[u8; UID_LEN], ProtoError> {
    let bytes = text.as_bytes();
    if bytes.len() != UID_LEN * 2 {
        return Err(ProtoError::InvalidUidHex);
    }
    let mut uid = [0u8; UID_LEN];
    for (i, chunk) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = hex_nibble(chunk[0]).ok_or(ProtoError::InvalidUidHex)?;
        let lo = hex_nibble(chunk[1]).ok_or(ProtoError::InvalidUidHex)?;
        if let Some(slot) = uid.get_mut(i) {
            *slot = (hi << 4) | lo;
        }
    }
    Ok(uid)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
