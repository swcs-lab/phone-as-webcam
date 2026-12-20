//! `0x10` button frames and host/phone value conversion helpers.
//!
//! Payload layout (exactly 8 bytes, total frame 12):
//!
//! | Payload offset | Size | Field |
//! |----------------|------|-------|
//! | +0             | 4    | `button` u32 |
//! | +4             | 4    | `value_bits` u32 (raw int or IEEE-754 float bits) |
//!
//! The same frame carries phone-originated state events (phone -> host) and
//! host-originated commands (host -> phone). Inbound button state semantics
//! differ from outbound commands, so decoding never restricts button numbers
//! or values.

use crate::{
    error::ProtoError,
    impl_frame_codec,
    util::{
        ensure_payload_within_limit,
        read_u32,
    },
    MSG_BUTTON,
};

/// Button 1: AE/AWB lock toggle (phone supports it; `ButtonEvent` never emits it).
pub const BUTTON_AE_AWB_LOCK: u32 = 1;
/// Button 2: flash toggle (host command forced to value 0; phone emits 0/1/2).
pub const BUTTON_FLASH: u32 = 2;
/// Button 3: horizontal mirror toggle (host command forced to value 0).
pub const BUTTON_MIRROR: u32 = 3;
/// Button 4: zoom 0..=100 (raw value).
pub const BUTTON_ZOOM: u32 = 4;
/// Button 5: next camera / camera menu (host command forced to value 0).
pub const BUTTON_NEXT_CAMERA: u32 = 5;
/// Button 6: ISO (raw signed value; negative = auto).
pub const BUTTON_ISO: u32 = 6;
/// Button 7: exposure time (float seconds bits host -> phone; `-1.0` = auto).
pub const BUTTON_EXPOSURE_TIME: u32 = 7;
/// Button 8: exposure bias / EV (float bits host -> phone; negative EV valid).
pub const BUTTON_EXPOSURE_BIAS: u32 = 8;
/// Button 9: white balance Kelvin (raw signed value; negative = auto AWB).
pub const BUTTON_WHITE_BALANCE: u32 = 9;
/// Button 10: microphone toggle (host command forced to value 0).
pub const BUTTON_MIC: u32 = 10;
/// Button 11: shutdown/close-app request (host command always sends raw 2).
pub const BUTTON_CLOSE: u32 = 11;
/// Button 12: focus enable indicator (phone -> host only).
pub const BUTTON_FOCUS_ENABLE: u32 = 12;
/// Button 13: battery percentage (phone -> host only).
pub const BUTTON_BATTERY: u32 = 13;
/// Button 14: select camera index (raw value).
pub const BUTTON_SELECT_CAMERA: u32 = 14;

/// Fixed payload length of `0x10` (total frame 12 bytes).
pub const BUTTON_PAYLOAD_LEN: usize = 8;

/// Reinterpret a signed 32-bit integer as its two's-complement wire bits.
const fn i32_to_bits(value: i32) -> u32 {
    u32::from_le_bytes(value.to_le_bytes())
}

/// Reinterpret wire bits as a two's-complement signed 32-bit integer.
pub(crate) const fn bits_to_i32(bits: u32) -> i32 {
    i32::from_le_bytes(bits.to_le_bytes())
}

/// `0x10` button frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Button {
    /// Button identifier.
    pub button: u32,
    /// Raw value dword; interpreted as IEEE-754 f32 bits for buttons 7 and 8
    /// on PC -> phone commands.
    pub value_bits: u32,
}

impl Button {
    /// Construct a button frame from raw wire fields.
    #[must_use]
    pub const fn new(button: u32, value_bits: u32) -> Self {
        Self { button, value_bits }
    }

    /// Host-side `ButtonEvent` scaling from the PC UI's signed integer value.
    ///
    /// Returns `None` for button numbers ignored by the host's `ButtonEvent`
    /// path (everything outside `{2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 14}`; in
    /// particular button 1 is supported by the phone but is not emitted by the
    /// host helper).
    ///
    /// Transformations, matching `DESKTOP_PROTOCOL_SPEC.md` §11.1:
    ///
    /// - `2` (flash), `3` (flip/mirror), `5` (camera menu), `10` (mic): value
    ///   forced to `0` (`0.0f` bits).
    /// - `4` (zoom), `6` (ISO), `9` (white balance), `14` (camera selection):
    ///   `value` passed as raw 32-bit two's-complement bits.
    /// - `7` (exposure time): signed `value < 0` becomes float `-1.0f`
    ///   (`0xbf800000`, the auto sentinel; never raw `0xffffffff`); otherwise
    ///   `(value as f32) / 10000.0f` bits. `0` maps to `0.0f`, which is **not**
    ///   auto.
    /// - `8` (exposure bias): `(value as f32) / 10000.0f` bits; negative EV is
    ///   valid and has no auto sentinel.
    /// - `11` (close app): raw value `2`, regardless of the supplied `value`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn from_host_ui(button: u32, value: i32) -> Option<Self> {
        let value_bits = match button {
            BUTTON_FLASH | BUTTON_MIRROR | BUTTON_NEXT_CAMERA | BUTTON_MIC => 0,
            BUTTON_ZOOM | BUTTON_ISO | BUTTON_WHITE_BALANCE | BUTTON_SELECT_CAMERA => {
                i32_to_bits(value)
            }
            BUTTON_EXPOSURE_TIME => {
                // Mirrors the engine's `(float)value / 10000.0f`; `i32 as f32`
                // rounds to nearest even and cannot overflow.
                if value < 0 {
                    (-1.0_f32).to_bits()
                } else {
                    ((value as f32) / 10_000.0_f32).to_bits()
                }
            }
            BUTTON_EXPOSURE_BIAS => ((value as f32) / 10_000.0_f32).to_bits(),
            BUTTON_CLOSE => 2,
            _ => return None,
        };
        Some(Self { button, value_bits })
    }

    /// Direct host encoder for button 7 (exposure time): `seconds` is already
    /// in float seconds and is written as its IEEE-754 bits, verbatim.
    ///
    /// Use a negative value (canonically `-1.0`) for auto exposure. Non-finite
    /// values are not rejected here (they are just bits on the wire); the
    /// phone-side [`Button::phone_value`] conversion handles them safely by
    /// saturating.
    #[must_use]
    pub fn exposure_time_seconds(seconds: f32) -> Self {
        Self {
            button: BUTTON_EXPOSURE_TIME,
            value_bits: seconds.to_bits(),
        }
    }

    /// Raw value as a two's-complement signed 32-bit integer, without any
    /// button-specific float conversion. Useful for phone -> host state events
    /// and raw-value command buttons (4, 6, 9, 14, ...).
    #[must_use]
    pub const fn raw_value(&self) -> i32 {
        bits_to_i32(self.value_bits)
    }

    /// Phone-side conversion applied before calling the Java button handler.
    ///
    /// - Button 7 (exposure time): read `value_bits` as `f32` seconds, multiply
    ///   by `1e9f`, convert to `i32` nanoseconds (negative = auto, e.g.
    ///   `-1.0f` -> `-1_000_000_000`).
    /// - Button 8 (exposure bias): read `value_bits` as `f32`, multiply by
    ///   `1000.0f`, convert to `i32` milli-units.
    /// - Every other button: raw `value_bits` reinterpreted as `i32`.
    ///
    /// Float-to-integer conversion truncates toward zero and saturates like
    /// Rust's `as i32` cast, so it is always defined: NaN becomes `0`, values
    /// above `i32::MAX` become `i32::MAX`, and values below `i32::MIN` become
    /// `i32::MIN`. The reference Android C code is undefined for those inputs;
    /// this helper deliberately chooses deterministic, panic-free behavior.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn phone_value(&self) -> i32 {
        match self.button {
            BUTTON_EXPOSURE_TIME => {
                let seconds = f32::from_bits(self.value_bits);
                (seconds * 1_000_000_000.0_f32) as i32
            }
            BUTTON_EXPOSURE_BIAS => {
                let ev = f32::from_bits(self.value_bits);
                (ev * 1_000.0_f32) as i32
            }
            _ => self.raw_value(),
        }
    }

    /// Encode the exact 8-byte payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`Button`]; the `Result` matches the common
    /// message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(BUTTON_PAYLOAD_LEN);
        out.extend_from_slice(&self.button.to_le_bytes());
        out.extend_from_slice(&self.value_bits.to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x10` payload (exactly 8 bytes). Any button number and value
    /// bits are accepted; semantics depend on direction and button number.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 8 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() != BUTTON_PAYLOAD_LEN {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_BUTTON,
                expected: BUTTON_PAYLOAD_LEN,
                actual: payload.len(),
            });
        }
        let Some(button) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_BUTTON,
                expected: BUTTON_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(value_bits) = read_u32(payload, 4) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_BUTTON,
                expected: BUTTON_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self { button, value_bits })
    }
}

impl_frame_codec!(Button, MSG_BUTTON);
