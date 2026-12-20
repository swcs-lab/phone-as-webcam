//! Integration tests for the Media Foundation decoder backend using small
//! synthetic H.264/HEVC Annex B fixtures generated from a test pattern.

#![cfg(windows)]
#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use phone_as_webcam_winmedia::{
    probe,
    DecodePreference,
    DecoderBackend,
    MfVideoDecoder,
    VideoCodec,
};

const H264_FIXTURE: &[u8] = include_bytes!("fixtures/synthetic_h264_128x128.h264");
const HEVC_FIXTURE: &[u8] = include_bytes!("fixtures/synthetic_hevc_128x128.hevc");
const H264_SMALL: &[u8] = include_bytes!("fixtures/synthetic_h264_160x90.h264");
const HEVC_SMALL: &[u8] = include_bytes!("fixtures/synthetic_hevc_160x90.hevc");
const W: u32 = 128;
const H: u32 = 128;
const FRAMES: usize = 8;

#[derive(Clone, Copy)]
struct Nal {
    start: usize,
    end: usize,
    kind: u8,
}

fn nal_type(codec: VideoCodec, bytes: &[u8]) -> u8 {
    match codec {
        VideoCodec::H264 => bytes[0] & 0x1f,
        VideoCodec::Hevc => (bytes[0] >> 1) & 0x3f,
    }
}

fn is_aud(codec: VideoCodec, t: u8) -> bool {
    match codec {
        VideoCodec::H264 => t == 9,
        VideoCodec::Hevc => t == 35,
    }
}

fn is_param_set(codec: VideoCodec, t: u8) -> bool {
    match codec {
        VideoCodec::H264 => matches!(t, 7 | 8),
        VideoCodec::Hevc => matches!(t, 32..=34),
    }
}

fn scan_nals(codec: VideoCodec, data: &[u8]) -> Vec<Nal> {
    let n = data.len();
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i + 3 <= n {
        if data[i] == 0 && data[i + 1] == 0 {
            if i + 4 <= n && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, i + 4));
                i += 4;
                continue;
            }
            if data[i + 2] == 1 {
                starts.push((i, i + 3));
                i += 3;
                continue;
            }
        }
        i += 1;
    }
    let mut out = Vec::new();
    for (idx, &(start, header)) in starts.iter().enumerate() {
        let end = starts.get(idx + 1).map_or(n, |&(next, _)| next);
        if header >= end {
            continue;
        }
        if matches!(codec, VideoCodec::Hevc) && header + 2 > end {
            continue;
        }
        out.push(Nal {
            start,
            end,
            kind: nal_type(codec, &data[header..end]),
        });
    }
    out
}

/// Split an Annex B stream with access-unit delimiters into access units.
fn split_aus(codec: VideoCodec, data: &[u8]) -> Vec<Vec<u8>> {
    let nals = scan_nals(codec, data);
    let mut boundaries: Vec<usize> = nals
        .iter()
        .filter(|nal| is_aud(codec, nal.kind))
        .map(|nal| nal.start)
        .collect();
    assert!(!boundaries.is_empty(), "fixture has AUD per frame");
    boundaries.push(data.len());
    boundaries
        .windows(2)
        .map(|pair| data[pair[0]..pair[1]].to_vec())
        .collect()
}

/// Rebuild an Annex B unit keeping only NALs selected by `keep`.
fn filter_nals(codec: VideoCodec, data: &[u8], keep: impl Fn(u8) -> bool) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in scan_nals(codec, data) {
        if keep(nal.kind) {
            out.extend_from_slice(&data[nal.start..nal.end]);
        }
    }
    out
}

fn assert_canonical_frame(frame: &phone_as_webcam_winmedia::DecodedFrame) {
    assert_eq!((frame.width, frame.height), (W, H));
    assert_eq!(frame.data.len(), (W * H * 3 / 2) as usize);
    let y = &frame.data[..(W * H) as usize];
    let nonzero = y.iter().filter(|&&b| b != 0).count();
    assert!(
        nonzero > y.len() / 2,
        "decoded Y plane looks blank: {nonzero} non-zero of {}",
        y.len()
    );
    let min = *y.iter().min().unwrap();
    let max = *y.iter().max().unwrap();
    assert!(
        max - min > 32,
        "decoded Y plane has no contrast (min={min}, max={max})"
    );
    let uv = &frame.data[(W * H) as usize..];
    let uv_min = *uv.iter().min().unwrap();
    let uv_max = *uv.iter().max().unwrap();
    assert!(uv_max - uv_min > 8, "decoded UV plane looks constant");
}

fn ts(index: usize) -> i64 {
    i64::try_from(index).unwrap() * 10
}

fn expected_timestamps() -> Vec<i64> {
    (0..i64::try_from(FRAMES).unwrap())
        .map(|i| i * 10)
        .collect()
}

fn decode_all(
    codec: VideoCodec,
    preference: DecodePreference,
    aus: &[Vec<u8>],
) -> (
    Vec<phone_as_webcam_winmedia::DecodedFrame>,
    Option<phone_as_webcam_winmedia::DecoderInfo>,
) {
    let mut decoder = MfVideoDecoder::new(codec, W, H, preference);
    let mut frames = Vec::new();
    for (index, au) in aus.iter().enumerate() {
        let produced = decoder
            .decode(au, ts(index))
            .unwrap_or_else(|e| panic!("decode AU {index} failed: {e}"));
        frames.extend(produced);
    }
    let flushed = decoder.flush().expect("flush");
    frames.extend(flushed);
    let info = decoder.backend_info().cloned();
    assert_eq!(
        decoder.decoded_frames(),
        frames.len() as u64,
        "frame counter matches returned frames"
    );
    (frames, info)
}

#[test]
fn probe_reports_installed_decoders() {
    let h264 = probe(VideoCodec::H264).expect("H.264 decoder MFT must be available on Windows");
    assert!(!h264.decoder_name.is_empty());
    // The inbox Microsoft H.264 decoder is Direct3D 11 aware; the hardware
    // path can still be unavailable on a machine without a usable D3D11 GPU.
    eprintln!("H.264 probe: {h264:?}");
    if h264.hardware_available {
        assert!(h264.gpu_name.as_deref().is_some_and(|g| !g.is_empty()));
    }

    match probe(VideoCodec::Hevc) {
        Ok(hevc) => {
            assert!(!hevc.decoder_name.is_empty());
            eprintln!(
                "HEVC probe: decoder={:?} hardware={} gpu={:?}",
                hevc.decoder_name, hevc.hardware_available, hevc.gpu_name
            );
        }
        Err(e) => {
            eprintln!("HEVC decoder MFT not installed on this machine: {e}");
        }
    }
}

#[test]
fn synthetic_h264_decodes_all_frames_auto() {
    let report = probe(VideoCodec::H264).expect("H.264 probe");
    let aus = split_aus(VideoCodec::H264, H264_FIXTURE);
    assert_eq!(aus.len(), FRAMES);
    let (frames, info) = decode_all(VideoCodec::H264, DecodePreference::Auto, &aus);
    assert_eq!(frames.len(), FRAMES, "all H.264 frames decoded");
    for frame in &frames {
        assert_canonical_frame(frame);
    }
    let timestamps: Vec<i64> = frames.iter().map(|f| f.timestamp).collect();
    assert_eq!(timestamps, expected_timestamps());
    let info = info.expect("backend info after decode");
    let expected = if report.hardware_available {
        DecoderBackend::Hardware
    } else {
        DecoderBackend::Software
    };
    assert_eq!(info.backend, expected, "auto picks hardware when available");
    assert_eq!(info.decoder_name, report.decoder_name);
}

#[test]
fn synthetic_h264_hardware_and_software_paths() {
    let report = probe(VideoCodec::H264).expect("H.264 probe");
    let aus = split_aus(VideoCodec::H264, H264_FIXTURE);

    let (sw_frames, sw_info) = decode_all(VideoCodec::H264, DecodePreference::Software, &aus);
    assert_eq!(sw_frames.len(), FRAMES);
    let sw_info = sw_info.expect("software backend info");
    assert_eq!(sw_info.backend, DecoderBackend::Software);
    for frame in &sw_frames {
        assert_canonical_frame(frame);
    }

    let mut decoder = MfVideoDecoder::new(VideoCodec::H264, W, H, DecodePreference::Hardware);
    let mut hw_frames = Vec::new();
    for (index, au) in aus.iter().enumerate() {
        match decoder.decode(au, ts(index)) {
            Ok(produced) => hw_frames.extend(produced),
            Err(e) => {
                assert!(
                    !report.hardware_available,
                    "hardware H.264 decode failed: {e}"
                );
                eprintln!("hardware H.264 path unavailable, software path verified: {e}");
                return;
            }
        }
    }
    hw_frames.extend(decoder.flush().expect("flush"));
    assert_eq!(hw_frames.len(), FRAMES);
    for frame in &hw_frames {
        assert_canonical_frame(frame);
    }
    let hw_info = decoder.backend_info().expect("hardware backend info");
    assert_eq!(hw_info.backend, DecoderBackend::Hardware);
    assert_eq!(
        hw_frames.iter().map(|f| f.timestamp).collect::<Vec<_>>(),
        expected_timestamps()
    );
}

fn fixture_aus_with_host_style_params(codec: VideoCodec) -> (Vec<u8>, Vec<Vec<u8>>) {
    let fixture = match codec {
        VideoCodec::H264 => H264_FIXTURE,
        VideoCodec::Hevc => HEVC_FIXTURE,
    };
    let mut aus = split_aus(codec, fixture);
    assert_eq!(aus.len(), FRAMES);
    let first = aus.remove(0);
    let param_sets = filter_nals(codec, &first, |t| is_param_set(codec, t));
    assert!(!param_sets.is_empty());
    let idr_without_ps = filter_nals(codec, &first, |t| !is_param_set(codec, t));
    // The IDR unit contains VCL data even without parameter sets.
    let mut stream = vec![idr_without_ps];
    stream.extend(aus);
    (param_sets, stream)
}

#[test]
fn synthetic_hevc_config_cache_then_decode_all_frames() {
    let Ok(report) = probe(VideoCodec::Hevc) else {
        eprintln!("skipping HEVC test: HEVC decoder MFT not installed");
        return;
    };
    let (param_sets, vcl_aus) = fixture_aus_with_host_style_params(VideoCodec::Hevc);
    assert_eq!(vcl_aus.len(), FRAMES);

    // Auto: hardware when available, else software MFT fallback.
    let mut decoder = MfVideoDecoder::new(VideoCodec::Hevc, W, H, DecodePreference::Auto);
    assert!(
        decoder.backend_info().is_none(),
        "lazy before first VCL unit"
    );
    let config_out = decoder
        .decode(&param_sets, 0)
        .expect("config-only unit accepted");
    assert!(config_out.is_empty());
    assert!(
        decoder.backend_info().is_none(),
        "config-only unit must not initialize the MFT"
    );
    let mut frames = Vec::new();
    for (index, au) in vcl_aus.iter().enumerate() {
        let produced = decoder
            .decode(au, ts(index))
            .unwrap_or_else(|e| panic!("HEVC AU {index} failed: {e}"));
        frames.extend(produced);
    }
    frames.extend(decoder.flush().expect("flush"));
    assert_eq!(frames.len(), FRAMES, "all synthetic HEVC frames decoded");
    for frame in &frames {
        assert_canonical_frame(frame);
    }
    assert_eq!(
        frames.iter().map(|f| f.timestamp).collect::<Vec<_>>(),
        expected_timestamps()
    );
    // Consecutive frames must differ (the test pattern moves).
    assert_ne!(frames[0].data, frames[FRAMES - 1].data);
    let info = decoder.backend_info().expect("HEVC backend info");
    let expected = if report.hardware_available {
        DecoderBackend::Hardware
    } else {
        DecoderBackend::Software
    };
    assert_eq!(info.backend, expected);
    assert_eq!(info.decoder_name, report.decoder_name);
    eprintln!("HEVC Auto backend: {info:?}");
}

#[test]
fn synthetic_hevc_software_and_hardware_modes() {
    let Ok(report) = probe(VideoCodec::Hevc) else {
        eprintln!("skipping HEVC test: HEVC decoder MFT not installed");
        return;
    };
    let (param_sets, vcl_aus) = fixture_aus_with_host_style_params(VideoCodec::Hevc);

    // Software MFT path (system memory output) must always work when the MFT exists.
    let mut sw = MfVideoDecoder::new(VideoCodec::Hevc, W, H, DecodePreference::Software);
    assert!(sw.decode(&param_sets, 0).unwrap().is_empty());
    let mut sw_frames = Vec::new();
    for (index, au) in vcl_aus.iter().enumerate() {
        sw_frames.extend(sw.decode(au, ts(index)).expect("software HEVC decode"));
    }
    sw_frames.extend(sw.flush().expect("software flush"));
    assert_eq!(sw_frames.len(), FRAMES);
    for frame in &sw_frames {
        assert_canonical_frame(frame);
    }
    let sw_info = sw.backend_info().expect("software HEVC backend info");
    assert_eq!(sw_info.backend, DecoderBackend::Software);
    assert_eq!(
        sw_frames.iter().map(|f| f.timestamp).collect::<Vec<_>>(),
        expected_timestamps()
    );

    if !report.hardware_available {
        // Hardware-only preference must fail cleanly when the GPU path is unavailable.
        let mut hw = MfVideoDecoder::new(VideoCodec::Hevc, W, H, DecodePreference::Hardware);
        let err = hw
            .decode(&param_sets, 0)
            .and_then(|_| hw.decode(&vcl_aus[0], 10))
            .unwrap_err();
        assert!(err.is_init(), "expected init error, got {err:?}");
        eprintln!("hardware HEVC unavailable, clean error verified: {err}");
        return;
    }

    let mut hw = MfVideoDecoder::new(VideoCodec::Hevc, W, H, DecodePreference::Hardware);
    assert!(hw.decode(&param_sets, 0).unwrap().is_empty());
    let mut hw_frames = Vec::new();
    for (index, au) in vcl_aus.iter().enumerate() {
        hw_frames.extend(hw.decode(au, ts(index)).expect("hardware HEVC decode"));
    }
    hw_frames.extend(hw.flush().expect("hardware flush"));
    assert_eq!(hw_frames.len(), FRAMES);
    for frame in &hw_frames {
        assert_canonical_frame(frame);
    }
    let hw_info = hw.backend_info().expect("hardware HEVC backend info");
    assert_eq!(hw_info.backend, DecoderBackend::Hardware);
    assert!(hw_info.gpu_name.as_deref().is_some_and(|g| !g.is_empty()));
    eprintln!("HEVC Hardware backend: {hw_info:?}");
    assert_eq!(
        hw_frames.iter().map(|f| f.timestamp).collect::<Vec<_>>(),
        expected_timestamps()
    );
}

#[test]
fn resolution_change_reports_new_visible_dimensions() {
    // Mid-stream resolution change (host ChangeFormat/epoch flow): decode a
    // 128x128 stream, reset, then decode a 160x90 stream with new parameter
    // sets. Output frames must carry the new visible dimensions (160x90, not
    // the 16-aligned coded height).
    let cases: [(VideoCodec, &[u8], &[u8]); 2] = [
        (VideoCodec::H264, H264_FIXTURE, H264_SMALL),
        (VideoCodec::Hevc, HEVC_FIXTURE, HEVC_SMALL),
    ];
    for (codec, first_stream, second_stream) in cases {
        if let Err(e) = probe(codec) {
            eprintln!("skipping {codec:?} resolution-change test: {e}");
            continue;
        }
        for preference in [DecodePreference::Auto, DecodePreference::Software] {
            let mut decoder = MfVideoDecoder::new(codec, 128, 128, preference);
            let aus = split_aus(codec, first_stream);
            let mut frames = Vec::new();
            for (index, au) in aus.iter().enumerate() {
                frames.extend(decoder.decode(au, ts(index)).expect("first stream decode"));
            }
            frames.extend(decoder.flush().expect("first stream flush"));
            assert_eq!(
                frames.len(),
                FRAMES,
                "{codec:?} {preference:?} first stream"
            );
            for frame in &frames {
                assert_canonical_frame(frame);
            }

            // New epoch: host resets before the next IDR, which carries the new
            // parameter sets in its AU.
            decoder.reset();
            let aus = split_aus(codec, second_stream);
            assert_eq!(aus.len(), 4);
            let mut frames = Vec::new();
            for (index, au) in aus.iter().enumerate() {
                frames.extend(decoder.decode(au, 100 + ts(index)).unwrap_or_else(|e| {
                    panic!("{codec:?} {preference:?} second stream AU {index}: {e}")
                }));
            }
            frames.extend(decoder.flush().expect("second stream flush"));
            assert_eq!(frames.len(), 4, "{codec:?} {preference:?} second stream");
            for frame in &frames {
                assert_eq!(
                    (frame.width, frame.height),
                    (160, 90),
                    "{codec:?} {preference:?} visible dimensions after resolution change"
                );
                assert_eq!(frame.data.len(), (160 * 90 * 3 / 2) as usize);
                let y_len = (160 * 90) as usize;
                let nonzero = frame.data[..y_len].iter().filter(|&&b| b != 0).count();
                assert!(nonzero > y_len / 2, "Y plane looks blank");
                let min = *frame.data[..y_len].iter().min().unwrap();
                let max = *frame.data[..y_len].iter().max().unwrap();
                assert!(max - min > 32, "Y plane has no contrast");
            }
            assert_eq!(
                frames.iter().map(|f| f.timestamp).collect::<Vec<_>>(),
                vec![100, 110, 120, 130]
            );
        }
    }
}

#[test]
fn malformed_and_truncated_input_never_panics() {
    let mut codecs = vec![VideoCodec::H264];
    if probe(VideoCodec::Hevc).is_ok() {
        codecs.push(VideoCodec::Hevc);
    }
    for codec in codecs {
        let fixture = match codec {
            VideoCodec::H264 => H264_FIXTURE,
            VideoCodec::Hevc => HEVC_FIXTURE,
        };
        let (param_sets, vcl_aus) = fixture_aus_with_host_style_params(codec);
        let mut decoder = MfVideoDecoder::new(codec, W, H, DecodePreference::Auto);

        // Garbage, tiny, and truncated Annex B fragments before init.
        let malformed: Vec<Vec<u8>> = vec![
            vec![],
            vec![0],
            vec![0, 0, 0, 1],
            vec![0, 0, 1],
            vec![0, 0, 0, 1, 0x00],
            vec![0, 0, 0, 1, 0x67],
            vec![0, 0, 0, 1, 0x40, 0x01, 0x0c],
            vec![0xde, 0xad, 0xbe, 0xef, 0, 0, 1, 0xff],
            param_sets[..param_sets.len() / 2].to_vec(),
            fixture[..fixture.len().min(64)].to_vec(),
        ];
        for (index, data) in malformed.iter().enumerate() {
            let result = decoder.decode(data, i64::try_from(index).unwrap());
            // Errors are recoverable; the only requirement is no panic/hang.
            if let Ok(frames) = result {
                assert!(frames.is_empty(), "malformed input must not invent frames");
            }
        }

        // After malformed input the decoder must still initialize from a
        // parameter-set-bearing IDR unit.
        let full_first_au = {
            let mut unit = filter_nals(codec, param_sets.as_slice(), |_| true);
            let first_vcl = filter_nals(codec, &vcl_aus[0], |t| !is_param_set(codec, t));
            unit.extend_from_slice(&first_vcl);
            unit
        };
        let frames = decoder
            .decode(&full_first_au, 100)
            .expect("valid IDR after malformed input decodes");
        assert_eq!(frames.len(), 1);
        assert_canonical_frame(&frames[0]);

        // Truncated VCL unit mid-stream: either an error or no frame, never a panic.
        let truncated = &vcl_aus[1][..vcl_aus[1].len() / 3];
        let _ = decoder.decode(truncated, 110);
        // A reset followed by a full IDR recovers cleanly.
        decoder.reset();
        let frames = decoder
            .decode(&full_first_au, 120)
            .expect("valid IDR after reset decodes");
        assert_eq!(frames.len(), 1);
        assert_canonical_frame(&frames[0]);
    }
}

#[test]
fn created_on_main_thread_decodes_on_worker_thread() {
    let mut cases = vec![(VideoCodec::H264, H264_FIXTURE)];
    if probe(VideoCodec::Hevc).is_ok() {
        cases.push((VideoCodec::Hevc, HEVC_FIXTURE));
    }
    for (codec, fixture) in cases {
        let aus = split_aus(codec, fixture);
        // Host flow: decoder is created on the main thread before the video
        // worker exists, then moved into it and used there.
        let mut decoder = MfVideoDecoder::new(codec, W, H, DecodePreference::Auto);
        let handle = std::thread::spawn(move || {
            let mut frames = Vec::new();
            for (index, au) in aus.iter().enumerate() {
                let produced = decoder
                    .decode(au, ts(index))
                    .unwrap_or_else(|e| panic!("worker decode AU {index} failed: {e}"));
                frames.extend(produced);
            }
            frames.extend(decoder.flush().expect("worker flush"));
            let info = decoder.backend_info().cloned();
            // Drop happens on the worker thread as in the host video worker.
            drop(decoder);
            (frames, info)
        });
        let (frames, info) = handle.join().expect("worker thread must not panic");
        assert_eq!(frames.len(), FRAMES);
        for frame in &frames {
            assert_canonical_frame(frame);
        }
        assert!(info.is_some(), "backend selected on worker thread");
        assert_eq!(
            frames.iter().map(|f| f.timestamp).collect::<Vec<_>>(),
            expected_timestamps()
        );
    }
}

#[test]
fn active_decoder_can_move_between_threads_and_reset() {
    let mut cases = vec![(VideoCodec::H264, H264_FIXTURE)];
    if probe(VideoCodec::Hevc).is_ok() {
        cases.push((VideoCodec::Hevc, HEVC_FIXTURE));
    }
    for (codec, fixture) in cases {
        let aus = split_aus(codec, fixture);
        let mut decoder = MfVideoDecoder::new(codec, W, H, DecodePreference::Auto);
        // Decode the first three units on the creating thread.
        let mut frames = Vec::new();
        for (index, au) in aus.iter().take(3).enumerate() {
            frames.extend(decoder.decode(au, ts(index)).expect("main-thread decode"));
        }
        let first_backend = decoder.backend_info().cloned().expect("backend info");
        // Move the initialized decoder to another thread and finish there.
        let rest: Vec<(usize, Vec<u8>)> = aus
            .iter()
            .enumerate()
            .skip(3)
            .map(|(i, au)| (i, au.clone()))
            .collect();
        let handle = std::thread::spawn(move || {
            let mut frames = Vec::new();
            for (index, au) in &rest {
                let produced = decoder
                    .decode(au, ts(*index))
                    .unwrap_or_else(|e| panic!("cross-thread decode AU {index} failed: {e}"));
                frames.extend(produced);
            }
            frames.extend(decoder.flush().expect("flush"));
            assert_eq!(decoder.backend_info(), Some(&first_backend));
            // Reset and reinitialize from a fresh IDR (still on the worker).
            let aus = split_aus(codec, fixture);
            decoder.reset();
            assert!(decoder.backend_info().is_none());
            let mut again = decoder.decode(&aus[0], 500).expect("decode after reset");
            again.extend(decoder.flush().expect("flush after reset"));
            assert_eq!(again.len(), 1);
            assert_canonical_frame(&again[0]);
            let info = decoder.backend_info().cloned();
            drop(decoder);
            (frames, info)
        });
        let (rest_frames, info) = handle.join().expect("worker thread must not panic");
        frames.extend(rest_frames);
        assert_eq!(frames.len(), FRAMES, "{codec:?}");
        for frame in &frames {
            assert_canonical_frame(frame);
        }
        assert!(info.is_some());
        assert_eq!(
            frames.iter().map(|f| f.timestamp).collect::<Vec<_>>(),
            expected_timestamps()
        );
    }
}

#[test]
fn repeated_create_reset_drop_cycles_are_stable() {
    let mut cases = vec![(VideoCodec::H264, H264_FIXTURE)];
    if probe(VideoCodec::Hevc).is_ok() {
        cases.push((VideoCodec::Hevc, HEVC_FIXTURE));
    }
    for (codec, _) in cases {
        let (param_sets, vcl_aus) = fixture_aus_with_host_style_params(codec);
        for cycle in 0..8 {
            let mut decoder = MfVideoDecoder::new(codec, W, H, DecodePreference::Auto);
            assert!(decoder.decode(&param_sets, 0).unwrap().is_empty());
            let mut frames = decoder.decode(&vcl_aus[0], 10).expect("IDR decode");
            frames.extend(decoder.decode(&vcl_aus[1], 20).expect("P decode"));
            frames.extend(decoder.flush().expect("flush"));
            assert_eq!(frames.len(), 2, "{codec:?} cycle {cycle}");
            decoder.reset();
            assert!(decoder.backend_info().is_none());
            let mut frames = decoder
                .decode(&vcl_aus[0], 30)
                .expect("IDR decode after reset");
            frames.extend(decoder.flush().expect("flush after reset"));
            assert_eq!(frames.len(), 1, "{codec:?} cycle {cycle} after reset");
            drop(decoder);
        }
    }
}
