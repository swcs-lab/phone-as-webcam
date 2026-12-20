//! Deterministic fuzz-smoke tests: truncation, mutation, and random input
//! across framing and every message decoder. Any panic, hang, or OOM fails.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::redundant_clone
)]

use phone_as_webcam_proto::{
    AudioFrame,
    Button,
    CameraList,
    Challenge,
    Codec,
    DeviceBlock,
    Diagnostic,
    ExpBiasInfo,
    ExpTimeInfo,
    FocusAction,
    FocusDistance,
    FocusPoint,
    FormatEntry,
    FormatList,
    FormatSelect,
    Frame,
    FrameBuffer,
    HostConstants,
    IsoInfo,
    Message,
    ProtoError,
    StatusIndicator,
    TimingAck,
    VideoFrame,
    WbInfo,
    MAX_FRAME_LEN,
    MAX_FRAME_PAYLOAD_LEN,
    MSG_AUDIO,
    MSG_BUTTON,
    MSG_CAMERA_LIST,
    MSG_CHALLENGE,
    MSG_DEVICE_BLOCK,
    MSG_DIAGNOSTIC,
    MSG_EXP_BIAS_INFO,
    MSG_EXP_TIME_INFO,
    MSG_FOCUS_DISTANCE,
    MSG_FOCUS_POINT,
    MSG_FORMAT_LIST,
    MSG_FORMAT_SELECT,
    MSG_HOST_CONSTANTS,
    MSG_ISO_INFO,
    MSG_STATUS_INDICATOR,
    MSG_TIMING_ACK,
    MSG_VIDEO,
    MSG_WB_INFO,
};

/// xorshift64* PRNG: deterministic, no external dependencies.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        let limit = u64::try_from(bound).unwrap_or(u64::MAX);
        usize::try_from(self.next_u64() % limit).unwrap_or(0)
    }

    fn fill(&mut self, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            out.extend_from_slice(&self.next_u64().to_le_bytes());
        }
        out.truncate(len);
        out
    }

    fn bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = self.next_usize(max_len + 1);
        self.fill(len)
    }
}

fn representative_frames() -> Vec<Frame> {
    vec![
        DeviceBlock::android([0x5a; 16], "Representative Phone")
            .to_frame()
            .unwrap(),
        Frame::new(0x02, vec![]).unwrap(),
        Frame::new(0x03, vec![]).unwrap(),
        Frame::new(0x04, vec![]).unwrap(),
        Frame::new(0x05, vec![]).unwrap(),
        Frame::new(0x06, vec![]).unwrap(),
        AudioFrame::new(vec![0xf8, 0xff, 0xfe, 0x01, 0x02])
            .to_frame()
            .unwrap(),
        VideoFrame::new(1.25, vec![0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f])
            .unwrap()
            .to_frame()
            .unwrap(),
        TimingAck::new(1.25, 0.01, 0.02).to_frame().unwrap(),
        FormatList::new(
            0x0001_0001,
            vec![
                FormatEntry::new(1280, 720, 30.0),
                FormatEntry::new(1920, 1080, 60.0),
            ],
        )
        .to_frame()
        .unwrap(),
        FormatSelect::new(true, Codec::H264, 1280, 720, 30.0)
            .unwrap()
            .to_frame()
            .unwrap(),
        Diagnostic::host_default().to_frame().unwrap(),
        Button::new(7, 1.0f32.to_bits()).to_frame().unwrap(),
        HostConstants::DEFAULT.to_frame().unwrap(),
        FocusPoint::new(0.25, 0.75, FocusAction::UnlockContinuous)
            .unwrap()
            .to_frame()
            .unwrap(),
        IsoInfo::new(100, 3200, 800, true).to_frame().unwrap(),
        ExpTimeInfo::new(0.001, 1.0, 0.016, false)
            .to_frame()
            .unwrap(),
        ExpBiasInfo::new(-2.0, 2.0, 0.5, 0.25).to_frame().unwrap(),
        WbInfo::new(2000, 8000, -1, false).to_frame().unwrap(),
        Challenge::new(0x0123_4567_89ab_cdef).to_frame().unwrap(),
        CameraList::new(1, vec!["Front".into(), "Back".into()])
            .to_frame()
            .unwrap(),
        FocusDistance::manual(0.5).unwrap().to_frame().unwrap(),
        StatusIndicator::new(2, 1, 2).to_frame().unwrap(),
        Frame::new(0x0d, vec![0xaa, 0xbb]).unwrap(),
        Frame::new(0x0e, vec![]).unwrap(),
        Frame::new(0x7f, vec![1, 2, 3, 4]).unwrap(),
        Frame::new(0xff, vec![]).unwrap(),
    ]
}

fn typed_decode(msg_type: u8, payload: &[u8]) -> Result<(), ProtoError> {
    match msg_type {
        MSG_DEVICE_BLOCK => DeviceBlock::from_payload(payload).map(|_| ()),
        MSG_AUDIO => AudioFrame::from_payload(payload).map(|_| ()),
        MSG_VIDEO => VideoFrame::from_payload(payload).map(|_| ()),
        MSG_TIMING_ACK => TimingAck::from_payload(payload).map(|_| ()),
        MSG_FORMAT_LIST => FormatList::from_payload(payload).map(|_| ()),
        MSG_FORMAT_SELECT => FormatSelect::from_payload(payload).map(|_| ()),
        MSG_DIAGNOSTIC => Diagnostic::from_payload(payload).map(|_| ()),
        MSG_BUTTON => Button::from_payload(payload).map(|_| ()),
        MSG_HOST_CONSTANTS => HostConstants::from_payload(payload).map(|_| ()),
        MSG_FOCUS_POINT => FocusPoint::from_payload(payload).map(|_| ()),
        MSG_ISO_INFO => IsoInfo::from_payload(payload).map(|_| ()),
        MSG_EXP_TIME_INFO => ExpTimeInfo::from_payload(payload).map(|_| ()),
        MSG_EXP_BIAS_INFO => ExpBiasInfo::from_payload(payload).map(|_| ()),
        MSG_WB_INFO => WbInfo::from_payload(payload).map(|_| ()),
        MSG_CHALLENGE => Challenge::from_payload(payload).map(|_| ()),
        MSG_CAMERA_LIST => CameraList::from_payload(payload).map(|_| ()),
        MSG_FOCUS_DISTANCE => FocusDistance::from_payload(payload).map(|_| ()),
        MSG_STATUS_INDICATOR => StatusIndicator::from_payload(payload).map(|_| ()),
        _ => Ok(()),
    }
}

#[test]
fn truncation_at_every_length_never_panics() {
    for frame in representative_frames() {
        let bytes = frame.encode().unwrap();
        let msg_type = frame.msg_type;

        // Streaming reassembly of every prefix: must not panic; a non-empty
        // prefix of a single frame that is shorter than the full frame must
        // fail `finish()` as Truncated (unless the prefix is itself a complete
        // frame because the declared length was mutated? The original header is
        // intact, so total_len == bytes.len(); any shorter cut is truncated).
        for cut in 0..bytes.len() {
            let mut fb = FrameBuffer::new();
            fb.push(&bytes[..cut]).unwrap();
            assert!(
                fb.pop_frame().unwrap().is_none(),
                "cut {cut} type {msg_type:#x}"
            );
            if cut == 0 {
                fb.finish().unwrap();
            } else {
                let err = fb.finish().unwrap_err();
                assert!(
                    matches!(err, ProtoError::Truncated { .. }),
                    "cut {cut} type {msg_type:#x}: {err:?}"
                );
            }
        }

        // Direct payload prefixes into both the typed codec and Message.
        for cut in 0..=frame.payload.len() {
            let payload = &frame.payload[..cut];
            let _ = typed_decode(msg_type, payload);
            let truncated = Frame {
                msg_type,
                payload: payload.to_vec(),
            };
            if let Ok(message) = Message::from_frame(&truncated) {
                // Anything accepted must re-encode cleanly and re-decode.
                let reencoded = message.to_frame().unwrap();
                let _ = Message::from_frame(&reencoded).unwrap();
            }
        }

        // Byte-by-byte feeding of the full frame must always succeed.
        let mut fb = FrameBuffer::new();
        for byte in &bytes {
            fb.push(&[*byte]).unwrap();
        }
        let decoded = fb.pop_frame().unwrap().unwrap();
        assert_eq!(decoded, frame);
        fb.finish().unwrap();
    }
}

#[test]
fn single_byte_mutations_never_panic() {
    for frame in representative_frames() {
        let bytes = frame.encode().unwrap();
        for index in 0..bytes.len() {
            for replacement in [
                0x00u8,
                0x01,
                0x7f,
                0x80,
                0xff,
                bytes[index].wrapping_add(1),
                bytes[index] ^ 0x5a,
            ] {
                let mut mutated = bytes.clone();
                mutated[index] = replacement;

                // Feed through the streaming framing layer.
                let mut fb = FrameBuffer::new();
                if fb.push(&mutated).is_ok() {
                    while let Ok(Some(frame)) = fb.pop_frame() {
                        if let Ok(message) = Message::from_frame(&frame) {
                            let reencoded = message.to_frame().unwrap();
                            let mut fb2 = FrameBuffer::new();
                            fb2.push(&reencoded.encode().unwrap()).unwrap();
                            let popped = fb2.pop_frame().unwrap().unwrap();
                            let _ = Message::from_frame(&popped).unwrap();
                            fb2.finish().unwrap();
                        }
                    }
                    let _ = fb.finish();
                }

                // Also decode the mutated payload directly through the typed
                // codec and the generic Message dispatcher.
                let payload = &mutated[4.min(mutated.len())..];
                let _ = typed_decode(frame.msg_type, payload);
                let direct = Frame {
                    msg_type: frame.msg_type,
                    payload: payload.to_vec(),
                };
                if let Ok(message) = Message::from_frame(&direct) {
                    let _ = message.to_frame().unwrap();
                }
            }
        }
    }
}

#[test]
fn random_raw_bytes_never_panic_in_frame_buffer() {
    let mut rng = Rng::new(0x9e37_79b9_7f4a_7c15);
    for _ in 0..400 {
        let chunk_count = 1 + rng.next_usize(6);
        let mut fb = FrameBuffer::new();
        for _ in 0..chunk_count {
            let chunk = rng.bytes(24);

            // Sometimes inject crafted length words (valid, boundary, huge).
            let chunk = match rng.next_usize(8) {
                0 => {
                    let mut v = (0x0800_0000u32 | 0x4c_4b40).to_le_bytes().to_vec();
                    v.extend_from_slice(&rng.bytes(8));
                    v
                }
                1 => {
                    let mut v = (0x0800_0000u32 | 0x4c_4b41).to_le_bytes().to_vec();
                    v.extend_from_slice(&rng.bytes(8));
                    v
                }
                2 => {
                    let mut v = (0x0100_0000u32 | rng.next_u32() & 0x00ff_ffff)
                        .to_le_bytes()
                        .to_vec();
                    v.extend_from_slice(&rng.bytes(8));
                    v
                }
                3 => vec![0u8; rng.next_usize(4)],
                _ => chunk,
            };

            if fb.push(&chunk).is_ok() {
                while let Ok(Some(frame)) = fb.pop_frame() {
                    if let Ok(message) = Message::from_frame(&frame) {
                        let reencoded = message.to_frame().unwrap();
                        let encoded = reencoded.encode().unwrap();
                        assert!(encoded.len() <= MAX_FRAME_LEN);
                        assert!(encoded.len() >= 4);
                    }
                }
            }
            // Bound memory across cases: once the buffer holds a big partial
            // frame, try more chunks only until a sane bound, then stop.
            if fb.buffered_len() > 256 * 1024 {
                break;
            }
        }
        let _ = fb.clone().finish();
        fb.clear();
        assert!(fb.is_empty());
        assert!(!fb.is_failed());
    }
}

#[test]
fn random_frames_and_payloads_never_panic() {
    let mut rng = Rng::new(0x1234_5678_9abc_def0);
    for _ in 0..5000 {
        let msg_type = match rng.next_usize(4) {
            0 | 1 => u8::try_from(rng.next_u32() & 0x1f).unwrap_or(0),
            _ => u8::try_from(rng.next_u32() & 0xff).unwrap_or(0),
        };
        let payload_len = match rng.next_usize(10) {
            0 => rng.next_usize(300),
            1 => 8 + rng.next_usize(4),
            2 => 12 + rng.next_usize(4),
            3 => 0x100 + rng.next_usize(16),
            4 => 0x108,
            _ => rng.next_usize(80),
        };
        let mut payload = rng.bytes(payload_len);
        // Occasionally craft plausible counts or headers inside the payload.
        if payload.len() >= 8 && rng.next_usize(3) == 0 {
            let count = match rng.next_usize(5) {
                0 => 0u32,
                1 => 1,
                2 => 2,
                3 => rng.next_u32(),
                _ => u32::MAX,
            };
            payload[..4].copy_from_slice(&rng.next_u32().to_le_bytes());
            payload[4..8].copy_from_slice(&count.to_le_bytes());
        }
        let Ok(frame) = Frame::new(msg_type, payload) else {
            continue;
        };
        if let Ok(message) = Message::from_frame(&frame) {
            let reencoded = message.to_frame().unwrap();
            let encoded = reencoded.encode().unwrap();
            assert_eq!(encoded.len(), reencoded.total_len());
            assert!(encoded.len() >= 4 && encoded.len() <= MAX_FRAME_LEN);

            // Feed the re-encoded frame through FrameBuffer and decode again.
            let mut fb = FrameBuffer::new();
            let split = rng.next_usize(encoded.len() + 1);
            fb.push(&encoded[..split]).unwrap();
            if split < encoded.len() {
                fb.push(&encoded[split..]).unwrap();
            }
            let popped = fb.pop_frame().unwrap().unwrap();
            assert_eq!(popped, reencoded);
            fb.finish().unwrap();
            let again = Message::from_frame(&popped).unwrap();
            // Second decode always succeeds and re-encodes to the same bytes
            // (canonical form), even when the first decode was an unknown or
            // legacy frame.
            assert_eq!(again.encode().unwrap(), encoded);
        }
    }
}

#[test]
fn crafted_huge_counts_and_oversized_lengths_are_rejected_fast() {
    // 0x0a with count = u32::MAX and minimal payload.
    let mut payload = 0u32.to_le_bytes().to_vec();
    payload.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        FormatList::from_payload(&payload),
        Err(ProtoError::CountOutOfRange { .. })
    ));

    // 0x18 with count = u32::MAX and minimal payload (count is the first
    // dword, currentIdx the second).
    let mut payload = u32::MAX.to_le_bytes().to_vec();
    payload.extend_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        CameraList::from_payload(&payload),
        Err(ProtoError::CountOutOfRange { .. })
    ));

    // Near-overflow counts for both strides: count * 12 and count * 256 fit in
    // u64 for u32 counts, so the check must compare against available bytes.
    for count in [u32::MAX, u32::MAX / 12 + 1, 0x4000_0000] {
        let mut p = vec![0u8; 8];
        p[4..8].copy_from_slice(&count.to_le_bytes());
        assert!(FormatList::from_payload(&p).is_err());
    }
    for count in [u32::MAX, u32::MAX / 256 + 1, 0x0100_0000] {
        let mut p = vec![0u8; 8];
        p[0..4].copy_from_slice(&count.to_le_bytes());
        assert!(CameraList::from_payload(&p).is_err());
    }

    // Direct from_payload on slices above the maximum frame payload must fail
    // before doing any work (and without copying the input).
    let too_big = vec![0u8; MAX_FRAME_PAYLOAD_LEN + 1];
    assert!(matches!(
        DeviceBlock::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        AudioFrame::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        VideoFrame::from_payload(&too_big),
        Err(ProtoError::VideoPayloadTooLarge { .. })
    ));
    assert!(matches!(
        FormatList::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        CameraList::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        Diagnostic::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        TimingAck::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        Challenge::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        FocusPoint::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        FocusDistance::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));
    assert!(matches!(
        StatusIndicator::from_payload(&too_big),
        Err(ProtoError::FrameTooLong { .. })
    ));

    // FrameBuffer must reject a header for 0x4c4b41 immediately.
    let mut fb = FrameBuffer::new();
    assert!(fb.push(&0x084c_4b41u32.to_le_bytes()).is_err());
    assert!(fb.is_failed());
    assert_eq!(fb.buffered_len(), 0);
}

#[test]
fn deterministic_prng_sanity() {
    // The fuzz tests rely on a well-behaved deterministic generator.
    let mut a = Rng::new(1);
    let mut b = Rng::new(1);
    for _ in 0..10 {
        assert_eq!(a.next_u64(), b.next_u64());
    }
    let mut r = Rng::new(7);
    let mut saw_zero = false;
    let mut saw_nonzero = false;
    for _ in 0..100 {
        let v = r.next_u64();
        if v == 0 {
            saw_zero = true;
        } else {
            saw_nonzero = true;
        }
    }
    assert!(saw_nonzero);
    let _ = saw_zero;
}
