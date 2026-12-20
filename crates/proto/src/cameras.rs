//! `0x18` camera list.
//!
//! Payload layout (total length `>= 12 + 0x100 * count`):
//!
//! | Payload offset | Size    | Field |
//! |----------------|---------|-------|
//! | +0             | 4       | `count` u32 |
//! | +4             | 4       | `currentIdx` u32 |
//! | +8             | 0x100*n | `count` fixed 0x100-byte camera-name slots |

use crate::{
    error::ProtoError,
    frame::{
        HEADER_LEN,
        MAX_FRAME_PAYLOAD_LEN,
    },
    impl_frame_codec,
    util::{
        ensure_payload_within_limit,
        read_string_slot,
        read_u32,
        u64_to_usize,
        usize_to_u64,
        write_string_slot,
        STRING_SLOT_LEN,
    },
    MSG_CAMERA_LIST,
};

/// Size of one camera-name slot in bytes (`0x100`).
pub const CAMERA_NAME_LEN: usize = STRING_SLOT_LEN;

/// Fixed part of a `0x18` payload: count + currentIdx (8 bytes; frame total 12).
pub const CAMERA_LIST_HEADER_LEN: usize = 8;

/// Maximum number of camera-name slots that fit in one valid frame (19,531).
pub const MAX_CAMERA_COUNT: usize =
    (MAX_FRAME_PAYLOAD_LEN - CAMERA_LIST_HEADER_LEN) / CAMERA_NAME_LEN;

/// `0x18` camera list sent by the phone on connect and when the camera list or
/// selected index changes.
///
/// Decoding accepts any payload of at least 8 bytes (frame total `>= 12`) and
/// tolerates trailing bytes after the declared slots, matching the documented
/// `total_len >= 12 + 0x100 * count`. Count arithmetic is checked before any
/// allocation. Each 0x100-byte slot is decoded up to its first NUL (or the full
/// slot if unterminated) as lossy UTF-8, so malformed bytes never panic.
///
/// Encoding writes exactly `8 + 0x100 * count` payload bytes; each name is
/// truncated to at most 255 bytes on a UTF-8 character boundary and zero-padded
/// so the slot always ends with a NUL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraList {
    /// Phone-selected camera index (wire `currentIdx`); kept verbatim, may be
    /// out of range of `cameras`.
    pub current_index: u32,
    /// Camera names in wire order. Never joined with `/` inside this codec.
    pub cameras: Vec<String>,
}

impl CameraList {
    /// Construct a camera list.
    #[must_use]
    pub fn new(current_index: u32, cameras: Vec<String>) -> Self {
        Self {
            current_index,
            cameras,
        }
    }

    /// Number of camera names in the list.
    #[must_use]
    pub fn count(&self) -> usize {
        self.cameras.len()
    }

    /// Name of the currently selected camera, or `None` when the list is empty
    /// or `current_index` does not address an entry.
    #[must_use]
    pub fn current_name(&self) -> Option<&str> {
        let index = usize::try_from(self.current_index).ok()?;
        self.cameras.get(index).map(String::as_str)
    }

    /// Encode the payload (exact `8 + 0x100 * cameras.len()` bytes).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] when the camera count cannot be
    /// represented as a `u32` or the frame would exceed
    /// [`crate::MAX_FRAME_LEN`] (`MAX_CAMERA_COUNT` slots fit).
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let count_usize = self.cameras.len();
        let count =
            u32::try_from(count_usize).map_err(|_| ProtoError::FrameTooLong { len: usize::MAX })?;
        let slots_len = count_usize
            .checked_mul(CAMERA_NAME_LEN)
            .ok_or(ProtoError::FrameTooLong { len: usize::MAX })?;
        let payload_len = CAMERA_LIST_HEADER_LEN
            .checked_add(slots_len)
            .ok_or(ProtoError::FrameTooLong { len: usize::MAX })?;
        if payload_len > MAX_FRAME_PAYLOAD_LEN {
            return Err(ProtoError::FrameTooLong {
                len: payload_len.saturating_add(HEADER_LEN),
            });
        }
        let mut out = Vec::with_capacity(payload_len);
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&self.current_index.to_le_bytes());
        let mut slot = [0u8; CAMERA_NAME_LEN];
        for name in &self.cameras {
            write_string_slot(&mut slot, name);
            out.extend_from_slice(&slot);
        }
        Ok(out)
    }

    /// Decode a `0x18` payload.
    ///
    /// # Errors
    ///
    /// - [`ProtoError::FrameTooLong`] for payloads above [`MAX_FRAME_PAYLOAD_LEN`].
    /// - [`ProtoError::PayloadTooShort`] for payloads below 8 bytes (frame
    ///   total below 12, the documented minimum `12 + 0x100 * 0`).
    /// - [`ProtoError::CountOutOfRange`] when `8 + 0x100 * count` does not fit
    ///   in the payload; the count is checked with `checked_mul` before the
    ///   result vector is allocated.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() < CAMERA_LIST_HEADER_LEN {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_CAMERA_LIST,
                min: CAMERA_LIST_HEADER_LEN,
                actual: payload.len(),
            });
        }
        let Some(count) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_CAMERA_LIST,
                min: CAMERA_LIST_HEADER_LEN,
                actual: payload.len(),
            });
        };
        let Some(current_index) = read_u32(payload, 4) else {
            return Err(ProtoError::PayloadTooShort {
                msg_type: MSG_CAMERA_LIST,
                min: CAMERA_LIST_HEADER_LEN,
                actual: payload.len(),
            });
        };
        let available = payload.len() - CAMERA_LIST_HEADER_LEN;
        let available_u64 = usize_to_u64(available);
        let count_u64 = u64::from(count);
        let slot_stride = usize_to_u64(CAMERA_NAME_LEN);
        let required = count_u64
            .checked_mul(slot_stride)
            .ok_or(ProtoError::CountOutOfRange {
                msg_type: MSG_CAMERA_LIST,
                count: count_u64,
                required: u64::MAX,
                available: available_u64,
            })?;
        if required > available_u64 {
            return Err(ProtoError::CountOutOfRange {
                msg_type: MSG_CAMERA_LIST,
                count: count_u64,
                required,
                available: available_u64,
            });
        }
        let Some(count_usize) = u64_to_usize(count_u64) else {
            return Err(ProtoError::CountOutOfRange {
                msg_type: MSG_CAMERA_LIST,
                count: count_u64,
                required,
                available: available_u64,
            });
        };
        // `required <= available` bounds `count_usize` by `available / 0x100`,
        // at most 19,531 entries for the largest valid frame.
        let mut cameras = Vec::with_capacity(count_usize);
        for index in 0..count_usize {
            let Some(base) = index
                .checked_mul(CAMERA_NAME_LEN)
                .and_then(|offset| offset.checked_add(CAMERA_LIST_HEADER_LEN))
            else {
                return Err(ProtoError::CountOutOfRange {
                    msg_type: MSG_CAMERA_LIST,
                    count: count_u64,
                    required,
                    available: available_u64,
                });
            };
            let Some(end) = base.checked_add(CAMERA_NAME_LEN) else {
                return Err(ProtoError::CountOutOfRange {
                    msg_type: MSG_CAMERA_LIST,
                    count: count_u64,
                    required,
                    available: available_u64,
                });
            };
            let Some(slot) = payload.get(base..end) else {
                return Err(ProtoError::CountOutOfRange {
                    msg_type: MSG_CAMERA_LIST,
                    count: count_u64,
                    required,
                    available: available_u64,
                });
            };
            cameras.push(read_string_slot(slot));
        }
        Ok(Self {
            current_index,
            cameras,
        })
    }
}

impl_frame_codec!(CameraList, MSG_CAMERA_LIST);
