//! Button scaling, focus validation, and generic `Message` dispatch tests.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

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
    HostConstants,
    IsoInfo,
    Message,
    ProtoError,
    StatusIndicator,
    TimingAck,
    VideoFrame,
    WbInfo,
    BUTTON_AE_AWB_LOCK,
    BUTTON_BATTERY,
    BUTTON_CLOSE,
    BUTTON_EXPOSURE_BIAS,
    BUTTON_EXPOSURE_TIME,
    BUTTON_FLASH,
    BUTTON_FOCUS_ENABLE,
    BUTTON_ISO,
    BUTTON_MIC,
    BUTTON_MIRROR,
    BUTTON_NEXT_CAMERA,
    BUTTON_SELECT_CAMERA,
    BUTTON_WHITE_BALANCE,
    BUTTON_ZOOM,
    FOCUS_AF_TAP_LOCK,
    FOCUS_AF_UNLOCK_CONTINUOUS,
    FOCUS_DISTANCE_AUTO,
    FOCUS_DISTANCE_FLAG_MANUAL,
    MAX_FRAME_PAYLOAD_LEN,
    MAX_VIDEO_PAYLOAD,
    MSG_AUDIO,
    MSG_AUTHORIZED,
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
    MSG_HANDSHAKE_ACK,
    MSG_HANDSHAKE_REQUEST,
    MSG_HOST_CONSTANTS,
    MSG_ISO_INFO,
    MSG_LEGACY_06,
    MSG_RESET,
    MSG_STATUS_INDICATOR,
    MSG_TIMING_ACK,
    MSG_VIDEO,
    MSG_WB_INFO,
};

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

// ---------------------------------------------------------------------------
// 0x10 Button
// ---------------------------------------------------------------------------

#[test]
fn button_golden_layout_and_unrestricted_decode() {
    let button = Button::new(4, 55);
    let frame = button.to_frame().unwrap();
    assert_eq!(frame.msg_type, MSG_BUTTON);
    assert_eq!(frame.payload.len(), 8);
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), 12);
    assert_eq!(&bytes[..4], &[0x0c, 0x00, 0x00, 0x10]);
    assert_eq!(u32_at(&bytes, 4), 4);
    assert_eq!(u32_at(&bytes, 8), 55);
    assert_eq!(Button::from_frame(&frame).unwrap(), button);
    assert_eq!(Button::from_payload(&frame.payload).unwrap(), button);

    // Decode does not restrict button numbers or value bits in either
    // direction (phone state events vs host commands).
    for (b, v) in [
        (0u32, 0u32),
        (1, 1),
        (999, 0xdead_beef),
        (u32::MAX, 0xffff_ffff),
    ] {
        let raw = Button::new(b, v);
        let round = Button::from_payload(&raw.to_payload().unwrap()).unwrap();
        assert_eq!(round, raw);
        assert_eq!(round.raw_value(), i32::from_le_bytes(v.to_le_bytes()));
    }

    for len in [0usize, 4, 7, 9, 12] {
        assert_eq!(
            Button::from_payload(&vec![0u8; len]).unwrap_err(),
            ProtoError::PayloadLength {
                msg_type: MSG_BUTTON,
                expected: 8,
                actual: len
            }
        );
    }
}

#[test]
fn button_host_ui_scaling_whitelist() {
    // Buttons 2, 3, 5, 10: forced to 0 regardless of the UI value.
    for button in [BUTTON_FLASH, BUTTON_MIRROR, BUTTON_NEXT_CAMERA, BUTTON_MIC] {
        for value in [0, 1, -1, 12345, i32::MAX, i32::MIN] {
            let out = Button::from_host_ui(button, value).unwrap();
            assert_eq!(out, Button::new(button, 0), "button {button} value {value}");
            assert_eq!(out.raw_value(), 0);
            assert_eq!(out.phone_value(), 0);
        }
    }

    // Button 11: always raw 2 (ignores UI value).
    for value in [0, 1, 2, 3, -7, i32::MAX, i32::MIN] {
        let out = Button::from_host_ui(BUTTON_CLOSE, value).unwrap();
        assert_eq!(out, Button::new(BUTTON_CLOSE, 2));
        assert_eq!(out.raw_value(), 2);
        assert_eq!(out.phone_value(), 2);
    }

    // Buttons 4, 6, 9, 14: raw 32-bit signed value passed through as
    // two's-complement bits (and interpreted back on the phone).
    for button in [
        BUTTON_ZOOM,
        BUTTON_ISO,
        BUTTON_WHITE_BALANCE,
        BUTTON_SELECT_CAMERA,
    ] {
        for value in [0, 1, 100, -1, -100, i32::MIN, i32::MAX] {
            let out = Button::from_host_ui(button, value).unwrap();
            assert_eq!(out.button, button);
            assert_eq!(out.raw_value(), value, "button {button} value {value}");
            assert_eq!(out.phone_value(), value, "button {button} value {value}");
        }
        let neg_one = Button::from_host_ui(button, -1).unwrap();
        assert_eq!(neg_one.value_bits, 0xffff_ffff, "two's complement -1");
        let min = Button::from_host_ui(button, i32::MIN).unwrap();
        assert_eq!(min.value_bits, 0x8000_0000);
    }

    // Ignored buttons: everything outside {2,3,4,5,6,7,8,9,10,11,14}.
    for button in [
        0u32,
        BUTTON_AE_AWB_LOCK,
        BUTTON_FOCUS_ENABLE,
        BUTTON_BATTERY,
        15,
        99,
        u32::MAX,
    ] {
        assert_eq!(Button::from_host_ui(button, 1), None, "button {button}");
    }
}

#[test]
fn button7_exposure_time_scaling_edge_cases() {
    // Negative signed int values all map to float -1.0 bits (auto); never raw
    // 0xffffffff.
    for value in [-1, -2, -10_000, -123_456, i32::MIN] {
        let b = Button::from_host_ui(BUTTON_EXPOSURE_TIME, value).unwrap();
        assert_eq!(b.button, 7);
        assert_eq!(b.value_bits, 0xbf80_0000, "value {value}");
        assert_eq!(b.value_bits, (-1.0f32).to_bits());
        assert_eq!(
            b.phone_value(),
            -1_000_000_000,
            "value {value} -> -1s in ns"
        );
    }

    // Zero maps to +0.0f (bits 0), which is NOT the auto sentinel.
    let zero = Button::from_host_ui(BUTTON_EXPOSURE_TIME, 0).unwrap();
    assert_eq!(zero.value_bits, 0x0000_0000);
    assert_eq!(zero.value_bits, 0.0f32.to_bits());
    assert_eq!(zero.phone_value(), 0);

    // Nonnegative values divide by 10000 as f32.
    let one_ms = Button::from_host_ui(BUTTON_EXPOSURE_TIME, 10).unwrap();
    assert_eq!(one_ms.value_bits, (10.0f32 / 10_000.0f32).to_bits());
    let one_sec = Button::from_host_ui(BUTTON_EXPOSURE_TIME, 10_000).unwrap();
    assert_eq!(one_sec.value_bits, 1.0f32.to_bits());
    assert_eq!(one_sec.value_bits, 0x3f80_0000);
    assert_eq!(one_sec.phone_value(), 1_000_000_000);
    let half = Button::from_host_ui(BUTTON_EXPOSURE_TIME, 5_000).unwrap();
    assert_eq!(half.value_bits, 0.5f32.to_bits());
    assert_eq!(half.value_bits, 0x3f00_0000);
    assert_eq!(half.phone_value(), 500_000_000);

    // Direct f32-seconds encoder.
    let direct = Button::exposure_time_seconds(1.5);
    assert_eq!(direct, Button::new(BUTTON_EXPOSURE_TIME, 1.5f32.to_bits()));
    assert_eq!(direct.phone_value(), 1_500_000_000);
    let direct_auto = Button::exposure_time_seconds(-1.0);
    assert_eq!(direct_auto.value_bits, 0xbf80_0000);
    assert_eq!(direct_auto.phone_value(), -1_000_000_000);
    assert_eq!(
        Button::exposure_time_seconds(0.0),
        Button::from_host_ui(BUTTON_EXPOSURE_TIME, 0).unwrap()
    );

    // i32::MAX mirrors C (float)value / 10000.0f.
    let max = Button::from_host_ui(BUTTON_EXPOSURE_TIME, i32::MAX).unwrap();
    #[allow(clippy::cast_precision_loss)]
    let expected = (i32::MAX as f32) / 10_000.0f32;
    assert_eq!(max.value_bits, expected.to_bits());
    assert_eq!(max.phone_value(), i32::MAX, "overflow saturates");
}

#[test]
fn button8_exposure_bias_scaling_edge_cases() {
    // Always (value as f32) / 10000.0f, including negative EV (no auto sentinel).
    let cases: [(i32, f32, i32); 6] = [
        (0, 0.0, 0),
        (10_000, 1.0, 1000),
        (-10_000, -1.0, -1000),
        (5_000, 0.5, 500),
        (-5_000, -0.5, -500),
        (2_500, 0.25, 250),
    ];
    for (value, expected_float, expected_phone) in cases {
        let b = Button::from_host_ui(BUTTON_EXPOSURE_BIAS, value).unwrap();
        assert_eq!(b.button, 8);
        assert_eq!(b.value_bits, expected_float.to_bits(), "value {value}");
        assert_eq!(b.phone_value(), expected_phone, "value {value}");
    }
    // Negative one step: -1 / 10000 as f32 bits, phone truncates toward zero.
    let tiny_neg = Button::from_host_ui(BUTTON_EXPOSURE_BIAS, -1).unwrap();
    assert_eq!(tiny_neg.value_bits, (-0.0001f32).to_bits());
    assert!(tiny_neg.value_bits != 0xffff_ffff);
    assert!(tiny_neg.raw_value() < 0);
    assert_eq!(tiny_neg.phone_value(), 0, "-0.1 milli-units truncates to 0");

    // i32::MIN is a valid negative float, not auto.
    let min = Button::from_host_ui(BUTTON_EXPOSURE_BIAS, i32::MIN).unwrap();
    #[allow(clippy::cast_precision_loss)]
    let expected = (i32::MIN as f32) / 10_000.0f32;
    assert_eq!(min.value_bits, expected.to_bits());
    assert!(f32::from_bits(min.value_bits) < 0.0);
    // The f32 product rounds before the saturating int cast, so the result is
    // the f32-rounded nanosecond-equivalent rather than exactly i32::MIN.
    #[allow(clippy::cast_possible_truncation)]
    let expected_phone = (expected * 1_000.0f32) as i32;
    assert_eq!(min.phone_value(), expected_phone);
    assert!(min.phone_value() < -200_000_000);
}

#[test]
fn button_phone_conversion_nan_and_overflow_safety() {
    // Button 7: float seconds * 1e9 -> i32 ns, saturating and NaN -> 0.
    let cases: [(u32, i32); 10] = [
        (1.0f32.to_bits(), 1_000_000_000),
        (2.0f32.to_bits(), 2_000_000_000),
        ((-1.0f32).to_bits(), -1_000_000_000),
        (0.0f32.to_bits(), 0),
        ((-0.0f32).to_bits(), 0),
        (3.0f32.to_bits(), i32::MAX),
        ((-3.0f32).to_bits(), i32::MIN),
        (f32::INFINITY.to_bits(), i32::MAX),
        (f32::NEG_INFINITY.to_bits(), i32::MIN),
        (f32::NAN.to_bits(), 0),
    ];
    for (bits, expected) in cases {
        let b = Button::new(BUTTON_EXPOSURE_TIME, bits);
        assert_eq!(b.phone_value(), expected, "bits {bits:#010x}");
    }
    // Signaling-NaN payload bit pattern also maps to 0 without panic.
    assert_eq!(Button::new(7, 0x7f80_0001).phone_value(), 0);

    // Button 8: float * 1000 -> i32, saturating and NaN -> 0.
    let cases: [(u32, i32); 9] = [
        (0.5f32.to_bits(), 500),
        ((-0.5f32).to_bits(), -500),
        (2.0f32.to_bits(), 2000),
        (0.0f32.to_bits(), 0),
        (3_000_000.0f32.to_bits(), i32::MAX),
        ((-3_000_000.0f32).to_bits(), i32::MIN),
        (f32::INFINITY.to_bits(), i32::MAX),
        (f32::NEG_INFINITY.to_bits(), i32::MIN),
        (f32::NAN.to_bits(), 0),
    ];
    for (bits, expected) in cases {
        let b = Button::new(BUTTON_EXPOSURE_BIAS, bits);
        assert_eq!(b.phone_value(), expected, "bits {bits:#010x}");
    }

    // Other buttons ignore float semantics entirely; bits are raw i32.
    let raw_neg = Button::new(BUTTON_ISO, u32::from_le_bytes((-5i32).to_le_bytes()));
    assert_eq!(raw_neg.phone_value(), -5);
    assert_eq!(raw_neg.raw_value(), -5);
    let raw_float_like = Button::new(BUTTON_ZOOM, (-1.0f32).to_bits());
    assert_eq!(
        raw_float_like.phone_value(),
        i32::from_le_bytes(0xbf80_0000u32.to_le_bytes())
    );
    assert_eq!(raw_float_like.raw_value(), -1_082_130_432);
}

// ---------------------------------------------------------------------------
// 0x12 FocusPoint
// ---------------------------------------------------------------------------

#[test]
fn focus_action_raw_mapping() {
    assert_eq!(FOCUS_AF_TAP_LOCK, 0);
    assert_eq!(FOCUS_AF_UNLOCK_CONTINUOUS, 1);
    assert_eq!(FocusAction::TapLock.to_raw(), 0);
    assert_eq!(FocusAction::UnlockContinuous.to_raw(), 1);
    assert_eq!(FocusAction::from_raw(0), Some(FocusAction::TapLock));
    assert_eq!(
        FocusAction::from_raw(1),
        Some(FocusAction::UnlockContinuous)
    );
    for raw in [2u32, 3, 255, u32::MAX] {
        assert_eq!(FocusAction::from_raw(raw), None);
    }
    assert!(!FocusAction::TapLock.autofocus_flag());
    assert!(FocusAction::UnlockContinuous.autofocus_flag());
}

#[test]
fn focus_point_coordinate_validation() {
    // Valid boundary and interior coordinates.
    for (x, y) in [
        (0.0f32, 0.0f32),
        (1.0, 1.0),
        (0.0, 1.0),
        (1.0, 0.0),
        (0.5, 0.25),
        (-0.0, 0.5),
    ] {
        assert!(
            FocusPoint::new(x, y, FocusAction::TapLock).is_ok(),
            "({x}, {y})"
        );
        assert!(FocusPoint::new(x, y, FocusAction::UnlockContinuous).is_ok());
    }

    // Invalid coordinates: NaN, infinities, outside [0, 1].
    let invalid = [
        f32::NAN,
        -f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -0.0001,
        1.0001,
        -1.0,
        2.0,
        100.0,
    ];
    for bad in invalid {
        let err = FocusPoint::new(bad, 0.5, FocusAction::TapLock).unwrap_err();
        match err {
            ProtoError::InvalidFocusPoint { x_bits, y_bits } => {
                assert_eq!(x_bits, bad.to_bits());
                assert_eq!(y_bits, 0.5f32.to_bits());
            }
            other => panic!("unexpected error for x={bad}: {other:?}"),
        }
        let err = FocusPoint::new(0.5, bad, FocusAction::TapLock).unwrap_err();
        match err {
            ProtoError::InvalidFocusPoint { x_bits, y_bits } => {
                assert_eq!(x_bits, 0.5f32.to_bits());
                assert_eq!(y_bits, bad.to_bits());
            }
            other => panic!("unexpected error for y={bad}: {other:?}"),
        }
    }

    // Direct field mutation is caught by validate() and to_payload().
    let mut bad = FocusPoint::new(0.5, 0.5, FocusAction::TapLock).unwrap();
    bad.x = f32::NAN;
    assert!(bad.validate().is_err());
    assert!(matches!(
        bad.to_payload(),
        Err(ProtoError::InvalidFocusPoint { .. })
    ));
    bad.x = 0.5;
    bad.y = 1.5;
    assert!(matches!(
        bad.to_frame(),
        Err(ProtoError::InvalidFocusPoint { .. })
    ));
}

#[test]
fn focus_point_decode_lengths_and_af_validation() {
    // Full payload with valid/invalid af dwords.
    let mut payload = FocusPoint::new(0.25, 0.75, FocusAction::TapLock)
        .unwrap()
        .to_payload()
        .unwrap();
    assert_eq!(payload.len(), 12);
    assert_eq!(
        FocusPoint::from_payload(&payload).unwrap().action,
        FocusAction::TapLock
    );

    payload[8..12].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(
        FocusPoint::from_payload(&payload).unwrap().action,
        FocusAction::UnlockContinuous
    );
    for af in [2u32, 3, 255, u32::MAX] {
        payload[8..12].copy_from_slice(&af.to_le_bytes());
        assert_eq!(
            FocusPoint::from_payload(&payload).unwrap_err(),
            ProtoError::InvalidFocusAction { af }
        );
    }

    // Invalid raw coordinates in a 12-byte payload are rejected on decode.
    let mut bad = FocusPoint::new(0.5, 0.5, FocusAction::TapLock)
        .unwrap()
        .to_payload()
        .unwrap();
    bad[0..4].copy_from_slice(&f32::NAN.to_bits().to_le_bytes());
    assert!(matches!(
        FocusPoint::from_payload(&bad),
        Err(ProtoError::InvalidFocusPoint { .. })
    ));
    let mut bad = FocusPoint::new(0.5, 0.5, FocusAction::TapLock)
        .unwrap()
        .to_payload()
        .unwrap();
    bad[4..8].copy_from_slice(&(-0.25f32).to_bits().to_le_bytes());
    assert!(matches!(
        FocusPoint::from_payload(&bad),
        Err(ProtoError::InvalidFocusPoint { .. })
    ));

    // Short payload (x, y only; total 12) => TapLock default.
    let short = &FocusPoint::new(0.1, 0.2, FocusAction::UnlockContinuous)
        .unwrap()
        .to_payload()
        .unwrap()[..8];
    let decoded = FocusPoint::from_payload(short).unwrap();
    assert_eq!(decoded.action, FocusAction::TapLock);
    assert_eq!(decoded.x, 0.1);
    assert_eq!(decoded.y, 0.2);
    // Short payload with invalid coordinates still rejected.
    let mut bad_short = short.to_vec();
    bad_short[0..4].copy_from_slice(&f32::INFINITY.to_bits().to_le_bytes());
    assert!(matches!(
        FocusPoint::from_payload(&bad_short),
        Err(ProtoError::InvalidFocusPoint { .. })
    ));

    // Partial af fields (payload 9..=11 => total 13..=15) and all other
    // lengths are rejected. Encoding is always the exact 16-byte frame.
    for len in [0usize, 1, 4, 7, 9, 10, 11, 13, 16, 20] {
        let payload = vec![0u8; len];
        assert_eq!(
            FocusPoint::from_payload(&payload).unwrap_err(),
            ProtoError::PayloadLength {
                msg_type: MSG_FOCUS_POINT,
                expected: 12,
                actual: len
            },
            "len {len}"
        );
        let frame = Frame::new(MSG_FOCUS_POINT, payload).unwrap();
        assert!(FocusPoint::from_frame(&frame).is_err());
        assert!(Message::from_frame(&frame).is_err());
    }
    let encoded = FocusPoint::new(0.5, 0.5, FocusAction::UnlockContinuous)
        .unwrap()
        .to_frame()
        .unwrap();
    assert_eq!(encoded.total_len(), 16);
    assert_eq!(encoded.payload.len(), 12);
}

#[test]
fn focus_point_invalid_coordinates_with_af_one_are_rejected() {
    // Invalid coordinates with a valid af=1 dword are still rejected as focus
    // point errors (not action errors), and valid af=1 full payloads decode.
    for (bad_x, bad_y) in [
        (2.0f32, 0.5f32),
        (0.5, -1.0),
        (f32::NAN, 0.5),
        (0.5, f32::INFINITY),
    ] {
        let mut payload = FocusPoint::new(0.5, 0.5, FocusAction::UnlockContinuous)
            .unwrap()
            .to_payload()
            .unwrap();
        payload[0..4].copy_from_slice(&bad_x.to_bits().to_le_bytes());
        payload[4..8].copy_from_slice(&bad_y.to_bits().to_le_bytes());
        payload[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert!(
            matches!(
                FocusPoint::from_payload(&payload),
                Err(ProtoError::InvalidFocusPoint { .. })
            ),
            "({bad_x}, {bad_y}, af=1)"
        );
    }
    let mut valid_unlock = FocusPoint::new(0.0, 1.0, FocusAction::UnlockContinuous)
        .unwrap()
        .to_payload()
        .unwrap();
    valid_unlock[8..12].copy_from_slice(&1u32.to_le_bytes());
    let decoded_unlock = FocusPoint::from_payload(&valid_unlock).unwrap();
    assert_eq!(decoded_unlock.action, FocusAction::UnlockContinuous);
    assert!(decoded_unlock.action.autofocus_flag());
}

// ---------------------------------------------------------------------------
// 0x19 FocusDistance
// ---------------------------------------------------------------------------

#[test]
fn focus_distance_manual_and_auto_semantics() {
    assert_eq!(FOCUS_DISTANCE_FLAG_MANUAL, 1);
    assert_eq!(FOCUS_DISTANCE_AUTO, -1.0);

    // Manual distance 0.0 (closest) .. 1.0 (infinity).
    for d in [0.0f32, 0.25, 0.5, 1.0] {
        let fd = FocusDistance::manual(d).unwrap();
        assert_eq!(fd.flags, 1);
        assert_eq!(fd.distance, d);
        assert!(fd.is_manual());
        assert_eq!(fd.manual_distance(), Some(d));
        assert_eq!(fd.effective_phone_distance(), d);
        let round = FocusDistance::from_payload(&fd.to_payload().unwrap()).unwrap();
        assert_eq!(round, fd);
    }
    for bad in [-0.0001f32, 1.0001, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(
            FocusDistance::manual(bad).unwrap_err(),
            ProtoError::InvalidFocusDistance {
                distance_bits: bad.to_bits()
            }
        );
    }

    // auto(): flags 0, distance -1.0.
    let auto = FocusDistance::auto();
    assert_eq!(auto.flags, 0);
    assert_eq!(auto.distance, -1.0);
    assert!(!auto.is_manual());
    assert_eq!(auto.manual_distance(), None);
    assert_eq!(auto.effective_phone_distance(), -1.0);

    // flags bit0 clear forces auto on the phone even when distance is 0..=1.
    let forced_auto = FocusDistance::new(0, 0.7).unwrap();
    assert!(!forced_auto.is_manual());
    assert_eq!(forced_auto.manual_distance(), None);
    assert_eq!(forced_auto.effective_phone_distance(), -1.0);
    let raw = FocusDistance::from_payload(&forced_auto.to_payload().unwrap()).unwrap();
    assert_eq!(raw, forced_auto);

    // Extra flag bits are preserved verbatim.
    let extra = FocusDistance::new(0x8000_0000 | 0x0000_0002 | 1, 0.3).unwrap();
    assert!(extra.is_manual());
    assert_eq!(extra.manual_distance(), Some(0.3));
    assert_eq!(extra.flags, 0x8000_0003);
    let round = FocusDistance::from_payload(&extra.to_payload().unwrap()).unwrap();
    assert_eq!(round.flags, 0x8000_0003);

    // Negative finite distances are accepted at the codec boundary (-1.0 is
    // the documented auto value; other negatives mean continuous AF).
    for negative in [-1.0f32, -0.5, -123.0, -0.0001] {
        let fd = FocusDistance::new(1, negative).unwrap();
        assert!(fd.is_manual());
        assert_eq!(fd.manual_distance(), None, "out of 0..=1 manual range");
        assert_eq!(fd.effective_phone_distance(), negative);
        let round = FocusDistance::from_payload(&fd.to_payload().unwrap()).unwrap();
        assert_eq!(round, fd);
    }

    // Values above 1 are accepted by the raw codec constructor (only non-finite
    // is rejected there); range is enforced only by manual helpers.
    let out_of_range = FocusDistance::new(1, 1.5).unwrap();
    assert_eq!(out_of_range.manual_distance(), None);
    assert!(FocusDistance::manual(1.5).is_err());
    assert!(FocusDistance::new(1, -0.5).is_ok());

    // Direct field mutation to a non-finite distance falls back to auto in
    // both helpers (matching the phone's `distance >= 0` check being false).
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mutated = FocusDistance {
            flags: 1,
            distance: bad,
        };
        assert_eq!(mutated.manual_distance(), None);
        assert_eq!(mutated.effective_phone_distance(), FOCUS_DISTANCE_AUTO);
        assert!(mutated.validate().is_err());
    }
}

#[test]
fn focus_distance_rejects_non_finite_everywhere() {
    for bad in [f32::NAN, -f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(
            FocusDistance::new(1, bad).unwrap_err(),
            ProtoError::InvalidFocusDistance {
                distance_bits: bad.to_bits()
            }
        );
        let mut payload = FocusDistance::auto().to_payload().unwrap();
        payload[4..8].copy_from_slice(&bad.to_bits().to_le_bytes());
        assert_eq!(
            FocusDistance::from_payload(&payload).unwrap_err(),
            ProtoError::InvalidFocusDistance {
                distance_bits: bad.to_bits()
            }
        );
        let frame = Frame::new(MSG_FOCUS_DISTANCE, payload).unwrap();
        assert!(Message::from_frame(&frame).is_err());
        let direct = FocusDistance {
            flags: 1,
            distance: bad,
        };
        assert_eq!(
            direct.to_payload().unwrap_err(),
            ProtoError::InvalidFocusDistance {
                distance_bits: bad.to_bits()
            }
        );
    }

    // Exact payload length 8 (total 12).
    for len in [0usize, 4, 7, 9, 12] {
        assert_eq!(
            FocusDistance::from_payload(&vec![0u8; len]).unwrap_err(),
            ProtoError::PayloadLength {
                msg_type: MSG_FOCUS_DISTANCE,
                expected: 8,
                actual: len
            }
        );
    }
}

// ---------------------------------------------------------------------------
// Message enum dispatch
// ---------------------------------------------------------------------------

fn sample_messages() -> Vec<(Message, u8, usize)> {
    vec![
        (
            Message::DeviceBlock(DeviceBlock::android([7u8; 16], "Phone")),
            MSG_DEVICE_BLOCK,
            0x114,
        ),
        (Message::Reset, MSG_RESET, 0),
        (Message::HandshakeRequest, MSG_HANDSHAKE_REQUEST, 0),
        (Message::HandshakeReply, MSG_HANDSHAKE_ACK, 0),
        (Message::Authorized, MSG_AUTHORIZED, 0),
        (Message::Legacy06, MSG_LEGACY_06, 0),
        (Message::Audio(AudioFrame::new(vec![1, 2, 3])), MSG_AUDIO, 7),
        (
            Message::Video(VideoFrame::new(0.5, vec![9, 8, 7, 6]).unwrap()),
            MSG_VIDEO,
            8,
        ),
        (
            Message::TimingAck(TimingAck::new(0.5, 0.01, 0.02)),
            MSG_TIMING_ACK,
            12,
        ),
        (
            Message::FormatList(FormatList::new(
                3,
                vec![
                    FormatEntry::new(640, 480, 30.0),
                    FormatEntry::new(1280, 720, 30.0),
                ],
            )),
            MSG_FORMAT_LIST,
            32,
        ),
        (
            Message::FormatSelect(FormatSelect::new(true, Codec::Hevc, 1280, 720, 30.0).unwrap()),
            MSG_FORMAT_SELECT,
            20,
        ),
        (
            Message::Diagnostic(Diagnostic::host_default()),
            MSG_DIAGNOSTIC,
            0x108,
        ),
        (Message::Button(Button::new(4, 55)), MSG_BUTTON, 8),
        (
            Message::HostConstants(HostConstants::DEFAULT),
            MSG_HOST_CONSTANTS,
            8,
        ),
        (
            Message::FocusPoint(FocusPoint::new(0.5, 0.5, FocusAction::UnlockContinuous).unwrap()),
            MSG_FOCUS_POINT,
            12,
        ),
        (
            Message::IsoInfo(IsoInfo::new(100, 3200, 800, true)),
            MSG_ISO_INFO,
            16,
        ),
        (
            Message::ExpTimeInfo(ExpTimeInfo::new(0.001, 1.0, 0.5, false)),
            MSG_EXP_TIME_INFO,
            16,
        ),
        (
            Message::ExpBiasInfo(ExpBiasInfo::new(-2.0, 2.0, 0.5, 0.0)),
            MSG_EXP_BIAS_INFO,
            16,
        ),
        (
            Message::WbInfo(WbInfo::new(2000, 8000, -1, false)),
            MSG_WB_INFO,
            16,
        ),
        (
            Message::Challenge(Challenge::new(0x1234_5678_9abc_def0)),
            MSG_CHALLENGE,
            12,
        ),
        (
            Message::CameraList(CameraList::new(1, vec!["A".into(), "B".into()])),
            MSG_CAMERA_LIST,
            8 + 512,
        ),
        (
            Message::FocusDistance(FocusDistance::auto()),
            MSG_FOCUS_DISTANCE,
            8,
        ),
        (
            Message::StatusIndicator(StatusIndicator::new(2, 1, 2)),
            MSG_STATUS_INDICATOR,
            12,
        ),
        (
            Message::Unknown(Frame::new(0x7f, vec![1, 2, 3]).unwrap()),
            0x7f,
            3,
        ),
    ]
}

#[test]
fn message_enum_round_trips_all_known_types() {
    for (message, msg_type, payload_len) in sample_messages() {
        assert_eq!(message.msg_type(), msg_type, "{message:?}");
        assert_eq!(message.is_unknown(), msg_type == 0x7f);
        let frame = message.to_frame().unwrap();
        assert_eq!(frame.msg_type, msg_type);
        assert_eq!(frame.payload.len(), payload_len, "{message:?}");
        assert_eq!(frame.total_len(), payload_len + 4);
        let bytes = message.encode().unwrap();
        assert_eq!(bytes, frame.encode().unwrap());
        let decoded = Message::from_frame(&frame).unwrap();
        assert_eq!(decoded, message, "roundtrip {message:?}");
        assert_eq!(
            Message::from_frame(&decoded.to_frame().unwrap()).unwrap(),
            decoded
        );
    }
}

#[test]
fn message_unknown_and_ignored_types() {
    // 0x0d/0x0e and arbitrary unknown types are preserved verbatim.
    for msg_type in [0x0du8, 0x0e, 0x0f, 0x1b, 0x7f, 0xff] {
        let frame = Frame::new(msg_type, vec![0xde, 0xad, 0xbe, 0xef]).unwrap();
        let message = Message::from_frame(&frame).unwrap();
        assert!(message.is_unknown());
        match &message {
            Message::Unknown(inner) => assert_eq!(inner, &frame),
            other => panic!("expected Unknown, got {other:?}"),
        }
        assert_eq!(message.msg_type(), msg_type);
        assert_eq!(message.to_frame().unwrap(), frame);
        assert_eq!(message.encode().unwrap(), frame.encode().unwrap());
    }

    // Unknown with an empty payload.
    let empty = Frame::new(0x0d, vec![]).unwrap();
    assert_eq!(
        Message::from_frame(&empty).unwrap(),
        Message::Unknown(empty.clone())
    );
}

#[test]
fn message_legacy_variants_are_tolerant_on_decode_and_canonical_on_encode() {
    let cases = [
        (MSG_RESET, Message::Reset),
        (MSG_HANDSHAKE_REQUEST, Message::HandshakeRequest),
        (MSG_HANDSHAKE_ACK, Message::HandshakeReply),
        (MSG_AUTHORIZED, Message::Authorized),
        (MSG_LEGACY_06, Message::Legacy06),
    ];
    for (msg_type, expected) in cases {
        // Header-only canonical frame: 4 bytes total.
        let frame = Frame::new(msg_type, vec![]).unwrap();
        assert_eq!(frame.encode().unwrap(), vec![0x04, 0x00, 0x00, msg_type]);
        assert_eq!(Message::from_frame(&frame).unwrap(), expected);
        assert_eq!(expected.to_frame().unwrap(), frame);
        assert_eq!(expected.msg_type(), msg_type);

        // Any payload within frame limits is tolerated on decode (notably 0x02
        // is documented as "4 (any >= 4)"), and encoding canonicalizes to empty.
        for payload in [vec![0u8; 1], vec![0u8; 4], vec![0xaa; 64]] {
            let with_payload = Frame::new(msg_type, payload).unwrap();
            let decoded = Message::from_frame(&with_payload).unwrap();
            assert_eq!(decoded, expected);
            assert_eq!(decoded.to_frame().unwrap(), frame);
        }
        assert_eq!(
            SessionEventProbe::event_name(
                &Message::from_frame(&Frame::new(msg_type, vec![]).unwrap()).unwrap()
            ),
            msg_type
        );
    }

    // Typed `from_frame` rejects mismatched types.
    let reset = Frame::new(MSG_RESET, vec![]).unwrap();
    assert_eq!(
        VideoFrame::from_frame(&reset).unwrap_err(),
        ProtoError::UnexpectedMessageType {
            expected: MSG_VIDEO,
            actual: MSG_RESET
        }
    );
    let wrong = Frame::new(0x99, vec![0; 12]).unwrap();
    assert_eq!(
        Challenge::from_frame(&wrong).unwrap_err(),
        ProtoError::UnexpectedMessageType {
            expected: MSG_CHALLENGE,
            actual: 0x99
        }
    );
}

/// Small helper so legacy tests can check the mapped event type byte without
/// depending on `SessionEvent` internals.
struct SessionEventProbe;
impl SessionEventProbe {
    fn event_name(message: &Message) -> u8 {
        use phone_as_webcam_proto::SessionEvent;
        match SessionEvent::from_message(message) {
            SessionEvent::Reset => MSG_RESET,
            SessionEvent::HandshakeRequest => MSG_HANDSHAKE_REQUEST,
            SessionEvent::Authorized => MSG_AUTHORIZED,
            SessionEvent::Other(t) => t,
            other => panic!("unexpected event {other:?}"),
        }
    }
}

#[test]
fn message_decode_rejects_malformed_known_types_but_not_unknown() {
    // Oversized payload on any type (constructed directly, bypassing new).
    let huge = Frame {
        msg_type: 0x0d,
        payload: vec![0u8; MAX_FRAME_PAYLOAD_LEN + 1],
    };
    assert_eq!(
        Message::from_frame(&huge).unwrap_err(),
        ProtoError::FrameTooLong {
            len: MAX_FRAME_PAYLOAD_LEN + 1 + 4
        }
    );
    // Unknown at the exact maximum payload is fine.
    let max_unknown = Frame {
        msg_type: 0x0d,
        payload: vec![0u8; MAX_FRAME_PAYLOAD_LEN],
    };
    assert!(Message::from_frame(&max_unknown).is_ok());

    // Known malformed payloads error rather than becoming Unknown.
    let bad_video = Frame::new(MSG_VIDEO, vec![0u8; 3]).unwrap();
    assert!(matches!(
        Message::from_frame(&bad_video),
        Err(ProtoError::PayloadTooShort { .. })
    ));
    let mut bad_select = FormatSelect::new(true, Codec::H264, 640, 480, 30.0)
        .unwrap()
        .to_payload()
        .unwrap();
    bad_select[4..8].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        Message::from_frame(&Frame::new(MSG_FORMAT_SELECT, bad_select).unwrap()).unwrap_err(),
        ProtoError::InvalidCodec { codec: 0 }
    );

    // Oversized direct frames for every legacy type (0x02..=0x06) are rejected
    // before any legacy tolerance applies.
    for msg_type in [
        MSG_RESET,
        MSG_HANDSHAKE_REQUEST,
        MSG_HANDSHAKE_ACK,
        MSG_AUTHORIZED,
        MSG_LEGACY_06,
    ] {
        let oversized = Frame {
            msg_type,
            payload: vec![0u8; MAX_FRAME_PAYLOAD_LEN + 1],
        };
        assert_eq!(
            Message::from_frame(&oversized).unwrap_err(),
            ProtoError::FrameTooLong {
                len: MAX_FRAME_PAYLOAD_LEN + 1 + 4
            },
            "msg_type {msg_type:#x}"
        );
    }

    // Video message at the maximum access unit round-trips through Message.
    let video = VideoFrame::new(1.0, vec![0u8; MAX_VIDEO_PAYLOAD]).unwrap();
    let msg = Message::Video(video);
    let frame = msg.to_frame().unwrap();
    let bytes = frame.encode().unwrap();
    assert_eq!(bytes.len(), phone_as_webcam_proto::MAX_FRAME_LEN);
    assert_eq!(u32_at(&bytes, 0), 0x084c_4b40);
    let mut fb = phone_as_webcam_proto::FrameBuffer::new();
    fb.push(&bytes).unwrap();
    let popped = fb.pop_frame().unwrap().unwrap();
    assert_eq!(Message::from_frame(&popped).unwrap(), msg);
    fb.finish().unwrap();
}
