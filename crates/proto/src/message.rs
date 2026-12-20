//! Typed [`Message`] dispatch over every documented message type.
//!
//! [`Message::from_frame`] decodes known types strictly (returning errors for
//! malformed payloads) and wraps unrecognized types verbatim in
//! [`Message::Unknown`] so callers can ignore or log them without panicking.
//! [`Message::to_frame`] encodes any message back into a [`Frame`].

use crate::{
    button::Button,
    cameras::CameraList,
    challenge::Challenge,
    device::DeviceBlock,
    error::ProtoError,
    focus::{
        FocusDistance,
        FocusPoint,
    },
    formats::{
        FormatList,
        FormatSelect,
    },
    frame::{
        Frame,
        HEADER_LEN,
        MAX_FRAME_PAYLOAD_LEN,
    },
    host::{
        Diagnostic,
        HostConstants,
        StatusIndicator,
    },
    media::{
        AudioFrame,
        TimingAck,
        VideoFrame,
    },
    telemetry::{
        ExpBiasInfo,
        ExpTimeInfo,
        IsoInfo,
        WbInfo,
    },
};

/// Message type `0x01`: device info block.
pub const MSG_DEVICE_BLOCK: u8 = 0x01;
/// Message type `0x02`: session reset / stream stop (legacy; Android never sends).
pub const MSG_RESET: u8 = 0x02;
/// Message type `0x03`: legacy handshake/ping request (host replies `0x04`).
pub const MSG_HANDSHAKE_REQUEST: u8 = 0x03;
/// Message type `0x04`: legacy handshake reply / phone stream-clock reset.
pub const MSG_HANDSHAKE_ACK: u8 = 0x04;
/// Message type `0x05`: legacy "authorized/ready" notification (marks streaming).
pub const MSG_AUTHORIZED: u8 = 0x05;
/// Message type `0x06`: legacy header-only message (Android no-op).
pub const MSG_LEGACY_06: u8 = 0x06;
/// Message type `0x07`: audio frame (reserved dword + Opus packet).
pub const MSG_AUDIO: u8 = 0x07;
/// Message type `0x08`: video frame (`pts_seconds` + encoded access unit).
pub const MSG_VIDEO: u8 = 0x08;
/// Message type `0x09`: host timing feedback for a video frame.
pub const MSG_TIMING_ACK: u8 = 0x09;
/// Message type `0x0a`: phone format list.
pub const MSG_FORMAT_LIST: u8 = 0x0a;
/// Message type `0x0b`: host format selection / stream start.
pub const MSG_FORMAT_SELECT: u8 = 0x0b;
/// Message type `0x0c`: host diagnostic frame (log-only on Android).
pub const MSG_DIAGNOSTIC: u8 = 0x0c;
/// Message type `0x0d`: ignored by the host (decoded as [`Message::Unknown`]).
pub const MSG_IGNORED_0D: u8 = 0x0d;
/// Message type `0x0e`: ignored no-op (decoded as [`Message::Unknown`]).
pub const MSG_IGNORED_0E: u8 = 0x0e;
/// Message type `0x10`: button event (both directions).
pub const MSG_BUTTON: u8 = 0x10;
/// Message type `0x11`: host constants `{12, 17}`.
pub const MSG_HOST_CONSTANTS: u8 = 0x11;
/// Message type `0x12`: host focus point.
pub const MSG_FOCUS_POINT: u8 = 0x12;
/// Message type `0x13`: ISO telemetry.
pub const MSG_ISO_INFO: u8 = 0x13;
/// Message type `0x14`: exposure time telemetry.
pub const MSG_EXP_TIME_INFO: u8 = 0x14;
/// Message type `0x15`: exposure bias telemetry.
pub const MSG_EXP_BIAS_INFO: u8 = 0x15;
/// Message type `0x16`: white balance telemetry.
pub const MSG_WB_INFO: u8 = 0x16;
/// Message type `0x17`: passcode challenge / reply.
pub const MSG_CHALLENGE: u8 = 0x17;
/// Message type `0x18`: phone camera list.
pub const MSG_CAMERA_LIST: u8 = 0x18;
/// Message type `0x19`: focus distance (both directions).
pub const MSG_FOCUS_DISTANCE: u8 = 0x19;
/// Message type `0x1a`: host status indicator.
pub const MSG_STATUS_INDICATOR: u8 = 0x1a;

/// A decoded, typed protocol message.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// `0x01` device info block.
    DeviceBlock(DeviceBlock),
    /// `0x02` legacy reset / stream stop (host stage 0).
    Reset,
    /// `0x03` legacy handshake/ping request; host replies with
    /// [`Message::HandshakeReply`].
    HandshakeRequest,
    /// `0x04` legacy handshake reply; Android also resets `stream_base` when it
    /// receives this.
    HandshakeReply,
    /// `0x05` legacy authorized/ready notification; host marks streaming.
    Authorized,
    /// `0x06` legacy header-only frame (no-op on Android).
    Legacy06,
    /// `0x07` audio frame (reserved dword + Opus packet).
    Audio(AudioFrame),
    /// `0x08` video frame (timestamp + access unit).
    Video(VideoFrame),
    /// `0x09` host timing feedback.
    TimingAck(TimingAck),
    /// `0x0a` format list.
    FormatList(FormatList),
    /// `0x0b` format selection.
    FormatSelect(FormatSelect),
    /// `0x0c` host diagnostic.
    Diagnostic(Diagnostic),
    /// `0x10` button event.
    Button(Button),
    /// `0x11` host constants.
    HostConstants(HostConstants),
    /// `0x12` focus point.
    FocusPoint(FocusPoint),
    /// `0x13` ISO telemetry.
    IsoInfo(IsoInfo),
    /// `0x14` exposure time telemetry.
    ExpTimeInfo(ExpTimeInfo),
    /// `0x15` exposure bias telemetry.
    ExpBiasInfo(ExpBiasInfo),
    /// `0x16` white balance telemetry.
    WbInfo(WbInfo),
    /// `0x17` passcode challenge or reply.
    Challenge(Challenge),
    /// `0x18` camera list.
    CameraList(CameraList),
    /// `0x19` focus distance.
    FocusDistance(FocusDistance),
    /// `0x1a` status indicator.
    StatusIndicator(StatusIndicator),
    /// Any other message type (`0x0d`, `0x0e`, reserved, or future types),
    /// preserved verbatim as the original frame.
    Unknown(Frame),
}

impl Message {
    /// Decode a typed message from a [`Frame`].
    ///
    /// Known types are decoded strictly. The legacy header-only types
    /// (`0x02`..=`0x06`) accept any payload within frame limits and decode to
    /// their unit variants (payload bytes are ignored and not re-emitted by
    /// [`Message::to_frame`]). Unrecognized types are returned as
    /// [`Message::Unknown`] without error.
    ///
    /// # Errors
    ///
    /// Returns [`ProtoError::FrameTooLong`] if `frame.payload` exceeds
    /// [`MAX_FRAME_PAYLOAD_LEN`], or the specific codec error for a malformed
    /// payload of a known type.
    pub fn from_frame(frame: &Frame) -> Result<Self, ProtoError> {
        if frame.payload.len() > MAX_FRAME_PAYLOAD_LEN {
            return Err(ProtoError::FrameTooLong {
                len: frame.payload.len().saturating_add(HEADER_LEN),
            });
        }
        match frame.msg_type {
            MSG_DEVICE_BLOCK => DeviceBlock::from_frame(frame).map(Self::DeviceBlock),
            MSG_RESET => Ok(Self::Reset),
            MSG_HANDSHAKE_REQUEST => Ok(Self::HandshakeRequest),
            MSG_HANDSHAKE_ACK => Ok(Self::HandshakeReply),
            MSG_AUTHORIZED => Ok(Self::Authorized),
            MSG_LEGACY_06 => Ok(Self::Legacy06),
            MSG_AUDIO => AudioFrame::from_frame(frame).map(Self::Audio),
            MSG_VIDEO => VideoFrame::from_frame(frame).map(Self::Video),
            MSG_TIMING_ACK => TimingAck::from_frame(frame).map(Self::TimingAck),
            MSG_FORMAT_LIST => FormatList::from_frame(frame).map(Self::FormatList),
            MSG_FORMAT_SELECT => FormatSelect::from_frame(frame).map(Self::FormatSelect),
            MSG_DIAGNOSTIC => Diagnostic::from_frame(frame).map(Self::Diagnostic),
            MSG_BUTTON => Button::from_frame(frame).map(Self::Button),
            MSG_HOST_CONSTANTS => HostConstants::from_frame(frame).map(Self::HostConstants),
            MSG_FOCUS_POINT => FocusPoint::from_frame(frame).map(Self::FocusPoint),
            MSG_ISO_INFO => IsoInfo::from_frame(frame).map(Self::IsoInfo),
            MSG_EXP_TIME_INFO => ExpTimeInfo::from_frame(frame).map(Self::ExpTimeInfo),
            MSG_EXP_BIAS_INFO => ExpBiasInfo::from_frame(frame).map(Self::ExpBiasInfo),
            MSG_WB_INFO => WbInfo::from_frame(frame).map(Self::WbInfo),
            MSG_CHALLENGE => Challenge::from_frame(frame).map(Self::Challenge),
            MSG_CAMERA_LIST => CameraList::from_frame(frame).map(Self::CameraList),
            MSG_FOCUS_DISTANCE => FocusDistance::from_frame(frame).map(Self::FocusDistance),
            MSG_STATUS_INDICATOR => StatusIndicator::from_frame(frame).map(Self::StatusIndicator),
            _ => Ok(Self::Unknown(frame.clone())),
        }
    }

    /// Encode this message into a [`Frame`].
    ///
    /// Legacy unit variants encode as 4-byte header-only frames. For
    /// [`Message::Unknown`], the wrapped frame is length-validated and returned
    /// unchanged.
    ///
    /// # Errors
    ///
    /// Returns the codec validation error for invalid fields, or
    /// [`ProtoError::FrameTooLong`] when the encoded frame would exceed
    /// [`crate::MAX_FRAME_LEN`].
    pub fn to_frame(&self) -> Result<Frame, ProtoError> {
        match self {
            Self::DeviceBlock(inner) => inner.to_frame(),
            Self::Reset => Ok(header_only_frame(MSG_RESET)),
            Self::HandshakeRequest => Ok(header_only_frame(MSG_HANDSHAKE_REQUEST)),
            Self::HandshakeReply => Ok(header_only_frame(MSG_HANDSHAKE_ACK)),
            Self::Authorized => Ok(header_only_frame(MSG_AUTHORIZED)),
            Self::Legacy06 => Ok(header_only_frame(MSG_LEGACY_06)),
            Self::Audio(inner) => inner.to_frame(),
            Self::Video(inner) => inner.to_frame(),
            Self::TimingAck(inner) => inner.to_frame(),
            Self::FormatList(inner) => inner.to_frame(),
            Self::FormatSelect(inner) => inner.to_frame(),
            Self::Diagnostic(inner) => inner.to_frame(),
            Self::Button(inner) => inner.to_frame(),
            Self::HostConstants(inner) => inner.to_frame(),
            Self::FocusPoint(inner) => inner.to_frame(),
            Self::IsoInfo(inner) => inner.to_frame(),
            Self::ExpTimeInfo(inner) => inner.to_frame(),
            Self::ExpBiasInfo(inner) => inner.to_frame(),
            Self::WbInfo(inner) => inner.to_frame(),
            Self::Challenge(inner) => inner.to_frame(),
            Self::CameraList(inner) => inner.to_frame(),
            Self::FocusDistance(inner) => inner.to_frame(),
            Self::StatusIndicator(inner) => inner.to_frame(),
            Self::Unknown(frame) => Frame::new(frame.msg_type, frame.payload.clone()),
        }
    }

    /// Encode this message directly to wire bytes (header + payload).
    ///
    /// # Errors
    ///
    /// Same conditions as [`Message::to_frame`] and [`Frame::encode`].
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        self.to_frame()?.encode()
    }

    /// The message type byte for this message.
    #[must_use]
    pub fn msg_type(&self) -> u8 {
        match self {
            Self::DeviceBlock(_) => MSG_DEVICE_BLOCK,
            Self::Reset => MSG_RESET,
            Self::HandshakeRequest => MSG_HANDSHAKE_REQUEST,
            Self::HandshakeReply => MSG_HANDSHAKE_ACK,
            Self::Authorized => MSG_AUTHORIZED,
            Self::Legacy06 => MSG_LEGACY_06,
            Self::Audio(_) => MSG_AUDIO,
            Self::Video(_) => MSG_VIDEO,
            Self::TimingAck(_) => MSG_TIMING_ACK,
            Self::FormatList(_) => MSG_FORMAT_LIST,
            Self::FormatSelect(_) => MSG_FORMAT_SELECT,
            Self::Diagnostic(_) => MSG_DIAGNOSTIC,
            Self::Button(_) => MSG_BUTTON,
            Self::HostConstants(_) => MSG_HOST_CONSTANTS,
            Self::FocusPoint(_) => MSG_FOCUS_POINT,
            Self::IsoInfo(_) => MSG_ISO_INFO,
            Self::ExpTimeInfo(_) => MSG_EXP_TIME_INFO,
            Self::ExpBiasInfo(_) => MSG_EXP_BIAS_INFO,
            Self::WbInfo(_) => MSG_WB_INFO,
            Self::Challenge(_) => MSG_CHALLENGE,
            Self::CameraList(_) => MSG_CAMERA_LIST,
            Self::FocusDistance(_) => MSG_FOCUS_DISTANCE,
            Self::StatusIndicator(_) => MSG_STATUS_INDICATOR,
            Self::Unknown(frame) => frame.msg_type,
        }
    }

    /// Whether this message is an unrecognized/ignored frame type.
    #[must_use]
    pub const fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown(_))
    }
}

fn header_only_frame(msg_type: u8) -> Frame {
    Frame {
        msg_type,
        payload: Vec::new(),
    }
}
