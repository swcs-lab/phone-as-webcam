//! Human-readable per-frame summaries built on phone-as-webcam-proto typed codecs.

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
    FocusDistance,
    FocusPoint,
    FormatList,
    FormatSelect,
    Frame,
    HostConstants,
    IsoInfo,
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
    FLAG_AUDIO_AVAILABLE,
    FLAG_HEVC_ADVERTISED,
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

use crate::{
    hex::hex_prefix,
    media::describe_video_packet,
    opus::describe_opus_packet,
};

/// Short type label used in log lines and summaries.
#[must_use]
pub const fn msg_type_label(msg_type: u8) -> &'static str {
    match msg_type {
        MSG_DEVICE_BLOCK => "device",
        MSG_RESET => "legacy_reset",
        MSG_HANDSHAKE_REQUEST => "legacy_handshake_request",
        MSG_HANDSHAKE_ACK => "legacy_handshake_reply",
        MSG_AUTHORIZED => "legacy_authorized",
        MSG_LEGACY_06 => "legacy_06",
        MSG_AUDIO => "audio",
        MSG_VIDEO => "video",
        MSG_TIMING_ACK => "timing_ack",
        MSG_FORMAT_LIST => "format_list",
        MSG_FORMAT_SELECT => "format_select",
        MSG_DIAGNOSTIC => "diagnostic",
        MSG_BUTTON => "button",
        MSG_HOST_CONSTANTS => "host_constants",
        MSG_FOCUS_POINT => "focus_point",
        MSG_ISO_INFO => "iso",
        MSG_EXP_TIME_INFO => "exp_time",
        MSG_EXP_BIAS_INFO => "exp_bias",
        MSG_WB_INFO => "wb",
        MSG_CHALLENGE => "challenge",
        MSG_CAMERA_LIST => "camera_list",
        MSG_FOCUS_DISTANCE => "focus_distance",
        MSG_STATUS_INDICATOR => "status_indicator",
        _ => "unknown",
    }
}

/// Summarize one frame payload using the typed phone-as-webcam-proto codecs.
///
/// # Errors
///
/// Returns the codec's [`ProtoError`] when a known frame type has a malformed
/// payload. Unknown types never fail.
pub fn summarize_frame(frame: &Frame, codec: Codec) -> Result<String, ProtoError> {
    match frame.msg_type {
        MSG_DEVICE_BLOCK | MSG_FORMAT_LIST | MSG_CAMERA_LIST | MSG_CHALLENGE | MSG_AUDIO
        | MSG_VIDEO => summarize_media(frame, codec),
        MSG_BUTTON => Ok(format_button(Button::from_frame(frame)?)),
        MSG_ISO_INFO | MSG_EXP_TIME_INFO | MSG_EXP_BIAS_INFO | MSG_WB_INFO | MSG_FOCUS_DISTANCE
        | MSG_TIMING_ACK | MSG_FORMAT_SELECT => summarize_control(frame),
        _ => summarize_other(frame),
    }
}

fn summarize_media(frame: &Frame, codec: Codec) -> Result<String, ProtoError> {
    match frame.msg_type {
        MSG_DEVICE_BLOCK => {
            let block = DeviceBlock::from_frame(frame)?;
            Ok(format!(
                "device uid={} category={} constant={} name={:?}",
                block.uid_hex(),
                block.category,
                block.constant,
                block.name
            ))
        }
        MSG_FORMAT_LIST => {
            let list = FormatList::from_frame(frame)?;
            Ok(format_format_list(&list))
        }
        MSG_CAMERA_LIST => {
            let list = CameraList::from_frame(frame)?;
            Ok(format!(
                "camera_list count={} current_index={} current_name={:?} cameras={:?}",
                list.count(),
                list.current_index,
                list.current_name(),
                list.cameras
            ))
        }
        MSG_CHALLENGE => {
            let challenge = Challenge::from_frame(frame)?;
            Ok(format!(
                "challenge reserved={} challenge=0x{:016x} ({})",
                challenge.reserved, challenge.challenge, challenge.challenge
            ))
        }
        MSG_AUDIO => {
            let audio = AudioFrame::from_frame(frame)?;
            Ok(format!(
                "audio reserved={} opus_len={} {}",
                audio.reserved,
                audio.opus.len(),
                describe_opus_packet(&audio.opus)
            ))
        }
        MSG_VIDEO => {
            let video = VideoFrame::from_frame(frame)?;
            Ok(format!(
                "video pts_seconds={} au_len={} {}",
                video.pts_seconds,
                video.data.len(),
                describe_video_packet(&video.data, codec)
            ))
        }
        _ => summarize_other(frame),
    }
}

fn summarize_control(frame: &Frame) -> Result<String, ProtoError> {
    match frame.msg_type {
        MSG_ISO_INFO => {
            let iso = IsoInfo::from_frame(frame)?;
            Ok(format!(
                "iso min={} max={} value={} manual={}",
                iso.min, iso.max, iso.value, iso.manual
            ))
        }
        MSG_EXP_TIME_INFO => {
            let info = ExpTimeInfo::from_frame(frame)?;
            Ok(format!(
                "exp_time min={} max={} value={} manual={}",
                info.min, info.max, info.value, info.manual
            ))
        }
        MSG_EXP_BIAS_INFO => {
            let info = ExpBiasInfo::from_frame(frame)?;
            Ok(format!(
                "exp_bias min={} max={} step={} value={}",
                info.min, info.max, info.step, info.value
            ))
        }
        MSG_WB_INFO => {
            let info = WbInfo::from_frame(frame)?;
            Ok(format!(
                "wb min={} max={} value={} manual={}",
                info.min, info.max, info.value, info.manual
            ))
        }
        MSG_FOCUS_DISTANCE => {
            let focus = FocusDistance::from_frame(frame)?;
            Ok(format!(
                "focus_distance flags=0x{:08x} manual={} distance={}",
                focus.flags,
                focus.is_manual(),
                focus.distance
            ))
        }
        MSG_TIMING_ACK => {
            let ack = TimingAck::from_frame(frame)?;
            Ok(format!(
                "timing_ack echo_ts={} interval={} render_duration={}",
                ack.echo_ts, ack.interval, ack.render_duration
            ))
        }
        MSG_FORMAT_SELECT => {
            let select = FormatSelect::from_frame(frame)?;
            Ok(format!(
                "format_select audio_enable={} codec={}({}) width={} height={} fps={}",
                select.audio_enable,
                select.codec.to_raw(),
                codec_name(select.codec),
                select.width,
                select.height,
                select.fps
            ))
        }
        _ => summarize_other(frame),
    }
}

fn summarize_other(frame: &Frame) -> Result<String, ProtoError> {
    match frame.msg_type {
        MSG_DIAGNOSTIC => {
            let diagnostic = Diagnostic::from_frame(frame)?;
            Ok(format!(
                "diagnostic a={} b={} text={:?}",
                diagnostic.a, diagnostic.b, diagnostic.text
            ))
        }
        MSG_HOST_CONSTANTS => {
            let constants = HostConstants::from_frame(frame)?;
            Ok(format!(
                "host_constants first={} second={}",
                constants.first, constants.second
            ))
        }
        MSG_FOCUS_POINT => {
            let point = FocusPoint::from_frame(frame)?;
            Ok(format!(
                "focus_point x={} y={} action={:?}",
                point.x, point.y, point.action
            ))
        }
        MSG_STATUS_INDICATOR => {
            let status = StatusIndicator::from_frame(frame)?;
            Ok(format!(
                "status_indicator total_cameras={} instance_idx={} status_val={}",
                status.total_cameras, status.instance_idx, status.status_val
            ))
        }
        MSG_RESET | MSG_HANDSHAKE_REQUEST | MSG_HANDSHAKE_ACK | MSG_AUTHORIZED | MSG_LEGACY_06 => {
            Ok(format!(
                "{} payload_len={}",
                msg_type_label(frame.msg_type),
                frame.payload.len()
            ))
        }
        other => Ok(format!(
            "unknown_type=0x{other:02x} payload_len={} prefix={}",
            frame.payload.len(),
            hex_prefix(&frame.payload, 16)
        )),
    }
}

fn format_format_list(list: &FormatList) -> String {
    let known_flags = FLAG_AUDIO_AVAILABLE | FLAG_HEVC_ADVERTISED;
    let unknown_flags = list.flags & !known_flags;
    let entries: Vec<String> = list
        .formats
        .iter()
        .map(|entry| format!("{}x{}@{}", entry.width, entry.height, entry.fps))
        .collect();
    format!(
        "format_list flags=0x{:08x} audio_available={} hevc_advertised={} unknown_flags=0x{:08x} count={} formats=[{}]",
        list.flags,
        list.audio_available(),
        list.hevc_advertised(),
        unknown_flags,
        list.formats.len(),
        entries.join(", ")
    )
}

fn format_button(button: Button) -> String {
    let float = if button.button == BUTTON_EXPOSURE_TIME || button.button == BUTTON_EXPOSURE_BIAS {
        format!(" float={}", f32::from_bits(button.value_bits))
    } else {
        String::new()
    };
    format!(
        "button id={}({}) value_bits=0x{:08x} raw={}{float}",
        button.button,
        button_name(button.button),
        button.value_bits,
        button.raw_value()
    )
}

const fn button_name(button: u32) -> &'static str {
    match button {
        BUTTON_AE_AWB_LOCK => "ae_awb_lock",
        BUTTON_FLASH => "flash",
        BUTTON_MIRROR => "mirror",
        BUTTON_ZOOM => "zoom",
        BUTTON_NEXT_CAMERA => "next_camera",
        BUTTON_ISO => "iso",
        BUTTON_EXPOSURE_TIME => "exposure_time",
        BUTTON_EXPOSURE_BIAS => "exposure_bias",
        BUTTON_WHITE_BALANCE => "white_balance",
        BUTTON_MIC => "mic",
        BUTTON_CLOSE => "close",
        BUTTON_FOCUS_ENABLE => "focus_enable",
        BUTTON_BATTERY => "battery",
        BUTTON_SELECT_CAMERA => "select_camera",
        _ => "unknown",
    }
}

/// Short codec label used in summaries.
#[must_use]
pub const fn codec_name(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "h264",
        Codec::Hevc => "hevc",
    }
}

/// Result of formatting one received frame log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameLogLine {
    /// Complete human-readable line.
    pub line: String,
    /// Whether typed payload decoding succeeded.
    pub decode_ok: bool,
}

/// Format one received frame log line:
/// `timestamp_ms=... frame=NNN type=0xTT(label) total_len=N | <summary>`.
///
/// Decode failures are recorded in the line (`DECODE_ERROR: ...`) with a hex
/// payload prefix instead of failing the whole log.
#[must_use]
pub fn format_rx_line(index: u64, timestamp_ms: u64, frame: &Frame, codec: Codec) -> FrameLogLine {
    let header = format!(
        "timestamp_ms={timestamp_ms} frame={index:03} type=0x{:02x}({}) total_len={}",
        frame.msg_type,
        msg_type_label(frame.msg_type),
        frame.total_len()
    );
    match summarize_frame(frame, codec) {
        Ok(summary) => FrameLogLine {
            line: format!("{header} | {summary}"),
            decode_ok: true,
        },
        Err(err) => FrameLogLine {
            line: format!(
                "{header} | DECODE_ERROR: {err} | payload_len={} payload_prefix={}",
                frame.payload.len(),
                hex_prefix(&frame.payload, 16)
            ),
            decode_ok: false,
        },
    }
}

/// Format one transmitted frame log line (`tx` replaces `frame=`).
#[must_use]
pub fn format_tx_line(timestamp_ms: u64, frame: &Frame, codec: Codec) -> String {
    let summary =
        summarize_frame(frame, codec).unwrap_or_else(|err| format!("SUMMARY_ERROR: {err}"));
    format!(
        "timestamp_ms={timestamp_ms} tx type=0x{:02x}({}) total_len={} | {summary}",
        frame.msg_type,
        msg_type_label(frame.msg_type),
        frame.total_len()
    )
}

#[cfg(test)]
mod tests {
    use phone_as_webcam_proto::{
        AudioFrame,
        Button,
        CameraList,
        Challenge,
        DeviceBlock,
        ExpBiasInfo,
        ExpTimeInfo,
        FocusDistance,
        FormatEntry,
        FormatList,
        Frame,
        IsoInfo,
        WbInfo,
        MSG_FORMAT_LIST,
    };

    use super::*;

    fn frame_of<T: ToFrameForTest>(value: &T) -> Frame {
        value.to_test_frame()
    }

    trait ToFrameForTest {
        fn to_test_frame(&self) -> Frame;
    }

    macro_rules! impl_to_frame {
        ($ty:ty) => {
            impl ToFrameForTest for $ty {
                fn to_test_frame(&self) -> Frame {
                    self.to_frame().expect("test frame encodes")
                }
            }
        };
    }

    impl_to_frame!(DeviceBlock);
    impl_to_frame!(FormatList);
    impl_to_frame!(CameraList);
    impl_to_frame!(Challenge);
    impl_to_frame!(AudioFrame);
    impl_to_frame!(VideoFrame);
    impl_to_frame!(Button);
    impl_to_frame!(IsoInfo);
    impl_to_frame!(ExpTimeInfo);
    impl_to_frame!(ExpBiasInfo);
    impl_to_frame!(WbInfo);
    impl_to_frame!(FocusDistance);
    impl_to_frame!(TimingAck);
    impl_to_frame!(FormatSelect);
    impl_to_frame!(HostConstants);

    #[test]
    fn device_block_summary() {
        let frame = frame_of(&DeviceBlock::android([0xab; 16], "Probe Phone"));
        let line = format_rx_line(0, 123, &frame, Codec::H264);
        assert!(line.decode_ok);
        assert!(
            line.line.starts_with(
                "timestamp_ms=123 frame=000 type=0x01(device) total_len=280 | device uid=ABAB"
            ),
            "{}",
            line.line
        );
        assert!(
            line.line
                .contains("category=2 constant=2 name=\"Probe Phone\""),
            "{}",
            line.line
        );
    }

    #[test]
    fn format_list_summary_includes_flags_and_entries() {
        let list = FormatList::new(
            FLAG_AUDIO_AVAILABLE | FLAG_HEVC_ADVERTISED | 0x0000_0100,
            vec![
                FormatEntry::new(1280, 720, 30.0),
                FormatEntry::new(640, 480, 30.0),
            ],
        );
        let frame = list.to_frame().expect("frame");
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert!(summary.contains("flags=0x00010101"), "{summary}");
        assert!(summary.contains("audio_available=true"), "{summary}");
        assert!(summary.contains("hevc_advertised=true"), "{summary}");
        assert!(summary.contains("unknown_flags=0x00000100"), "{summary}");
        assert!(summary.contains("count=2"), "{summary}");
        assert!(
            summary.contains("formats=[1280x720@30, 640x480@30]"),
            "{summary}"
        );
    }

    #[test]
    fn camera_list_summary_includes_names_and_current() {
        let list = CameraList::new(1, vec!["Back".to_owned(), "Front".to_owned()]);
        let frame = list.to_frame().expect("frame");
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert!(
            summary.contains("camera_list count=2 current_index=1 current_name=Some(\"Front\")"),
            "{summary}"
        );
        assert!(
            summary.contains("cameras=[\"Back\", \"Front\"]"),
            "{summary}"
        );
    }

    #[test]
    fn challenge_audio_and_video_summaries() {
        let frame = frame_of(&Challenge::new(0x0123_4567_89ab_cdef));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert!(
            summary.contains("challenge=0x0123456789abcdef"),
            "{summary}"
        );

        let audio = AudioFrame::new(vec![0x7c, 0x01, 0x02]);
        let frame = audio.to_frame().expect("frame");
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert!(summary.contains("reserved=0 opus_len=3"), "{summary}");
        assert!(
            summary.contains("toc=0x7c config=15 mode=hybrid"),
            "{summary}"
        );

        let annex_b = vec![
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1,
            0x65, 0x88, 0x84,
        ];
        let video = VideoFrame::new(1.25, annex_b).expect("video");
        let frame = video.to_frame().expect("frame");
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert!(summary.contains("pts_seconds=1.25"), "{summary}");
        assert!(summary.contains("au_len=23"), "{summary}");
        assert!(summary.contains("framing=annex-b"), "{summary}");
        assert!(
            summary.contains("keyframe=yes sps=yes pps=yes"),
            "{summary}"
        );
    }

    #[test]
    fn button_summaries() {
        let frame = frame_of(&Button::new(BUTTON_FLASH, 1));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert_eq!(summary, "button id=2(flash) value_bits=0x00000001 raw=1");

        let frame = frame_of(&Button::new(BUTTON_EXPOSURE_TIME, 1.0_f32.to_bits()));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert!(summary.contains("id=7(exposure_time)"), "{summary}");
        assert!(summary.contains("raw=1065353216"), "{summary}");
        assert!(summary.contains("float=1"), "{summary}");

        let frame = frame_of(&Button::new(99, 7));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert!(summary.contains("id=99(unknown)"), "{summary}");
    }

    #[test]
    fn telemetry_and_focus_summaries() {
        let frame = frame_of(&IsoInfo::new(100, 3200, 400, true));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert_eq!(summary, "iso min=100 max=3200 value=400 manual=true");

        let frame = frame_of(&ExpTimeInfo::new(0.001, 0.5, 0.01, false));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert!(
            summary.contains("exp_time min=0.001 max=0.5 value=0.01 manual=false"),
            "{summary}"
        );

        let frame = frame_of(&ExpBiasInfo::new(-2.0, 2.0, 0.5, -0.5));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert_eq!(summary, "exp_bias min=-2 max=2 step=0.5 value=-0.5");

        let frame = frame_of(&WbInfo::new(2000, 8000, -1, false));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert_eq!(summary, "wb min=2000 max=8000 value=-1 manual=false");

        let frame = frame_of(&FocusDistance::new(1, 0.25).expect("focus"));
        let summary = summarize_frame(&frame, Codec::H264).expect("summary");
        assert_eq!(
            summary,
            "focus_distance flags=0x00000001 manual=true distance=0.25"
        );
    }

    #[test]
    fn host_side_codecs_decode_from_unknown_or_legacy_frames() {
        let ack = frame_of(&TimingAck::new(3.5, 0.033, 0.0));
        let summary = summarize_frame(&ack, Codec::H264).expect("summary");
        assert!(summary.contains("timing_ack echo_ts=3.5"), "{summary}");

        let select =
            frame_of(&FormatSelect::new(false, Codec::Hevc, 1920, 1080, 30.0).expect("valid"));
        let summary = summarize_frame(&select, Codec::H264).expect("summary");
        assert_eq!(
            summary,
            "format_select audio_enable=false codec=2(hevc) width=1920 height=1080 fps=30"
        );

        let constants = frame_of(&HostConstants::DEFAULT);
        let summary = summarize_frame(&constants, Codec::H264).expect("summary");
        assert_eq!(summary, "host_constants first=12 second=17");

        let legacy = Frame::new(MSG_RESET, Vec::new()).expect("frame");
        let line = format_rx_line(3, 10, &legacy, Codec::H264);
        assert!(line.decode_ok);
        assert!(
            line.line.contains("type=0x02(legacy_reset)"),
            "{}",
            line.line
        );
        assert!(
            line.line.contains("legacy_reset payload_len=0"),
            "{}",
            line.line
        );
    }

    #[test]
    fn unknown_type_prints_length_and_prefix() {
        let frame = Frame::new(0x7f, vec![0x01, 0x02, 0x03]).expect("frame");
        let line = format_rx_line(5, 77, &frame, Codec::H264);
        assert!(line.decode_ok);
        assert!(line.line.contains("frame=005"), "{}", line.line);
        assert!(
            line.line.contains("type=0x7f(unknown) total_len=7"),
            "{}",
            line.line
        );
        assert!(
            line.line
                .contains("unknown_type=0x7f payload_len=3 prefix=01 02 03"),
            "{}",
            line.line
        );
    }

    #[test]
    fn malformed_known_frame_reports_decode_error_without_panicking() {
        let frame = Frame::new(MSG_BUTTON, vec![0x00, 0x01]).expect("frame");
        let line = format_rx_line(9, 88, &frame, Codec::H264);
        assert!(!line.decode_ok);
        assert!(
            line.line.contains("type=0x10(button) total_len=6"),
            "{}",
            line.line
        );
        assert!(
            line.line.contains("DECODE_ERROR: message 0x10"),
            "{}",
            line.line
        );
        assert!(line.line.contains("payload_prefix=00 01"), "{}", line.line);

        let list = Frame::new(MSG_FORMAT_LIST, vec![0; 4]).expect("frame");
        let line = format_rx_line(10, 99, &list, Codec::H264);
        assert!(!line.decode_ok);
        assert!(line.line.contains("DECODE_ERROR"), "{}", line.line);
    }

    #[test]
    fn tx_line_formatting() {
        let frame = frame_of(&HostConstants::DEFAULT);
        let line = format_tx_line(42, &frame, Codec::H264);
        assert_eq!(
            line,
            "timestamp_ms=42 tx type=0x11(host_constants) total_len=12 | host_constants first=12 second=17"
        );
    }
}
