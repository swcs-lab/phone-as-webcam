//! Integration tests for the pure helpers in `phone_as_webcam_ui::model`.

use std::time::{Duration, Instant};

use phone_as_webcam_host::{
    AudioOutputMode, ControlCommand, DecoderKind, SelectedFormat, UiPhase, VideoSinkMode,
};
use phone_as_webcam_proto::{Codec, FocusAction, FormatEntry};
use phone_as_webcam_sinks::AudioDeviceInfo;
use phone_as_webcam_ui::model::*;

fn device(name: &str, is_default: bool) -> AudioDeviceInfo {
    AudioDeviceInfo {
        index: 0,
        name: name.to_owned(),
        is_default,
        sample_format: "F32".to_owned(),
        channels: 2,
        sample_rate: 48_000,
    }
}

fn form(endpoint: &str) -> ConnectForm {
    ConnectForm {
        endpoint: endpoint.to_owned(),
        passcode: String::new(),
        codec_raw: 1,
        audio: AudioChoice::Default,
    }
}

#[test]
fn connect_form_builds_expected_host_config() {
    let cfg = form("  127.0.0.1:1  ").to_host_config().unwrap();
    assert_eq!(cfg.connect, "127.0.0.1:1");
    assert_eq!(cfg.codec_raw, 1);
    assert!(cfg.audio);
    assert_eq!(cfg.passcode, None);
    assert_eq!(cfg.seconds, None);
    assert_eq!(cfg.audio_output, AudioOutputMode::Default);
    assert_eq!(cfg.video_sink, VideoSinkMode::Shm);
    assert_eq!(cfg.shm_name, SHM_NAME);
    assert_eq!(cfg.decoder, DecoderKind::Native);
    assert_eq!(cfg.read_timeout_ms, 100);
    assert_eq!(cfg.width, None);
    assert_eq!(cfg.height, None);
    assert_eq!(cfg.fps, None);
}

#[test]
fn connect_form_maps_codec_passcode_and_audio() {
    let mut f = form("192.168.1.8:4699");
    f.codec_raw = 2;
    f.passcode = "  123456  ".to_owned();
    f.audio = AudioChoice::Device("Speakers (USB)".to_owned());
    let cfg = f.to_host_config().unwrap();
    assert_eq!(cfg.codec_raw, 2);
    assert_eq!(cfg.passcode.as_deref(), Some("123456"));
    assert_eq!(
        cfg.audio_output,
        AudioOutputMode::Device("Speakers (USB)".to_owned())
    );

    f.passcode = "   ".to_owned();
    f.audio = AudioChoice::None;
    let cfg = f.to_host_config().unwrap();
    assert_eq!(cfg.passcode, None);
    assert_eq!(cfg.audio_output, AudioOutputMode::None);
}

#[test]
fn connect_form_rejects_bad_input() {
    assert!(form("").to_host_config().is_err());
    assert!(form("   ").to_host_config().is_err());
    assert!(form("192.168.1.8 4699").to_host_config().is_err());
    let mut f = form("127.0.0.1:4699");
    f.codec_raw = 3;
    let err = f.to_host_config().unwrap_err();
    assert!(err.contains("codec"), "{err}");
}

#[test]
fn audio_choices_and_labels() {
    let devices = vec![
        device("Speakers", true),
        device("Headset", false),
        device("Speakers", true),
    ];
    let choices = audio_choices(&devices);
    assert_eq!(
        choices,
        vec![
            AudioChoice::None,
            AudioChoice::Default,
            AudioChoice::Device("Speakers".to_owned()),
            AudioChoice::Device("Headset".to_owned()),
        ]
    );
    assert_eq!(
        audio_choice_label(&choices[0], &devices),
        "None (no playback)"
    );
    assert_eq!(audio_choice_label(&choices[1], &devices), "System default");
    assert_eq!(
        audio_choice_label(&choices[2], &devices),
        "Speakers (system default)"
    );
    assert_eq!(audio_choice_label(&choices[3], &devices), "Headset");
    assert_eq!(
        audio_choice_label(&AudioChoice::Device("Gone".to_owned()), &devices),
        "Gone (not found)"
    );
}

#[test]
fn fps_and_format_labels() {
    assert_eq!(format_fps(30.0), "30");
    assert_eq!(format_fps(29.97), "29.97");
    assert_eq!(format_fps(59.94), "59.94");
    assert_eq!(format_fps(24.5), "24.5");
    assert_eq!(format_fps(f32::NAN), "?");
    assert_eq!(format_label(1280, 720, 30.0), "1280x720 @ 30 fps");
    assert_eq!(
        format_entry_label(&FormatEntry::new(1920, 1080, 60.0)),
        "1920x1080 @ 60 fps"
    );
}

#[test]
fn selected_info_matches_and_labels() {
    let selected = SelectedFormat {
        selection: phone_as_webcam_proto::FormatSelect::new(true, Codec::H264, 1280, 720, 30.0)
            .unwrap(),
    };
    let info = SelectedInfo::from_selected(&selected);
    assert_eq!(info.codec_raw, 1);
    assert!(info.matches(&FormatEntry::new(1280, 720, 30.0)));
    assert!(info.matches(&FormatEntry::new(1280, 720, 30.02)));
    assert!(!info.matches(&FormatEntry::new(1920, 1080, 30.0)));
    assert!(!info.matches(&FormatEntry::new(1280, 720, 60.0)));
    assert_eq!(info.label(), "1280x720 @ 30 fps · H.264 · audio on");
}

#[test]
fn status_and_selection_lines() {
    assert_eq!(
        status_headline(UiPhase::Idle, "", None, None),
        "Idle · not connected"
    );
    assert_eq!(
        status_headline(
            UiPhase::Streaming,
            "192.168.1.8:4699",
            Some("Phone"),
            Some("abcd")
        ),
        "Streaming · 192.168.1.8:4699 · Peer Phone · UID abcd"
    );
    assert_eq!(
        selected_line(None, "System default"),
        "Selected: — · output System default"
    );

    let info = SelectedInfo {
        width: 1920,
        height: 1080,
        fps: 30.0,
        codec_raw: 2,
        audio_enable: false,
    };
    assert_eq!(
        selected_line(Some(&info), "None (no playback)"),
        "Selected: 1920x1080 @ 30 fps · HEVC · audio off · output None (no playback)"
    );
    assert_eq!(codec_name(2), "HEVC");
    assert_eq!(codec_name(9), "unknown codec");
}

#[test]
fn last_button_formatting() {
    assert_eq!(last_button_line(None), "Last phone button: —");
    assert_eq!(
        last_button_line(Some((BUTTON_ZOOM, 50))),
        "Last phone button: Zoom: 50"
    );
    assert_eq!(
        last_button_line(Some((BUTTON_AE_AWB_LOCK, 1))),
        "Last phone button: AE/AWB lock: 1"
    );
    assert_eq!(
        last_button_description(7, 0.5f32.to_bits()),
        "Exposure time: 0.500"
    );
    assert_eq!(
        last_button_description(8, (-0.25f32).to_bits()),
        "Exposure bias: -0.250"
    );
    assert_eq!(
        last_button_description(7, 0x7fc0_0000),
        "Exposure time: 0x7fc00000"
    );
    assert_eq!(last_button_description(99, 7), "Button 99: 7 (0x00000007)");
}

#[test]
fn placeholders_follow_phase() {
    assert_eq!(placeholder_title(UiPhase::Idle), "No preview yet");
    assert_eq!(placeholder_title(UiPhase::Error), "Session error");
    assert!(placeholder_hint(UiPhase::Idle, "").contains("Connect"));
    assert!(placeholder_hint(UiPhase::Connecting, "127.0.0.1:1").contains("127.0.0.1:1"));
    assert!(placeholder_hint(UiPhase::Connected, "x:1").contains("Handshake"));
    assert!(placeholder_hint(UiPhase::Streaming, "x:1").contains("first frame"));
    assert!(placeholder_hint(UiPhase::Ended, "x:1").contains("Connect"));
    assert!(placeholder_hint(UiPhase::Error, "x:1").contains("error"));
}

#[test]
fn truncate_label_respects_character_limit() {
    assert_eq!(truncate_label("Back camera", 20), "Back camera");
    assert_eq!(truncate_label("Back camera", 6), "Back …");
    assert_eq!(truncate_label("Back camera", 1), "…");
    assert_eq!(truncate_label("Back camera", 0), "");
    assert_eq!(truncate_label("Cámara trasera", 8), "Cámara …");
}

#[test]
fn zoom_track_mapping() {
    assert_eq!(zoom_from_track_x(0.0, 190.0), 0);
    assert_eq!(zoom_from_track_x(95.0, 190.0), 50);
    assert_eq!(zoom_from_track_x(190.0, 190.0), 100);
    assert_eq!(zoom_from_track_x(500.0, 190.0), 100);
    assert_eq!(zoom_from_track_x(-10.0, 190.0), 0);
    assert_eq!(zoom_from_track_x(f32::NAN, 190.0), 0);
    assert_eq!(zoom_from_track_x(10.0, 0.0), 0);
}

#[test]
fn preview_point_normalization_handles_aspect_fit() {
    // Same aspect: whole view maps linearly.
    let (x, y) = normalize_preview_point(350.0, 197.0, 700.0, 394.0, 1280, 720).unwrap();
    assert!((x - 0.5).abs() < 1e-4);
    assert!((y - 0.5).abs() < 1e-4);

    // 4:3 frame inside a 16:9 view is height-limited: 640x480 scaled by
    // 394/480 gives a 525.33 x 393.75 image centered at x = 87.33..612.67.
    let scale = 394.0 / 480.0;
    let x0 = (700.0 - 640.0 * scale) / 2.0;
    let x1 = 700.0 - x0;
    assert!(normalize_preview_point(50.0, 197.0, 700.0, 394.0, 640, 480).is_none());
    assert!(normalize_preview_point(650.0, 197.0, 700.0, 394.0, 640, 480).is_none());
    let (x, y) = normalize_preview_point(x0 + 1.0, 197.0, 700.0, 394.0, 640, 480).unwrap();
    assert!(x > 0.0 && x < 0.01, "{x}");
    assert!((y - 0.5).abs() < 1e-4, "{y}");
    let (x, _) = normalize_preview_point(x1 - 0.01, 197.0, 700.0, 394.0, 640, 480).unwrap();
    assert!((x - 1.0).abs() < 1e-3, "{x}");
    let (x, _) =
        normalize_preview_point(x0 + (x1 - x0) / 2.0, 197.0, 700.0, 394.0, 640, 480).unwrap();
    assert!((x - 0.5).abs() < 1e-3, "{x}");

    // 16:9 frame inside a 4:3 view gets letterboxed at y = 75..225.
    assert!(normalize_preview_point(200.0, 20.0, 400.0, 300.0, 1280, 720).is_none());
    let (_, y) = normalize_preview_point(200.0, 150.0, 400.0, 300.0, 1280, 720).unwrap();
    assert!((y - 0.5).abs() < 1e-4);

    assert!(normalize_preview_point(1.0, 1.0, 700.0, 394.0, 0, 720).is_none());
    assert!(normalize_preview_point(f32::NAN, 1.0, 700.0, 394.0, 1280, 720).is_none());
}

#[test]
fn nv12_layout_validation() {
    assert!(valid_nv12_layout(1280, 720, 1280 * 720 * 3 / 2));
    assert!(valid_nv12_layout(1920, 1080, 1920 * 1080 * 3 / 2));
    assert!(!valid_nv12_layout(1280, 720, 1280 * 720));
    assert!(!valid_nv12_layout(1281, 720, (1281 * 720 * 3) / 2));
    assert!(!valid_nv12_layout(0, 720, 0));
    assert!(!valid_nv12_layout(u32::MAX, u32::MAX, usize::MAX));
}

#[test]
fn focus_commands() {
    assert_eq!(
        focus_tap_command(0.25, 1.5),
        Some(ControlCommand::FocusPoint {
            x: 0.25,
            y: 1.0,
            action: FocusAction::TapLock,
        })
    );
    assert_eq!(focus_tap_command(f32::NAN, 0.5), None);
    assert_eq!(
        focus_auto_command(),
        ControlCommand::FocusDistance {
            flags: 0,
            distance: -1.0,
        }
    );
}

#[test]
fn client_state_clamps_zoom_and_toggles() {
    let mut state = ClientState::default();
    assert_eq!(state.zoom, 0);
    assert!(state.mic_on);
    assert!(!state.ae_locked);
    assert_eq!(state.set_zoom(150), 100);
    assert_eq!(state.step_zoom(-ZOOM_STEP), 95);
    assert_eq!(state.step_zoom(-500), 0);
}

#[test]
fn rate_meter_smooths_and_decays() {
    let t0 = Instant::now();
    let mut meter = RateMeter::default();
    assert_eq!(meter.update(0, t0), 0.0);
    // 15 frames in the first 0.5 s window => 30 fps.
    let t1 = t0 + Duration::from_millis(500);
    assert!((meter.update(15, t1) - 30.0).abs() < 0.01);
    // 16 frames in the next window => sample 32, smoothed 30*0.6 + 32*0.4 = 30.8.
    let t2 = t1 + Duration::from_millis(500);
    let fps = meter.update(31, t2);
    assert!((fps - 30.8).abs() < 0.05, "{fps}");
    // No frames for one window: the estimate decays toward zero.
    let t3 = t2 + Duration::from_millis(500);
    let decayed = meter.update(31, t3);
    assert!(decayed < fps && decayed > 0.0, "{decayed}");
    // Counter reset (new session) starts clean.
    assert_eq!(meter.update(0, t3 + Duration::from_millis(500)), 0.0);
}

#[test]
fn elapsed_formatting() {
    assert_eq!(format_elapsed(Duration::from_secs(0)), "00:00");
    assert_eq!(format_elapsed(Duration::from_secs(75)), "01:15");
    assert_eq!(format_elapsed(Duration::from_secs(6003)), "100:03");
}
