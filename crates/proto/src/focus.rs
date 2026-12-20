//! Focus controls: `0x12` focus point and `0x19` focus distance.
//!
//! `0x12` (host -> phone): payload 12 bytes (total 16):
//!
//! | Payload offset | Size | Field |
//! |----------------|------|-------|
//! | +0             | 4    | `x` f32, finite, `0.0..=1.0` |
//! | +4             | 4    | `y` f32, finite, `0.0..=1.0` |
//! | +8             | 4    | `af` u32: 0 = tap/lock, 1 = unlock/continuous |
//!
//! `x` and `y` are normalized coordinates. `af == 1` is the phone's
//! "unlock / continuous AF" boolean; `af == 0` is tap-to-focus then lock.
//! Android treats a frame of total length 12 (payload 8, no `af` field) as
//! `af = 0`; a frame of total length 16 carries the optional dword. Partial
//! `af` fields (total lengths 13..=15) are rejected, as are other lengths.
//!
//! `0x19` (host -> phone and phone -> host telemetry): payload 8 bytes
//! (total 12): `{ u32 flags, f32 distance }`. Bit 0 of `flags` is the manual
//! flag. `distance` is normalized: `0.0` = closest, `1.0` = infinity; `-1.0`
//! or `flags & 1 == 0` means auto. Decoding rejects only non-finite distances
//! and preserves all extra flag bits.

use crate::{
    error::ProtoError,
    impl_frame_codec,
    util::{
        ensure_payload_within_limit,
        read_f32,
        read_u32,
    },
    MSG_FOCUS_DISTANCE,
    MSG_FOCUS_POINT,
};

/// Fixed payload length of a full `0x12` focus point (total frame 16 bytes).
pub const FOCUS_POINT_PAYLOAD_LEN: usize = 12;

/// Payload length of a short `0x12` focus point without the optional `af`
/// dword (total frame 12 bytes), which defaults to [`FocusAction::TapLock`].
pub const FOCUS_POINT_SHORT_PAYLOAD_LEN: usize = 8;

/// `0x12` `af` dword value 0: tap-to-focus and lock.
pub const FOCUS_AF_TAP_LOCK: u32 = 0;

/// `0x12` `af` dword value 1: unlock / continuous AF.
pub const FOCUS_AF_UNLOCK_CONTINUOUS: u32 = 1;

/// Fixed payload length of `0x19` (total frame 12 bytes).
pub const FOCUS_DISTANCE_PAYLOAD_LEN: usize = 8;

/// `0x19` flags bit 0: manual focus distance mode.
pub const FOCUS_DISTANCE_FLAG_MANUAL: u32 = 1;

/// `0x19` auto-focus distance sentinel (`-1.0`).
pub const FOCUS_DISTANCE_AUTO: f32 = -1.0;

/// Semantic action encoded in the `0x12` `af` dword.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FocusAction {
    /// `af = 0`: tap/short press — trigger AF at `(x, y)`, set AF mode AUTO,
    /// meter AF/AE around the point, then lock AE/AWB.
    TapLock,
    /// `af = 1`: long press / unlock — set AF mode `CONTINUOUS_VIDEO` and clear
    /// AE/AWB locks.
    UnlockContinuous,
}

impl FocusAction {
    /// Raw `af` dword (`0` or `1`).
    #[must_use]
    pub const fn to_raw(self) -> u32 {
        match self {
            Self::TapLock => FOCUS_AF_TAP_LOCK,
            Self::UnlockContinuous => FOCUS_AF_UNLOCK_CONTINUOUS,
        }
    }

    /// Parse the raw `af` dword; only `0` and `1` are valid.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            FOCUS_AF_TAP_LOCK => Some(Self::TapLock),
            FOCUS_AF_UNLOCK_CONTINUOUS => Some(Self::UnlockContinuous),
            _ => None,
        }
    }

    /// The phone's boolean interpretation `af == 1`: `true` means
    /// unlock/continuous AF, `false` means tap/lock.
    #[must_use]
    pub const fn autofocus_flag(self) -> bool {
        matches!(self, Self::UnlockContinuous)
    }
}

/// `0x12` focus point with normalized coordinates.
///
/// Both coordinates must be finite and within `0.0..=1.0` (inclusive); NaN,
/// infinities, negatives, and values above 1.0 are rejected by the
/// constructor, the decoder, and the encoder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusPoint {
    /// Normalized x coordinate (`0.0..=1.0`).
    pub x: f32,
    /// Normalized y coordinate (`0.0..=1.0`).
    pub y: f32,
    /// Tap/lock vs unlock/continuous AF.
    pub action: FocusAction,
}

impl FocusPoint {
    /// Construct and validate a focus point.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFocusPoint`] when `x` or `y` is NaN,
    /// infinite, or outside `0.0..=1.0`.
    pub fn new(x: f32, y: f32, action: FocusAction) -> Result<Self, ProtoError> {
        let point = Self { x, y, action };
        point.validate()?;
        Ok(point)
    }

    /// Validate both coordinates (finite and within `0.0..=1.0`).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFocusPoint`] with the raw bits of both
    /// coordinates when either is invalid.
    pub fn validate(&self) -> Result<(), ProtoError> {
        let x_ok = self.x.is_finite() && (0.0..=1.0).contains(&self.x);
        let y_ok = self.y.is_finite() && (0.0..=1.0).contains(&self.y);
        if x_ok && y_ok {
            Ok(())
        } else {
            Err(ProtoError::InvalidFocusPoint {
                x_bits: self.x.to_bits(),
                y_bits: self.y.to_bits(),
            })
        }
    }

    /// Encode the exact 12-byte payload (total frame 16 bytes).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFocusPoint`] when `x` or `y` is invalid
    /// (possible only when fields were mutated directly).
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        self.validate()?;
        let mut out = Vec::with_capacity(FOCUS_POINT_PAYLOAD_LEN);
        out.extend_from_slice(&self.x.to_bits().to_le_bytes());
        out.extend_from_slice(&self.y.to_bits().to_le_bytes());
        out.extend_from_slice(&self.action.to_raw().to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x12` payload.
    ///
    /// Accepted payload lengths: 8 bytes (total 12, optional `af` absent ->
    /// [`FocusAction::TapLock`]) and 12 bytes (total 16, full form). Total
    /// lengths 13..=15 (partial `af` dword) and all other lengths are rejected.
    ///
    /// # Errors
    ///
    /// - [`ProtoError::FrameTooLong`] for payloads above frame limits.
    /// - [`ProtoError::PayloadLength`] for any payload length other than 8 or
    ///   12 (reporting `expected: 12`).
    /// - [`ProtoError::InvalidFocusAction`] when `af` is not 0 or 1.
    /// - [`ProtoError::InvalidFocusPoint`] when `x` or `y` is non-finite or out
    ///   of `0.0..=1.0`.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        let (x, y, action) = match payload.len() {
            FOCUS_POINT_PAYLOAD_LEN => {
                let Some(x) = read_f32(payload, 0) else {
                    return Err(ProtoError::PayloadLength {
                        msg_type: MSG_FOCUS_POINT,
                        expected: FOCUS_POINT_PAYLOAD_LEN,
                        actual: payload.len(),
                    });
                };
                let Some(y) = read_f32(payload, 4) else {
                    return Err(ProtoError::PayloadLength {
                        msg_type: MSG_FOCUS_POINT,
                        expected: FOCUS_POINT_PAYLOAD_LEN,
                        actual: payload.len(),
                    });
                };
                let Some(raw_af) = read_u32(payload, 8) else {
                    return Err(ProtoError::PayloadLength {
                        msg_type: MSG_FOCUS_POINT,
                        expected: FOCUS_POINT_PAYLOAD_LEN,
                        actual: payload.len(),
                    });
                };
                let Some(action) = FocusAction::from_raw(raw_af) else {
                    return Err(ProtoError::InvalidFocusAction { af: raw_af });
                };
                (x, y, action)
            }
            FOCUS_POINT_SHORT_PAYLOAD_LEN => {
                let Some(x) = read_f32(payload, 0) else {
                    return Err(ProtoError::PayloadLength {
                        msg_type: MSG_FOCUS_POINT,
                        expected: FOCUS_POINT_PAYLOAD_LEN,
                        actual: payload.len(),
                    });
                };
                let Some(y) = read_f32(payload, 4) else {
                    return Err(ProtoError::PayloadLength {
                        msg_type: MSG_FOCUS_POINT,
                        expected: FOCUS_POINT_PAYLOAD_LEN,
                        actual: payload.len(),
                    });
                };
                (x, y, FocusAction::TapLock)
            }
            actual => {
                return Err(ProtoError::PayloadLength {
                    msg_type: MSG_FOCUS_POINT,
                    expected: FOCUS_POINT_PAYLOAD_LEN,
                    actual,
                });
            }
        };
        Self::new(x, y, action)
    }
}

impl_frame_codec!(FocusPoint, MSG_FOCUS_POINT);

/// `0x19` focus distance frame.
///
/// `flags` bit 0 indicates manual focus distance. Extra flag bits are preserved
/// verbatim. `distance` must be finite at the codec boundary; negative values
/// (canonically `-1.0`, [`FOCUS_DISTANCE_AUTO`]) are allowed and mean auto.
/// The phone forces distance `-1.0` whenever `flags & 1 == 0`. In manual mode
/// `0.0` is closest and `1.0` is infinity; range checking for manual mode is
/// provided by [`FocusDistance::manual`] / [`FocusDistance::manual_distance`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusDistance {
    /// Raw flags dword; bit 0 is [`FOCUS_DISTANCE_FLAG_MANUAL`].
    pub flags: u32,
    /// Normalized focus distance (`0.0` closest, `1.0` infinity, negative =
    /// auto); must be finite.
    pub distance: f32,
}

impl FocusDistance {
    /// Construct a focus distance, rejecting non-finite values while allowing
    /// negative auto sentinels and preserving every flag bit.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFocusDistance`] when `distance` is NaN or
    /// infinite.
    pub fn new(flags: u32, distance: f32) -> Result<Self, ProtoError> {
        if !distance.is_finite() {
            return Err(ProtoError::InvalidFocusDistance {
                distance_bits: distance.to_bits(),
            });
        }
        Ok(Self { flags, distance })
    }

    /// Auto-focus distance frame: `flags = 0`, `distance = -1.0`.
    #[must_use]
    pub const fn auto() -> Self {
        Self {
            flags: 0,
            distance: FOCUS_DISTANCE_AUTO,
        }
    }

    /// Manual focus distance frame with `flags = 1`; enforces the normalized
    /// manual range `0.0..=1.0` (`0.0` closest, `1.0` infinity).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFocusDistance`] when `distance` is not
    /// finite or is outside `0.0..=1.0`.
    pub fn manual(distance: f32) -> Result<Self, ProtoError> {
        if !(distance.is_finite() && (0.0..=1.0).contains(&distance)) {
            return Err(ProtoError::InvalidFocusDistance {
                distance_bits: distance.to_bits(),
            });
        }
        Ok(Self {
            flags: FOCUS_DISTANCE_FLAG_MANUAL,
            distance,
        })
    }

    /// Whether flags bit 0 (manual focus distance) is set.
    #[must_use]
    pub const fn is_manual(&self) -> bool {
        self.flags & FOCUS_DISTANCE_FLAG_MANUAL != 0
    }

    /// Validated manual distance: `Some(distance)` only when the manual bit is
    /// set and the distance lies in `0.0..=1.0`; otherwise `None`.
    #[must_use]
    pub fn manual_distance(&self) -> Option<f32> {
        if self.is_manual() && self.distance.is_finite() && (0.0..=1.0).contains(&self.distance) {
            Some(self.distance)
        } else {
            None
        }
    }

    /// Distance the phone effectively applies after its rule
    /// "if `(flags & 1) == 0`, force distance = -1.0".
    ///
    /// Non-finite values (reachable only by direct field mutation) also fall
    /// back to [`FOCUS_DISTANCE_AUTO`] as a safe normalization: NaN and
    /// `-inf` would also fail the phone's `distance >= 0` check, while
    /// `+inf` is treated as auto here instead of being forwarded.
    #[must_use]
    pub fn effective_phone_distance(&self) -> f32 {
        if self.is_manual() && self.distance.is_finite() {
            self.distance
        } else {
            FOCUS_DISTANCE_AUTO
        }
    }

    /// Validate that `distance` is finite.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFocusDistance`] when `distance` is NaN or
    /// infinite.
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.distance.is_finite() {
            Ok(())
        } else {
            Err(ProtoError::InvalidFocusDistance {
                distance_bits: self.distance.to_bits(),
            })
        }
    }

    /// Encode the exact 8-byte payload (`flags` u32 + `distance` f32).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::InvalidFocusDistance`] when `distance` is
    /// non-finite (possible only when fields were mutated directly).
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        self.validate()?;
        let mut out = Vec::with_capacity(FOCUS_DISTANCE_PAYLOAD_LEN);
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.distance.to_bits().to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x19` payload (exactly 8 bytes). Rejects only non-finite
    /// distances; negative values and extra flag bits are preserved.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 8 bytes,
    /// or [`ProtoError::InvalidFocusDistance`] for NaN/infinite distances.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() != FOCUS_DISTANCE_PAYLOAD_LEN {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FOCUS_DISTANCE,
                expected: FOCUS_DISTANCE_PAYLOAD_LEN,
                actual: payload.len(),
            });
        }
        let Some(flags) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FOCUS_DISTANCE,
                expected: FOCUS_DISTANCE_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(distance) = read_f32(payload, 4) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_FOCUS_DISTANCE,
                expected: FOCUS_DISTANCE_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Self::new(flags, distance)
    }
}

impl_frame_codec!(FocusDistance, MSG_FOCUS_DISTANCE);
