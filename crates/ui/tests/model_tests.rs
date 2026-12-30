//! Integration tests for the pure helpers in `phone_as_webcam_ui::model`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::redundant_clone,
    clippy::cloned_ref_to_slice_refs,
    clippy::assert_is_empty
)]

use std::time::{
    Duration,
    Instant,
};

use phone_as_webcam_host::{
    AudioOutputMode,
    BatteryLevel,
    ControlCommand,
    DecoderKind,
    DoctorCheck,
    DoctorReport,
    DoctorStatus,
    PhoneBattery,
    SelectedFormat,
    UiAudioStatus,
    UiPhase,
    VideoSinkMode,
};
use phone_as_webcam_proto::{
    Codec,
    FocusAction,
    FormatEntry,
};
use phone_as_webcam_sinks::AudioDeviceInfo;
use phone_as_webcam_ui::{
    model::*,
    shell::*,
};

fn device(name: &str, is_default: bool) -> AudioDeviceInfo {
    AudioDeviceInfo {
        index: 0,
        id: Some(format!("render:{name}")),
        name: name.to_owned(),
        is_default,
        sample_format: "F32".to_owned(),
        channels: 2,
        sample_rate: 48_000,
        microphone_capable: false,
        microphone_capture: None,
        microphone_capture_id: None,
    }
}

fn mic_device(name: &str, capture: &str) -> AudioDeviceInfo {
    AudioDeviceInfo {
        microphone_capable: true,
        microphone_capture: Some(capture.to_owned()),
        microphone_capture_id: Some(format!("capture:{capture}")),
        ..device(name, false)
    }
}

fn audio_status(device: &str, microphone_capable: bool) -> UiAudioStatus {
    UiAudioStatus {
        device: device.to_owned(),
        microphone_capable,
        microphone_capture: microphone_capable
            .then(|| "CABLE Output (VB-Audio Virtual Cable)".to_owned()),
        peak_level: 0.25,
        stream_errors: 0,
        last_stream_error: None,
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
#[allow(clippy::too_many_lines)]
fn microphone_targets_are_labelled_first_and_persisted() {
    let cable = mic_device(
        "CABLE Input (VB-Audio Virtual Cable)",
        "CABLE Output (VB-Audio Virtual Cable)",
    );
    let speakers = device("Speakers", true);
    assert!(!has_microphone_target(std::slice::from_ref(&speakers)));
    assert!(has_microphone_target(&[speakers.clone(), cable.clone()]));

    let choices = audio_choices(&[speakers.clone(), cable.clone()]);
    assert_eq!(
        choices,
        vec![
            AudioChoice::None,
            AudioChoice::Default,
            AudioChoice::Device(cable.name.clone()),
            AudioChoice::Device(speakers.name.clone()),
        ]
    );
    assert_eq!(
        audio_choice_label(&choices[2], &[speakers.clone(), cable.clone()]),
        "Microphone: CABLE Input (VB-Audio Virtual Cable) → CABLE Output (VB-Audio Virtual Cable)"
    );
    assert_eq!(
        suggested_microphone_choice(&[speakers.clone(), cable.clone()]),
        Some(AudioChoice::Device(cable.name.clone()))
    );
    assert_eq!(
        suggested_microphone_choice(std::slice::from_ref(&speakers)),
        None
    );
    assert!(!is_microphone_route(
        &AudioChoice::None,
        &[speakers.clone(), cable.clone()]
    ));
    assert!(!is_microphone_route(
        &AudioChoice::Default,
        &[speakers.clone(), cable.clone()]
    ));
    assert!(is_microphone_route(
        &choices[2],
        &[speakers.clone(), cable.clone()]
    ));
    // `Default` is a microphone route only when the system default itself is
    // a microphone-capable cable endpoint.
    let default_cable = AudioDeviceInfo {
        is_default: true,
        ..cable.clone()
    };
    assert!(is_microphone_route(
        &AudioChoice::Default,
        &[speakers.clone(), default_cable.clone()]
    ));
    assert_eq!(
        audio_choice_label(
            &AudioChoice::Device(default_cable.name.clone()),
            &[speakers.clone(), default_cable]
        ),
        "Microphone: CABLE Input (VB-Audio Virtual Cable) → CABLE Output (VB-Audio Virtual Cable) (system default)"
    );

    // With two cables, the one-click suggestion and the capture hint must name
    // the same cable: the system default cable wins over the first listed one.
    let cable_a = mic_device(
        "CABLE-A Input (VB-Audio Cable A)",
        "CABLE-A Output (VB-Audio Cable A)",
    );
    let cable_b = AudioDeviceInfo {
        is_default: true,
        ..mic_device(
            "CABLE-B Input (VB-Audio Cable B)",
            "CABLE-B Output (VB-Audio Cable B)",
        )
    };
    let two_cables = vec![speakers.clone(), cable_a, cable_b.clone()];
    assert_eq!(
        suggested_microphone_choice(&two_cables),
        Some(AudioChoice::Device(cable_b.name.clone()))
    );
    assert_eq!(
        microphone_capture_hint(&AudioChoice::None, &two_cables, None),
        "CABLE-B Output (VB-Audio Cable B)"
    );
    assert_eq!(
        microphone_capture_hint(&AudioChoice::Default, &two_cables, None),
        "CABLE-B Output (VB-Audio Cable B)"
    );

    let hint = microphone_capture_hint(&choices[2], &[speakers.clone(), cable.clone()], None);
    assert_eq!(hint, "CABLE Output (VB-Audio Virtual Cable)");
    // Before connecting with System default selected, the hint still names the
    // detected cable's capture endpoint instead of a generic placeholder.
    assert_eq!(
        microphone_capture_hint(
            &AudioChoice::Default,
            &[speakers.clone(), cable.clone()],
            None
        ),
        "CABLE Output (VB-Audio Virtual Cable)"
    );
    let status = audio_status(&cable.name, true);
    assert_eq!(
        microphone_capture_hint(&AudioChoice::Default, &[], Some(&status)),
        "CABLE Output (VB-Audio Virtual Cable)"
    );

    for choice in [
        AudioChoice::None,
        AudioChoice::Default,
        AudioChoice::Device("CABLE Input (VB-Audio Virtual Cable)".to_owned()),
    ] {
        let text = serialize_audio_choice(&choice);
        assert_eq!(parse_audio_choice(&text), Some(choice));
    }
    assert_eq!(
        parse_audio_choice("default\r\n"),
        Some(AudioChoice::Default)
    );
    assert_eq!(parse_audio_choice("device:   "), None);
    assert_eq!(parse_audio_choice("bogus"), None);
    assert_eq!(
        parse_audio_choice("device:Line 1 (Virtual Audio Cable)\n"),
        Some(AudioChoice::Device(
            "Line 1 (Virtual Audio Cable)".to_owned()
        ))
    );
    assert_eq!(
        parse_audio_choice("device: CABLE Input "),
        Some(AudioChoice::Device(" CABLE Input ".to_owned()))
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn microphone_status_is_honest_about_route_and_availability() {
    let route = audio_status("CABLE Input (VB-Audio Virtual Cable)", true);
    let speakers = audio_status("Speakers (Realtek(R) Audio)", false);
    let base = MicObservation {
        active: true,
        controls_ready: true,
        audio_enabled: Some(true),
        audio_available: Some(true),
        echo: Some(true),
        optimistic_on: true,
        audio_error: None,
        audio_stalled: false,
        audio_status: Some(&route),
    };

    let live = microphone_status(&base);
    assert_eq!(live.state, MicState::Live);
    assert_eq!(
        live.label,
        "Mic live · CABLE Input (VB-Audio Virtual Cable)"
    );
    assert!(live.toggle_enabled);
    assert!(live.is_on(&base));

    let muted = microphone_status(&MicObservation {
        echo: Some(false),
        optimistic_on: false,
        ..base
    });
    assert_eq!(muted.state, MicState::Muted);
    assert_eq!(muted.label, "Mic muted");
    assert!(muted.toggle_enabled);
    assert!(!muted.is_on(&MicObservation {
        echo: Some(false),
        optimistic_on: false,
        ..base
    }));

    // Before the first echo the optimistic toggle state is shown.
    let optimistic = microphone_status(&MicObservation {
        echo: None,
        optimistic_on: true,
        ..base
    });
    assert_eq!(optimistic.state, MicState::Live);

    let disabled_format = microphone_status(&MicObservation {
        audio_enabled: Some(false),
        ..base
    });
    assert_eq!(disabled_format.state, MicState::Unavailable);
    assert_eq!(disabled_format.label, "Microphone unavailable");
    assert!(!disabled_format.toggle_enabled);
    assert!(disabled_format
        .detail
        .as_deref()
        .unwrap()
        .contains("disabled"));

    let denied = microphone_status(&MicObservation {
        audio_available: Some(false),
        ..base
    });
    assert_eq!(denied.state, MicState::Unavailable);
    assert!(denied.detail.as_deref().unwrap().contains("RECORD_AUDIO"));
    assert!(!denied.toggle_enabled);

    let open_failed = microphone_status(&MicObservation {
        audio_error: Some("no output device matching 'CABLE Input'"),
        ..base
    });
    assert_eq!(open_failed.state, MicState::Unavailable);
    assert!(open_failed
        .detail
        .as_deref()
        .unwrap()
        .contains("CABLE Input"));
    assert!(!open_failed.toggle_enabled);

    // Sender echo false merely means muted; it must not be guessed as
    // unavailable (the phone can start muted).
    let starts_muted = microphone_status(&MicObservation {
        echo: Some(false),
        optimistic_on: false,
        ..base
    });
    assert_eq!(starts_muted.state, MicState::Muted);
    assert!(starts_muted.toggle_enabled);

    let stalled = microphone_status(&MicObservation {
        audio_stalled: true,
        ..base
    });
    assert_eq!(stalled.state, MicState::Unavailable);
    assert!(stalled
        .detail
        .as_deref()
        .unwrap()
        .contains("No audio frames"));
    assert!(stalled.toggle_enabled);

    let not_routed = microphone_status(&MicObservation {
        audio_status: Some(&speakers),
        ..base
    });
    assert_eq!(not_routed.state, MicState::NotRouted);
    assert_eq!(not_routed.label, "Not routed");
    assert!(not_routed.toggle_enabled);
    assert!(not_routed.is_on(&MicObservation {
        audio_status: Some(&speakers),
        ..base
    }));

    let no_output = microphone_status(&MicObservation {
        audio_status: None,
        ..base
    });
    assert_eq!(no_output.state, MicState::NotRouted);

    let errored = UiAudioStatus {
        stream_errors: 2,
        last_stream_error: Some("device lost".to_owned()),
        ..route.clone()
    };
    let broken = microphone_status(&MicObservation {
        audio_status: Some(&errored),
        ..base
    });
    assert_eq!(broken.state, MicState::NotRouted);
    assert!(broken.detail.as_deref().unwrap().contains("device lost"));
    assert!(broken.toggle_enabled);

    let idle = microphone_status(&MicObservation {
        active: false,
        ..base
    });
    assert_eq!(idle.state, MicState::NotRouted);
    assert!(!idle.toggle_enabled);
}

#[test]
fn renamed_cable_endpoints_are_detected_and_migrate_legacy_saved_routes() {
    let renamed = mic_device(
        "phone as webcam playback (VB-Audio Virtual Cable)",
        "phone as webcam microphone (VB-Audio Virtual Cable)",
    );
    let renamed_bare = mic_device("phone as webcam playback", "phone as webcam microphone");
    let speakers = device("Speakers", true);

    assert!(has_microphone_target(&[speakers.clone(), renamed.clone()]));
    assert_eq!(
        suggested_microphone_choice(&[speakers.clone(), renamed.clone()]),
        Some(AudioChoice::Device(renamed.name.clone()))
    );
    assert_eq!(
        audio_choice_label(
            &AudioChoice::Device(renamed.name.clone()),
            &[speakers.clone(), renamed.clone()]
        ),
        "Microphone: phone as webcam playback (VB-Audio Virtual Cable) → phone as webcam microphone (VB-Audio Virtual Cable)"
    );
    assert_eq!(
        microphone_capture_hint(
            &AudioChoice::Device(renamed_bare.name.clone()),
            &[speakers.clone(), renamed_bare.clone()],
            None
        ),
        "phone as webcam microphone"
    );

    // A legacy saved route that only has the old VB-Cable name migrates to
    // the renamed playback endpoint instead of falling back to speakers.
    let legacy = SavedAudioChoice {
        choice: AudioChoice::Device("CABLE Input (VB-Audio Virtual Cable)".to_owned()),
        device_id: None,
        capture_name: None,
        capture_id: None,
    };
    assert_eq!(
        resolve_audio_choice(&legacy, &[speakers, renamed.clone()]),
        Some(AudioChoice::Device(renamed.name.clone()))
    );

    // Endpoint ID wins over the old name even when both changed.
    let stable = SavedAudioChoice {
        choice: AudioChoice::Device("old friendly name".to_owned()),
        device_id: renamed.id.clone(),
        capture_name: None,
        capture_id: None,
    };
    assert_eq!(
        resolve_audio_choice(&stable, &[renamed.clone()]),
        Some(AudioChoice::Device(renamed.name.clone()))
    );

    // Saved settings round-trip IDs and capture metadata; the legacy single
    // line remains parseable.
    let saved = saved_audio_choice_for(
        &AudioChoice::Device(renamed.name.clone()),
        &[renamed.clone()],
    );
    let text = serialize_audio_settings(&saved);
    assert_eq!(parse_audio_settings(&text), Some(saved));
    assert_eq!(
        parse_audio_settings("device:CABLE Input (VB-Audio Virtual Cable)\r\n"),
        Some(SavedAudioChoice {
            choice: AudioChoice::Device("CABLE Input (VB-Audio Virtual Cable)".to_owned()),
            device_id: None,
            capture_name: None,
            capture_id: None,
        })
    );
}

#[test]
fn missing_saved_route_is_not_routed_and_default_playback_warns() {
    let speakers = device("Speakers", true);
    let missing = SavedAudioChoice {
        choice: AudioChoice::Device("Saved cable that disappeared".to_owned()),
        device_id: Some("gone-id".to_owned()),
        capture_name: None,
        capture_id: None,
    };
    assert_eq!(resolve_audio_choice(&missing, &[speakers.clone()]), None);
    assert_eq!(AudioChoice::NotRouted.to_mode(), AudioOutputMode::None);
    assert_eq!(
        serialize_audio_choice(&AudioChoice::NotRouted),
        "not-routed"
    );
    assert_eq!(
        parse_audio_choice("not-routed"),
        Some(AudioChoice::NotRouted)
    );
    assert_eq!(
        audio_choice_label(&AudioChoice::NotRouted, &[speakers.clone()]),
        "Not routed (saved output unavailable)"
    );

    let default_cable = AudioDeviceInfo {
        is_default: true,
        ..mic_device(
            "phone as webcam playback (VB-Audio Virtual Cable)",
            "phone as webcam microphone (VB-Audio Virtual Cable)",
        )
    };
    assert!(microphone_route_default_playback_warning(
        &AudioChoice::Device(default_cable.name.clone()),
        &[speakers.clone(), default_cable.clone()]
    )
    .is_some_and(|warning| warning.contains("default playback device")));
    assert!(microphone_route_default_playback_warning(
        &AudioChoice::Default,
        &[speakers.clone(), default_cable.clone()]
    )
    .is_some());
    let non_default_cable = mic_device("phone as webcam playback", "phone as webcam microphone");
    assert_eq!(
        microphone_route_default_playback_warning(
            &AudioChoice::Device(non_default_cable.name.clone()),
            &[speakers, non_default_cable]
        ),
        None
    );
}

#[test]
fn battery_readout_tracks_value_levels_and_staleness() {
    let t0 = Instant::now();
    assert_eq!(battery_display(None, t0), None);

    for percent in [0_u8, 1, 50, 100] {
        let battery = PhoneBattery::from_percent(percent, t0).unwrap();
        let display = battery_display(Some(battery), t0).unwrap();
        assert!(display.text.contains(&format!("{percent}%")), "{display:?}");
        assert!(!display.stale);
    }

    let normal = battery_display(
        PhoneBattery::from_percent(21, t0),
        t0 + Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(normal.text, "Phone battery 21%");
    assert_eq!(normal.level, BatteryLevel::Normal);

    let low = battery_display(PhoneBattery::from_percent(20, t0), t0).unwrap();
    assert_eq!(low.text, "Phone battery 20% · Low battery");
    assert_eq!(low.level, BatteryLevel::Low);

    let critical = battery_display(PhoneBattery::from_percent(10, t0), t0).unwrap();
    assert_eq!(critical.text, "Phone battery 10% · Critical battery");
    assert_eq!(critical.level, BatteryLevel::Critical);

    // At exactly 5 s the readout is still fresh; after that it hides the old
    // percentage and reports how long ago it was last seen.
    let fresh = battery_display(
        PhoneBattery::from_percent(87, t0),
        t0 + Duration::from_secs(5),
    )
    .unwrap();
    assert!(!fresh.stale);
    assert_eq!(fresh.text, "Phone battery 87%");

    let stale = battery_display(
        PhoneBattery::from_percent(87, t0),
        t0 + Duration::from_secs(12),
    )
    .unwrap();
    assert!(stale.stale);
    assert_eq!(stale.text, "Phone battery — · last seen 12 s ago");
    assert!(!stale.text.contains("87"));
    assert_eq!(stale.age_secs, 12);

    // A fresh valid value restores the normal readout immediately.
    let refreshed_at = t0 + Duration::from_secs(13);
    let restored =
        battery_display(PhoneBattery::from_percent(86, refreshed_at), refreshed_at).unwrap();
    assert!(!restored.stale);
    assert_eq!(restored.text, "Phone battery 86%");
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

#[test]
fn qr_matrix_encodes_with_quiet_zone_and_countdown_formats() {
    let text = "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000";
    let matrix = encode_qr_matrix(text).expect("pairing QR fits");
    assert!(
        matrix.width >= 29,
        "expected at least version 2 with quiet zone"
    );
    assert_eq!(matrix.cells.len(), matrix.width * matrix.width);
    // Four-module quiet zone stays light on all edges.
    for i in 0..matrix.width {
        for q in 0..QR_QUIET_ZONE {
            assert!(!matrix.is_dark(i, q));
            assert!(!matrix.is_dark(i, matrix.width - 1 - q));
            assert!(!matrix.is_dark(q, i));
            assert!(!matrix.is_dark(matrix.width - 1 - q, i));
        }
    }
    assert!(matrix.cells.iter().any(|dark| *dark));
    assert!(!matrix.is_dark(matrix.width, matrix.width));
    assert!(encode_qr_matrix(&"x".repeat(5000)).is_err());

    assert_eq!(format_pairing_countdown(0), "0:00");
    assert_eq!(format_pairing_countdown(5), "0:05");
    assert_eq!(format_pairing_countdown(65), "1:05");
    assert_eq!(format_pairing_countdown(120), "2:00");
}

#[test]
fn saved_devices_round_trip_upsert_and_labels() {
    let mut devices = parse_saved_devices(
        "192.168.1.8:4699\tPixel 7\t0123456789abcdef0123456789abcdef\r\n\
         \n\
         malformed endpoint line\n\
         192.168.1.9:4699\t\t\n",
    );
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].name.as_deref(), Some("Pixel 7"));
    assert_eq!(
        devices[0].uid.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );
    assert_eq!(
        saved_device_label(&devices[0]),
        "Pixel 7 — 192.168.1.8:4699"
    );
    assert_eq!(saved_device_label(&devices[1]), "192.168.1.9:4699");

    // Same endpoint updates metadata; same UID on a new IP moves the entry.
    upsert_saved_device(
        &mut devices,
        SavedDevice {
            endpoint: "192.168.1.8:4699".to_owned(),
            name: Some("Pixel 7 Pro".to_owned()),
            uid: Some("0123456789abcdef0123456789abcdef".to_owned()),
        },
    );
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].name.as_deref(), Some("Pixel 7 Pro"));

    upsert_saved_device(
        &mut devices,
        SavedDevice {
            endpoint: "192.168.1.42:4699".to_owned(),
            name: Some("Pixel 7 Pro".to_owned()),
            uid: Some("0123456789abcdef0123456789abcdef".to_owned()),
        },
    );
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].endpoint, "192.168.1.42:4699");

    let round_trip = serialize_saved_devices(&devices);
    assert_eq!(parse_saved_devices(&round_trip), devices);
    assert!(serialize_saved_devices(&[SavedDevice {
        endpoint: "bad endpoint".to_owned(),
        name: Some("x".to_owned()),
        uid: None,
    }])
    .is_empty());
}

fn advertised(width: u32, height: u32, fps: f32) -> FormatEntry {
    FormatEntry::new(width, height, fps)
}

#[test]
fn resolutions_group_dedupe_order_and_skip_invalid() {
    let formats = vec![
        advertised(640, 480, 30.0),
        advertised(1280, 720, 30.0),
        advertised(1280, 720, 60.0),
        advertised(1280, 720, 59.98), // within tolerance of 60
        advertised(1920, 1080, 30.0),
        advertised(1920, 1080, 29.97),
        advertised(1920, 1080, 24.0),
        advertised(0, 720, 30.0),
        advertised(1280, 0, 30.0),
        advertised(1280, 720, f32::NAN),
        advertised(1280, 720, 0.0),
        advertised(1280, 720, -30.0),
    ];
    let grouped = resolutions(&formats);
    assert_eq!(
        grouped,
        vec![
            Resolution {
                width: 1920,
                height: 1080
            },
            Resolution {
                width: 1280,
                height: 720
            },
            Resolution {
                width: 640,
                height: 480
            },
        ]
    );
    assert_eq!(grouped[1].label(), "1280x720");
    assert_eq!(Resolution::parse("1280x720"), Some(grouped[1]));
    assert_eq!(Resolution::parse("1280*720"), None);

    assert_eq!(fps_for(&formats, 1280, 720), vec![60.0, 30.0]);
    assert_eq!(fps_for(&formats, 1920, 1080), vec![30.0, 24.0]);
    assert!(fps_for(&formats, 0, 720).is_empty());
    assert!(fps_for(&formats, 800, 600).is_empty());
}

#[test]
fn format_cascade_keeps_or_falls_back_to_nearest_advertised_fps() {
    let formats = vec![
        advertised(640, 480, 30.0),
        advertised(1280, 720, 30.0),
        advertised(1280, 720, 60.0),
        advertised(1920, 1080, 24.0),
        advertised(1920, 1080, 30.0),
    ];
    let resolution = Resolution {
        width: 1920,
        height: 1080,
    };
    // Keeps the previously selected fps when advertised.
    assert_eq!(
        resolve_format(&formats, resolution, 30.0),
        Some(advertised(1920, 1080, 30.0))
    );
    // Falls back to the nearest advertised rate (ties toward the higher one).
    assert_eq!(
        resolve_format(&formats, resolution, 60.0),
        Some(advertised(1920, 1080, 30.0))
    );
    let tie = vec![advertised(640, 480, 20.0), advertised(640, 480, 40.0)];
    assert_eq!(
        resolve_format(
            &tie,
            Resolution {
                width: 640,
                height: 480
            },
            30.0
        ),
        Some(advertised(640, 480, 40.0))
    );
    assert_eq!(
        resolve_format(
            &tie,
            Resolution {
                width: 640,
                height: 480
            },
            25.0
        ),
        Some(advertised(640, 480, 20.0))
    );
    // Non-finite preference picks the highest advertised rate; missing pair is None.
    assert_eq!(
        resolve_format(
            &tie,
            Resolution {
                width: 640,
                height: 480
            },
            f32::NAN
        ),
        Some(advertised(640, 480, 40.0))
    );
    assert_eq!(
        resolve_format(
            &formats,
            Resolution {
                width: 800,
                height: 600
            },
            30.0
        ),
        None
    );
    assert_eq!(
        resolve_format(
            &[],
            Resolution {
                width: 1280,
                height: 720
            },
            30.0
        ),
        None
    );
}

#[test]
fn dropdown_state_follows_active_selection_and_falls_back() {
    let formats = vec![
        advertised(640, 480, 30.0),
        advertised(1280, 720, 30.0),
        advertised(1280, 720, 60.0),
    ];
    let selected = SelectedInfo {
        width: 1280,
        height: 720,
        fps: 60.0,
        codec_raw: 1,
        audio_enable: true,
    };
    let res = current_resolution(&formats, Some(&selected));
    assert_eq!(
        res,
        Some(Resolution {
            width: 1280,
            height: 720
        })
    );
    assert_eq!(
        current_fps(&formats, Some(&selected), res.unwrap()),
        Some(60.0)
    );

    // Active resolution gone after a refreshed 0x0a list: fall back to the
    // first advertised resolution and its resolved nearest fps.
    let refreshed = vec![advertised(640, 480, 30.0)];
    let res = current_resolution(&refreshed, Some(&selected));
    assert_eq!(
        res,
        Some(Resolution {
            width: 640,
            height: 480
        })
    );
    assert_eq!(
        current_fps(&refreshed, Some(&selected), res.unwrap()),
        Some(30.0)
    );

    // No selected format yet still shows the first advertised resolution and
    // its highest rate.
    let res = current_resolution(&formats, None);
    assert_eq!(
        res,
        Some(Resolution {
            width: 1280,
            height: 720
        })
    );
    assert_eq!(current_fps(&formats, None, res.unwrap()), Some(60.0));

    assert_eq!(current_resolution(&[], None), None);
    assert_eq!(current_resolution(&[], Some(&selected)), None);
}

#[test]
fn shell_settings_defaults_roundtrip_and_corrupt_fallback() {
    let defaults = ShellSettings::default();
    assert_eq!(defaults.close_behavior, CloseBehavior::HideToTray);
    assert_eq!(
        defaults.hotkeys.get(HotkeyAction::ShowHideWindow),
        Some("ctrl+alt+w")
    );
    assert_eq!(
        defaults.hotkeys.get(HotkeyAction::ToggleStreaming),
        Some("ctrl+alt+s")
    );
    assert_eq!(
        defaults.hotkeys.get(HotkeyAction::ToggleMic),
        Some("ctrl+alt+m")
    );

    let mut settings = ShellSettings {
        close_behavior: CloseBehavior::QuitApplication,
        ..ShellSettings::default()
    };
    settings
        .hotkeys
        .assign_normalized(
            HotkeyAction::ToggleMic,
            Some(normalize_hotkey("Win+Shift+M").unwrap()),
        )
        .unwrap();
    settings
        .hotkeys
        .set_raw(HotkeyAction::ToggleStreaming, None);
    let text = settings.serialize();
    let round_trip = ShellSettings::parse(&text);
    assert_eq!(round_trip, settings);
    assert!(text.contains("close=quit"));
    assert!(text.contains("toggle_streaming=\n"));

    // Garbage and invalid values fall back safely instead of failing.
    let corrupt =
        "close=explode\nshow_hide=notakey\ntoggle_streaming=w\ntoggle_mic=shift+a\nunknown=1\n";
    let parsed = ShellSettings::parse(corrupt);
    assert_eq!(parsed.close_behavior, CloseBehavior::HideToTray);
    assert_eq!(
        parsed.hotkeys,
        phone_as_webcam_ui::shell::HotkeyBindings::default()
    );

    // A corrupt close value keeps the default while valid hotkeys survive.
    let partial = ShellSettings::parse("close=maybe\nshow_hide=ctrl+shift+h\n");
    assert_eq!(partial.close_behavior, CloseBehavior::HideToTray);
    assert_eq!(
        partial.hotkeys.get(HotkeyAction::ShowHideWindow),
        Some("ctrl+shift+h")
    );

    // Colliding bindings are resolved deterministically (first action wins).
    let colliding = ShellSettings::parse("show_hide=ctrl+alt+k\ntoggle_streaming=ctrl+alt+k\n");
    assert_eq!(
        colliding.hotkeys.get(HotkeyAction::ShowHideWindow),
        Some("ctrl+alt+k")
    );
    assert_eq!(colliding.hotkeys.get(HotkeyAction::ToggleStreaming), None);
}

#[test]
fn hotkey_validation_conflict_and_capture() {
    assert_eq!(normalize_hotkey("Ctrl+Alt+W").unwrap(), "ctrl+alt+w");
    assert_eq!(normalize_hotkey(" win+shift+m ").unwrap(), "shift+win+m");
    assert_eq!(normalize_hotkey("F10").unwrap(), "f10");
    assert_eq!(hotkey_label("ctrl+alt+w"), "Ctrl+Alt+W");
    assert!(normalize_hotkey("").is_err());
    assert!(normalize_hotkey("notakey").is_err());
    assert!(normalize_hotkey("w").is_err(), "bare typing key refused");
    assert!(normalize_hotkey("shift+a").is_err(), "Shift alone refused");

    let mut bindings = HotkeyBindings::default();
    let conflict = bindings
        .assign_normalized(
            HotkeyAction::ToggleMic,
            Some(normalize_hotkey("ctrl+alt+w").unwrap()),
        )
        .unwrap_err();
    assert!(conflict.contains("Show / hide window"), "{conflict}");
    assert_eq!(
        bindings.get(HotkeyAction::ToggleMic),
        Some("ctrl+alt+m"),
        "failed conflict leaves the old binding intact"
    );
    bindings
        .assign_normalized(HotkeyAction::ToggleMic, None)
        .unwrap();
    assert_eq!(bindings.get(HotkeyAction::ToggleMic), None);

    let modifiers = nsh_core::keymap::Modifiers {
        ctrl: true,
        alt: true,
        ..Default::default()
    };
    assert_eq!(
        hotkey_from_key_event("KeyW", "w", &modifiers).as_deref(),
        Some("ctrl+alt+w")
    );
    assert_eq!(
        hotkey_from_key_event("F5", "F5", &nsh_core::keymap::Modifiers::default()).as_deref(),
        Some("f5")
    );
    assert_eq!(
        hotkey_from_key_event("KeyA", "a", &nsh_core::keymap::Modifiers::default()),
        None,
        "unmodified letter is not a global hotkey"
    );
    assert_eq!(
        hotkey_from_key_event("ControlLeft", "Control", &modifiers),
        None,
        "modifier-only press is ignored"
    );
    let alt_gr = nsh_core::keymap::Modifiers {
        ctrl: true,
        alt: true,
        alt_graph: true,
        ..Default::default()
    };
    assert_eq!(hotkey_from_key_event("KeyQ", "@", &alt_gr), None);
}

fn shell_state(phase: UiPhase, active: bool) -> ShellState {
    ShellState {
        phase,
        active,
        stopping: false,
        endpoint: "192.168.1.8:4699".to_owned(),
        peer_name: Some("Pixel 7".to_owned()),
        selected_label: Some("1280x720 @ 30".to_owned()),
        mic_on: true,
        mic_available: active && matches!(phase, UiPhase::Connected | UiPhase::Streaming),
        saved_devices: Vec::new(),
        window_visible: true,
        last_error: None,
    }
}

#[test]
fn tray_model_maps_live_state_and_enabled_actions() {
    let hotkeys = HotkeyBindings::default();
    let idle = shell_state(UiPhase::Idle, false);
    let idle_model = tray_model(&idle, &hotkeys);
    assert!(
        idle_model.tooltip.contains("Idle"),
        "{}",
        idle_model.tooltip
    );
    assert!(idle_model.tooltip.len() <= TRAY_TOOLTIP_MAX_UTF16 * 4);
    assert!(idle_model.tooltip.contains("Mic on"));
    let idle_entry = |label: &str| {
        idle_model
            .entries
            .iter()
            .any(|entry| matches!(entry, TrayEntry::Action { label: l, .. } if l == label))
    };
    assert!(idle_entry("Hide window"));
    assert!(idle_entry("Start streaming"));
    assert!(idle_entry("Mute microphone"));
    assert!(idle_entry("Quit"));
    let mic_entry = idle_model.entries.iter().find_map(|entry| match entry {
        TrayEntry::Action {
            label,
            action: action @ ShellAction::ToggleMic { .. },
            enabled,
            ..
        } if label == "Mute microphone" => Some((*enabled, action.clone())),
        _ => None,
    });
    let (mic_enabled, mic_action) = mic_entry.unwrap();
    assert!(!mic_enabled, "mic is disabled while idle");
    assert!(!action_enabled(&idle, &mic_action));

    let mut streaming = shell_state(UiPhase::Streaming, true);
    streaming.window_visible = false;
    streaming.mic_on = false;
    let model = tray_model(&streaming, &hotkeys);
    assert!(model.status.contains("phone-as-webcam"));
    assert!(model.status.contains("Streaming"));
    assert!(model.status.contains("Pixel 7"));
    assert!(model.status.contains("1280x720 @ 30"));
    let entries = |label: &str| {
        model
            .entries
            .iter()
            .any(|entry| matches!(entry, TrayEntry::Action { label: l, .. } if l == label))
    };
    assert!(entries("Show window"));
    assert!(entries("Stop streaming"));
    assert!(entries("Unmute microphone"));
    let stop = model.entries.iter().find_map(|entry| match entry {
        TrayEntry::Action {
            label,
            action,
            enabled,
            shortcut,
        } if label == "Stop streaming" => Some((*enabled, action.clone(), shortcut.clone())),
        _ => None,
    });
    let (enabled, action, shortcut) = stop.unwrap();
    assert!(enabled);
    assert!(action_enabled(&streaming, &action));
    assert_eq!(shortcut.as_deref(), Some("ctrl+alt+s"));

    // Stopping disables streaming/mic toggles and never double-dispatches.
    let mut stopping = streaming.clone();
    stopping.stopping = true;
    let action = ShellAction::ToggleStreaming { device_id: None };
    assert!(!action_enabled(&stopping, &action));
    let stop_model = tray_model(&stopping, &hotkeys);
    assert!(stop_model.status.contains("stopping"));
    assert!(stop_model.tooltip.contains("stopping"));
    assert!(matches!(
        stop_model.entries.get(3),
        Some(TrayEntry::Action { label, enabled: false, .. }) if label == "Stopping…"
    ));

    // Errors and long names are surfaced safely within the tooltip limit.
    let mut error_state = shell_state(UiPhase::Error, false);
    error_state.last_error = Some("connection timed out".to_owned());
    error_state.peer_name = Some("x".repeat(300));
    let error_model = tray_model(&error_state, &hotkeys);
    assert!(error_model.status.contains("error: connection timed out"));
    assert!(error_model.tooltip.encode_utf16().count() <= TRAY_TOOLTIP_MAX_UTF16);
}

#[test]
fn tray_model_includes_saved_device_selection_when_idle() {
    let hotkeys = HotkeyBindings::default();
    let mut state = shell_state(UiPhase::Idle, false);
    state.saved_devices = vec![
        SavedDevice {
            endpoint: "192.168.1.8:4699".to_owned(),
            name: Some("Pixel 7".to_owned()),
            uid: None,
        },
        SavedDevice {
            endpoint: "192.168.1.9:4699".to_owned(),
            name: None,
            uid: None,
        },
    ];
    let model = tray_model(&state, &hotkeys);
    let devices = model.entries.iter().find_map(|entry| match entry {
        TrayEntry::Submenu {
            label,
            enabled,
            entries,
        } if label == "Devices" => Some((*enabled, entries.clone())),
        _ => None,
    });
    let (enabled, entries) = devices.expect("devices submenu");
    assert!(enabled);
    assert_eq!(entries.len(), 2);
    let first = entries.first().unwrap();
    match first {
        TrayEntry::Action {
            label,
            action,
            enabled,
            ..
        } => {
            assert_eq!(label, "Pixel 7 — 192.168.1.8:4699");
            assert!(*enabled);
            assert_eq!(
                action,
                &ShellAction::ConnectSaved {
                    device_id: None,
                    endpoint: "192.168.1.8:4699".to_owned(),
                }
            );
        }
        other => panic!("expected action, got {other:?}"),
    }

    // While a session is active the saved-device list is disabled, and an
    // active device action is not enabled.
    state.active = true;
    state.phase = UiPhase::Streaming;
    let active_model = tray_model(&state, &hotkeys);
    assert!(active_model.entries.iter().any(|entry| matches!(
        entry,
        TrayEntry::Submenu { label, enabled: false, .. } if label == "Devices"
    )));
    assert!(!action_enabled(
        &state,
        &ShellAction::ConnectSaved {
            device_id: None,
            endpoint: "192.168.1.9:4699".to_owned(),
        }
    ));
}

#[test]
fn utf16_truncation_preserves_boundaries() {
    assert_eq!(truncate_utf16("hello", 10), "hello");
    assert_eq!(truncate_utf16("hello world", 8), "hello w…");
    assert!(truncate_utf16(&"😀".repeat(10), 5).encode_utf16().count() <= 5);
    assert_eq!(truncate_utf16("abc", 0), "");
}

fn doctor_check(
    label: &str,
    status: DoctorStatus,
    detail: &str,
    fix: Option<&str>,
    fixed: bool,
) -> DoctorCheck {
    DoctorCheck {
        label: label.to_owned(),
        status,
        detail: detail.to_owned(),
        fix: fix.map(str::to_owned),
        fixed,
    }
}

#[test]
fn doctor_summary_and_activity_messages() {
    let clean = DoctorReport {
        checks: vec![doctor_check(
            "Windows build",
            DoctorStatus::Ok,
            "Windows 11",
            None,
            false,
        )],
    };
    assert_eq!(doctor_summary(&clean), "No issues found");
    assert_eq!(
        doctor_activity_message(&clean, false),
        "Camera doctor: no issues found"
    );
    assert_eq!(
        doctor_activity_message(&clean, true),
        "Camera doctor: repair ran — no issues found"
    );

    let repaired = DoctorReport {
        checks: vec![doctor_check(
            "Per-user virtual camera registration",
            DoctorStatus::Ok,
            "visible — re-registered by --fix",
            None,
            true,
        )],
    };
    assert_eq!(
        doctor_activity_message(&repaired, true),
        "Camera doctor: virtual camera re-registered — no issues found"
    );

    let mixed = DoctorReport {
        checks: vec![
            doctor_check("Windows build", DoctorStatus::Ok, "Windows 11", None, false),
            doctor_check(
                "COM registration",
                DoctorStatus::Fail,
                "missing",
                Some("Run register.ps1"),
                false,
            ),
            doctor_check(
                "Legacy DirectShow camera",
                DoctorStatus::Warn,
                "registered",
                None,
                false,
            ),
        ],
    };
    assert_eq!(doctor_summary(&mixed), "1 issue(s), 1 warning(s)");
    assert_eq!(
        doctor_activity_message(&mixed, false),
        "Camera doctor: 1 issue(s), 1 warning(s) — open Settings to inspect"
    );
    assert_eq!(
        doctor_activity_message(&mixed, true),
        "Camera doctor: repair still failing — 1 issue(s), 1 warning(s) — open Settings to inspect"
    );

    let partial_repair = DoctorReport {
        checks: vec![
            doctor_check(
                "Per-user virtual camera registration",
                DoctorStatus::Ok,
                "visible",
                None,
                true,
            ),
            doctor_check(
                "COM registration",
                DoctorStatus::Fail,
                "missing",
                None,
                false,
            ),
            doctor_check(
                "Legacy DirectShow camera",
                DoctorStatus::Warn,
                "registered",
                None,
                false,
            ),
        ],
    };
    assert_eq!(
        doctor_activity_message(&partial_repair, true),
        "Camera doctor: camera re-registered, but 1 issue(s), 1 warning(s) remain — open Settings to inspect"
    );
    assert_eq!(DoctorStatus::Ok.symbol(), "[✓]");
    assert_eq!(DoctorStatus::Warn.symbol(), "[!]");
    assert_eq!(DoctorStatus::Fail.symbol(), "[✗]");
    assert_eq!(DoctorStatus::Info.symbol(), "[i]");
}

#[test]
fn doctor_fix_text_collapses_command_hints() {
    let fix = "Build and register the Media Foundation virtual camera as Administrator:\n         powershell -ExecutionPolicy Bypass -File sinks\\win-vcam-mf\\register.ps1";
    assert_eq!(
        doctor_fix_text(fix),
        "Build and register the Media Foundation virtual camera as Administrator: powershell -ExecutionPolicy Bypass -File sinks\\win-vcam-mf\\register.ps1"
    );
    assert_eq!(doctor_fix_text("  "), "");
}
