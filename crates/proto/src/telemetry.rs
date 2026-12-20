//! Camera telemetry frames `0x13`-`0x16` sent by the phone while streaming.
//!
//! All four payloads are exactly 16 bytes (total frame 20):
//!
//! | Type   | Layout (payload offsets) |
//! |--------|--------------------------|
//! | `0x13` | `u32 min`, `u32 max`, `u32 value`, `u32 manual` |
//! | `0x14` | `f32 min`, `f32 max`, `f32 value`, `u32 manual` |
//! | `0x15` | `f32 min`, `f32 max`, `f32 step`, `f32 value` |
//! | `0x16` | `u32 min`, `u32 max`, `i32 value`, `u32 manual` |
//!
//! `manual` is a boolean flag on the wire: decoded as `raw != 0` and encoded as
//! `u32::from(bool)` (`0` or `1`). `WbInfo::value` is modeled as `i32` because
//! Android sends `-1` (`0xffffffff`) for auto white balance; the wire bits are
//! identical to `u32`.

use crate::{
    error::ProtoError,
    impl_frame_codec,
    util::{
        ensure_payload_within_limit,
        read_f32,
        read_u32,
    },
    MSG_EXP_BIAS_INFO,
    MSG_EXP_TIME_INFO,
    MSG_ISO_INFO,
    MSG_WB_INFO,
};

/// Fixed payload length of `0x13`-`0x16` (total frame 20 bytes).
pub const TELEMETRY_PAYLOAD_LEN: usize = 16;

fn require_exact(payload: &[u8], msg_type: u8) -> Result<(), ProtoError> {
    ensure_payload_within_limit(payload.len())?;
    if payload.len() != TELEMETRY_PAYLOAD_LEN {
        return Err(ProtoError::PayloadLength {
            msg_type,
            expected: TELEMETRY_PAYLOAD_LEN,
            actual: payload.len(),
        });
    }
    Ok(())
}

fn payload_length_error(msg_type: u8, actual: usize) -> ProtoError {
    ProtoError::PayloadLength {
        msg_type,
        expected: TELEMETRY_PAYLOAD_LEN,
        actual,
    }
}

/// `0x13` ISO information (`min`, `max`, `value` raw u32; `manual` flag).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IsoInfo {
    /// Minimum supported ISO value.
    pub min: u32,
    /// Maximum supported ISO value.
    pub max: u32,
    /// Current ISO value.
    pub value: u32,
    /// Manual ISO mode flag (`raw != 0` on the wire).
    pub manual: bool,
}

impl IsoInfo {
    /// Construct ISO telemetry.
    #[must_use]
    pub const fn new(min: u32, max: u32, value: u32, manual: bool) -> Self {
        Self {
            min,
            max,
            value,
            manual,
        }
    }

    /// Encode the exact 16-byte payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`IsoInfo`]; the `Result` matches the common
    /// message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(TELEMETRY_PAYLOAD_LEN);
        out.extend_from_slice(&self.min.to_le_bytes());
        out.extend_from_slice(&self.max.to_le_bytes());
        out.extend_from_slice(&self.value.to_le_bytes());
        out.extend_from_slice(&u32::from(self.manual).to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x13` payload (exactly 16 bytes); `manual` is `raw != 0`.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 16 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        require_exact(payload, MSG_ISO_INFO)?;
        let min = read_u32(payload, 0)
            .ok_or_else(|| payload_length_error(MSG_ISO_INFO, payload.len()))?;
        let max = read_u32(payload, 4)
            .ok_or_else(|| payload_length_error(MSG_ISO_INFO, payload.len()))?;
        let value = read_u32(payload, 8)
            .ok_or_else(|| payload_length_error(MSG_ISO_INFO, payload.len()))?;
        let manual_raw = read_u32(payload, 12)
            .ok_or_else(|| payload_length_error(MSG_ISO_INFO, payload.len()))?;
        Ok(Self {
            min,
            max,
            value,
            manual: manual_raw != 0,
        })
    }
}

impl_frame_codec!(IsoInfo, MSG_ISO_INFO);

/// `0x14` exposure time information (seconds; floats plus `manual` flag).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExpTimeInfo {
    /// Minimum exposure time in seconds.
    pub min: f32,
    /// Maximum exposure time in seconds.
    pub max: f32,
    /// Current exposure time in seconds.
    pub value: f32,
    /// Manual exposure time flag (`raw != 0` on the wire).
    pub manual: bool,
}

impl ExpTimeInfo {
    /// Construct exposure time telemetry.
    #[must_use]
    pub const fn new(min: f32, max: f32, value: f32, manual: bool) -> Self {
        Self {
            min,
            max,
            value,
            manual,
        }
    }

    /// Encode the exact 16-byte payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`ExpTimeInfo`]; the `Result` matches the common
    /// message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(TELEMETRY_PAYLOAD_LEN);
        out.extend_from_slice(&self.min.to_bits().to_le_bytes());
        out.extend_from_slice(&self.max.to_bits().to_le_bytes());
        out.extend_from_slice(&self.value.to_bits().to_le_bytes());
        out.extend_from_slice(&u32::from(self.manual).to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x14` payload (exactly 16 bytes); `manual` is `raw != 0`.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 16 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        require_exact(payload, MSG_EXP_TIME_INFO)?;
        let len = payload.len();
        let min =
            read_f32(payload, 0).ok_or_else(|| payload_length_error(MSG_EXP_TIME_INFO, len))?;
        let max =
            read_f32(payload, 4).ok_or_else(|| payload_length_error(MSG_EXP_TIME_INFO, len))?;
        let value =
            read_f32(payload, 8).ok_or_else(|| payload_length_error(MSG_EXP_TIME_INFO, len))?;
        let manual_raw =
            read_u32(payload, 12).ok_or_else(|| payload_length_error(MSG_EXP_TIME_INFO, len))?;
        Ok(Self {
            min,
            max,
            value,
            manual: manual_raw != 0,
        })
    }
}

impl_frame_codec!(ExpTimeInfo, MSG_EXP_TIME_INFO);

/// `0x15` exposure bias / compensation information (EV-like floats).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExpBiasInfo {
    /// Minimum exposure compensation value.
    pub min: f32,
    /// Maximum exposure compensation value.
    pub max: f32,
    /// Compensation step size.
    pub step: f32,
    /// Current compensation value.
    pub value: f32,
}

impl ExpBiasInfo {
    /// Construct exposure bias telemetry.
    #[must_use]
    pub const fn new(min: f32, max: f32, step: f32, value: f32) -> Self {
        Self {
            min,
            max,
            step,
            value,
        }
    }

    /// Encode the exact 16-byte payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`ExpBiasInfo`]; the `Result` matches the common
    /// message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(TELEMETRY_PAYLOAD_LEN);
        out.extend_from_slice(&self.min.to_bits().to_le_bytes());
        out.extend_from_slice(&self.max.to_bits().to_le_bytes());
        out.extend_from_slice(&self.step.to_bits().to_le_bytes());
        out.extend_from_slice(&self.value.to_bits().to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x15` payload (exactly 16 bytes).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 16 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        require_exact(payload, MSG_EXP_BIAS_INFO)?;
        let len = payload.len();
        let min =
            read_f32(payload, 0).ok_or_else(|| payload_length_error(MSG_EXP_BIAS_INFO, len))?;
        let max =
            read_f32(payload, 4).ok_or_else(|| payload_length_error(MSG_EXP_BIAS_INFO, len))?;
        let step =
            read_f32(payload, 8).ok_or_else(|| payload_length_error(MSG_EXP_BIAS_INFO, len))?;
        let value =
            read_f32(payload, 12).ok_or_else(|| payload_length_error(MSG_EXP_BIAS_INFO, len))?;
        Ok(Self {
            min,
            max,
            step,
            value,
        })
    }
}

impl_frame_codec!(ExpBiasInfo, MSG_EXP_BIAS_INFO);

/// `0x16` white balance information (Kelvin values; `value` is `i32` because
/// Android sends `-1` when AWB is automatic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WbInfo {
    /// Minimum supported color temperature in Kelvin.
    pub min: u32,
    /// Maximum supported color temperature in Kelvin.
    pub max: u32,
    /// Current Kelvin value, or `-1` when automatic.
    pub value: i32,
    /// Manual white balance flag (`raw != 0` on the wire).
    pub manual: bool,
}

impl WbInfo {
    /// Construct white balance telemetry.
    #[must_use]
    pub const fn new(min: u32, max: u32, value: i32, manual: bool) -> Self {
        Self {
            min,
            max,
            value,
            manual,
        }
    }

    /// Encode the exact 16-byte payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`WbInfo`]; the `Result` matches the common
    /// message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(TELEMETRY_PAYLOAD_LEN);
        out.extend_from_slice(&self.min.to_le_bytes());
        out.extend_from_slice(&self.max.to_le_bytes());
        out.extend_from_slice(&self.value.to_le_bytes());
        out.extend_from_slice(&u32::from(self.manual).to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x16` payload (exactly 16 bytes); `manual` is `raw != 0`.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 16 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        require_exact(payload, MSG_WB_INFO)?;
        let len = payload.len();
        let min = read_u32(payload, 0).ok_or_else(|| payload_length_error(MSG_WB_INFO, len))?;
        let max = read_u32(payload, 4).ok_or_else(|| payload_length_error(MSG_WB_INFO, len))?;
        let value_bits =
            read_u32(payload, 8).ok_or_else(|| payload_length_error(MSG_WB_INFO, len))?;
        let manual_raw =
            read_u32(payload, 12).ok_or_else(|| payload_length_error(MSG_WB_INFO, len))?;
        Ok(Self {
            min,
            max,
            value: i32::from_le_bytes(value_bits.to_le_bytes()),
            manual: manual_raw != 0,
        })
    }
}

impl_frame_codec!(WbInfo, MSG_WB_INFO);
