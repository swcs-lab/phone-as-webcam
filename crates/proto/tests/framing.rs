//! Framing, header, and streaming `FrameBuffer` tests.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use phone_as_webcam_proto::{
    Frame,
    FrameBuffer,
    FrameHeader,
    Message,
    ProtoError,
    HEADER_LEN,
    MAX_FRAME_LEN,
    MAX_FRAME_PAYLOAD_LEN,
    MAX_VIDEO_PAYLOAD,
    MIN_FRAME_LEN,
    MSG_AUDIO,
    MSG_VIDEO,
};

#[test]
fn constants_match_spec() {
    assert_eq!(HEADER_LEN, 4);
    assert_eq!(MIN_FRAME_LEN, 4);
    assert_eq!(MAX_FRAME_LEN, 0x4c_4b40);
    assert_eq!(MAX_FRAME_LEN, 5_000_000);
    assert_eq!(MAX_FRAME_PAYLOAD_LEN, 0x4c_4b3c);
    assert_eq!(MAX_VIDEO_PAYLOAD, 0x4c_4b38);
    // Total video frame = 4 header + 4 pts + access unit.
    assert_eq!(MAX_VIDEO_PAYLOAD + 8, MAX_FRAME_LEN);
    assert_eq!(MAX_FRAME_PAYLOAD_LEN, MAX_FRAME_LEN - HEADER_LEN);
}

#[test]
fn header_golden_encoding() {
    // Device block frame: type 0x01, total 0x118 -> word 0x01000118.
    let header = FrameHeader::new(0x01, 0x114).unwrap();
    assert_eq!(header.msg_type(), 0x01);
    assert_eq!(header.total_len(), 0x118);
    assert_eq!(header.payload_len(), 0x114);
    assert_eq!(header.to_u32(), 0x0100_0118);
    assert_eq!(header.encode(), [0x18, 0x01, 0x00, 0x01]);
    assert_eq!(
        FrameHeader::parse([0x18, 0x01, 0x00, 0x01]).unwrap(),
        header
    );
    assert_eq!(FrameHeader::from_u32(0x0100_0118).unwrap(), header);

    // Header-only type 0x04: 0x04000004.
    let empty = FrameHeader::new(0x04, 0).unwrap();
    assert_eq!(empty.to_u32(), 0x0400_0004);
    assert_eq!(empty.encode(), [0x04, 0x00, 0x00, 0x04]);

    // High type byte does not bleed into length bits.
    let high = FrameHeader::new(0xff, 0).unwrap();
    assert_eq!(high.to_u32(), 0xff00_0004);
    assert_eq!(FrameHeader::from_u32(0xff00_0004).unwrap(), high);

    // Timing ack: type 0x09, total 16.
    let timing = FrameHeader::new(0x09, 12).unwrap();
    assert_eq!(timing.to_u32(), 0x0900_0010);
}

#[test]
fn header_length_boundaries() {
    // 4 is the minimum accepted length; 3 and 0 are rejected.
    assert!(FrameHeader::from_u32(0xff00_0004).is_ok());
    for len in 0u32..4 {
        let word = 0x0100_0000 | len;
        assert_eq!(
            FrameHeader::from_u32(word).unwrap_err(),
            ProtoError::FrameTooShort { len: len as usize }
        );
    }

    // 0x4c4b40 is accepted; 0x4c4b41 is the first rejected length.
    let max = FrameHeader::from_u32(0x084c_4b40).unwrap();
    assert_eq!(max.msg_type(), 0x08);
    assert_eq!(max.total_len(), 0x4c_4b40);
    assert_eq!(max.payload_len(), MAX_FRAME_PAYLOAD_LEN);
    assert_eq!(max.to_u32(), 0x084c_4b40);

    let over = FrameHeader::from_u32(0x084c_4b41).unwrap_err();
    assert_eq!(over, ProtoError::FrameTooLong { len: 0x4c_4b41 });
    // The largest 24-bit length is also rejected.
    assert_eq!(
        FrameHeader::from_u32(0x00ff_ffff).unwrap_err(),
        ProtoError::FrameTooLong { len: 0x00ff_ffff }
    );
}

#[test]
fn frame_encode_decode() {
    let frame = Frame::new(0x04, vec![]).unwrap();
    assert_eq!(frame.encode().unwrap(), vec![0x04, 0x00, 0x00, 0x04]);
    assert_eq!(frame.total_len(), 4);

    let frame = Frame::new(0x10, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 12);
    assert_eq!(bytes[..4], [0x0c, 0x00, 0x00, 0x10]);
    assert_eq!(&bytes[4..], &[1, 2, 3, 4, 5, 6, 7, 8]);

    let mut buf = FrameBuffer::new();
    buf.push(&bytes).unwrap();
    let decoded = buf.pop_frame().unwrap().unwrap();
    assert_eq!(decoded, frame);
    assert!(buf.pop_frame().unwrap().is_none());
    buf.finish().unwrap();
}

#[test]
fn frame_payload_max_boundaries() {
    // Payload at MAX_FRAME_PAYLOAD_LEN is accepted, one more byte is rejected.
    let max_payload = vec![0u8; MAX_FRAME_PAYLOAD_LEN];
    let frame = Frame::new(0x08, max_payload).unwrap();
    assert_eq!(frame.total_len(), MAX_FRAME_LEN);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), MAX_FRAME_LEN);
    assert_eq!(
        &bytes[..4],
        &(0x084c_4b40u32).to_le_bytes(),
        "max frame header must be 0x084c4b40"
    );

    let too_big = vec![0u8; MAX_FRAME_PAYLOAD_LEN + 1];
    assert_eq!(
        Frame::new(0x08, too_big.clone()).unwrap_err(),
        ProtoError::FrameTooLong {
            len: MAX_FRAME_LEN + 1
        }
    );

    // Direct struct construction bypasses `new`, but encoding and header
    // computation still reject the oversized frame.
    let direct = Frame {
        msg_type: 0x08,
        payload: too_big,
    };
    assert_eq!(
        direct.header().unwrap_err(),
        ProtoError::FrameTooLong {
            len: MAX_FRAME_LEN + 1
        }
    );
    assert_eq!(
        direct.encode().unwrap_err(),
        ProtoError::FrameTooLong {
            len: MAX_FRAME_LEN + 1
        }
    );
    let mut out = vec![0xaa];
    assert!(direct.encode_into(&mut out).is_err());
    assert_eq!(out, vec![0xaa], "failed encode_into must not append");
}

#[test]
fn frame_buffer_handles_multiple_frames_in_one_chunk() {
    let f1 = Frame::new(0x01, vec![]).unwrap().encode().unwrap();
    let f2 = Frame::new(0x0a, (0..40).collect())
        .unwrap()
        .encode()
        .unwrap();
    let f3 = Frame::new(0x08, (0..9).collect())
        .unwrap()
        .encode()
        .unwrap();

    let mut stream = Vec::new();
    stream.extend_from_slice(&f1);
    stream.extend_from_slice(&f2);
    stream.extend_from_slice(&f3);

    let mut buf = FrameBuffer::new();
    buf.push(&stream).unwrap();
    assert_eq!(buf.buffered_len(), stream.len());
    let mut frames = Vec::new();
    while let Some(frame) = buf.pop_frame().unwrap() {
        frames.push(frame);
    }
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0], Frame::new(0x01, vec![]).unwrap());
    assert_eq!(frames[1], Frame::new(0x0a, (0..40).collect()).unwrap());
    assert_eq!(frames[2], Frame::new(0x08, (0..9).collect()).unwrap());
    assert!(buf.is_empty());
    assert_eq!(buf.buffered_len(), 0);
    buf.finish().unwrap();
}

#[test]
fn frame_buffer_byte_by_byte_and_arbitrary_splits() {
    let frames = vec![
        Frame::new(0x0d, vec![]).unwrap(),
        Frame::new(0x10, vec![0xde, 0xad, 0xbe, 0xef]).unwrap(),
        Frame::new(0x07, vec![0; 4]).unwrap(),
        Frame::new(0xff, (0..=255u8).collect()).unwrap(),
    ];
    let mut stream = Vec::new();
    for frame in &frames {
        stream.extend(frame.encode().unwrap());
    }

    // One byte at a time.
    let mut buf = FrameBuffer::new();
    let mut decoded = Vec::new();
    for byte in &stream {
        buf.push(&[*byte]).unwrap();
        while let Some(frame) = buf.pop_frame().unwrap() {
            decoded.push(frame);
        }
    }
    assert_eq!(decoded, frames);
    assert!(buf.is_empty());
    buf.finish().unwrap();

    // Odd chunk sizes.
    for chunk_size in [2usize, 3, 5, 7, 13] {
        let mut buf = FrameBuffer::new();
        let mut decoded = Vec::new();
        for chunk in stream.chunks(chunk_size) {
            buf.push(chunk).unwrap();
            while let Some(frame) = buf.pop_frame().unwrap() {
                decoded.push(frame);
            }
        }
        assert_eq!(decoded, frames, "chunk size {chunk_size}");
        buf.finish().unwrap();
    }
}

#[test]
fn frame_buffer_rejects_invalid_header_at_first_chunk() {
    // 0x4c4b41 total length (type 0x08) is rejected.
    let bad = 0x084c_4b41u32.to_le_bytes();
    let mut buf = FrameBuffer::new();
    assert_eq!(
        buf.push(&bad).unwrap_err(),
        ProtoError::FrameTooLong { len: 0x4c_4b41 }
    );
    assert!(buf.is_failed());
    assert_eq!(buf.buffered_len(), 0);
    // Stays poisoned, returning the same error, until clear().
    assert_eq!(
        buf.push(&bad).unwrap_err(),
        ProtoError::FrameTooLong { len: 0x4c_4b41 }
    );
    assert!(buf.pop_frame().is_err());
    buf.clear();
    assert!(!buf.is_failed());

    // Length below 4 is rejected.
    let mut buf = FrameBuffer::new();
    for len in 0u32..4 {
        buf.clear();
        let bad = (0x0200_0000u32 | len).to_le_bytes();
        assert_eq!(
            buf.push(&bad).unwrap_err(),
            ProtoError::FrameTooShort { len: len as usize }
        );
        assert_eq!(buf.buffered_len(), 0);
        assert!(buf.is_failed());
    }
}

#[test]
fn frame_buffer_rejects_invalid_header_split_across_chunks() {
    // First two bytes of an invalid header, then the rest.
    let bad = [0x41u8, 0x4b, 0x4c, 0x08]; // 0x084c4b41
    let mut buf = FrameBuffer::new();
    buf.push(&bad[..2]).unwrap();
    assert_eq!(buf.buffered_len(), 2);
    assert_eq!(
        buf.push(&bad[2..]).unwrap_err(),
        ProtoError::FrameTooLong { len: 0x4c_4b41 }
    );
    assert_eq!(buf.buffered_len(), 0, "invalid prefix must be discarded");
    assert!(buf.is_failed());
}

#[test]
fn frame_buffer_accepts_max_frame_and_rejects_invalid_after_valid() {
    // Build the exact maximum-length video frame: pts(4) + 0x4c4b38 bytes.
    let mut payload = Vec::with_capacity(MAX_FRAME_PAYLOAD_LEN);
    payload.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
    payload.resize(MAX_FRAME_PAYLOAD_LEN, 0x5a);
    let frame = Frame::new(0x08, payload).unwrap();
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), MAX_FRAME_LEN);
    assert_eq!(bytes[..4], [0x40, 0x4b, 0x4c, 0x08]);

    let mut buf = FrameBuffer::new();
    // Only the header first: nothing is allocated based on declared length and
    // no frame is produced yet.
    buf.push(&bytes[..4]).unwrap();
    assert_eq!(buf.buffered_len(), 4);
    assert!(buf.pop_frame().unwrap().is_none());
    // Now the rest in two chunks.
    let mid = bytes.len() / 2;
    buf.push(&bytes[4..mid]).unwrap();
    assert!(buf.pop_frame().unwrap().is_none());
    buf.push(&bytes[mid..]).unwrap();
    let decoded = buf.pop_frame().unwrap().unwrap();
    assert_eq!(decoded.msg_type, 0x08);
    assert_eq!(decoded.payload.len(), MAX_FRAME_PAYLOAD_LEN);
    assert_eq!(decoded, frame);
    buf.finish().unwrap();

    // A valid small frame followed by an invalid header in one chunk: the
    // first frame pops, the second pop reports the bad header and poisons.
    let small = Frame::new(0x04, vec![]).unwrap().encode().unwrap();
    let mut combined = small.clone();
    combined.extend_from_slice(&0x084c_4b41u32.to_le_bytes());
    combined.extend_from_slice(&[0; 8]);
    let mut buf = FrameBuffer::new();
    buf.push(&combined).unwrap();
    assert_eq!(
        buf.pop_frame().unwrap().unwrap(),
        Frame::new(0x04, vec![]).unwrap()
    );
    assert_eq!(
        buf.pop_frame().unwrap_err(),
        ProtoError::FrameTooLong { len: 0x4c_4b41 }
    );
    assert!(buf.is_failed());
    buf.clear();
    buf.push(&small).unwrap();
    assert!(buf.pop_frame().unwrap().is_some());
}

#[test]
fn frame_buffer_truncation_and_eof() {
    // Empty stream finishes cleanly.
    FrameBuffer::new().finish().unwrap();

    // Header declares a frame but only header bytes (or fewer) arrived.
    let mut buf = FrameBuffer::new();
    buf.push(&[0x10, 0x00, 0x00, 0x04]).unwrap(); // total 0x10, only 4 present
    assert!(buf.pop_frame().unwrap().is_none());
    assert_eq!(
        buf.clone().finish().unwrap_err(),
        ProtoError::Truncated {
            expected: 0x10,
            actual: 4
        }
    );
    buf.push(&[1, 2, 3]).unwrap(); // 7 bytes total
    assert!(buf.pop_frame().unwrap().is_none());
    assert_eq!(
        buf.clone().finish().unwrap_err(),
        ProtoError::Truncated {
            expected: 0x10,
            actual: 7
        }
    );

    // Partial header at EOF (1..3 bytes).
    for n in 1..4usize {
        let mut buf = FrameBuffer::new();
        buf.push(&[0x10, 0x00, 0x00, 0x04][..n]).unwrap();
        assert_eq!(
            buf.finish().unwrap_err(),
            ProtoError::Truncated {
                expected: 4,
                actual: n
            }
        );
    }

    // Poisoned buffer keeps its original error in finish().
    let mut buf = FrameBuffer::new();
    assert!(buf.push(&[0x03, 0x00, 0x00, 0x02]).is_err());
    assert_eq!(
        buf.finish().unwrap_err(),
        ProtoError::FrameTooShort { len: 3 }
    );
}

#[test]
fn frame_buffer_declared_max_without_payload_does_not_complete() {
    let mut buf = FrameBuffer::new();
    buf.push(&0x084c_4b40u32.to_le_bytes()).unwrap();
    assert_eq!(buf.buffered_len(), 4);
    assert!(buf.pop_frame().unwrap().is_none());
    assert_eq!(
        buf.finish().unwrap_err(),
        ProtoError::Truncated {
            expected: MAX_FRAME_LEN,
            actual: 4
        }
    );
}

#[test]
fn frame_buffer_compaction_preserves_partial_frame() {
    // Frame 1 is larger than the 64 KiB compaction threshold; frame 2 is small
    // and split across two pushes so a partial frame remains after frame 1 is
    // popped, exercising the buffer compaction path.
    let frame1 = Frame::new(MSG_VIDEO, vec![0x5a; 70_000]).unwrap();
    // Use an ignored/unknown type (0x0d) so the 4-byte payload is unremarkable.
    let frame2 = Frame::new(0x0d, vec![0xaa, 0xbb, 0xcc, 0xdd]).unwrap();
    let bytes1 = frame1.encode().unwrap();
    let bytes2 = frame2.encode().unwrap();
    assert!(bytes1.len() > 64 * 1024);

    let mut fb = FrameBuffer::new();
    let mut combined = bytes1.clone();
    combined.extend_from_slice(&bytes2[..3]);
    fb.push(&combined).unwrap();
    assert_eq!(fb.buffered_len(), bytes1.len() + 3);

    let popped = fb.pop_frame().unwrap().unwrap();
    assert_eq!(popped, frame1);
    assert_eq!(
        fb.buffered_len(),
        3,
        "only the 3-byte partial header remains"
    );
    assert!(fb.pop_frame().unwrap().is_none());

    fb.push(&bytes2[3..]).unwrap();
    assert_eq!(fb.pop_frame().unwrap().unwrap(), frame2);
    assert!(fb.is_empty());
    fb.finish().unwrap();
}

#[test]
fn short_media_frames_total_4_to_7_decode_as_payload_too_short() {
    // Total lengths 4..=7 are valid frames for any type; 0x07/0x08 require a
    // payload of at least 4 bytes (total 8), so the framing layer yields them
    // and the typed decoder reports PayloadTooShort.
    for msg_type in [MSG_AUDIO, MSG_VIDEO] {
        for total in 4usize..=8 {
            let payload = vec![0u8; total - 4];
            let frame = Frame::new(msg_type, payload).unwrap();
            let bytes = frame.encode().unwrap();
            assert_eq!(bytes.len(), total);
            let mut fb = FrameBuffer::new();
            fb.push(&bytes).unwrap();
            let popped = fb.pop_frame().unwrap().unwrap();
            fb.finish().unwrap();
            assert_eq!(popped, frame);
            match Message::from_frame(&popped) {
                Ok(_) => assert_eq!(
                    total, 8,
                    "payload of 4 bytes is the minimum valid media payload"
                ),
                Err(err) => {
                    assert!(total < 8);
                    assert_eq!(
                        err,
                        ProtoError::PayloadTooShort {
                            msg_type,
                            min: 4,
                            actual: total - 4
                        }
                    );
                }
            }
        }
    }
}

#[test]
fn frame_buffer_empty_chunks_are_noops() {
    let mut buf = FrameBuffer::new();
    buf.push(&[]).unwrap();
    assert!(buf.is_empty());
    let frame = Frame::new(0x06, vec![]).unwrap();
    let bytes = frame.encode().unwrap();
    buf.push(&bytes[..2]).unwrap();
    buf.push(&[]).unwrap();
    buf.push(&bytes[2..]).unwrap();
    assert_eq!(buf.pop_frame().unwrap().unwrap(), frame);
}
