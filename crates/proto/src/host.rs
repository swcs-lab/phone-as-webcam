//! Host-originated control frames: `0x0c` diagnostic, `0x11` host constants,
//! and `0x1a` status indicator.
//!
//! - `0x11` host constants (payload exactly 8, total 12): `{ u32 12, u32 17 }`.
//! - `0x0c` diagnostic (payload exactly 0x108, total exactly 0x10c):
//!   `{ u32 a = 12, u32 b = 17, char text[0x100] }`. Android logs
//!   `"perr-<a>@<b>:<text>"` only when the total length is exactly 0x10c and
//!   `b >= 15`.
//! - `0x1a` status indicator (payload exactly 12, total 16):
//!   `{ u32 total_cameras, u32 instance_idx, u32 status_val }`. The phone
//!   ignores frames with `total_cameras < 2`.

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
        write_string_slot,
        STRING_SLOT_LEN,
    },
    MSG_DIAGNOSTIC,
    MSG_HOST_CONSTANTS,
    MSG_STATUS_INDICATOR,
};

/// First host constant advertised in `0x11` and `0x0c` (`type` = 12).
pub const HOST_CONSTANT_A: u32 = 12;

/// Second host constant advertised in `0x11` and `0x0c` (`version` = 17).
pub const HOST_CONSTANT_B: u32 = 17;

/// Fixed payload length of `0x11` (total frame 12 bytes).
pub const HOST_CONSTANTS_PAYLOAD_LEN: usize = 8;

/// Fixed payload length of a `0x0c` diagnostic (total frame 0x10c bytes).
pub const DIAGNOSTIC_PAYLOAD_LEN: usize = 0x108;

/// Size of the diagnostic text slot in bytes (`0x100`).
pub const DIAGNOSTIC_TEXT_LEN: usize = STRING_SLOT_LEN;

/// Total encoded length of a `0x0c` frame including the 4-byte header (`0x10c`).
pub const DIAGNOSTIC_FRAME_LEN: usize = HEADER_LEN + DIAGNOSTIC_PAYLOAD_LEN;

/// Minimum `b` value the phone accepts for logging a `0x0c` diagnostic (15).
pub const DIAGNOSTIC_MIN_B: u32 = 15;

/// Fixed payload length of `0x1a` (total frame 16 bytes).
pub const STATUS_INDICATOR_PAYLOAD_LEN: usize = 12;

/// `status_val` 0: hide the selected status icon.
pub const STATUS_HIDE: u32 = 0;

/// `status_val` 1: show the selected status icon in gray.
pub const STATUS_GRAY: u32 = 1;

/// `status_val` 2: show the selected status icon in red.
pub const STATUS_RED: u32 = 2;

/// `0x11` host constants sent immediately after an incoming `0x0a` and before
/// `0x0c`/`0x0b`.
///
/// Android stores both dwords and passes them to its encoder-start callback as
/// `(type, version)`; the canonical values are [`HOST_CONSTANT_A`] (12) and
/// [`HOST_CONSTANT_B`] (17).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HostConstants {
    /// First constant (`type`, canonically 12).
    pub first: u32,
    /// Second constant (`version`, canonically 17).
    pub second: u32,
}

impl HostConstants {
    /// Canonical host constants `{ first: 12, second: 17 }`.
    pub const DEFAULT: Self = Self {
        first: HOST_CONSTANT_A,
        second: HOST_CONSTANT_B,
    };

    /// macOS reference host constants `{ first: 15, second: 15 }`. Android
    /// treats these as informational/analytics values and accepts both this
    /// and [`Self::DEFAULT`].
    pub const MACOS: Self = Self::new(15, 15);

    /// Construct arbitrary host constants.
    #[must_use]
    pub const fn new(first: u32, second: u32) -> Self {
        Self { first, second }
    }

    /// Encode the exact 8-byte payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`HostConstants`]; the `Result` matches the
    /// common message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(HOST_CONSTANTS_PAYLOAD_LEN);
        out.extend_from_slice(&self.first.to_le_bytes());
        out.extend_from_slice(&self.second.to_le_bytes());
        Ok(out)
    }

    /// Decode an `0x11` payload (exactly 8 bytes).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 8 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() != HOST_CONSTANTS_PAYLOAD_LEN {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_HOST_CONSTANTS,
                expected: HOST_CONSTANTS_PAYLOAD_LEN,
                actual: payload.len(),
            });
        }
        let Some(first) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_HOST_CONSTANTS,
                expected: HOST_CONSTANTS_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(second) = read_u32(payload, 4) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_HOST_CONSTANTS,
                expected: HOST_CONSTANTS_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self { first, second })
    }
}

impl_frame_codec!(HostConstants, MSG_HOST_CONSTANTS);

/// `0x0c` host diagnostic frame.
///
/// Android's receiver requires total length **exactly** `0x10c` (payload
/// `0x108`) and `b >= 15`; it logs `"perr-<a>@<b>:<text>"` with no protocol
/// or state effect. This codec enforces both rules on decode and encode. The
/// 0x100-byte text slot is encoded NUL-terminated (at most 255 bytes on a
/// UTF-8 character boundary, zero-padded); decode reads up to the first NUL or
/// the end of the slot, lossily.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// First dword at payload `+0` (absolute `+0x04`); canonically 12.
    pub a: u32,
    /// Second dword at payload `+4` (absolute `+0x08`); canonically 17 and
    /// required to be at least [`DIAGNOSTIC_MIN_B`] (15).
    pub b: u32,
    /// Diagnostic text slot at payload `+8` (absolute `+0x0c`).
    pub text: String,
}

impl Diagnostic {
    /// Construct and validate a diagnostic payload.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::DiagnosticVersionTooLow`] when `b < 15`.
    pub fn new(a: u32, b: u32, text: impl Into<String>) -> Result<Self, ProtoError> {
        let diagnostic = Self {
            a,
            b,
            text: text.into(),
        };
        diagnostic.validate()?;
        Ok(diagnostic)
    }

    /// Canonical host diagnostic `{ a: 12, b: 17, text: "" }`, which the
    /// Android phone logs as `"perr-12@17:"`.
    #[must_use]
    pub fn host_default() -> Self {
        Self {
            a: HOST_CONSTANT_A,
            b: HOST_CONSTANT_B,
            text: String::new(),
        }
    }

    /// Validate the `b >= 15` requirement.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::DiagnosticVersionTooLow`] when `b < 15`.
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.b < DIAGNOSTIC_MIN_B {
            return Err(ProtoError::DiagnosticVersionTooLow { b: self.b });
        }
        Ok(())
    }

    /// Format the string Android logs for this diagnostic:
    /// `"perr-<a>@<b>:<text>"`.
    ///
    /// This uses the full in-memory `self.text` verbatim (including any bytes
    /// after an embedded NUL and text longer than 255 bytes). On the wire,
    /// [`Diagnostic::to_payload`] truncates the text slot to at most 255 bytes
    /// on a UTF-8 character boundary and NUL-pads it, and Android stops at the
    /// first NUL, so the logged string for a transmitted frame is the prefix
    /// up to the first NUL or the UTF-8 character-boundary truncation limit
    /// (<= 255 bytes), whichever comes first.
    #[must_use]
    pub fn log_line(&self) -> String {
        format!("perr-{}@{}:{}", self.a, self.b, self.text)
    }

    /// Encode the exact 0x108-byte payload (total frame 0x10c).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::DiagnosticVersionTooLow`] when `b < 15`.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        self.validate()?;
        let mut out = vec![0u8; DIAGNOSTIC_PAYLOAD_LEN];
        out[0..4].copy_from_slice(&self.a.to_le_bytes());
        out[4..8].copy_from_slice(&self.b.to_le_bytes());
        write_string_slot(&mut out[8..8 + DIAGNOSTIC_TEXT_LEN], &self.text);
        Ok(out)
    }

    /// Decode an `0x0c` payload (must be exactly 0x108 bytes, total 0x10c).
    ///
    /// # Errors
    ///
    /// - [`ProtoError::PayloadLength`] when the payload is not exactly 0x108
    ///   bytes (including short and over-long frames).
    /// - [`ProtoError::DiagnosticVersionTooLow`] when `b < 15`.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() != DIAGNOSTIC_PAYLOAD_LEN {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_DIAGNOSTIC,
                expected: DIAGNOSTIC_PAYLOAD_LEN,
                actual: payload.len(),
            });
        }
        let Some(a) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_DIAGNOSTIC,
                expected: DIAGNOSTIC_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(b) = read_u32(payload, 4) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_DIAGNOSTIC,
                expected: DIAGNOSTIC_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        if b < DIAGNOSTIC_MIN_B {
            return Err(ProtoError::DiagnosticVersionTooLow { b });
        }
        let Some(text_bytes) = payload.get(8..8 + DIAGNOSTIC_TEXT_LEN) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_DIAGNOSTIC,
                expected: DIAGNOSTIC_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self {
            a,
            b,
            text: read_string_slot(text_bytes),
        })
    }
}

impl_frame_codec!(Diagnostic, MSG_DIAGNOSTIC);

/// Effect of a `0x1a` status indicator on the phone's UI, when the frame is
/// applicable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusColor {
    /// `status_val = 0`: hide the selected status icon.
    Hide,
    /// `status_val = 1`: show the selected status icon in gray.
    Gray,
    /// `status_val = 2`: show the selected status icon in red.
    Red,
}

/// `0x1a` multi-instance status indicator sent by the host.
///
/// The phone ignores the frame when `total_cameras < 2`. Otherwise
/// `instance_idx` selects icon slot 0..3 (values `>= 3` map to the fourth icon)
/// and `status_val` selects the effect: 0 hide, 1 gray, 2 red; any other
/// value is a no-op. It is not a camera selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StatusIndicator {
    /// Total host camera/instance count (`engine+0xb440`); phone requires >= 2.
    pub total_cameras: u32,
    /// Host instance index 0..3 (selects status icon 1..4).
    pub instance_idx: u32,
    /// Status/color value: 0 hide, 1 gray, 2 red, other no-op.
    pub status_val: u32,
}

impl StatusIndicator {
    /// Construct a status indicator.
    #[must_use]
    pub const fn new(total_cameras: u32, instance_idx: u32, status_val: u32) -> Self {
        Self {
            total_cameras,
            instance_idx,
            status_val,
        }
    }

    /// Whether the phone ignores this frame because `total_cameras < 2`.
    #[must_use]
    pub const fn is_ignored_by_phone(&self) -> bool {
        self.total_cameras < 2
    }

    /// Icon slot selected on the phone, clamped to `0..=3` (values `>= 3` all
    /// select the fourth icon).
    #[must_use]
    pub const fn icon_slot(&self) -> u32 {
        if self.instance_idx >= 3 {
            3
        } else {
            self.instance_idx
        }
    }

    /// Effect applied by the phone, or `None` when the frame is ignored
    /// (`total_cameras < 2`) or `status_val` is not 0, 1, or 2 (no-op).
    #[must_use]
    pub const fn phone_effect(&self) -> Option<StatusColor> {
        if self.total_cameras < 2 {
            return None;
        }
        match self.status_val {
            STATUS_HIDE => Some(StatusColor::Hide),
            STATUS_GRAY => Some(StatusColor::Gray),
            STATUS_RED => Some(StatusColor::Red),
            _ => None,
        }
    }

    /// Encode the exact 12-byte payload.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`StatusIndicator`]; the `Result` matches the
    /// common message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(STATUS_INDICATOR_PAYLOAD_LEN);
        out.extend_from_slice(&self.total_cameras.to_le_bytes());
        out.extend_from_slice(&self.instance_idx.to_le_bytes());
        out.extend_from_slice(&self.status_val.to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x1a` payload (exactly 12 bytes).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 12 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() != STATUS_INDICATOR_PAYLOAD_LEN {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_STATUS_INDICATOR,
                expected: STATUS_INDICATOR_PAYLOAD_LEN,
                actual: payload.len(),
            });
        }
        let Some(total_cameras) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_STATUS_INDICATOR,
                expected: STATUS_INDICATOR_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(instance_idx) = read_u32(payload, 4) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_STATUS_INDICATOR,
                expected: STATUS_INDICATOR_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(status_val) = read_u32(payload, 8) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_STATUS_INDICATOR,
                expected: STATUS_INDICATOR_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self {
            total_cameras,
            instance_idx,
            status_val,
        })
    }
}

impl_frame_codec!(StatusIndicator, MSG_STATUS_INDICATOR);

// Keep the unused constant check local: MAX_FRAME_PAYLOAD_LEN is referenced by
// the helper bound and documents why 0x10c fits comfortably inside a frame.
const _: () = assert!(DIAGNOSTIC_PAYLOAD_LEN <= MAX_FRAME_PAYLOAD_LEN);
