//! Crate-internal helpers for bounds-checked reads and fixed-width strings.

use crate::{
    error::ProtoError,
    frame::{
        HEADER_LEN,
        MAX_FRAME_PAYLOAD_LEN,
    },
};

/// Length of the fixed `char[0x100]` name/text slots used by `0x01`, `0x0c`,
/// and `0x18`.
pub(crate) const STRING_SLOT_LEN: usize = 0x100;

/// Reject payload slices that could never be part of a valid frame.
///
/// This keeps direct `from_payload` calls bounded by the same maximum frame
/// size as the framing layer.
pub(crate) fn ensure_payload_within_limit(payload_len: usize) -> Result<(), ProtoError> {
    if payload_len > MAX_FRAME_PAYLOAD_LEN {
        return Err(ProtoError::FrameTooLong {
            len: payload_len.saturating_add(HEADER_LEN),
        });
    }
    Ok(())
}

/// Bounds-checked fixed-size array extraction.
pub(crate) fn array_at<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    let end = offset.checked_add(N)?;
    let slice = bytes.get(offset..end)?;
    <[u8; N]>::try_from(slice).ok()
}

/// Bounds-checked little-endian `u16` read.
pub(crate) fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    array_at::<2>(bytes, offset).map(u16::from_le_bytes)
}

/// Bounds-checked little-endian `u32` read.
pub(crate) fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    array_at::<4>(bytes, offset).map(u32::from_le_bytes)
}

/// Bounds-checked little-endian `u64` read.
pub(crate) fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    array_at::<8>(bytes, offset).map(u64::from_le_bytes)
}

/// Bounds-checked little-endian `f32` read (raw IEEE-754 bits).
pub(crate) fn read_f32(bytes: &[u8], offset: usize) -> Option<f32> {
    read_u32(bytes, offset).map(f32::from_bits)
}

/// Widen a `u64` to `usize`, or `None` if the platform cannot represent it.
pub(crate) fn u64_to_usize(value: u64) -> Option<usize> {
    usize::try_from(value).ok()
}

/// Widen a `usize` to `u64`, saturating only on hypothetical platforms with a
/// `usize` wider than 64 bits.
pub(crate) fn usize_to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Write `value` into a fixed-size slot: truncate to at most 255 bytes on a
/// UTF-8 character boundary, then zero-fill so the slot always ends with a NUL
/// byte.
pub(crate) fn write_string_slot(slot: &mut [u8], value: &str) {
    slot.fill(0);
    let max = slot.len().saturating_sub(1);
    let bytes = value.as_bytes();
    let len = if bytes.len() <= max {
        bytes.len()
    } else {
        let mut end = max;
        while end > 0 && !value.is_char_boundary(end) {
            end -= 1;
        }
        end
    };
    if let Some(dst) = slot.get_mut(..len) {
        if let Some(src) = bytes.get(..len) {
            dst.copy_from_slice(src);
        }
    }
}

/// Read a fixed-size NUL-padded UTF-8 string slot.
///
/// Bytes up to the first NUL, or the entire slot when no NUL is present, are
/// decoded lossily so malformed UTF-8 can never panic.
pub(crate) fn read_string_slot(slot: &[u8]) -> String {
    let end = slot
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(slot.len());
    let bytes = slot.get(..end).unwrap_or(slot);
    String::from_utf8_lossy(bytes).into_owned()
}
