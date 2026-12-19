//! Session lifecycle state machine.
//!
//! States follow the host's connection stages while keeping format negotiation
//! explicit:
//!
//! | State | Numeric stage | Meaning |
//! |-------|---------------|---------|
//! | [`SessionState::Disconnected`] | 0 | No session; initial state and state after `0x02` reset or disconnect |
//! | [`SessionState::TcpConnected`] | 2 | TCP established, awaiting challenge/format list |
//! | [`SessionState::PasscodeRequired`] | 4 | `0x17` challenge received; stores the challenge `u64` |
//! | [`SessionState::Negotiating`] | 2 | `0x0a` format list received, host negotiates and sends `0x0b` |
//! | [`SessionState::Streaming`] | 3 | First `0x08` video frame (or legacy `0x05`) received |
//!
//! # Transition table
//!
//! | Current state | Event | Next state |
//! |---------------|-------|------------|
//! | any | [`SessionEvent::TcpConnected`] | `TcpConnected` |
//! | any | [`SessionEvent::Disconnected`] (EOF/reset/timeout) | `Disconnected` |
//! | any | [`SessionEvent::Reset`] (incoming `0x02`) | `Disconnected` |
//! | `Disconnected` | any incoming frame event | `Disconnected` (ignored; no session) |
//! | `TcpConnected` | [`SessionEvent::Challenge`] (`0x17`) | `PasscodeRequired { challenge }` |
//! | `TcpConnected` | [`SessionEvent::FormatList`] (`0x0a`) | `Negotiating` |
//! | `TcpConnected` | [`SessionEvent::Video`] (`0x08`) or [`SessionEvent::Authorized`] (`0x05`) | `Streaming` |
//! | `TcpConnected` | other frames (`0x01`, `0x18`, `0x03`, ...) | `TcpConnected` |
//! | `Negotiating` | [`SessionEvent::Challenge`] (`0x17`) | `PasscodeRequired { challenge }` |
//! | `Negotiating` | [`SessionEvent::FormatList`] | `Negotiating` |
//! | `Negotiating` | [`SessionEvent::Video`] or [`SessionEvent::Authorized`] | `Streaming` |
//! | `Negotiating` | other frames | `Negotiating` |
//! | `PasscodeRequired` | [`SessionEvent::Challenge`] (`0x17` again) | `PasscodeRequired { new challenge }` |
//! | `PasscodeRequired` | [`SessionEvent::FormatList`] (`0x0a`) | `PasscodeRequired` (unchanged, challenge preserved) |
//! | `PasscodeRequired` | `0x01`, `0x18`, `0x10`, `0x03`, ... | `PasscodeRequired` (unchanged) |
//! | `PasscodeRequired` | [`SessionEvent::Video`] (`0x08`) or [`SessionEvent::Authorized`] (`0x05`) | `Streaming` |
//! | `Streaming` | [`SessionEvent::Challenge`] (`0x17`) | `PasscodeRequired { challenge }` |
//! | `Streaming` | [`SessionEvent::FormatList`] (`0x0a`, e.g. mid-stream size update) | `Streaming` |
//! | `Streaming` | any other frame | `Streaming` |
//!
//! Android v2.9.7 sends `0x17` (optional), then `0x01`, `0x0a`, and `0x18`
//! immediately on accept, even while a passcode challenge is pending; the
//! caller should keep parsing and caching those frames while the state remains
//! `PasscodeRequired`. Android never sends `0x02`, `0x03`, `0x05`, or `0x09`:
//! `0x02`/`0x03`/`0x05` exist for legacy peers (host replies `0x04` to `0x03`
//! without changing state, and a synchronous socket close/error/timeout is
//! delivered as [`SessionEvent::Disconnected`]).
//!
//! The host does not send `0x17` until a challenge arrives, and sending the
//! reply does not change the state: the state remains `PasscodeRequired` until
//! the first video frame (or legacy `0x05`) marks `Streaming`, matching the
//! reference host, which stays at stage 4 until `0x08`/`0x05` sets stage 3.

use crate::error::ProtoError;
use crate::frame::Frame;
use crate::message::Message;

/// High-level session state for one host connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SessionState {
    /// No active session (stage 0). Initial state; also entered on disconnect
    /// or an incoming `0x02` reset.
    #[default]
    Disconnected,
    /// TCP connected, awaiting passcode challenge, format list, or video
    /// (stage 2).
    TcpConnected,
    /// A `0x17` challenge was received and must be answered (stage 4). The
    /// 64-bit challenge is retained here so the caller can build the XOR reply.
    PasscodeRequired {
        /// The 64-bit challenge from the `0x17` frame.
        challenge: u64,
    },
    /// A `0x0a` format list was received and the host is selecting a format and
    /// sending `0x0b` (stage 2 until the first video frame arrives).
    Negotiating,
    /// First `0x08` video frame (or legacy `0x05`) received (stage 3).
    Streaming,
}

impl SessionState {
    /// Numeric host status/stage code for this state:
    /// `Disconnected` -> 0, `TcpConnected`/`Negotiating` -> 2,
    /// `Streaming` -> 3, `PasscodeRequired` -> 4.
    #[must_use]
    pub const fn stage(self) -> u8 {
        match self {
            Self::Disconnected => 0,
            Self::TcpConnected | Self::Negotiating => 2,
            Self::Streaming => 3,
            Self::PasscodeRequired { .. } => 4,
        }
    }

    /// Whether a TCP session is active (any state other than `Disconnected`).
    #[must_use]
    pub const fn is_connected(self) -> bool {
        !matches!(self, Self::Disconnected)
    }

    /// Whether the session is in [`SessionState::Streaming`].
    #[must_use]
    pub const fn is_streaming(self) -> bool {
        matches!(self, Self::Streaming)
    }

    /// Whether a passcode challenge is outstanding.
    #[must_use]
    pub const fn is_passcode_required(self) -> bool {
        matches!(self, Self::PasscodeRequired { .. })
    }

    /// The stored challenge when in [`SessionState::PasscodeRequired`].
    #[must_use]
    pub const fn challenge(self) -> Option<u64> {
        match self {
            Self::PasscodeRequired { challenge } => Some(challenge),
            _ => None,
        }
    }

    /// Pure transition function: compute the next state for `event`.
    ///
    /// See the [module-level transition table](self) for every case.
    #[must_use]
    pub const fn next(self, event: SessionEvent) -> Self {
        match event {
            SessionEvent::TcpConnected => Self::TcpConnected,
            SessionEvent::Disconnected | SessionEvent::Reset => Self::Disconnected,
            SessionEvent::Challenge { challenge } => match self {
                Self::Disconnected => Self::Disconnected,
                Self::TcpConnected
                | Self::PasscodeRequired { .. }
                | Self::Negotiating
                | Self::Streaming => Self::PasscodeRequired { challenge },
            },
            SessionEvent::FormatList => match self {
                Self::Disconnected => Self::Disconnected,
                Self::TcpConnected | Self::Negotiating => Self::Negotiating,
                Self::PasscodeRequired { challenge } => Self::PasscodeRequired { challenge },
                Self::Streaming => Self::Streaming,
            },
            SessionEvent::Video | SessionEvent::Authorized => match self {
                Self::Disconnected => Self::Disconnected,
                _ => Self::Streaming,
            },
            SessionEvent::HandshakeRequest | SessionEvent::Other(_) => self,
        }
    }
}

/// Inputs that drive [`SessionState`] transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionEvent {
    /// The TCP connection to the phone was established.
    TcpConnected,
    /// The TCP connection closed, reset, errored, or hit the inactivity timeout.
    Disconnected,
    /// Incoming `0x17` carrying the phone's challenge.
    Challenge {
        /// 64-bit challenge from the `0x17` frame.
        challenge: u64,
    },
    /// Incoming `0x0a` format list.
    FormatList,
    /// Incoming `0x08` video frame (first one marks streaming).
    Video,
    /// Incoming legacy `0x05` "authorized/ready" frame (marks streaming).
    Authorized,
    /// Incoming legacy `0x03` handshake request (host replies `0x04`; state
    /// unchanged).
    HandshakeRequest,
    /// Incoming `0x02` reset / stream stop.
    Reset,
    /// Any other frame type; carries the message type byte for diagnostics and
    /// leaves the state unchanged.
    Other(u8),
}

impl SessionEvent {
    /// Map a decoded [`Message`] to the corresponding state-machine event.
    #[must_use]
    pub fn from_message(message: &Message) -> Self {
        match message {
            Message::Challenge(challenge) => Self::Challenge {
                challenge: challenge.challenge,
            },
            Message::FormatList(_) => Self::FormatList,
            Message::Video(_) => Self::Video,
            Message::Authorized => Self::Authorized,
            Message::HandshakeRequest => Self::HandshakeRequest,
            Message::Reset => Self::Reset,
            _ => Self::Other(message.msg_type()),
        }
    }

    /// Decode a complete frame into a [`Message`] and map it to an event.
    ///
    /// Every known message type is validated regardless of direction, so a
    /// malformed outbound-only type (for example a truncated `0x0b` or a bad
    /// `0x0c`) returns an error; a *valid* outbound-only frame maps to
    /// [`SessionEvent::Other`] and leaves the state unchanged. Unknown types
    /// map to [`SessionEvent::Other`].
    ///
    /// # Errors
    ///
    /// Returns the codec error when a known message type has a malformed
    /// payload; unknown types map to [`SessionEvent::Other`].
    pub fn from_frame(frame: &Frame) -> Result<Self, ProtoError> {
        let message = Message::from_frame(frame)?;
        Ok(Self::from_message(&message))
    }
}

/// Result of feeding one event to a [`Session`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Transition {
    /// State before the event.
    pub from: SessionState,
    /// State after the event.
    pub to: SessionState,
}

impl Transition {
    /// Whether the event changed the state.
    ///
    /// A repeated `0x17` with a different challenge while already in
    /// `PasscodeRequired` counts as a change because the stored challenge is
    /// updated.
    #[must_use]
    pub fn changed(self) -> bool {
        self.from != self.to
    }
}

/// Stateful wrapper around [`SessionState::next`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Session {
    state: SessionState,
}

impl Session {
    /// Create a new session in [`SessionState::Disconnected`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: SessionState::Disconnected,
        }
    }

    /// Current state.
    #[must_use]
    pub const fn state(&self) -> SessionState {
        self.state
    }

    /// Feed one event and return the before/after transition.
    pub fn handle(&mut self, event: SessionEvent) -> Transition {
        let from = self.state;
        let to = from.next(event);
        self.state = to;
        Transition { from, to }
    }

    /// Map a decoded message to an event and feed it.
    pub fn handle_message(&mut self, message: &Message) -> Transition {
        self.handle(SessionEvent::from_message(message))
    }

    /// Decode a frame and feed the resulting event.
    ///
    /// Like [`SessionEvent::from_frame`], known message types are validated
    /// strictly even when they are normally host -> phone only; a valid
    /// outbound-only frame is treated as a no-op event (`Other`).
    ///
    /// # Errors
    ///
    /// Returns the codec error if a known message type is malformed; the state
    /// is left unchanged in that case.
    pub fn handle_frame(&mut self, frame: &Frame) -> Result<Transition, ProtoError> {
        let event = SessionEvent::from_frame(frame)?;
        Ok(self.handle(event))
    }

    /// Numeric host stage for the current state.
    #[must_use]
    pub const fn stage(&self) -> u8 {
        self.state.stage()
    }

    /// Whether the underlying state is connected.
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.state.is_connected()
    }

    /// Whether the underlying state is streaming.
    #[must_use]
    pub const fn is_streaming(&self) -> bool {
        self.state.is_streaming()
    }

    /// Stored challenge when in [`SessionState::PasscodeRequired`].
    #[must_use]
    pub const fn challenge(&self) -> Option<u64> {
        self.state.challenge()
    }
}
