//! Additive local QR pairing protocol (`FR-005`).
//!
//! This is a separate, short-lived protocol between the desktop host and the
//! clean-room Android sender. It does **not** use the TCP 4699 framing and
//! does not add or change any session message type, so Android v2.9.7 and
//! existing desktop peers are unaffected.
//!
//! # QR payload
//!
//! ```text
//! paw-pair:1:<host-ipv4>:<port>:<32-hex-token>:<expires-unix-seconds>
//! ```
//!
//! The host listens on an ephemeral TCP port bound to the advertised IPv4
//! address. A fresh 128-bit random token is generated for every offer; the
//! offer expires and is invalidated after the first successful pairing.
//!
//! # Pairing request/reply (one connection, UTF-8 line protocol)
//!
//! ```text
//! phone -> host:  PAWPAIR/1 <32-hex-token>\n
//! host -> phone:  OK\n | ERR <code>\n
//! ```
//!
//! `ERR` codes are short ASCII identifiers such as `token`, `expired` and
//! `protocol`.

use core::{
    fmt,
    net::Ipv4Addr,
    str::FromStr,
};

/// Prefix of a version 1 pairing QR payload.
pub const PAIRING_QR_PREFIX: &str = "paw-pair:1:";
/// Length of a pairing token in bytes.
pub const PAIRING_TOKEN_LEN: usize = 16;
/// Prefix of a pairing request line (including the trailing space).
pub const PAIRING_REQUEST_PREFIX: &str = "PAWPAIR/1 ";
/// Successful pairing reply line.
pub const PAIRING_OK_REPLY: &str = "OK\n";
/// Prefix of an error pairing reply line.
pub const PAIRING_ERROR_REPLY_PREFIX: &str = "ERR ";
/// Maximum accepted QR payload length in bytes.
pub const PAIRING_MAX_QR_LEN: usize = 128;
/// Maximum accepted pairing request/reply line length (including newline).
pub const PAIRING_MAX_LINE_LEN: usize = 96;

/// Error returned when parsing a pairing payload, request or reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingError {
    /// The QR payload is malformed, unsupported or exceeds the size bound.
    InvalidQr,
    /// A pairing token is not exactly 32 ASCII hexadecimal characters.
    InvalidToken,
    /// A pairing request line is malformed or exceeds the size bound.
    InvalidRequest,
    /// A pairing reply line is malformed or exceeds the size bound.
    InvalidReply,
}

impl fmt::Display for PairingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidQr => f.write_str("invalid pairing QR payload"),
            Self::InvalidToken => f.write_str("invalid pairing token"),
            Self::InvalidRequest => f.write_str("invalid pairing request"),
            Self::InvalidReply => f.write_str("invalid pairing reply"),
        }
    }
}

impl std::error::Error for PairingError {}

/// Parsed QR pairing offer shown by the desktop host.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairingOffer {
    /// Desktop IPv4 address the phone should connect to.
    pub host: Ipv4Addr,
    /// Ephemeral TCP port of the host pairing listener.
    pub port: u16,
    /// One-time random token validating the pairing request.
    pub token: [u8; PAIRING_TOKEN_LEN],
    /// Unix timestamp (seconds) after which the host rejects the offer.
    pub expires_unix: u64,
}

impl fmt::Debug for PairingOffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The token is a short-lived secret: never expose it through Debug.
        f.debug_struct("PairingOffer")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .field("expires_unix", &self.expires_unix)
            .finish()
    }
}

impl PairingOffer {
    /// Creates a pairing offer from already validated fields.
    #[must_use]
    pub const fn new(
        host: Ipv4Addr,
        port: u16,
        token: [u8; PAIRING_TOKEN_LEN],
        expires_unix: u64,
    ) -> Self {
        Self {
            host,
            port,
            token,
            expires_unix,
        }
    }

    /// Encodes this offer as the compact version 1 QR payload.
    #[must_use]
    pub fn to_qr_string(&self) -> String {
        format!(
            "{PAIRING_QR_PREFIX}{}:{}:{}:{}",
            self.host,
            self.port,
            encode_token_hex(&self.token),
            self.expires_unix
        )
    }

    /// Parses and validates a version 1 QR payload.
    ///
    /// # Errors
    ///
    /// Returns [`PairingError::InvalidQr`] if the prefix, field count, IPv4
    /// address, port, token or expiry is invalid or the input is too long.
    pub fn from_qr_string(text: &str) -> Result<Self, PairingError> {
        if text.len() > PAIRING_MAX_QR_LEN || !text.is_ascii() {
            return Err(PairingError::InvalidQr);
        }
        if text
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        {
            return Err(PairingError::InvalidQr);
        }
        let Some(payload) = text.strip_prefix(PAIRING_QR_PREFIX) else {
            return Err(PairingError::InvalidQr);
        };
        let mut fields = payload.split(':');
        let (Some(host), Some(port), Some(token), Some(expires), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(PairingError::InvalidQr);
        };
        let host = Ipv4Addr::from_str(host).map_err(|_| PairingError::InvalidQr)?;
        if host.is_unspecified() || host.is_broadcast() || host.is_multicast() {
            return Err(PairingError::InvalidQr);
        }
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or(PairingError::InvalidQr)?;
        let token = decode_token_hex(token).map_err(|_| PairingError::InvalidQr)?;
        if expires.is_empty()
            || expires.len() > 20
            || !expires.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(PairingError::InvalidQr);
        }
        let expires_unix = expires
            .parse::<u64>()
            .ok()
            .filter(|expires| *expires != 0)
            .ok_or(PairingError::InvalidQr)?;
        Ok(Self {
            host,
            port,
            token,
            expires_unix,
        })
    }
}

/// Encodes a pairing token as 32 lowercase ASCII hex characters.
#[must_use]
pub fn encode_token_hex(token: &[u8; PAIRING_TOKEN_LEN]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(PAIRING_TOKEN_LEN * 2);
    for &byte in token {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

/// Decodes exactly 32 ASCII hex characters (case-insensitive) into a token.
///
/// # Errors
///
/// Returns [`PairingError::InvalidToken`] when the input is not exactly 32
/// hexadecimal characters.
pub fn decode_token_hex(text: &str) -> Result<[u8; PAIRING_TOKEN_LEN], PairingError> {
    let bytes = text.as_bytes();
    if bytes.len() != PAIRING_TOKEN_LEN * 2 {
        return Err(PairingError::InvalidToken);
    }
    let mut token = [0u8; PAIRING_TOKEN_LEN];
    for (index, chunk) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = hex_nibble(chunk[0]).ok_or(PairingError::InvalidToken)?;
        let lo = hex_nibble(chunk[1]).ok_or(PairingError::InvalidToken)?;
        if let Some(slot) = token.get_mut(index) {
            *slot = (hi << 4) | lo;
        }
    }
    Ok(token)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Encodes a pairing request line including its trailing `\n`.
#[must_use]
pub fn encode_pairing_request(token: &[u8; PAIRING_TOKEN_LEN]) -> String {
    format!("{PAIRING_REQUEST_PREFIX}{}\n", encode_token_hex(token))
}

/// Parses one pairing request line (`PAWPAIR/1 <token>\n`).
///
/// A single trailing `\n` or `\r\n` is accepted; any other whitespace,
/// trailing bytes or oversized input is rejected.
///
/// # Errors
///
/// Returns [`PairingError::InvalidRequest`] if the line is malformed or too
/// long, or [`PairingError::InvalidToken`] if the token hex is malformed.
pub fn parse_pairing_request(line: &str) -> Result<[u8; PAIRING_TOKEN_LEN], PairingError> {
    if line.len() > PAIRING_MAX_LINE_LEN || !line.is_ascii() {
        return Err(PairingError::InvalidRequest);
    }
    let body = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .ok_or(PairingError::InvalidRequest)?;
    let token = body
        .strip_prefix(PAIRING_REQUEST_PREFIX)
        .ok_or(PairingError::InvalidRequest)?;
    if token
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return Err(PairingError::InvalidRequest);
    }
    decode_token_hex(token)
}

/// Decoded pairing reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingReply {
    /// Host accepted the pairing offer.
    Ok,
    /// Host rejected the pairing request with a short error code.
    Rejected(String),
}

/// Encodes a rejection reply line (`ERR <code>\n`).
///
/// Characters other than ASCII alphanumeric/`_`/`-` are filtered out and the
/// code is capped at 24 chars so the reply stays within the line protocol
/// bounds; an empty result falls back to `error`.
#[must_use]
pub fn encode_pairing_error(code: &str) -> String {
    let safe: String = code
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .take(24)
        .collect();
    if safe.is_empty() {
        format!("{PAIRING_ERROR_REPLY_PREFIX}error\n")
    } else {
        format!("{PAIRING_ERROR_REPLY_PREFIX}{safe}\n")
    }
}

/// Parses one pairing reply line (`OK\n` or `ERR <code>\n`).
///
/// # Errors
///
/// Returns [`PairingError::InvalidReply`] if the line is malformed or too long.
pub fn parse_pairing_reply(line: &str) -> Result<PairingReply, PairingError> {
    if line.len() > PAIRING_MAX_LINE_LEN || !line.is_ascii() {
        return Err(PairingError::InvalidReply);
    }
    let body = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .ok_or(PairingError::InvalidReply)?;
    if body == "OK" {
        return Ok(PairingReply::Ok);
    }
    let code = body
        .strip_prefix(PAIRING_ERROR_REPLY_PREFIX)
        .ok_or(PairingError::InvalidReply)?;
    if code.is_empty()
        || code.len() > 24
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err(PairingError::InvalidReply);
    }
    Ok(PairingReply::Rejected(code.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: [u8; 16] = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ];

    #[test]
    fn qr_offer_round_trips_and_rejects_malformed_input() {
        let offer = PairingOffer::new(Ipv4Addr::new(192, 168, 1, 25), 51234, TOKEN, 1_800_000_000);
        let text = offer.to_qr_string();
        assert_eq!(
            text,
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000"
        );
        assert_eq!(PairingOffer::from_qr_string(&text), Ok(offer));
        // Tokens are case-insensitive in QR input.
        let upper = text.replace(
            "00112233445566778899aabbccddeeff",
            "00112233445566778899AABBCCDDEEFF",
        );
        assert_eq!(PairingOffer::from_qr_string(&upper), Ok(offer));

        for bad in [
            "",
            "paw-pair:2:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:192.168.1.25:0:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:0",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000:extra",
            "paw-pair:1:0.0.0.0:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:255.255.255.255:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:224.0.0.1:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:not-an-ip:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:192.168.1.25:51234:001122:1800000000",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeZZ:1800000000",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000 ",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000\n",
            "paw-pair:1:::",
        ] {
            assert!(
                PairingOffer::from_qr_string(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
        assert!(PairingOffer::from_qr_string(&"x".repeat(PAIRING_MAX_QR_LEN + 1)).is_err());
    }

    #[test]
    fn token_hex_round_trips_and_validates() {
        assert_eq!(encode_token_hex(&TOKEN), "00112233445566778899aabbccddeeff");
        assert_eq!(decode_token_hex(&encode_token_hex(&TOKEN)), Ok(TOKEN));
        assert_eq!(
            decode_token_hex("00112233445566778899AABBCCDDEEFF"),
            Ok(TOKEN)
        );
        assert!(decode_token_hex("").is_err());
        assert!(decode_token_hex("00112233445566778899aabbccddee").is_err());
        assert!(decode_token_hex("00112233445566778899aabbccddeeff00").is_err());
        assert!(decode_token_hex("zz112233445566778899aabbccddeeff").is_err());
    }

    #[test]
    fn request_line_round_trips_and_rejects_malformed() {
        let line = encode_pairing_request(&TOKEN);
        assert_eq!(line, "PAWPAIR/1 00112233445566778899aabbccddeeff\n");
        assert_eq!(parse_pairing_request(&line), Ok(TOKEN));
        assert_eq!(
            parse_pairing_request(&line.replace('\n', "\r\n")),
            Ok(TOKEN)
        );
        for bad in [
            "",
            "PAWPAIR/1 00112233445566778899aabbccddeeff",
            "PAWPAIR/2 00112233445566778899aabbccddeeff\n",
            "PAWPAIR/1  00112233445566778899aabbccddeeff\n",
            "PAWPAIR/1 00112233445566778899aabbccddeeff \n",
            "PAWPAIR/1 00112233445566778899aabbccddeeff\n\n",
            "PAWPAIR/1 001122\n",
            "PAWPAIR/1 00112233445566778899aabbccddeeff\r",
            "prefix\n",
        ] {
            assert!(
                parse_pairing_request(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
        assert!(parse_pairing_request(&format!(
            "PAWPAIR/1 {}\n",
            "a".repeat(PAIRING_MAX_LINE_LEN)
        ))
        .is_err());
    }

    #[test]
    fn reply_lines_round_trip_and_reject_malformed() {
        assert_eq!(parse_pairing_reply(PAIRING_OK_REPLY), Ok(PairingReply::Ok));
        assert_eq!(parse_pairing_reply("OK\r\n"), Ok(PairingReply::Ok));
        assert_eq!(
            parse_pairing_reply(&encode_pairing_error("expired")),
            Ok(PairingReply::Rejected("expired".to_owned()))
        );
        assert_eq!(
            parse_pairing_reply(&encode_pairing_error("bad code!")),
            Ok(PairingReply::Rejected("badcode".to_owned()))
        );
        assert_eq!(encode_pairing_error(""), "ERR error\n");
        for bad in ["", "OK", "ERR \n", "ERR bad code\n", "WAT\n", "ERR a/b\n"] {
            assert!(
                parse_pairing_reply(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }
}
