//! Session state machine tests: transition table, normal/passcode/legacy flows.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use phone_as_webcam_proto::{
    AudioFrame,
    Button,
    CameraList,
    Challenge,
    DeviceBlock,
    FocusDistance,
    FormatEntry,
    FormatList,
    Frame,
    Message,
    ProtoError,
    Session,
    SessionEvent,
    SessionState,
    Transition,
    VideoFrame,
    MSG_CHALLENGE,
    MSG_DEVICE_BLOCK,
    MSG_FOCUS_DISTANCE,
    MSG_FORMAT_LIST,
    MSG_VIDEO,
};

fn challenge_frame(challenge: u64) -> Frame {
    Challenge::new(challenge).to_frame().unwrap()
}

fn format_list_frame() -> Frame {
    FormatList::new(1, vec![FormatEntry::new(1280, 720, 30.0)])
        .to_frame()
        .unwrap()
}

fn video_frame() -> Frame {
    VideoFrame::new(0.25, vec![0, 0, 0, 1, 0x65])
        .unwrap()
        .to_frame()
        .unwrap()
}

#[test]
fn initial_state_and_stage_mapping() {
    let session = Session::new();
    assert_eq!(session.state(), SessionState::Disconnected);
    assert_eq!(session.stage(), 0);
    assert!(!session.is_connected());
    assert!(!session.is_streaming());
    assert_eq!(session.challenge(), None);
    assert_eq!(Session::default(), session);

    let states = [
        (SessionState::Disconnected, 0u8),
        (SessionState::TcpConnected, 2),
        (SessionState::PasscodeRequired { challenge: 7 }, 4),
        (SessionState::Negotiating, 2),
        (SessionState::Streaming, 3),
    ];
    for (state, stage) in states {
        assert_eq!(state.stage(), stage, "{state:?}");
    }
    assert!(!SessionState::Disconnected.is_connected());
    for state in [
        SessionState::TcpConnected,
        SessionState::PasscodeRequired { challenge: 1 },
        SessionState::Negotiating,
        SessionState::Streaming,
    ] {
        assert!(state.is_connected());
    }
    assert!(SessionState::Streaming.is_streaming());
    assert!(!SessionState::Negotiating.is_streaming());
    assert!(SessionState::PasscodeRequired { challenge: 9 }.is_passcode_required());
    assert_eq!(
        SessionState::PasscodeRequired { challenge: 9 }.challenge(),
        Some(9)
    );
    assert_eq!(SessionState::Streaming.challenge(), None);
}

#[test]
fn normal_connect_sequence() {
    let mut session = Session::new();
    let challenge = 0x1234_5678_9abc_def0u64;

    let t = session.handle(SessionEvent::TcpConnected);
    assert_eq!(
        t,
        Transition {
            from: SessionState::Disconnected,
            to: SessionState::TcpConnected
        }
    );
    assert!(t.changed());
    assert_eq!(session.stage(), 2);

    let t = session.handle(SessionEvent::Other(MSG_DEVICE_BLOCK));
    assert_eq!(t.to, SessionState::TcpConnected);
    assert!(!t.changed());

    let t = session.handle(SessionEvent::Other(0x18));
    assert_eq!(t.to, SessionState::TcpConnected);

    let t = session.handle(SessionEvent::FormatList);
    assert_eq!(
        t,
        Transition {
            from: SessionState::TcpConnected,
            to: SessionState::Negotiating
        }
    );
    assert!(t.changed());
    assert_eq!(session.stage(), 2, "still stage 2 until video arrives");

    // 0x01/0x18/control frames during negotiation keep Negotiating.
    let t = session.handle(SessionEvent::Other(MSG_DEVICE_BLOCK));
    assert_eq!(t.to, SessionState::Negotiating);
    assert!(!t.changed());
    assert_eq!(
        session.handle(SessionEvent::Other(0x18)).to,
        SessionState::Negotiating
    );
    assert_eq!(
        session.handle(SessionEvent::Other(0x10)).to,
        SessionState::Negotiating
    );

    let t = session.handle(SessionEvent::Video);
    assert_eq!(
        t,
        Transition {
            from: SessionState::Negotiating,
            to: SessionState::Streaming
        }
    );
    assert!(t.changed());
    assert_eq!(session.stage(), 3);
    assert!(session.is_streaming());

    // Further video frames stay Streaming.
    let t = session.handle(SessionEvent::Video);
    assert_eq!(t.to, SessionState::Streaming);
    assert!(!t.changed());
    assert_eq!(session.stage(), 3);

    // Mid-stream 0x0a (size update) does not drop back to Negotiating.
    let t = session.handle(SessionEvent::FormatList);
    assert_eq!(t.to, SessionState::Streaming);
    assert!(!t.changed());
    assert_eq!(
        session.handle(SessionEvent::Other(0x10)).to,
        SessionState::Streaming
    );

    // Disconnect resets to Disconnected / stage 0.
    let t = session.handle(SessionEvent::Disconnected);
    assert_eq!(
        t,
        Transition {
            from: SessionState::Streaming,
            to: SessionState::Disconnected
        }
    );
    assert!(t.changed());
    assert_eq!(session.stage(), 0);
    assert_eq!(session.challenge(), None);

    // Unused helper check: challenge frame has the right type.
    assert_eq!(challenge_frame(challenge).msg_type, MSG_CHALLENGE);
}

#[test]
fn passcode_sequence_keeps_state_while_info_frames_arrive() {
    let mut session = Session::new();
    let challenge = 0xdead_beef_cafe_f00du64;
    session.handle(SessionEvent::TcpConnected);

    // 0x17 sets PasscodeRequired and stores the challenge.
    let t = session.handle(SessionEvent::Challenge { challenge });
    assert_eq!(
        t,
        Transition {
            from: SessionState::TcpConnected,
            to: SessionState::PasscodeRequired { challenge }
        }
    );
    assert_eq!(session.stage(), 4);
    assert_eq!(session.challenge(), Some(challenge));

    // Android still sends 0x01, 0x0a, 0x18 before auth completes. Processing
    // 0x0a must NOT lose PasscodeRequired (or its stored challenge).
    let t = session.handle(SessionEvent::Other(MSG_DEVICE_BLOCK));
    assert_eq!(t.to, SessionState::PasscodeRequired { challenge });
    assert!(!t.changed());
    let t = session.handle(SessionEvent::FormatList);
    assert_eq!(t.to, SessionState::PasscodeRequired { challenge });
    assert!(!t.changed());
    assert_eq!(
        session.state(),
        SessionState::PasscodeRequired { challenge }
    );
    assert_eq!(session.challenge(), Some(challenge));
    assert_eq!(session.stage(), 4);
    let t = session.handle(SessionEvent::Other(0x18));
    assert_eq!(t.to, SessionState::PasscodeRequired { challenge });
    assert!(!t.changed());
    let t = session.handle(SessionEvent::Other(0x10));
    assert_eq!(t.to, SessionState::PasscodeRequired { challenge });
    // Legacy handshake request during passcode prompt also doesn't disturb it.
    assert_eq!(
        session.handle(SessionEvent::HandshakeRequest).to,
        SessionState::PasscodeRequired { challenge }
    );

    // First video frame marks Streaming (stage 3), as the engine's 0x08
    // handler sets stage 3 whenever the stage is not already 3.
    let t = session.handle(SessionEvent::Video);
    assert_eq!(
        t,
        Transition {
            from: SessionState::PasscodeRequired { challenge },
            to: SessionState::Streaming
        }
    );
    assert!(t.changed());
    assert_eq!(session.stage(), 3);
    assert_eq!(session.challenge(), None);

    // Sending/processing nothing else is needed for the reply itself: the
    // reply is a host action and does not change the state early.
}

#[test]
fn challenge_transitions_from_other_connected_states() {
    let challenge = 42u64;

    // From Negotiating (0x17 arriving after 0x0a) -> PasscodeRequired.
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    session.handle(SessionEvent::FormatList);
    assert_eq!(session.state(), SessionState::Negotiating);
    let t = session.handle(SessionEvent::Challenge { challenge });
    assert_eq!(t.to, SessionState::PasscodeRequired { challenge });
    assert_eq!(session.stage(), 4);

    // From Streaming (re-auth) -> PasscodeRequired.
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    session.handle(SessionEvent::Video);
    assert_eq!(session.state(), SessionState::Streaming);
    let t = session.handle(SessionEvent::Challenge { challenge });
    assert_eq!(t.to, SessionState::PasscodeRequired { challenge });
    assert_eq!(session.stage(), 4);

    // A second 0x17 while already in PasscodeRequired replaces the challenge
    // and counts as a state change.
    let t = session.handle(SessionEvent::Challenge { challenge: 99 });
    assert_eq!(t.from, SessionState::PasscodeRequired { challenge });
    assert_eq!(t.to, SessionState::PasscodeRequired { challenge: 99 });
    assert!(t.changed());
    assert_eq!(session.challenge(), Some(99));

    // Same challenge again is not a change.
    let t = session.handle(SessionEvent::Challenge { challenge: 99 });
    assert!(!t.changed());
}

#[test]
fn legacy_0x03_and_0x05_sequences() {
    // Legacy handshake request does not change state; legacy 0x05 marks
    // streaming even without a preceding 0x0a.
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    let t = session.handle(SessionEvent::HandshakeRequest);
    assert_eq!(
        t,
        Transition {
            from: SessionState::TcpConnected,
            to: SessionState::TcpConnected
        }
    );
    assert!(!t.changed());
    assert_eq!(session.state(), SessionState::TcpConnected);

    let t = session.handle(SessionEvent::Authorized);
    assert_eq!(
        t,
        Transition {
            from: SessionState::TcpConnected,
            to: SessionState::Streaming
        }
    );
    assert!(t.changed());
    assert_eq!(session.stage(), 3);

    // Handshake request while streaming is a no-op.
    assert_eq!(
        session.handle(SessionEvent::HandshakeRequest).to,
        SessionState::Streaming
    );

    // 0x03 -> 0x0a -> 0x04 reply -> 0x05 also works.
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    session.handle(SessionEvent::HandshakeRequest);
    session.handle(SessionEvent::FormatList);
    assert_eq!(session.state(), SessionState::Negotiating);
    session.handle(SessionEvent::HandshakeRequest);
    assert_eq!(session.state(), SessionState::Negotiating);
    let t = session.handle(SessionEvent::Authorized);
    assert_eq!(t.from, SessionState::Negotiating);
    assert_eq!(t.to, SessionState::Streaming);

    // Legacy 0x05 while passcode pending also marks Streaming (engine 0x05
    // handler calls stage 3 whenever the peer stage is not 3).
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    session.handle(SessionEvent::Challenge { challenge: 5 });
    let t = session.handle(SessionEvent::Authorized);
    assert_eq!(
        t,
        Transition {
            from: SessionState::PasscodeRequired { challenge: 5 },
            to: SessionState::Streaming
        }
    );
}

#[test]
fn reset_and_disconnect_transitions() {
    // 0x02 Reset returns to Disconnected from every connected state.
    let connected_states = [
        (vec![SessionEvent::TcpConnected], SessionState::TcpConnected),
        (
            vec![SessionEvent::TcpConnected, SessionEvent::FormatList],
            SessionState::Negotiating,
        ),
        (
            vec![
                SessionEvent::TcpConnected,
                SessionEvent::Challenge { challenge: 11 },
            ],
            SessionState::PasscodeRequired { challenge: 11 },
        ),
        (
            vec![SessionEvent::TcpConnected, SessionEvent::Video],
            SessionState::Streaming,
        ),
    ];
    for (events, expected) in &connected_states {
        let mut session = Session::new();
        for event in events {
            session.handle(*event);
        }
        assert_eq!(session.state(), *expected);

        let mut via_reset = session;
        let t = via_reset.handle(SessionEvent::Reset);
        assert_eq!(t.from, *expected);
        assert_eq!(t.to, SessionState::Disconnected);
        assert_eq!(via_reset.stage(), 0);

        let mut via_disconnect = session;
        let t = via_disconnect.handle(SessionEvent::Disconnected);
        assert_eq!(t.from, *expected);
        assert_eq!(t.to, SessionState::Disconnected);
        assert_eq!(via_disconnect.stage(), 0);
    }

    // Reset/disconnect while already Disconnected stay Disconnected.
    let mut session = Session::new();
    assert!(!session.handle(SessionEvent::Reset).changed());
    assert!(!session.handle(SessionEvent::Disconnected).changed());

    // A fresh TcpConnected from any state starts a new session at
    // TcpConnected, clearing any stored challenge.
    for (events, _) in &connected_states {
        let mut session = Session::new();
        for event in events {
            session.handle(*event);
        }
        let t = session.handle(SessionEvent::TcpConnected);
        assert_eq!(t.to, SessionState::TcpConnected);
        assert_eq!(session.challenge(), None);
        assert!(!session.is_streaming());
    }
}

#[test]
fn disconnected_ignores_incoming_frame_events() {
    let events = [
        SessionEvent::FormatList,
        SessionEvent::Video,
        SessionEvent::Authorized,
        SessionEvent::HandshakeRequest,
        SessionEvent::Challenge { challenge: 77 },
        SessionEvent::Other(MSG_DEVICE_BLOCK),
    ];
    for event in events {
        let mut session = Session::new();
        let t = session.handle(event);
        assert_eq!(
            t,
            Transition {
                from: SessionState::Disconnected,
                to: SessionState::Disconnected
            },
            "event {event:?}"
        );
        assert!(!t.changed());
        assert_eq!(session.state(), SessionState::Disconnected);
        assert_eq!(session.challenge(), None);
    }
}

#[test]
fn session_event_from_message_mapping() {
    let cases: Vec<(Message, SessionEvent)> = vec![
        (
            Message::Challenge(Challenge::new(0xfeed_face)),
            SessionEvent::Challenge {
                challenge: 0xfeed_face,
            },
        ),
        (
            Message::FormatList(FormatList::new(0, vec![])),
            SessionEvent::FormatList,
        ),
        (
            Message::Video(VideoFrame::new(0.0, vec![]).unwrap()),
            SessionEvent::Video,
        ),
        (Message::Authorized, SessionEvent::Authorized),
        (Message::HandshakeRequest, SessionEvent::HandshakeRequest),
        (Message::Reset, SessionEvent::Reset),
        (
            Message::DeviceBlock(DeviceBlock::android([0u8; 16], "p")),
            SessionEvent::Other(MSG_DEVICE_BLOCK),
        ),
        (
            Message::CameraList(CameraList::new(0, vec![])),
            SessionEvent::Other(0x18),
        ),
        (
            Message::Audio(AudioFrame::new(vec![])),
            SessionEvent::Other(0x07),
        ),
        (
            Message::Button(Button::new(4, 1)),
            SessionEvent::Other(0x10),
        ),
        (
            Message::TimingAck(phone_as_webcam_proto::TimingAck::new(0.0, 0.0, 0.0)),
            SessionEvent::Other(0x09),
        ),
        (
            Message::HostConstants(phone_as_webcam_proto::HostConstants::DEFAULT),
            SessionEvent::Other(0x11),
        ),
        (
            Message::FocusDistance(FocusDistance::auto()),
            SessionEvent::Other(MSG_FOCUS_DISTANCE),
        ),
        (Message::HandshakeReply, SessionEvent::Other(0x04)),
        (Message::Legacy06, SessionEvent::Other(0x06)),
        (
            Message::Unknown(Frame::new(0x0d, vec![]).unwrap()),
            SessionEvent::Other(0x0d),
        ),
    ];
    for (message, expected) in cases {
        assert_eq!(
            SessionEvent::from_message(&message),
            expected,
            "{message:?}"
        );
        let frame = message.to_frame().unwrap();
        assert_eq!(
            SessionEvent::from_frame(&frame).unwrap(),
            expected,
            "{message:?}"
        );
    }
}

#[test]
fn session_handle_frame_end_to_end_sequences() {
    // Passcode flow with real frames: 0x17, 0x01, 0x0a, 0x18, then 0x08.
    let mut session = Session::new();
    session
        .handle_frame(&Frame::new(0x04, vec![]).unwrap())
        .unwrap(); // ignored while D
    assert_eq!(session.state(), SessionState::Disconnected);

    session.handle(SessionEvent::TcpConnected);
    let t = session
        .handle_frame(&challenge_frame(0x1122_3344_5566_7788))
        .unwrap();
    assert_eq!(
        t.to,
        SessionState::PasscodeRequired {
            challenge: 0x1122_3344_5566_7788
        }
    );

    // 0x01 device block
    let device = DeviceBlock::android([3u8; 16], "Phone");
    let t = session.handle_frame(&device.to_frame().unwrap()).unwrap();
    assert_eq!(
        t.to,
        SessionState::PasscodeRequired {
            challenge: 0x1122_3344_5566_7788
        }
    );

    // 0x0a format list: must stay PasscodeRequired.
    let t = session.handle_frame(&format_list_frame()).unwrap();
    assert_eq!(
        t.to,
        SessionState::PasscodeRequired {
            challenge: 0x1122_3344_5566_7788
        }
    );
    assert_eq!(session.challenge(), Some(0x1122_3344_5566_7788));

    // 0x18 camera list
    let cameras = CameraList::new(0, vec!["Back".into()]).to_frame().unwrap();
    let t = session.handle_frame(&cameras).unwrap();
    assert_eq!(
        t.to,
        SessionState::PasscodeRequired {
            challenge: 0x1122_3344_5566_7788
        }
    );

    // First 0x08 video -> Streaming.
    let t = session.handle_frame(&video_frame()).unwrap();
    assert_eq!(
        t,
        Transition {
            from: SessionState::PasscodeRequired {
                challenge: 0x1122_3344_5566_7788
            },
            to: SessionState::Streaming
        }
    );
    assert_eq!(session.stage(), 3);

    // Incoming 0x02 reset -> Disconnected.
    let t = session
        .handle_frame(&Frame::new(0x02, vec![]).unwrap())
        .unwrap();
    assert_eq!(t.to, SessionState::Disconnected);

    // Normal flow with real frames only.
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    let t = session.handle_frame(&format_list_frame()).unwrap();
    assert_eq!(t.to, SessionState::Negotiating);
    let t = session.handle_frame(&video_frame()).unwrap();
    assert_eq!(t.to, SessionState::Streaming);

    // Legacy 0x03 then 0x05 frames.
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    let t = session
        .handle_frame(&Frame::new(0x03, vec![]).unwrap())
        .unwrap();
    assert_eq!(t.to, SessionState::TcpConnected);
    let t = session
        .handle_frame(&Frame::new(0x05, vec![]).unwrap())
        .unwrap();
    assert_eq!(t.to, SessionState::Streaming);
}

#[test]
fn malformed_frame_leaves_session_state_unchanged() {
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    session.handle(SessionEvent::Challenge { challenge: 123 });

    // Malformed 0x17 (11-byte payload): decoding fails, state untouched.
    let bad_challenge = Frame::new(MSG_CHALLENGE, vec![0u8; 11]).unwrap();
    assert_eq!(
        session.handle_frame(&bad_challenge).unwrap_err(),
        ProtoError::PayloadLength {
            msg_type: MSG_CHALLENGE,
            expected: 12,
            actual: 11
        }
    );
    assert_eq!(
        session.state(),
        SessionState::PasscodeRequired { challenge: 123 }
    );

    // Malformed 0x0a (count exceeds payload): decoding fails, state untouched.
    let mut bad_format_payload = vec![0u8; 8];
    bad_format_payload[4..8].copy_from_slice(&2u32.to_le_bytes());
    let bad_format = Frame::new(MSG_FORMAT_LIST, bad_format_payload).unwrap();
    assert!(matches!(
        session.handle_frame(&bad_format),
        Err(ProtoError::CountOutOfRange { .. })
    ));
    assert_eq!(
        session.state(),
        SessionState::PasscodeRequired { challenge: 123 }
    );

    // Malformed 0x08 (3-byte payload): state untouched.
    let bad_video = Frame::new(MSG_VIDEO, vec![0u8; 3]).unwrap();
    assert!(matches!(
        session.handle_frame(&bad_video),
        Err(ProtoError::PayloadTooShort { .. })
    ));
    assert_eq!(
        session.state(),
        SessionState::PasscodeRequired { challenge: 123 }
    );
    assert_eq!(session.stage(), 4);

    // A valid unknown frame maps to Other and leaves state unchanged.
    let unknown = Frame::new(0x0d, vec![1, 2, 3]).unwrap();
    let t = session.handle_frame(&unknown).unwrap();
    assert_eq!(t.to, SessionState::PasscodeRequired { challenge: 123 });
    assert!(!t.changed());
}

#[test]
fn android_handshake_burst_through_frame_buffer() {
    use phone_as_webcam_proto::FrameBuffer;

    let challenge = 0x0f1e_2d3c_4b5a_6978u64;
    let device = DeviceBlock::android([9u8; 16], "Burst Phone");
    let formats = FormatList::new(1, vec![FormatEntry::new(1280, 720, 30.0)]);
    let cameras = CameraList::new(0, vec!["Back".into()]);
    let video = VideoFrame::new(0.5, vec![0, 0, 0, 1, 0x41]).unwrap();

    // Phone -> PC burst with passcode: 0x17, 0x01, 0x0a, 0x18 concatenated and
    // split into 5-byte chunks that cross every header/payload boundary.
    let mut stream = Vec::new();
    for frame in [
        Challenge::new(challenge).to_frame().unwrap(),
        device.to_frame().unwrap(),
        formats.to_frame().unwrap(),
        cameras.to_frame().unwrap(),
    ] {
        stream.extend_from_slice(&frame.encode().unwrap());
    }
    let video_bytes = video.to_frame().unwrap().encode().unwrap();

    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    let mut fb = FrameBuffer::new();
    let mut decoded_frames = 0usize;
    for chunk in stream.chunks(5) {
        fb.push(chunk).unwrap();
        while let Some(frame) = fb.pop_frame().unwrap() {
            session.handle_frame(&frame).unwrap();
            decoded_frames += 1;
        }
    }
    fb.finish().unwrap();
    assert_eq!(decoded_frames, 4);
    assert_eq!(
        session.state(),
        SessionState::PasscodeRequired { challenge }
    );
    assert_eq!(session.challenge(), Some(challenge));
    assert_eq!(session.stage(), 4);

    // First video frame split inside its header transitions to Streaming.
    let mut fb = FrameBuffer::new();
    fb.push(&video_bytes[..3]).unwrap();
    assert!(fb.pop_frame().unwrap().is_none());
    fb.push(&video_bytes[3..]).unwrap();
    let frame = fb.pop_frame().unwrap().unwrap();
    fb.finish().unwrap();
    let t = session.handle_frame(&frame).unwrap();
    assert_eq!(
        t,
        Transition {
            from: SessionState::PasscodeRequired { challenge },
            to: SessionState::Streaming
        }
    );
    assert_eq!(session.stage(), 3);

    // Normal (no-passcode) burst: 0x01 + 0x0a + 0x18 in 7-byte chunks, then 0x08.
    let mut normal = Vec::new();
    for frame in [
        device.to_frame().unwrap(),
        formats.to_frame().unwrap(),
        cameras.to_frame().unwrap(),
    ] {
        normal.extend_from_slice(&frame.encode().unwrap());
    }
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    let mut fb = FrameBuffer::new();
    for chunk in normal.chunks(7) {
        fb.push(chunk).unwrap();
        while let Some(frame) = fb.pop_frame().unwrap() {
            session.handle_frame(&frame).unwrap();
        }
    }
    fb.finish().unwrap();
    assert_eq!(session.state(), SessionState::Negotiating);
    session.handle_frame(&video.to_frame().unwrap()).unwrap();
    assert_eq!(session.state(), SessionState::Streaming);
}

#[test]
fn outbound_only_frames_in_handle_frame_are_validated_then_ignored() {
    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);
    session.handle(SessionEvent::FormatList);
    assert_eq!(session.state(), SessionState::Negotiating);

    // Valid host-origin frames arriving on the host decode fine and map to a
    // no-op Other event, leaving the state unchanged.
    let ack = phone_as_webcam_proto::TimingAck::new(0.5, 0.01, 0.02)
        .to_frame()
        .unwrap();
    let t = session.handle_frame(&ack).unwrap();
    assert_eq!(t.to, SessionState::Negotiating);
    assert!(!t.changed());
    let constants = phone_as_webcam_proto::HostConstants::DEFAULT
        .to_frame()
        .unwrap();
    assert_eq!(
        session.handle_frame(&constants).unwrap().to,
        SessionState::Negotiating
    );
    let diag = phone_as_webcam_proto::Diagnostic::host_default()
        .to_frame()
        .unwrap();
    assert_eq!(
        session.handle_frame(&diag).unwrap().to,
        SessionState::Negotiating
    );

    // Malformed host-origin frames are still rejected by the strict decoder and
    // leave the state unchanged.
    let bad_select = Frame::new(phone_as_webcam_proto::MSG_FORMAT_SELECT, vec![0u8; 19]).unwrap();
    assert!(matches!(
        session.handle_frame(&bad_select),
        Err(ProtoError::PayloadLength { .. })
    ));
    let bad_diag = Frame::new(phone_as_webcam_proto::MSG_DIAGNOSTIC, vec![0u8; 0x108]).unwrap();
    assert!(matches!(
        session.handle_frame(&bad_diag),
        Err(ProtoError::DiagnosticVersionTooLow { b: 0 })
    ));
    assert_eq!(session.state(), SessionState::Negotiating);
    assert_eq!(session.stage(), 2);
}
