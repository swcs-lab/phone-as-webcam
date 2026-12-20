//! `0x17` passcode challenge, FNV-1a 64-bit passcode hashing, and XOR replies.
//!
//! Wire payload (exactly 12 bytes, total frame 16):
//!
//! | Payload offset | Size | Field |
//! |----------------|------|-------|
//! | +0             | 4    | `reserved` u32 (0) |
//! | +4             | 8    | `challenge` u64 (little-endian) |
//!
//! The host reply uses the same frame layout with `challenge` replaced by
//! `challenge ^ passcode_hash`. There is **no RNG in this crate**: the phone
//! must generate a random `u64` challenge externally (e.g. from the OS CSPRNG).
//!
//! Passcode hashing:
//!
//! - [`fnv1a64`] is pure FNV-1a 64-bit over arbitrary bytes (offset basis
//!   `0xcbf29ce484222325`, prime `0x100000001b3`, `wrapping_mul`). In
//!   particular `fnv1a64(b"") == 0xcbf29ce484222325`.
//! - [`passcode_hash`] applies the phone's special case: the empty passcode
//!   hashes to `0` (meaning "no passcode"), while non-empty passcodes hash
//!   with [`fnv1a64`] over their UTF-8 bytes.

use crate::{
    error::ProtoError,
    impl_frame_codec,
    util::{
        ensure_payload_within_limit,
        read_u32,
        read_u64,
    },
    MSG_CHALLENGE,
};

/// FNV-1a 64-bit offset basis.
pub const FNV1A64_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a 64-bit prime.
pub const FNV1A64_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Fixed payload length of `0x17` (total frame 16 bytes).
pub const CHALLENGE_PAYLOAD_LEN: usize = 12;

/// Pure FNV-1a 64-bit hash over `bytes`.
///
/// Test vectors: `b""` -> `0xcbf29ce484222325`, `b"a"` ->
/// `0xaf63dc4c8601ec8c`, `b"foobar"` -> `0x85944171f73967e8`.
#[must_use]
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = FNV1A64_OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV1A64_PRIME);
    }
    hash
}

/// Passcode hash: FNV-1a 64-bit over the UTF-8 bytes of `passcode`,
/// with the empty string special-cased to `0` ("no passcode").
#[must_use]
pub fn passcode_hash(passcode: &str) -> u64 {
    if passcode.is_empty() {
        0
    } else {
        fnv1a64(passcode.as_bytes())
    }
}

/// `0x17` challenge frame (also used for the host's XOR reply).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Challenge {
    /// Reserved dword at payload `+0`; sent as 0, preserved verbatim on decode.
    pub reserved: u32,
    /// 64-bit challenge (or, in a reply, `challenge ^ passcode_hash`).
    pub challenge: u64,
}

impl Challenge {
    /// Create a phone challenge with `reserved = 0` from an externally
    /// generated random `u64`.
    #[must_use]
    pub const fn new(challenge: u64) -> Self {
        Self {
            reserved: 0,
            challenge,
        }
    }

    /// Create a challenge/reply preserving an explicit reserved dword.
    #[must_use]
    pub const fn with_reserved(reserved: u32, challenge: u64) -> Self {
        Self {
            reserved,
            challenge,
        }
    }

    /// Build the host reply for a stored passcode hash.
    ///
    /// Returns `None` when `passcode_hash == 0` (no passcode configured): the
    /// reference host sends no reply at all in that case. Otherwise returns
    /// `Some(Challenge { reserved: 0, challenge: self.challenge ^ passcode_hash })`.
    #[must_use]
    pub const fn reply_for_hash(&self, passcode_hash: u64) -> Option<Self> {
        if passcode_hash == 0 {
            None
        } else {
            Some(Self {
                reserved: 0,
                challenge: self.challenge ^ passcode_hash,
            })
        }
    }

    /// Build the host reply directly from a passcode string. Returns `None` for
    /// an empty passcode because [`passcode_hash("")`](passcode_hash) is 0.
    #[must_use]
    pub fn reply(&self, passcode: &str) -> Option<Self> {
        self.reply_for_hash(passcode_hash(passcode))
    }

    /// Phone-side verification against a stored passcode hash.
    ///
    /// Matches the phone's check `reply_u64 == challenge ^ passcode_hash`
    /// exactly (the phone sets `auth_pending = (challenge ^ hash) != reply`).
    /// With `passcode_hash == 0` (no passcode) this reduces to
    /// `reply.challenge == self.challenge`; a phone without a passcode never
    /// sends a challenge in the first place.
    #[must_use]
    pub const fn verify_hash(&self, reply: &Self, passcode_hash: u64) -> bool {
        reply.challenge == (self.challenge ^ passcode_hash)
    }

    /// Phone-side verification against a passcode string.
    #[must_use]
    pub fn verify(&self, reply: &Self, passcode: &str) -> bool {
        self.verify_hash(reply, passcode_hash(passcode))
    }

    /// Encode the exact 12-byte payload: reserved dword + little-endian u64.
    ///
    /// # Errors
    ///
    /// Never fails for a valid [`Challenge`]; the `Result` matches the common
    /// message codec surface.
    pub fn to_payload(&self) -> Result<Vec<u8>, ProtoError> {
        let mut out = Vec::with_capacity(CHALLENGE_PAYLOAD_LEN);
        out.extend_from_slice(&self.reserved.to_le_bytes());
        out.extend_from_slice(&self.challenge.to_le_bytes());
        Ok(out)
    }

    /// Decode a `0x17` payload (exactly 12 bytes).
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::PayloadLength`] when the payload is not 12 bytes.
    pub fn from_payload(payload: &[u8]) -> Result<Self, ProtoError> {
        ensure_payload_within_limit(payload.len())?;
        if payload.len() != CHALLENGE_PAYLOAD_LEN {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_CHALLENGE,
                expected: CHALLENGE_PAYLOAD_LEN,
                actual: payload.len(),
            });
        }
        let Some(reserved) = read_u32(payload, 0) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_CHALLENGE,
                expected: CHALLENGE_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        let Some(challenge) = read_u64(payload, 4) else {
            return Err(ProtoError::PayloadLength {
                msg_type: MSG_CHALLENGE,
                expected: CHALLENGE_PAYLOAD_LEN,
                actual: payload.len(),
            });
        };
        Ok(Self {
            reserved,
            challenge,
        })
    }
}

impl_frame_codec!(Challenge, MSG_CHALLENGE);
