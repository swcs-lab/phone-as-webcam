//! Golden-vector, round-trip, and rejection tests for every message codec.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::redundant_clone
)]

use phone_as_webcam_proto::{
    fnv1a64,
    passcode_hash,
    uid_from_hex,
    uid_to_hex,
    AudioFrame,
    CameraList,
    Challenge,
    Codec,
    DeviceBlock,
    Diagnostic,
    ExpBiasInfo,
    ExpTimeInfo,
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
    StatusColor,
    StatusIndicator,
    TimingAck,
    VideoFrame,
    WbInfo,
    ANDROID_CATEGORY,
    ANDROID_CONSTANT,
    CAMERA_NAME_LEN,
    DEVICE_BLOCK_LEN,
    DEVICE_BLOCK_PAYLOAD_LEN,
    DIAGNOSTIC_FRAME_LEN,
    DIAGNOSTIC_PAYLOAD_LEN,
    DIAGNOSTIC_TEXT_LEN,
    FLAG_AUDIO_AVAILABLE,
    FLAG_HEVC_ADVERTISED,
    FORMAT_ENTRY_LEN,
    FORMAT_LIST_HEADER_LEN,
    FORMAT_SELECT_PAYLOAD_LEN,
    HEADER_LEN,
    HOST_CONSTANTS_PAYLOAD_LEN,
    HOST_CONSTANT_A,
    HOST_CONSTANT_B,
    MAX_CAMERA_COUNT,
    MAX_FORMAT_COUNT,
    MAX_FRAME_LEN,
    MAX_FRAME_PAYLOAD_LEN,
    MAX_OPUS_PACKET_LEN,
    MAX_VIDEO_PAYLOAD,
    MSG_AUDIO,
    MSG_CAMERA_LIST,
    MSG_CHALLENGE,
    MSG_DEVICE_BLOCK,
    MSG_DIAGNOSTIC,
    MSG_EXP_BIAS_INFO,
    MSG_EXP_TIME_INFO,
    MSG_FORMAT_LIST,
    MSG_FORMAT_SELECT,
    MSG_HOST_CONSTANTS,
    MSG_ISO_INFO,
    MSG_STATUS_INDICATOR,
    MSG_TIMING_ACK,
    MSG_VIDEO,
    MSG_WB_INFO,
    STATUS_INDICATOR_PAYLOAD_LEN,
    TELEMETRY_PAYLOAD_LEN,
};

fn sample_uid() -> [u8; 16] {
    [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ]
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn f32_at(bytes: &[u8], offset: usize) -> f32 {
    f32::from_bits(u32_at(bytes, offset))
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

// ---------------------------------------------------------------------------
// 0x01 DeviceBlock
// ---------------------------------------------------------------------------

#[test]
fn device_block_golden_layout() {
    let block = DeviceBlock::android(sample_uid(), "Pixel 9");
    assert_eq!(block.category, ANDROID_CATEGORY);
    assert_eq!(block.constant, ANDROID_CONSTANT);

    let frame = block.to_frame().unwrap();
    assert_eq!(frame.msg_type, 0x01);
    assert_eq!(frame.payload.len(), DEVICE_BLOCK_PAYLOAD_LEN);
    assert_eq!(frame.payload.len(), 0x114);

    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), DEVICE_BLOCK_LEN);
    assert_eq!(bytes.len(), 0x118);
    assert_eq!(&bytes[..4], &[0x18, 0x01, 0x00, 0x01]);
    assert_eq!(u32_at(&bytes, 0), 0x0100_0118);

    // Absolute offsets in the full block.
    assert_eq!(&bytes[0x04..0x14], &sample_uid());
    assert_eq!(u16_at(&bytes, 0x14), 2);
    assert_eq!(u16_at(&bytes, 0x16), 2);
    assert_eq!(&bytes[0x18..0x20], b"Pixel 9\0");
    assert!(bytes[0x18 + 7..0x118].iter().all(|&b| b == 0));

    // Payload-relative offsets.
    let p = &frame.payload;
    assert_eq!(&p[0..16], &sample_uid());
    assert_eq!(u16_at(p, 0x10), 2);
    assert_eq!(u16_at(p, 0x12), 2);
    assert_eq!(&p[0x14..0x1c], b"Pixel 9\0");
    assert_eq!(frame.total_len(), 0x118);

    assert_eq!(DeviceBlock::from_frame(&frame).unwrap(), block);
    assert_eq!(DeviceBlock::from_payload(&frame.payload).unwrap(), block);
    assert_eq!(DeviceBlock::from_block(&bytes).unwrap(), block);

    // Raw block encoder emits the exact same bytes.
    assert_eq!(block.to_block(), bytes.as_slice());
    assert_eq!(u32_at(&block.to_block(), 0), 0x0100_0118);
    assert_eq!(&block.to_block()[..4], &[0x18, 0x01, 0x00, 0x01]);
}

#[test]
fn device_block_accepts_longer_frames_and_trailing_bytes() {
    let block = DeviceBlock::new(sample_uid(), 7, 0x1234, "Dev");
    let mut payload = block.to_payload().unwrap();
    payload.extend_from_slice(&[0xaa; 20]);
    let longer = DeviceBlock::from_payload(&payload).unwrap();
    assert_eq!(longer, block);

    // Total frame > 0x118 is accepted (frame + payload >= 0x114).
    let frame = Frame::new(0x01, payload).unwrap();
    assert_eq!(frame.total_len(), 0x118 + 20);
    assert_eq!(DeviceBlock::from_frame(&frame).unwrap(), block);

    // Raw block with trailing bytes and header total_len >= 0x118 accepted.
    let mut raw = block.to_block().to_vec();
    raw.extend_from_slice(&[0x11; 0x118]);
    assert_eq!(DeviceBlock::from_block(&raw).unwrap(), block);

    // Header total_len larger than 0x118 but type 1 is still accepted by the
    // documented UDP checks as long as at least 0x118 bytes are present.
    let mut raw = block.to_block();
    raw[..4].copy_from_slice(&0x0100_0120u32.to_le_bytes());
    assert_eq!(DeviceBlock::from_block(&raw).unwrap(), block);
}

#[test]
fn device_block_rejections() {
    let block = DeviceBlock::android(sample_uid(), "Dev");
    let payload = block.to_payload().unwrap();

    // Payload below 0x114 (frame total below 0x118) rejected.
    for cut in [0usize, 1, 15, 16, 0x113] {
        assert_eq!(
            DeviceBlock::from_payload(&payload[..cut]).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadTooShort {
                msg_type: MSG_DEVICE_BLOCK,
                min: 0x114,
                actual: cut
            },
            "cut {cut}"
        );
    }
    let frame = Frame::new(0x01, payload[..0x113].to_vec()).unwrap();
    assert!(DeviceBlock::from_frame(&frame).is_err());

    // Wrong message type.
    let wrong = Frame::new(0x08, payload.clone()).unwrap();
    assert_eq!(
        DeviceBlock::from_frame(&wrong).unwrap_err(),
        phone_as_webcam_proto::ProtoError::UnexpectedMessageType {
            expected: 0x01,
            actual: 0x08
        }
    );

    // Raw block: too short.
    let bytes = block.to_block();
    assert_eq!(
        DeviceBlock::from_block(&bytes[..0x117]).unwrap_err(),
        phone_as_webcam_proto::ProtoError::Truncated {
            expected: 0x118,
            actual: 0x117
        }
    );
    assert!(DeviceBlock::from_block(&[]).is_err());

    // Raw block: wrong type.
    let mut wrong_type = bytes;
    wrong_type[3] = 0x02;
    // Header word changes type to 0x02 with length 0x118.
    assert_eq!(
        DeviceBlock::from_block(&wrong_type).unwrap_err(),
        phone_as_webcam_proto::ProtoError::UnexpectedMessageType {
            expected: 0x01,
            actual: 0x02
        }
    );
    // Wrong type byte only affects type; length stays 0x118.
    assert_eq!(u32_at(&wrong_type, 0), 0x0200_0118);

    // Raw block: header declares a total length below 0x118.
    let mut short_header = bytes;
    short_header[..4].copy_from_slice(&0x0100_0117u32.to_le_bytes());
    assert_eq!(
        DeviceBlock::from_block(&short_header).unwrap_err(),
        phone_as_webcam_proto::ProtoError::PayloadTooShort {
            msg_type: MSG_DEVICE_BLOCK,
            min: 0x114,
            actual: 0x113
        }
    );

    // Raw block: header declares an oversized frame length.
    let mut huge_header = bytes;
    huge_header[..4].copy_from_slice(&0x01ff_ffffu32.to_le_bytes());
    assert!(matches!(
        DeviceBlock::from_block(&huge_header),
        Err(phone_as_webcam_proto::ProtoError::FrameTooLong { .. })
    ));

    // Raw block: length field below 4 is rejected by header validation.
    let mut tiny_header = bytes;
    tiny_header[..4].copy_from_slice(&0x0100_0003u32.to_le_bytes());
    assert_eq!(
        DeviceBlock::from_block(&tiny_header).unwrap_err(),
        phone_as_webcam_proto::ProtoError::FrameTooShort { len: 3 }
    );
}

#[test]
fn device_block_name_slot_rules() {
    // Decode name without any NUL terminator: full 0x100 bytes are the name.
    let mut payload = vec![0u8; DEVICE_BLOCK_PAYLOAD_LEN];
    payload[0x14..0x114].fill(b'A');
    let decoded = DeviceBlock::from_payload(&payload).unwrap();
    assert_eq!(decoded.name.len(), 0x100);
    assert!(decoded.name.bytes().all(|b| b == b'A'));

    // Encode truncates to at most 255 bytes and always leaves a trailing NUL.
    let long = DeviceBlock::android(sample_uid(), "x".repeat(300));
    let encoded = long.to_payload().unwrap();
    assert_eq!(encoded.len(), 0x114);
    assert_eq!(encoded[0x14 + 255], 0);
    assert!(encoded[0x14..0x14 + 255].iter().all(|&b| b == b'x'));
    let roundtrip = DeviceBlock::from_payload(&encoded).unwrap();
    assert_eq!(roundtrip.name, "x".repeat(255));

    // Multibyte UTF-8 truncation happens on a character boundary: 200 x 'é'
    // (400 bytes) truncates to 127 characters (254 bytes) + NUL(s).
    let long_utf8 = DeviceBlock::android(sample_uid(), "é".repeat(200));
    let encoded = long_utf8.to_payload().unwrap();
    let slot = &encoded[0x14..0x114];
    assert_eq!(slot[254], 0);
    assert_eq!(slot[255], 0);
    let roundtrip = DeviceBlock::from_payload(&encoded).unwrap();
    assert_eq!(roundtrip.name, "é".repeat(127));
    assert!(roundtrip.name.is_char_boundary(roundtrip.name.len()));

    // 255 ASCII bytes fit with a trailing NUL; 256 bytes truncate to 255.
    let exact = DeviceBlock::android(sample_uid(), "y".repeat(255));
    let encoded = exact.to_payload().unwrap();
    assert_eq!(encoded[0x14 + 254], b'y');
    assert_eq!(encoded[0x14 + 255], 0);
    assert_eq!(
        DeviceBlock::from_payload(&encoded).unwrap().name,
        "y".repeat(255)
    );

    // Embedded NUL stops decoding; bytes after it are ignored.
    let mut payload = vec![0u8; DEVICE_BLOCK_PAYLOAD_LEN];
    payload[0x14..0x14 + 6].copy_from_slice(b"Hi\0x\0y");
    assert_eq!(DeviceBlock::from_payload(&payload).unwrap().name, "Hi");

    // Invalid UTF-8 decodes lossily without panic.
    let mut payload = vec![0u8; DEVICE_BLOCK_PAYLOAD_LEN];
    payload[0x14] = 0xff;
    payload[0x15] = b'a';
    payload[0x16] = 0xfe;
    let name = DeviceBlock::from_payload(&payload).unwrap().name;
    assert_eq!(name, "\u{fffd}a\u{fffd}");

    // Empty name.
    let empty = DeviceBlock::android(sample_uid(), "");
    assert_eq!(
        empty.to_payload().unwrap()[0x14..]
            .iter()
            .filter(|&&b| b != 0)
            .count(),
        0
    );
    assert_eq!(
        DeviceBlock::from_payload(&empty.to_payload().unwrap())
            .unwrap()
            .name,
        ""
    );
}

#[test]
fn uid_hex_helpers() {
    let uid = sample_uid();
    let hex = uid_to_hex(&uid);
    assert_eq!(hex, "00112233445566778899AABBCCDDEEFF");
    assert_eq!(hex.len(), 32);
    assert_eq!(uid_from_hex(&hex).unwrap(), uid);
    assert_eq!(uid_from_hex(&hex.to_lowercase()).unwrap(), uid);
    assert_eq!(DeviceBlock::android(uid, "x").uid_hex(), hex);

    for bad in [
        "",
        "00",
        "00112233445566778899AABBCCDDEE",
        "00112233445566778899AABBCCDDEEFFF",
    ] {
        assert_eq!(
            uid_from_hex(bad).unwrap_err(),
            phone_as_webcam_proto::ProtoError::InvalidUidHex
        );
    }
    assert_eq!(
        uid_from_hex("00112233445566778899AABBCCDDEEFG").unwrap_err(),
        phone_as_webcam_proto::ProtoError::InvalidUidHex
    );
    assert_eq!(
        uid_from_hex("00112233445566778899AABBCCDDEEF\u{00e9}").unwrap_err(),
        phone_as_webcam_proto::ProtoError::InvalidUidHex
    );
}

// ---------------------------------------------------------------------------
// 0x07 Audio
// ---------------------------------------------------------------------------

#[test]
fn audio_golden_layout() {
    let audio = AudioFrame::new(vec![0xf8, 0xff, 0xfe]);
    assert_eq!(audio.reserved, 0);
    let frame = audio.to_frame().unwrap();
    assert_eq!(frame.msg_type, 0x07);
    assert_eq!(frame.payload.len(), 7);
    let bytes = frame.encode().unwrap();
    // Total = 4 + 4 + 3 = 11.
    assert_eq!(bytes.len(), 11);
    assert_eq!(&bytes[..4], &[0x0b, 0x00, 0x00, 0x07]);
    assert_eq!(u32_at(&bytes, 0), 0x0700_000b);
    assert_eq!(u32_at(&bytes, 4), 0, "reserved dword at absolute +4");
    assert_eq!(
        &bytes[8..],
        &[0xf8, 0xff, 0xfe],
        "Opus packet at absolute +8"
    );
    assert_eq!(AudioFrame::from_frame(&frame).unwrap(), audio);
    assert_eq!(AudioFrame::from_payload(&frame.payload).unwrap(), audio);
}

#[test]
fn audio_edge_cases() {
    // Minimum payload is 4 bytes (empty Opus packet, total 8).
    let empty = AudioFrame::new(Vec::new());
    let frame = empty.to_frame().unwrap();
    assert_eq!(frame.payload.len(), 4);
    assert_eq!(frame.encode().unwrap().len(), 8);
    assert_eq!(AudioFrame::from_payload(&[0, 0, 0, 0]).unwrap(), empty);

    for cut in 0..4usize {
        assert_eq!(
            AudioFrame::from_payload(&vec![0u8; cut]).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadTooShort {
                msg_type: MSG_AUDIO,
                min: 4,
                actual: cut
            }
        );
    }

    // Non-zero reserved dword is preserved, not rejected.
    let odd = AudioFrame::with_reserved(0xdead_beef, vec![1, 2]);
    let round = AudioFrame::from_payload(&odd.to_payload().unwrap()).unwrap();
    assert_eq!(round, odd);

    // Max frame payload (0x4c4b3c) => Opus bytes = 0x4c4b38.
    let max_opus = MAX_FRAME_PAYLOAD_LEN - 4;
    let frame = AudioFrame::new(vec![0u8; max_opus]).to_frame().unwrap();
    assert_eq!(frame.total_len(), MAX_FRAME_LEN);
    let too_big = AudioFrame::new(vec![0u8; max_opus + 1]);
    assert_eq!(
        too_big.to_payload().unwrap_err(),
        phone_as_webcam_proto::ProtoError::FrameTooLong {
            len: MAX_FRAME_LEN + 1
        }
    );

    // Protocol does not enforce the Android encoder's 0x1380 Opus bound.
    assert_eq!(MAX_OPUS_PACKET_LEN, 0x1380);
    let larger_than_encoder = AudioFrame::new(vec![0u8; MAX_OPUS_PACKET_LEN + 1]);
    assert!(larger_than_encoder.to_frame().is_ok());
}

// ---------------------------------------------------------------------------
// 0x08 Video
// ---------------------------------------------------------------------------

#[test]
fn video_golden_layout() {
    let video = VideoFrame::new(1.5_f32, vec![0x00, 0x00, 0x00, 0x01, 0x67]).unwrap();
    let frame = video.to_frame().unwrap();
    assert_eq!(frame.msg_type, 0x08);
    // payload = 4 (pts) + 5 (data) = 9; total = 13 (0x0d).
    assert_eq!(frame.payload.len(), 9);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 13);
    assert_eq!(&bytes[..4], &[0x0d, 0x00, 0x00, 0x08]);
    assert_eq!(u32_at(&bytes, 0), 0x0800_000d);
    assert_eq!(&bytes[4..8], &1.5f32.to_le_bytes());
    assert_eq!(f32_at(&bytes, 4), 1.5);
    assert_eq!(&bytes[8..], &[0x00, 0x00, 0x00, 0x01, 0x67]);
    assert_eq!(VideoFrame::from_frame(&frame).unwrap(), video);
    assert_eq!(VideoFrame::from_payload(&frame.payload).unwrap(), video);
}

#[test]
fn video_edge_cases_and_max_boundaries() {
    // Minimum payload is 4 (pts only, empty access unit, total 8).
    let empty = VideoFrame::new(-0.0_f32, Vec::new()).unwrap();
    let frame = empty.to_frame().unwrap();
    assert_eq!(frame.payload.len(), 4);
    let round = VideoFrame::from_frame(&frame).unwrap();
    assert_eq!(round.data.len(), 0);
    assert_eq!(round.pts_seconds.to_bits(), (-0.0_f32).to_bits());

    for cut in 0..4usize {
        assert_eq!(
            VideoFrame::from_payload(&vec![0u8; cut]).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadTooShort {
                msg_type: MSG_VIDEO,
                min: 4,
                actual: cut
            }
        );
    }

    // Maximum access unit: 0x4c4b38 bytes -> payload 0x4c4b3c, total 0x4c4b40.
    let mut max_data = vec![0u8; MAX_VIDEO_PAYLOAD];
    max_data[0] = 0x11;
    max_data[MAX_VIDEO_PAYLOAD - 1] = 0x22;
    let video = VideoFrame::new(12.25_f32, max_data).unwrap();
    let frame = video.to_frame().unwrap();
    assert_eq!(frame.payload.len(), MAX_FRAME_PAYLOAD_LEN);
    assert_eq!(frame.total_len(), MAX_FRAME_LEN);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), MAX_FRAME_LEN);
    assert_eq!(u32_at(&bytes, 0), 0x084c_4b40);
    assert_eq!(&bytes[4..8], &12.25f32.to_le_bytes());
    let decoded = VideoFrame::from_payload(&frame.payload).unwrap();
    assert_eq!(decoded.pts_seconds, 12.25);
    assert_eq!(decoded.data.len(), MAX_VIDEO_PAYLOAD);
    assert_eq!(decoded.data[0], 0x11);
    assert_eq!(decoded.data[MAX_VIDEO_PAYLOAD - 1], 0x22);

    // One byte more is rejected everywhere.
    assert_eq!(
        VideoFrame::new(0.0, vec![0u8; MAX_VIDEO_PAYLOAD + 1]).unwrap_err(),
        phone_as_webcam_proto::ProtoError::VideoPayloadTooLarge {
            len: MAX_VIDEO_PAYLOAD + 1
        }
    );
    let mut over_payload = vec![0u8; 4];
    over_payload.resize(4 + MAX_VIDEO_PAYLOAD + 1, 0);
    assert_eq!(
        VideoFrame::from_payload(&over_payload).unwrap_err(),
        phone_as_webcam_proto::ProtoError::VideoPayloadTooLarge {
            len: MAX_VIDEO_PAYLOAD + 1
        }
    );
    let direct = VideoFrame {
        pts_seconds: 0.0,
        data: vec![0u8; MAX_VIDEO_PAYLOAD + 1],
    };
    assert_eq!(
        direct.to_payload().unwrap_err(),
        phone_as_webcam_proto::ProtoError::VideoPayloadTooLarge {
            len: MAX_VIDEO_PAYLOAD + 1
        }
    );

    // Total 0x4c4b41 (access unit 0x4c4b39) is rejected; the generic Frame
    // layer also rejects it.
    let over_frame_payload = vec![0u8; MAX_FRAME_PAYLOAD_LEN + 1];
    assert_eq!(
        Frame::new(0x08, over_frame_payload).unwrap_err(),
        phone_as_webcam_proto::ProtoError::FrameTooLong {
            len: MAX_FRAME_LEN + 1
        }
    );

    // NaN timestamp bits are preserved verbatim.
    let nan_video = VideoFrame::new(f32::from_bits(0x7fc0_1234), vec![1]).unwrap();
    let round = VideoFrame::from_payload(&nan_video.to_payload().unwrap()).unwrap();
    assert_eq!(round.pts_seconds.to_bits(), 0x7fc0_1234);
}

// ---------------------------------------------------------------------------
// 0x09 TimingAck
// ---------------------------------------------------------------------------

#[test]
fn timing_ack_golden_layout() {
    let ack = TimingAck::new(1.0, 0.25, 0.5);
    let frame = ack.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_TIMING_ACK);
    assert_eq!(frame.payload.len(), 12);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 16);
    assert_eq!(&bytes[..4], &[0x10, 0x00, 0x00, 0x09]);
    assert_eq!(u32_at(&bytes, 0), 0x0900_0010);
    assert_eq!(f32_at(&bytes, 4), 1.0);
    assert_eq!(f32_at(&bytes, 8), 0.25);
    assert_eq!(f32_at(&bytes, 12), 0.5);
    assert_eq!(TimingAck::from_frame(&frame).unwrap(), ack);
    assert_eq!(TimingAck::from_payload(&frame.payload).unwrap(), ack);
}

#[test]
fn timing_ack_length_is_exact() {
    for payload in [vec![], vec![0; 8], vec![0; 11], vec![0; 13], vec![0; 16]] {
        let expected_len = payload.len();
        assert_eq!(
            TimingAck::from_payload(&payload).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadLength {
                msg_type: MSG_TIMING_ACK,
                expected: 12,
                actual: expected_len
            }
        );
    }
}

// ---------------------------------------------------------------------------
// 0x0a FormatList
// ---------------------------------------------------------------------------

#[test]
fn format_list_golden_layout() {
    let list = FormatList::new(
        FLAG_AUDIO_AVAILABLE | FLAG_HEVC_ADVERTISED,
        vec![
            FormatEntry::new(1280, 720, 30.0),
            FormatEntry::new(1920, 1080, 60.0),
        ],
    );
    assert!(list.audio_available());
    assert!(list.hevc_advertised());
    let frame = list.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_FORMAT_LIST);
    // payload = 8 + 2*12 = 32; total = 36 = 0x24.
    assert_eq!(frame.payload.len(), 32);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 36);
    assert_eq!(&bytes[..4], &[0x24, 0x00, 0x00, 0x0a]);
    assert_eq!(u32_at(&bytes, 0), 0x0a00_0024);
    // Absolute offsets: +4 flags, +8 count, +12 entries.
    assert_eq!(u32_at(&bytes, 4), 0x0001_0001);
    assert_eq!(u32_at(&bytes, 8), 2);
    assert_eq!(u32_at(&bytes, 12), 1280);
    assert_eq!(u32_at(&bytes, 16), 720);
    assert_eq!(f32_at(&bytes, 20), 30.0);
    assert_eq!(u32_at(&bytes, 24), 1920);
    assert_eq!(u32_at(&bytes, 28), 1080);
    assert_eq!(f32_at(&bytes, 32), 60.0);
    assert_eq!(FormatList::from_frame(&frame).unwrap(), list);
    assert_eq!(FormatList::from_payload(&frame.payload).unwrap(), list);
}

#[test]
fn format_list_flags_helpers_and_unknown_bits() {
    let mut list = FormatList::new(0, Vec::new());
    assert!(!list.audio_available());
    assert!(!list.hevc_advertised());

    list.set_audio_available(true);
    assert_eq!(list.flags, 1);
    assert!(list.audio_available());
    assert!(!list.hevc_advertised());

    list.set_hevc_advertised(true);
    assert_eq!(list.flags, 0x0001_0001);
    assert!(list.hevc_advertised());

    list.set_audio_available(false);
    assert_eq!(list.flags, 0x0001_0000);
    assert!(!list.audio_available());
    assert!(list.hevc_advertised());

    // Unknown flag bits are preserved and never rejected.
    let unknown = FormatList::new(0x8000_00a4, Vec::new());
    assert!(!unknown.audio_available());
    assert!(!unknown.hevc_advertised());
    let round = FormatList::from_payload(&unknown.to_payload().unwrap()).unwrap();
    assert_eq!(round.flags, 0x8000_00a4);
    // 0xffffffff has both documented bits set.
    let all = FormatList::from_payload(&{
        let mut p = 0xffff_ffffu32.to_le_bytes().to_vec();
        p.extend_from_slice(&0u32.to_le_bytes());
        p
    })
    .unwrap();
    assert!(all.audio_available());
    assert!(all.hevc_advertised());
}

#[test]
fn format_list_count_zero_and_trailing_bytes() {
    // count == 0 is valid: payload 8 bytes, total 12.
    let empty = FormatList::new(FLAG_AUDIO_AVAILABLE, Vec::new());
    let frame = empty.to_frame().unwrap();
    assert_eq!(frame.payload.len(), FORMAT_LIST_HEADER_LEN);
    assert_eq!(frame.total_len(), 12);
    let bytes = frame.encode().unwrap();
    assert_eq!(&bytes[..4], &[0x0c, 0x00, 0x00, 0x0a]);
    assert_eq!(u32_at(&bytes, 4), FLAG_AUDIO_AVAILABLE);
    assert_eq!(u32_at(&bytes, 8), 0);
    assert_eq!(FormatList::from_payload(&frame.payload).unwrap(), empty);

    // Trailing bytes after declared entries are tolerated (total >= 12+12n).
    let mut payload = FormatList::new(1, vec![FormatEntry::new(640, 480, 30.0)])
        .to_payload()
        .unwrap();
    payload.extend_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd]);
    let decoded = FormatList::from_payload(&payload).unwrap();
    assert_eq!(decoded.formats.len(), 1);
    assert_eq!(decoded.formats[0], FormatEntry::new(640, 480, 30.0));
    // Re-encode emits the canonical exact length (no trailing bytes).
    assert_eq!(decoded.to_payload().unwrap().len(), 8 + 12);
}

#[test]
fn format_list_truncation_and_count_overflow() {
    // Payload below 8 (total below 12) is too short.
    for cut in 0..8usize {
        assert_eq!(
            FormatList::from_payload(&vec![0u8; cut]).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadTooShort {
                msg_type: MSG_FORMAT_LIST,
                min: 8,
                actual: cut
            }
        );
    }

    // count = 1 with zero entry bytes; count = 2 with only one entry's worth.
    let mut payload = 0u32.to_le_bytes().to_vec(); // flags
    payload.extend_from_slice(&1u32.to_le_bytes()); // count
    assert_eq!(
        FormatList::from_payload(&payload).unwrap_err(),
        phone_as_webcam_proto::ProtoError::CountOutOfRange {
            msg_type: MSG_FORMAT_LIST,
            count: 1,
            required: 12,
            available: 0
        }
    );

    let mut payload = 0u32.to_le_bytes().to_vec();
    payload.extend_from_slice(&2u32.to_le_bytes());
    payload.extend_from_slice(&[0u8; 12]); // only one entry
    assert_eq!(
        FormatList::from_payload(&payload).unwrap_err(),
        phone_as_webcam_proto::ProtoError::CountOutOfRange {
            msg_type: MSG_FORMAT_LIST,
            count: 2,
            required: 24,
            available: 12
        }
    );

    // Huge count must fail fast before allocating.
    for count in [u32::MAX, u32::MAX - 1, 0x0010_0000, 500_000] {
        let mut payload = 0u32.to_le_bytes().to_vec();
        payload.extend_from_slice(&count.to_le_bytes());
        payload.extend_from_slice(&[0u8; 12]);
        assert_eq!(
            FormatList::from_payload(&payload).unwrap_err(),
            phone_as_webcam_proto::ProtoError::CountOutOfRange {
                msg_type: MSG_FORMAT_LIST,
                count: u64::from(count),
                required: u64::from(count) * 12,
                available: 12
            }
        );
    }
}

#[test]
fn format_list_encode_max_count_boundary() {
    // (0x4c4b3c - 8) / 12 = 416,665 entries fit; 416,666 do not.
    assert_eq!(MAX_FORMAT_COUNT, 416_665);
    assert_eq!(
        FORMAT_LIST_HEADER_LEN + MAX_FORMAT_COUNT * FORMAT_ENTRY_LEN,
        4_999_988
    );
    const {
        assert!(
            FORMAT_LIST_HEADER_LEN + (MAX_FORMAT_COUNT + 1) * FORMAT_ENTRY_LEN
                > MAX_FRAME_PAYLOAD_LEN
        );
    }

    let over = FormatList::new(
        0,
        vec![FormatEntry::new(640, 480, 30.0); MAX_FORMAT_COUNT + 1],
    );
    assert_eq!(
        over.to_payload().unwrap_err(),
        phone_as_webcam_proto::ProtoError::FrameTooLong {
            len: HEADER_LEN + FORMAT_LIST_HEADER_LEN + (MAX_FORMAT_COUNT + 1) * FORMAT_ENTRY_LEN
        }
    );

    let max = FormatList::new(1, vec![FormatEntry::new(640, 480, 30.0); MAX_FORMAT_COUNT]);
    let payload = max.to_payload().unwrap();
    assert_eq!(payload.len(), 4_999_988);
    assert_eq!(HEADER_LEN + payload.len(), 4_999_992);
    assert!(HEADER_LEN + payload.len() <= MAX_FRAME_LEN);
    let decoded = FormatList::from_payload(&payload).unwrap();
    assert_eq!(decoded.formats.len(), MAX_FORMAT_COUNT);
    assert_eq!(
        decoded.formats[MAX_FORMAT_COUNT - 1],
        FormatEntry::new(640, 480, 30.0)
    );
}

// ---------------------------------------------------------------------------
// 0x0b FormatSelect
// ---------------------------------------------------------------------------

#[test]
fn format_select_golden_layout() {
    let select = FormatSelect::new(true, Codec::H264, 1280, 720, 30.0).unwrap();
    let frame = select.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_FORMAT_SELECT);
    assert_eq!(frame.payload.len(), FORMAT_SELECT_PAYLOAD_LEN);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 24);
    assert_eq!(&bytes[..4], &[0x18, 0x00, 0x00, 0x0b]);
    assert_eq!(u32_at(&bytes, 0), 0x0b00_0018);
    assert_eq!(u32_at(&bytes, 4), 1, "audio_enable");
    assert_eq!(u32_at(&bytes, 8), 1, "codec H.264");
    assert_eq!(u32_at(&bytes, 12), 1280);
    assert_eq!(u32_at(&bytes, 16), 720);
    assert_eq!(f32_at(&bytes, 20), 30.0);
    assert_eq!(FormatSelect::from_frame(&frame).unwrap(), select);

    let hevc = FormatSelect::new(false, Codec::Hevc, 1920, 1080, 60.0).unwrap();
    let bytes = hevc.to_frame().unwrap().encode().unwrap();
    assert_eq!(u32_at(&bytes, 4), 0);
    assert_eq!(u32_at(&bytes, 8), 2, "codec HEVC");
    assert_eq!(u32_at(&bytes, 12), 1920);
    assert_eq!(u32_at(&bytes, 16), 1080);
    assert_eq!(f32_at(&bytes, 20), 60.0);
    assert_eq!(FormatSelect::from_payload(&bytes[4..]).unwrap(), hevc);

    assert_eq!(Codec::H264.to_raw(), 1);
    assert_eq!(Codec::Hevc.to_raw(), 2);
    assert_eq!(Codec::from_raw(1), Some(Codec::H264));
    assert_eq!(Codec::from_raw(2), Some(Codec::Hevc));
    assert_eq!(Codec::from_raw(0), None);
    assert_eq!(Codec::from_raw(3), None);
}

#[test]
fn format_select_rejections() {
    // Length must be exactly 20.
    let valid = FormatSelect::new(true, Codec::H264, 640, 480, 30.0)
        .unwrap()
        .to_payload()
        .unwrap();
    for len in [0usize, 8, 19, 21, 24] {
        let mut payload = valid.clone();
        payload.resize(len, 0);
        assert_eq!(
            FormatSelect::from_payload(&payload).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadLength {
                msg_type: MSG_FORMAT_SELECT,
                expected: 20,
                actual: len
            }
        );
    }

    // Codec 0 and unknown codecs rejected.
    for codec in [0u32, 3, 0xffff_ffff] {
        let mut payload = valid.clone();
        payload[4..8].copy_from_slice(&codec.to_le_bytes());
        assert_eq!(
            FormatSelect::from_payload(&payload).unwrap_err(),
            phone_as_webcam_proto::ProtoError::InvalidCodec { codec }
        );
    }

    // Non-finite or non-positive fps rejected.
    for fps in [
        0.0f32,
        -0.0,
        -30.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        assert_eq!(
            FormatSelect::new(true, Codec::H264, 640, 480, fps).unwrap_err(),
            phone_as_webcam_proto::ProtoError::InvalidFps {
                fps_bits: fps.to_bits()
            }
        );
        let mut payload = valid.clone();
        payload[16..20].copy_from_slice(&fps.to_bits().to_le_bytes());
        assert_eq!(
            FormatSelect::from_payload(&payload).unwrap_err(),
            phone_as_webcam_proto::ProtoError::InvalidFps {
                fps_bits: fps.to_bits()
            }
        );
        let direct = FormatSelect {
            fps,
            ..FormatSelect::new(true, Codec::H264, 640, 480, 30.0).unwrap()
        };
        assert_eq!(
            direct.to_payload().unwrap_err(),
            phone_as_webcam_proto::ProtoError::InvalidFps {
                fps_bits: fps.to_bits()
            }
        );
    }

    // Nonzero audio_enable canonicalizes to 1 on re-encode.
    let mut payload = valid.clone();
    payload[0..4].copy_from_slice(&7u32.to_le_bytes());
    let decoded = FormatSelect::from_payload(&payload).unwrap();
    assert!(decoded.audio_enable);
    assert_eq!(u32_at(&decoded.to_payload().unwrap(), 0), 1);
    let zero = FormatSelect::from_payload(&{
        let mut p = valid.clone();
        p[0..4].copy_from_slice(&0u32.to_le_bytes());
        p
    })
    .unwrap();
    assert!(!zero.audio_enable);
}

// ---------------------------------------------------------------------------
// 0x0c Diagnostic
// ---------------------------------------------------------------------------

#[test]
fn diagnostic_golden_layout() {
    let diag = Diagnostic::host_default();
    assert_eq!(diag.a, HOST_CONSTANT_A);
    assert_eq!(diag.b, HOST_CONSTANT_B);
    assert_eq!(diag.text, "");
    assert_eq!(diag.log_line(), "perr-12@17:");

    let frame = diag.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_DIAGNOSTIC);
    assert_eq!(frame.payload.len(), DIAGNOSTIC_PAYLOAD_LEN);
    assert_eq!(frame.payload.len(), 0x108);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), DIAGNOSTIC_FRAME_LEN);
    assert_eq!(bytes.len(), 0x10c);
    assert_eq!(&bytes[..4], &[0x0c, 0x01, 0x00, 0x0c]);
    assert_eq!(u32_at(&bytes, 0), 0x0c00_010c);
    // Absolute offsets: a at +4, b at +8, text at +0xc.
    assert_eq!(u32_at(&bytes, 4), 12);
    assert_eq!(u32_at(&bytes, 8), 17);
    assert!(bytes[12..0x10c].iter().all(|&b| b == 0));
    assert_eq!(bytes[0x10c - 1], 0, "trailing NUL in text slot");
    assert_eq!(Diagnostic::from_frame(&frame).unwrap(), diag);

    // Payload-relative offsets: a at +0, b at +4, text at +8.
    assert_eq!(u32_at(&frame.payload, 0), 12);
    assert_eq!(u32_at(&frame.payload, 4), 17);

    let with_text = Diagnostic::new(12, 17, "hello").unwrap();
    assert_eq!(with_text.log_line(), "perr-12@17:hello");
    let bytes = with_text.to_frame().unwrap().encode().unwrap();
    assert_eq!(u32_at(&bytes, 4), 12);
    assert_eq!(u32_at(&bytes, 8), 17);
    assert_eq!(&bytes[12..17], b"hello");
    assert!(bytes[17..].iter().all(|&b| b == 0));
    assert_eq!(Diagnostic::from_payload(&bytes[4..]).unwrap(), with_text);

    let other = Diagnostic::new(99, 15, "x").unwrap();
    assert_eq!(other.log_line(), "perr-99@15:x");
    let round = Diagnostic::from_frame(&other.to_frame().unwrap()).unwrap();
    assert_eq!(round, other);
}

#[test]
fn diagnostic_validation_and_slot_rules() {
    // Exact total length 0x10c required on decode: 1 byte short or long fails.
    let payload = Diagnostic::host_default().to_payload().unwrap();
    for len in [
        0usize,
        8,
        DIAGNOSTIC_PAYLOAD_LEN - 1,
        DIAGNOSTIC_PAYLOAD_LEN + 1,
    ] {
        let mut p = payload.clone();
        p.resize(len, 0);
        assert_eq!(
            Diagnostic::from_payload(&p).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadLength {
                msg_type: MSG_DIAGNOSTIC,
                expected: DIAGNOSTIC_PAYLOAD_LEN,
                actual: len
            }
        );
    }
    let short_frame = Frame::new(0x0c, payload[..DIAGNOSTIC_PAYLOAD_LEN - 1].to_vec()).unwrap();
    let long_frame = Frame::new(0x0c, {
        let mut p = payload.clone();
        p.push(0);
        p
    })
    .unwrap();
    assert!(Diagnostic::from_frame(&short_frame).is_err());
    assert!(Diagnostic::from_frame(&long_frame).is_err());
    // Feed through the framing layer: total 0x10b is a valid frame length, but
    // the 0x0c codec rejects it.
    let raw = short_frame.encode().unwrap();
    assert_eq!(raw.len(), 0x10b);
    let mut fb = FrameBuffer::new();
    fb.push(&raw).unwrap();
    let frame = fb.pop_frame().unwrap().unwrap();
    assert_eq!(frame.msg_type, 0x0c);
    assert_eq!(frame.payload.len(), 0x107);
    assert!(Message::from_frame(&frame).is_err());

    // b < 15 is rejected in constructor, encoder, and decoder.
    assert_eq!(
        Diagnostic::new(12, 14, "").unwrap_err(),
        phone_as_webcam_proto::ProtoError::DiagnosticVersionTooLow { b: 14 }
    );
    assert_eq!(
        Diagnostic::new(12, 0, "").unwrap_err(),
        phone_as_webcam_proto::ProtoError::DiagnosticVersionTooLow { b: 0 }
    );
    let mut low = payload.clone();
    low[4..8].copy_from_slice(&14u32.to_le_bytes());
    assert_eq!(
        Diagnostic::from_payload(&low).unwrap_err(),
        phone_as_webcam_proto::ProtoError::DiagnosticVersionTooLow { b: 14 }
    );
    let direct = Diagnostic {
        a: 12,
        b: 14,
        text: String::new(),
    };
    assert_eq!(
        direct.to_payload().unwrap_err(),
        phone_as_webcam_proto::ProtoError::DiagnosticVersionTooLow { b: 14 }
    );
    // b == 15 is the minimum accepted.
    let mut min_b = payload.clone();
    min_b[4..8].copy_from_slice(&15u32.to_le_bytes());
    assert_eq!(Diagnostic::from_payload(&min_b).unwrap().b, 15);

    // Text without NUL: full 0x100 bytes decoded.
    let mut full = payload.clone();
    full[8..8 + DIAGNOSTIC_TEXT_LEN].fill(b'Z');
    let decoded = Diagnostic::from_payload(&full).unwrap();
    assert_eq!(decoded.text.len(), DIAGNOSTIC_TEXT_LEN);
    assert!(decoded.text.bytes().all(|b| b == b'Z'));

    // Text after first NUL ignored; invalid UTF-8 lossy.
    let mut nul = payload.clone();
    nul[8..12].copy_from_slice(b"ab\0c");
    assert_eq!(Diagnostic::from_payload(&nul).unwrap().text, "ab");
    let mut bad_utf8 = payload.clone();
    bad_utf8[8] = 0xff;
    bad_utf8[9] = b'k';
    assert!(Diagnostic::from_payload(&bad_utf8)
        .unwrap()
        .text
        .starts_with('\u{fffd}'));

    // Encode truncates long text to 255 bytes on char boundary + trailing NUL.
    let long = Diagnostic::new(12, 17, "q".repeat(400)).unwrap();
    let encoded = long.to_payload().unwrap();
    assert_eq!(encoded[8 + 254], b'q');
    assert_eq!(encoded[8 + 255], 0);
    assert_eq!(
        Diagnostic::from_payload(&encoded).unwrap().text,
        "q".repeat(255)
    );

    let long_utf8 = Diagnostic::new(12, 17, "é".repeat(200)).unwrap();
    let encoded = long_utf8.to_payload().unwrap();
    assert_eq!(encoded[8 + 254], 0);
    assert_eq!(encoded[8 + 255], 0);
    assert_eq!(
        Diagnostic::from_payload(&encoded).unwrap().text,
        "é".repeat(127)
    );
    // log_line uses the full in-memory text, not the truncated slot.
    assert_eq!(long_utf8.log_line().len(), "perr-12@17:".len() + 400);
}

// ---------------------------------------------------------------------------
// 0x11 HostConstants
// ---------------------------------------------------------------------------

#[test]
fn host_constants_golden_layout() {
    let constants = HostConstants::DEFAULT;
    assert_eq!(constants.first, 12);
    assert_eq!(constants.second, 17);
    let frame = constants.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_HOST_CONSTANTS);
    assert_eq!(frame.payload.len(), HOST_CONSTANTS_PAYLOAD_LEN);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 12);
    assert_eq!(&bytes[..4], &[0x0c, 0x00, 0x00, 0x11]);
    assert_eq!(u32_at(&bytes, 4), 12);
    assert_eq!(u32_at(&bytes, 8), 17);
    assert_eq!(&bytes[4..], &[12, 0, 0, 0, 17, 0, 0, 0]);
    assert_eq!(HostConstants::from_frame(&frame).unwrap(), constants);

    let custom = HostConstants::new(0x1122_3344, 0x5566_7788);
    assert_eq!(
        HostConstants::from_payload(&custom.to_payload().unwrap()).unwrap(),
        custom
    );
    for len in [0usize, 7, 9, 12] {
        assert_eq!(
            HostConstants::from_payload(&vec![0u8; len]).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadLength {
                msg_type: MSG_HOST_CONSTANTS,
                expected: 8,
                actual: len
            }
        );
    }
}

// ---------------------------------------------------------------------------
// 0x17 Challenge and passcode math
// ---------------------------------------------------------------------------

#[test]
fn fnv1a64_vectors_and_passcode_empty_special_case() {
    assert_eq!(
        phone_as_webcam_proto::FNV1A64_OFFSET_BASIS,
        0xcbf2_9ce4_8422_2325
    );
    assert_eq!(phone_as_webcam_proto::FNV1A64_PRIME, 0x0000_0100_0000_01b3);
    assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    assert_eq!(fnv1a64(b"1234"), 0x1fab_bdf1_0314_a21d);

    // Empty passcode special case: 0, NOT the FNV offset basis.
    assert_eq!(passcode_hash(""), 0);
    assert_ne!(passcode_hash(""), fnv1a64(b""));
    // Non-empty passcodes use plain FNV-1a over UTF-8 bytes.
    assert_eq!(passcode_hash("a"), fnv1a64(b"a"));
    assert_eq!(passcode_hash("foobar"), fnv1a64(b"foobar"));
    assert_eq!(passcode_hash("pässcode"), fnv1a64("pässcode".as_bytes()));
    assert_eq!(passcode_hash("1234"), 0x1fab_bdf1_0314_a21d);
}

#[test]
fn challenge_golden_layout() {
    let challenge = Challenge::new(0x0102_0304_0506_0708);
    assert_eq!(challenge.reserved, 0);
    let frame = challenge.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_CHALLENGE);
    assert_eq!(frame.payload.len(), 12);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 16);
    assert_eq!(&bytes[..4], &[0x10, 0x00, 0x00, 0x17]);
    assert_eq!(u32_at(&bytes, 0), 0x1700_0010);
    // reserved at payload +0 (abs +4), u64 challenge LE at payload +4 (abs +8).
    assert_eq!(u32_at(&bytes, 4), 0);
    assert_eq!(
        &bytes[8..16],
        &[0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01]
    );
    let decoded = Challenge::from_frame(&frame).unwrap();
    assert_eq!(decoded, challenge);
    assert_eq!(Challenge::from_payload(&frame.payload).unwrap(), challenge);
}

#[test]
fn challenge_reply_and_verify() {
    let phone = Challenge::new(0xdead_beef_cafe_f00d);
    let pass = "s3cret";
    let hash = passcode_hash(pass);
    assert_ne!(hash, 0);

    // Host builds reply = challenge ^ hash, reserved 0.
    let reply = phone.reply_for_hash(hash).unwrap();
    assert_eq!(reply.reserved, 0);
    assert_eq!(reply.challenge, 0xdead_beef_cafe_f00d ^ hash);
    assert_eq!(phone.reply(pass).unwrap(), reply);
    assert_ne!(reply.challenge, phone.challenge);

    // Phone verifies.
    assert!(phone.verify_hash(&reply, hash));
    assert!(phone.verify(&reply, pass));
    assert!(!phone.verify(&reply, "wrong"));
    assert!(!phone.verify_hash(&reply, passcode_hash("wrong")));
    assert!(!phone.verify_hash(&Challenge::new(phone.challenge), hash));

    // Tampered reply fails; reserved is ignored by verification.
    let mut tampered = reply;
    tampered.challenge ^= 1;
    assert!(!phone.verify_hash(&tampered, hash));
    let with_reserved = Challenge::with_reserved(0x1234_5678, reply.challenge);
    assert!(phone.verify_hash(&with_reserved, hash));

    // Empty passcode / zero hash: host sends no reply.
    assert_eq!(passcode_hash(""), 0);
    assert_eq!(phone.reply_for_hash(0), None);
    assert_eq!(phone.reply(""), None);
    // Verification mirrors the phone's XOR formula: with hash 0 it reduces to
    // reply == challenge. A phone without a passcode never sends a challenge.
    let echo = Challenge::new(phone.challenge);
    assert!(phone.verify_hash(&echo, 0));
    assert!(phone.verify(&echo, ""));
    assert!(!phone.verify_hash(&reply, 0));

    // Round-trip of a reply frame preserves bits.
    let frame = reply.to_frame().unwrap();
    let decoded = Challenge::from_frame(&frame).unwrap();
    assert_eq!(decoded, reply);
    assert!(phone.verify_hash(&decoded, hash));

    // Reserved dword is preserved through decode/encode.
    let reserved = Challenge::with_reserved(7, 9);
    assert_eq!(
        Challenge::from_payload(&reserved.to_payload().unwrap()).unwrap(),
        reserved
    );

    // Exact payload length 12.
    for len in [0usize, 8, 11, 13, 16] {
        assert_eq!(
            Challenge::from_payload(&vec![0u8; len]).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadLength {
                msg_type: MSG_CHALLENGE,
                expected: 12,
                actual: len
            }
        );
    }
}

// ---------------------------------------------------------------------------
// 0x18 CameraList
// ---------------------------------------------------------------------------

#[test]
fn camera_list_golden_layout() {
    let list = CameraList::new(1, vec!["Front".into(), "Back".into()]);
    assert_eq!(list.count(), 2);
    assert_eq!(list.current_name(), Some("Back"));
    let frame = list.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_CAMERA_LIST);
    assert_eq!(frame.payload.len(), 8 + 2 * 0x100);
    let bytes = frame.encode().unwrap();
    // total = 12 + 2*256 = 524 = 0x20c.
    assert_eq!(bytes.len(), 524);
    assert_eq!(&bytes[..4], &[0x0c, 0x02, 0x00, 0x18]);
    assert_eq!(u32_at(&bytes, 0), 0x1800_020c);
    // Absolute: +4 count, +8 currentIdx, +12 slot 0, +0x10c slot 1.
    assert_eq!(u32_at(&bytes, 4), 2);
    assert_eq!(u32_at(&bytes, 8), 1);
    assert_eq!(&bytes[12..18], b"Front\0");
    assert!(bytes[18..12 + 0x100].iter().all(|&b| b == 0));
    assert_eq!(&bytes[0x10c..0x10c + 5], b"Back\0");
    assert!(bytes[0x10c + 5..].iter().all(|&b| b == 0));

    assert_eq!(CameraList::from_frame(&frame).unwrap(), list);
    assert_eq!(CameraList::from_payload(&frame.payload).unwrap(), list);
}

#[test]
fn camera_list_count_zero_and_current_index_safety() {
    // count == 0: payload 8, total 12.
    let empty = CameraList::new(0, Vec::new());
    let frame = empty.to_frame().unwrap();
    assert_eq!(frame.payload.len(), 8);
    assert_eq!(frame.total_len(), 12);
    let bytes = frame.encode().unwrap();
    assert_eq!(&bytes[..4], &[0x0c, 0x00, 0x00, 0x18]);
    assert_eq!(u32_at(&bytes, 4), 0);
    assert_eq!(u32_at(&bytes, 8), 0);
    assert_eq!(empty.current_name(), None);
    assert_eq!(CameraList::from_payload(&frame.payload).unwrap(), empty);
    assert_eq!(CameraList::new(5, Vec::new()).current_name(), None);
    assert_eq!(
        CameraList::new(5, Vec::new())
            .to_frame()
            .unwrap()
            .total_len(),
        12
    );

    // Out-of-range current_index: preserved on wire, helper returns None.
    let list = CameraList::new(3, vec!["A".into(), "B".into()]);
    assert_eq!(list.current_name(), None);
    let decoded = CameraList::from_payload(&list.to_payload().unwrap()).unwrap();
    assert_eq!(decoded.current_index, 3);
    assert_eq!(decoded.current_name(), None);
    let huge = CameraList::new(u32::MAX, vec!["Only".into()]);
    assert_eq!(huge.current_name(), None);
    let round = CameraList::from_payload(&huge.to_payload().unwrap()).unwrap();
    assert_eq!(round.current_index, u32::MAX);

    // Valid indices 0 and 1.
    let two = CameraList::new(0, vec!["Zero".into(), "One".into()]);
    assert_eq!(two.current_name(), Some("Zero"));
    assert_eq!(
        CameraList::new(1, vec!["Zero".into(), "One".into()]).current_name(),
        Some("One")
    );
}

#[test]
fn camera_list_slot_encoding_and_decoding_rules() {
    // Decode slots without NUL: full 0x100 bytes per slot.
    let mut payload = Vec::new();
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend(std::iter::repeat_n(b'B', CAMERA_NAME_LEN));
    let decoded = CameraList::from_payload(&payload).unwrap();
    assert_eq!(decoded.cameras.len(), 1);
    assert_eq!(decoded.cameras[0].len(), 0x100);
    assert!(decoded.cameras[0].bytes().all(|b| b == b'B'));

    // Embedded NUL bounds each name; invalid UTF-8 is lossy (no panic).
    let mut payload = Vec::new();
    payload.extend_from_slice(&2u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    let mut slot0 = [0u8; CAMERA_NAME_LEN];
    slot0[..5].copy_from_slice(b"ab\0cd");
    slot0[10] = 0xff;
    let mut slot1 = [0u8; CAMERA_NAME_LEN];
    slot1[0] = 0xff;
    slot1[1] = 0xfe;
    slot1[2] = b'x';
    payload.extend_from_slice(&slot0);
    payload.extend_from_slice(&slot1);
    let decoded = CameraList::from_payload(&payload).unwrap();
    assert_eq!(decoded.cameras[0], "ab");
    assert!(decoded.cameras[1].contains('\u{fffd}'));
    assert!(decoded.cameras[1].ends_with('x'));

    // Encoder: each name occupies exactly 0x100 bytes, truncated to <= 255
    // bytes on a UTF-8 char boundary with a trailing NUL.
    let list = CameraList::new(0, vec!["z".repeat(300), "é".repeat(200), String::new()]);
    let payload = list.to_payload().unwrap();
    assert_eq!(payload.len(), 8 + 3 * CAMERA_NAME_LEN);
    let slot0 = &payload[8..8 + 0x100];
    assert_eq!(slot0[254], b'z');
    assert_eq!(slot0[255], 0);
    let slot1 = &payload[8 + 0x100..8 + 2 * 0x100];
    assert_eq!(slot1[254], 0);
    assert_eq!(slot1[255], 0);
    let decoded = CameraList::from_payload(&payload).unwrap();
    assert_eq!(decoded.cameras[0], "z".repeat(255));
    assert_eq!(decoded.cameras[1], "é".repeat(127));
    assert_eq!(decoded.cameras[2], "");

    // Exactly 255 bytes leaves a trailing NUL.
    let exact = CameraList::new(0, vec!["k".repeat(255)]);
    let payload = exact.to_payload().unwrap();
    assert_eq!(payload[8 + 254], b'k');
    assert_eq!(payload[8 + 255], 0);
    assert_eq!(
        CameraList::from_payload(&payload).unwrap().cameras[0],
        "k".repeat(255)
    );
}

#[test]
fn camera_list_truncation_trailing_and_count_overflow() {
    // Payload below 8 (total below 12) rejected.
    for cut in 0..8usize {
        assert_eq!(
            CameraList::from_payload(&vec![0u8; cut]).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadTooShort {
                msg_type: MSG_CAMERA_LIST,
                min: 8,
                actual: cut
            }
        );
    }

    // count = 1 with less than 0x100 bytes available (count is the first
    // dword, currentIdx the second).
    let mut payload = 1u32.to_le_bytes().to_vec();
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&[0u8; 0xff]);
    assert_eq!(
        CameraList::from_payload(&payload).unwrap_err(),
        phone_as_webcam_proto::ProtoError::CountOutOfRange {
            msg_type: MSG_CAMERA_LIST,
            count: 1,
            required: 0x100,
            available: 0xff
        }
    );

    // Huge counts fail immediately before allocating.
    let max_plus_one = u32::try_from(MAX_CAMERA_COUNT).unwrap() + 1;
    for count in [u32::MAX, 0x8000_0000, 100_000, max_plus_one] {
        let mut payload = count.to_le_bytes().to_vec();
        payload.extend_from_slice(&0u32.to_le_bytes());
        payload.extend_from_slice(&[0u8; 16]);
        assert_eq!(
            CameraList::from_payload(&payload).unwrap_err(),
            phone_as_webcam_proto::ProtoError::CountOutOfRange {
                msg_type: MSG_CAMERA_LIST,
                count: u64::from(count),
                required: u64::from(count) * 0x100,
                available: 16
            }
        );
    }

    // Trailing bytes after the declared slots are tolerated.
    let mut payload = CameraList::new(0, vec!["Cam".into()]).to_payload().unwrap();
    payload.extend_from_slice(&[0x55; 33]);
    let decoded = CameraList::from_payload(&payload).unwrap();
    assert_eq!(decoded.cameras, vec!["Cam".to_string()]);
    assert_eq!(decoded.to_payload().unwrap().len(), 8 + 0x100);

    // Encode limits: MAX_CAMERA_COUNT slots fit in a valid frame; one more is
    // rejected.
    assert_eq!(MAX_CAMERA_COUNT, 19_531);
    assert_eq!(8 + MAX_CAMERA_COUNT * 0x100, 4_999_944);
    const {
        assert!(8 + (MAX_CAMERA_COUNT + 1) * 0x100 > MAX_FRAME_PAYLOAD_LEN);
    }
    let over = CameraList::new(0, vec![String::new(); MAX_CAMERA_COUNT + 1]);
    assert_eq!(
        over.to_payload().unwrap_err(),
        phone_as_webcam_proto::ProtoError::FrameTooLong {
            len: HEADER_LEN + 8 + (MAX_CAMERA_COUNT + 1) * 0x100
        }
    );
    let max = CameraList::new(0, vec![String::new(); MAX_CAMERA_COUNT]);
    let payload = max.to_payload().unwrap();
    assert_eq!(payload.len(), 4_999_944);
    assert!(HEADER_LEN + payload.len() <= MAX_FRAME_LEN);
    let decoded = CameraList::from_payload(&payload).unwrap();
    assert_eq!(decoded.cameras.len(), MAX_CAMERA_COUNT);
}

// ---------------------------------------------------------------------------
// 0x1a StatusIndicator
// ---------------------------------------------------------------------------

#[test]
fn status_indicator_golden_layout_and_effects() {
    let status = StatusIndicator::new(2, 1, 2);
    let frame = status.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_STATUS_INDICATOR);
    assert_eq!(frame.payload.len(), STATUS_INDICATOR_PAYLOAD_LEN);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 16);
    assert_eq!(&bytes[..4], &[0x10, 0x00, 0x00, 0x1a]);
    assert_eq!(u32_at(&bytes, 4), 2);
    assert_eq!(u32_at(&bytes, 8), 1);
    assert_eq!(u32_at(&bytes, 12), 2);
    assert_eq!(StatusIndicator::from_frame(&frame).unwrap(), status);

    assert_eq!(status.phone_effect(), Some(StatusColor::Red));
    assert!(!status.is_ignored_by_phone());
    assert_eq!(status.icon_slot(), 1);

    assert_eq!(
        StatusIndicator::new(2, 0, 0).phone_effect(),
        Some(StatusColor::Hide)
    );
    assert_eq!(
        StatusIndicator::new(2, 0, 1).phone_effect(),
        Some(StatusColor::Gray)
    );
    assert_eq!(
        StatusIndicator::new(2, 0, 2).phone_effect(),
        Some(StatusColor::Red)
    );
    for other in [3u32, 4, 255, u32::MAX] {
        assert_eq!(StatusIndicator::new(2, 0, other).phone_effect(), None);
    }

    // total_cameras < 2 is ignored regardless of status_val.
    for total in [0u32, 1] {
        let ignored = StatusIndicator::new(total, 0, 2);
        assert!(ignored.is_ignored_by_phone());
        assert_eq!(ignored.phone_effect(), None);
    }

    // Icon slot clamps to 0..=3 (values >= 3 select the fourth icon).
    for (idx, slot) in [(0, 0), (1, 1), (2, 2), (3, 3), (4, 3), (u32::MAX, 3)] {
        assert_eq!(StatusIndicator::new(2, idx, 1).icon_slot(), slot);
    }

    // Exactly 12 bytes payload.
    for len in [0usize, 8, 11, 13, 16] {
        assert_eq!(
            StatusIndicator::from_payload(&vec![0u8; len]).unwrap_err(),
            phone_as_webcam_proto::ProtoError::PayloadLength {
                msg_type: MSG_STATUS_INDICATOR,
                expected: 12,
                actual: len
            }
        );
    }
}

// ---------------------------------------------------------------------------
// Telemetry 0x13-0x16 and focus frames (0x12, 0x19) golden layouts
// ---------------------------------------------------------------------------

#[test]
fn telemetry_golden_layouts() {
    // 0x13 IsoInfo: u32 min/max/value/manual at abs +4/+8/+12/+16.
    let iso = IsoInfo::new(100, 3200, 800, true);
    let bytes = iso.to_frame().unwrap().encode().unwrap();
    assert_eq!(bytes.len(), 20);
    assert_eq!(&bytes[..4], &[0x14, 0x00, 0x00, 0x13]);
    assert_eq!(u32_at(&bytes, 4), 100);
    assert_eq!(u32_at(&bytes, 8), 3200);
    assert_eq!(u32_at(&bytes, 12), 800);
    assert_eq!(u32_at(&bytes, 16), 1);
    assert_eq!(IsoInfo::from_payload(&bytes[4..]).unwrap(), iso);
    // manual raw != 0 decodes true, encodes canonical 1.
    let mut p = iso.to_payload().unwrap();
    p[12..16].copy_from_slice(&9u32.to_le_bytes());
    let d = IsoInfo::from_payload(&p).unwrap();
    assert!(d.manual);
    assert_eq!(u32_at(&d.to_payload().unwrap(), 12), 1);
    let d = IsoInfo::from_payload(&{
        let mut p = iso.to_payload().unwrap();
        p[12..16].copy_from_slice(&0u32.to_le_bytes());
        p
    })
    .unwrap();
    assert!(!d.manual);

    // 0x14 ExpTimeInfo: f32 min/max/value at abs +4/+8/+12, manual at +16.
    let exp = ExpTimeInfo::new(0.001, 1.0, 0.5, true);
    let bytes = exp.to_frame().unwrap().encode().unwrap();
    assert_eq!(bytes.len(), 20);
    assert_eq!(&bytes[..4], &[0x14, 0x00, 0x00, 0x14]);
    assert_eq!(f32_at(&bytes, 4), 0.001);
    assert_eq!(f32_at(&bytes, 8), 1.0);
    assert_eq!(f32_at(&bytes, 12), 0.5);
    assert_eq!(u32_at(&bytes, 16), 1);
    assert_eq!(ExpTimeInfo::from_payload(&bytes[4..]).unwrap(), exp);
    let mut p = exp.to_payload().unwrap();
    p[12..16].copy_from_slice(&2u32.to_le_bytes());
    let d = ExpTimeInfo::from_payload(&p).unwrap();
    assert!(d.manual);
    assert_eq!(u32_at(&d.to_payload().unwrap(), 12), 1);

    // 0x15 ExpBiasInfo: f32 min/max/step/value at abs +4/+8/+12/+16.
    let bias = ExpBiasInfo::new(-2.0, 2.0, 0.5, 1.5);
    let bytes = bias.to_frame().unwrap().encode().unwrap();
    assert_eq!(bytes.len(), 20);
    assert_eq!(&bytes[..4], &[0x14, 0x00, 0x00, 0x15]);
    assert_eq!(f32_at(&bytes, 4), -2.0);
    assert_eq!(f32_at(&bytes, 8), 2.0);
    assert_eq!(f32_at(&bytes, 12), 0.5);
    assert_eq!(f32_at(&bytes, 16), 1.5);
    assert_eq!(ExpBiasInfo::from_payload(&bytes[4..]).unwrap(), bias);

    // 0x16 WbInfo: u32 min/max, i32 value (-1 = auto), manual at +16.
    let wb = WbInfo::new(2000, 8000, -1, false);
    let bytes = wb.to_frame().unwrap().encode().unwrap();
    assert_eq!(bytes.len(), 20);
    assert_eq!(&bytes[..4], &[0x14, 0x00, 0x00, 0x16]);
    assert_eq!(u32_at(&bytes, 4), 2000);
    assert_eq!(u32_at(&bytes, 8), 8000);
    assert_eq!(u32_at(&bytes, 12), 0xffff_ffff);
    assert_eq!(u32_at(&bytes, 16), 0);
    let decoded = WbInfo::from_payload(&bytes[4..]).unwrap();
    assert_eq!(decoded, wb);
    assert_eq!(decoded.value, -1);

    let wb2 = WbInfo::new(2000, 8000, 5600, true);
    let round = WbInfo::from_payload(&wb2.to_payload().unwrap()).unwrap();
    assert_eq!(round, wb2);
    let mut p = wb2.to_payload().unwrap();
    p[12..16].copy_from_slice(&7u32.to_le_bytes());
    let d = WbInfo::from_payload(&p).unwrap();
    assert!(d.manual);
    assert_eq!(u32_at(&d.to_payload().unwrap(), 12), 1);

    // All four reject non-16-byte payloads.
    for len in [0usize, 4, 12, 15, 17, 20] {
        for msg in [
            MSG_ISO_INFO,
            MSG_EXP_TIME_INFO,
            MSG_EXP_BIAS_INFO,
            MSG_WB_INFO,
        ] {
            let payload = vec![0u8; len];
            let err = match msg {
                MSG_ISO_INFO => IsoInfo::from_payload(&payload).unwrap_err(),
                MSG_EXP_TIME_INFO => ExpTimeInfo::from_payload(&payload).unwrap_err(),
                MSG_EXP_BIAS_INFO => ExpBiasInfo::from_payload(&payload).unwrap_err(),
                _ => WbInfo::from_payload(&payload).unwrap_err(),
            };
            assert_eq!(
                err,
                phone_as_webcam_proto::ProtoError::PayloadLength {
                    msg_type: msg,
                    expected: TELEMETRY_PAYLOAD_LEN,
                    actual: len
                }
            );
        }
    }
}

#[test]
fn trailing_bytes_at_maximum_payload_are_tolerated() {
    // A variable-length decoder must accept trailing bytes up to the exact
    // maximum valid frame payload (0x4c4b3c, total 0x4c4b40).
    let block = DeviceBlock::android(sample_uid(), "MaxTrail");
    let mut payload = block.to_payload().unwrap();
    payload.resize(MAX_FRAME_PAYLOAD_LEN, 0xee);
    let frame = Frame::new(MSG_DEVICE_BLOCK, payload.clone()).unwrap();
    assert_eq!(frame.total_len(), MAX_FRAME_LEN);
    assert_eq!(DeviceBlock::from_payload(&payload).unwrap(), block);
    assert_eq!(DeviceBlock::from_frame(&frame).unwrap(), block);
    assert_eq!(
        Message::from_frame(&frame).unwrap(),
        Message::DeviceBlock(block)
    );

    let list = FormatList::new(1, vec![FormatEntry::new(640, 480, 30.0)]);
    let mut payload = list.to_payload().unwrap();
    payload.resize(MAX_FRAME_PAYLOAD_LEN, 0xab);
    let frame = Frame::new(MSG_FORMAT_LIST, payload.clone()).unwrap();
    assert_eq!(frame.total_len(), MAX_FRAME_LEN);
    assert_eq!(FormatList::from_payload(&payload).unwrap(), list);
    assert_eq!(FormatList::from_frame(&frame).unwrap(), list);
    assert_eq!(
        Message::from_frame(&frame).unwrap(),
        Message::FormatList(list)
    );

    let cameras = CameraList::new(0, vec!["Trail".into()]);
    let mut payload = cameras.to_payload().unwrap();
    payload.resize(MAX_FRAME_PAYLOAD_LEN, 0);
    let frame = Frame::new(MSG_CAMERA_LIST, payload.clone()).unwrap();
    assert_eq!(frame.total_len(), MAX_FRAME_LEN);
    assert_eq!(CameraList::from_payload(&payload).unwrap(), cameras);
    assert_eq!(CameraList::from_frame(&frame).unwrap(), cameras);
    assert_eq!(
        Message::from_frame(&frame).unwrap(),
        Message::CameraList(cameras)
    );
}

#[test]
fn embedded_nul_in_string_slots_truncates_on_decode() {
    // DeviceBlock: the raw bytes (including embedded NUL and suffix) are
    // written into the slot with a trailing NUL; decoding stops at the first NUL.
    let block = DeviceBlock::android(sample_uid(), "ab\0cd");
    let payload = block.to_payload().unwrap();
    assert_eq!(&payload[0x14..0x1a], b"ab\0cd\0");
    assert_eq!(DeviceBlock::from_payload(&payload).unwrap().name, "ab");

    // Diagnostic: log_line uses the full in-memory string, while wire encoding
    // truncates the slot at the embedded NUL once decoded by the phone/codec.
    let diag = Diagnostic::new(12, 17, "ab\0cd").unwrap();
    assert_eq!(diag.log_line(), "perr-12@17:ab\0cd");
    let payload = diag.to_payload().unwrap();
    assert_eq!(payload.len(), DIAGNOSTIC_PAYLOAD_LEN);
    assert_eq!(&payload[8..14], b"ab\0cd\0");
    let decoded = Diagnostic::from_payload(&payload).unwrap();
    assert_eq!(decoded.text, "ab");
    assert_eq!(decoded.log_line(), "perr-12@17:ab");

    // CameraList: same fixed-slot rule for every name.
    let cameras = CameraList::new(0, vec!["ab\0cd".into(), "ef".into()]);
    let payload = cameras.to_payload().unwrap();
    assert_eq!(&payload[8..14], b"ab\0cd\0");
    assert_eq!(&payload[8 + 0x100..8 + 0x100 + 3], b"ef\0");
    let decoded = CameraList::from_payload(&payload).unwrap();
    assert_eq!(decoded.cameras, vec!["ab".to_string(), "ef".to_string()]);
}

#[test]
fn focus_frames_golden_layouts() {
    // 0x12 FocusPoint full: x at abs +4, y at abs +8, af at abs +12.
    let point = FocusPoint::new(0.25, 0.75, phone_as_webcam_proto::FocusAction::TapLock).unwrap();
    let bytes = point.to_frame().unwrap().encode().unwrap();
    assert_eq!(bytes.len(), 16);
    assert_eq!(&bytes[..4], &[0x10, 0x00, 0x00, 0x12]);
    assert_eq!(f32_at(&bytes, 4), 0.25);
    assert_eq!(f32_at(&bytes, 8), 0.75);
    assert_eq!(u32_at(&bytes, 12), 0);
    assert_eq!(FocusPoint::from_payload(&bytes[4..]).unwrap(), point);

    let unlock = FocusPoint::new(
        1.0,
        0.0,
        phone_as_webcam_proto::FocusAction::UnlockContinuous,
    )
    .unwrap();
    let bytes = unlock.to_frame().unwrap().encode().unwrap();
    assert_eq!(f32_at(&bytes, 4), 1.0);
    assert_eq!(f32_at(&bytes, 8), 0.0);
    assert_eq!(u32_at(&bytes, 12), 1);
    assert_eq!(FocusPoint::from_payload(&bytes[4..]).unwrap(), unlock);

    // 0x19 FocusDistance: flags at abs +4, distance at abs +8.
    let dist = FocusDistance::new(1, 0.5).unwrap();
    let bytes = dist.to_frame().unwrap().encode().unwrap();
    assert_eq!(bytes.len(), 12);
    assert_eq!(&bytes[..4], &[0x0c, 0x00, 0x00, 0x19]);
    assert_eq!(u32_at(&bytes, 4), 1);
    assert_eq!(f32_at(&bytes, 8), 0.5);
    assert_eq!(FocusDistance::from_payload(&bytes[4..]).unwrap(), dist);
}
