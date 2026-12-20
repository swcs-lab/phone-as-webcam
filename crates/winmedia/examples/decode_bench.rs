//! Decode benchmark / validation harness for the Media Foundation backend.
//!
//! Usage:
//!   `decode_bench <h264|hevc> <dir-or-annexb-file> [width] [height] [repeats]`
//!
//! For a directory, every file whose name contains `type=0x08` is treated as
//! one access unit (raw session capture layout). For a file, access units are
//! split at Annex B access-unit delimiters (AUD NALs). Parameter sets are
//! cached from config-only units and prefixed to IDR units when missing,
//! mirroring the host worker.
//!
//! Each available backend (Auto, Hardware, Software) is run and prints frame
//! count, dimensions, wall time, average latency, backend description, and a
//! FNV-1a hash of all decoded NV12 bytes so hardware and software output can
//! be compared.

use std::{
    path::{
        Path,
        PathBuf,
    },
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_winmedia::{
    probe,
    DecodePreference,
    DecoderBackend,
    DecoderInfo,
    MfVideoDecoder,
    VideoCodec,
};

#[derive(Default, Clone)]
#[allow(clippy::struct_excessive_bools)]
struct Scan {
    has_vcl: bool,
    has_idr: bool,
    has_vps: bool,
    has_sps: bool,
    has_pps: bool,
    vps: Option<Vec<u8>>,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
}

impl Scan {
    fn merge(&mut self, other: &Self) {
        if other.vps.is_some() {
            self.vps.clone_from(&other.vps);
        }
        if other.sps.is_some() {
            self.sps.clone_from(&other.sps);
        }
        if other.pps.is_some() {
            self.pps.clone_from(&other.pps);
        }
    }

    fn has_param_sets(&self) -> bool {
        self.has_vps || self.has_sps || self.has_pps
    }
}

fn nal_type(codec: VideoCodec, bytes: &[u8]) -> u8 {
    match codec {
        VideoCodec::H264 => bytes[0] & 0x1f,
        VideoCodec::Hevc => (bytes[0] >> 1) & 0x3f,
    }
}

/// Scan NALs as `(start_of_start_code, payload_start, end, type)`.
fn scan_nals(codec: VideoCodec, data: &[u8]) -> Vec<(usize, usize, usize, u8)> {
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
        out.push((start, header, end, nal_type(codec, &data[header..end])));
    }
    out
}

fn scan_unit(codec: VideoCodec, data: &[u8]) -> Scan {
    let mut scan = Scan::default();
    for (_start, header, end, kind) in scan_nals(codec, data) {
        let normalized = || {
            let mut nal = vec![0, 0, 0, 1];
            nal.extend_from_slice(&data[header..end]);
            nal
        };
        match (codec, kind) {
            (VideoCodec::H264, 7) | (VideoCodec::Hevc, 33) => {
                scan.has_sps = true;
                scan.sps = Some(normalized());
            }
            (VideoCodec::H264, 8) | (VideoCodec::Hevc, 34) => {
                scan.has_pps = true;
                scan.pps = Some(normalized());
            }
            (VideoCodec::Hevc, 32) => {
                scan.has_vps = true;
                scan.vps = Some(normalized());
            }
            (VideoCodec::H264, 1..=5) => {
                scan.has_vcl = true;
                if kind == 5 {
                    scan.has_idr = true;
                }
            }
            (VideoCodec::Hevc, 0..=31) => {
                scan.has_vcl = true;
                if (16..=21).contains(&kind) {
                    scan.has_idr = true;
                }
            }
            _ => {}
        }
    }
    scan
}

fn is_aud(codec: VideoCodec, kind: u8) -> bool {
    match codec {
        VideoCodec::H264 => kind == 9,
        VideoCodec::Hevc => kind == 35,
    }
}

fn split_at_aud(codec: VideoCodec, data: &[u8]) -> Vec<Vec<u8>> {
    let mut boundaries: Vec<usize> = scan_nals(codec, data)
        .into_iter()
        .filter(|&(_, _, _, kind)| is_aud(codec, kind))
        .map(|(start, _, _, _)| start)
        .collect();
    if boundaries.is_empty() || boundaries[0] != 0 {
        boundaries.insert(0, 0);
    }
    boundaries.push(data.len());
    boundaries
        .windows(2)
        .filter(|pair| pair[1] > pair[0])
        .map(|pair| data[pair[0]..pair[1]].to_vec())
        .collect()
}

fn load_units(codec: VideoCodec, input: &Path) -> Result<Vec<Vec<u8>>, String> {
    if input.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(input)
            .map_err(|error| format!("read fixture dir: {error}"))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains("type=0x08"))
            })
            .collect();
        files.sort();
        let mut units = Vec::with_capacity(files.len());
        for path in files {
            let data = std::fs::read(&path)
                .map_err(|error| format!("read {}: {error}", path.display()))?;
            units.push(data);
        }
        Ok(units)
    } else {
        let data = std::fs::read(input).map_err(|error| format!("read Annex B file: {error}"))?;
        Ok(split_at_aud(codec, &data))
    }
}

/// Feed units like the host worker: cache parameter sets, skip config-only
/// units, prefix missing parameter sets on IDR units only.
fn feed_units(
    codec: VideoCodec,
    decoder: &mut MfVideoDecoder,
    units: &[Vec<u8>],
    cached: &mut Scan,
    next_pts: &mut i64,
    frames: &mut Vec<phone_as_webcam_winmedia::DecodedFrame>,
) -> Result<(), String> {
    for data in units {
        let scan = scan_unit(codec, data);
        if !scan.has_vcl {
            if scan.has_param_sets() {
                cached.merge(&scan);
            }
            continue;
        }
        if scan.has_param_sets() {
            cached.merge(&scan);
        }
        let mut unit_data = Vec::new();
        if scan.has_idr {
            if matches!(codec, VideoCodec::Hevc) && !scan.has_vps {
                if let Some(vps) = &cached.vps {
                    unit_data.extend_from_slice(vps);
                }
            }
            if !scan.has_sps {
                if let Some(sps) = &cached.sps {
                    unit_data.extend_from_slice(sps);
                }
            }
            if !scan.has_pps {
                if let Some(pps) = &cached.pps {
                    unit_data.extend_from_slice(pps);
                }
            }
        }
        unit_data.extend_from_slice(data);
        let produced = decoder
            .decode(&unit_data, *next_pts)
            .map_err(|error| format!("decode access unit: {error}"))?;
        *next_pts += 1;
        frames.extend(produced);
    }
    Ok(())
}

struct RunResult {
    frames: usize,
    width: u32,
    height: u32,
    elapsed: Duration,
    info: Option<DecoderInfo>,
    hash: u64,
    first_nonzero_y: usize,
}

fn fnv1a(bytes: &[u8], mut hash: u64) -> u64 {
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn run(
    codec: VideoCodec,
    preference: DecodePreference,
    units: &[Vec<u8>],
    width: u32,
    height: u32,
    repeats: u32,
) -> Result<RunResult, String> {
    let mut decoder = MfVideoDecoder::new(codec, width, height, preference);
    let mut cached = Scan::default();
    let mut next_pts = 1i64;
    // Prime process-wide COM/MF/D3D11/module initialization with a throwaway
    // decoder. The timed decoder's own one-time lazy MFT/D3D11 creation is
    // still included in the elapsed total (amortized over `repeats` >= 10).
    {
        let mut warm = MfVideoDecoder::new(codec, width, height, preference);
        let mut warm_cached = Scan::default();
        let mut warm_pts = 1i64;
        let mut warm_frames = Vec::new();
        feed_units(
            codec,
            &mut warm,
            units,
            &mut warm_cached,
            &mut warm_pts,
            &mut warm_frames,
        )?;
        let _ = warm.flush().map_err(|e| e.to_string())?;
    }
    let start = Instant::now();
    let mut frames = Vec::new();
    for _ in 0..repeats {
        feed_units(
            codec,
            &mut decoder,
            units,
            &mut cached,
            &mut next_pts,
            &mut frames,
        )?;
    }
    frames.extend(decoder.flush().map_err(|e| e.to_string())?);
    let elapsed = start.elapsed();
    let info = decoder.backend_info().cloned();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for frame in &frames {
        hash = fnv1a(&frame.data, hash);
    }
    let first = frames
        .first()
        .ok_or_else(|| "no frames decoded".to_owned())?;
    let y_len = (first.width * first.height) as usize;
    let first_nonzero_y = first.data[..y_len].iter().filter(|&&b| b != 0).count();
    Ok(RunResult {
        frames: frames.len(),
        width: first.width,
        height: first.height,
        elapsed,
        info,
        hash,
        first_nonzero_y,
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!(
            "usage: decode_bench <h264|hevc> <dir-or-annexb-file> [width] [height] [repeats]"
        );
        std::process::exit(2);
    }
    let codec = match args[1].as_str() {
        "h264" => VideoCodec::H264,
        "hevc" => VideoCodec::Hevc,
        other => {
            eprintln!("unknown codec {other}");
            std::process::exit(2);
        }
    };
    let input = Path::new(&args[2]);
    let width: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1280);
    let height: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(720);
    let repeats: u32 = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(1);
    let report = match probe(codec) {
        Ok(report) => report,
        Err(e) => {
            eprintln!("probe failed: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "probe: decoder={:?} hardware_available={} gpu={:?}",
        report.decoder_name, report.hardware_available, report.gpu_name
    );
    let units = match load_units(codec, input) {
        Ok(units) => units,
        Err(error) => {
            eprintln!("load input failed: {error}");
            std::process::exit(1);
        }
    };
    let vcl_units = units
        .iter()
        .filter(|unit| scan_unit(codec, unit).has_vcl)
        .count();
    println!(
        "input: {} units ({} with VCL), size={}x{}, repeats={}",
        units.len(),
        vcl_units,
        width,
        height,
        repeats
    );
    let mut modes = vec![
        ("auto", DecodePreference::Auto),
        ("hardware", DecodePreference::Hardware),
        ("software", DecodePreference::Software),
    ];
    if !report.hardware_available {
        modes.retain(|(_, pref)| !matches!(pref, DecodePreference::Hardware));
    }
    for (name, preference) in modes {
        match run(codec, preference, &units, width, height, repeats) {
            Ok(result) => {
                let ms = result.elapsed.as_secs_f64() * 1000.0;
                let per_frame = if result.frames > 0 {
                    u32::try_from(result.frames).map_or(0.0, |frames| ms / f64::from(frames))
                } else {
                    0.0
                };
                let backend = result
                    .info
                    .as_ref()
                    .map_or_else(|| "none".to_owned(), |info| format!("{info:?}"));
                let hw_tag = result.info.as_ref().map(|info| info.backend);
                println!(
                    "{name}: frames={} {}x{} total={ms:.1}ms avg={per_frame:.3}ms/frame fps={:.1} nonzeroY={}/{} hash=0x{:016x} backend={backend}",
                    result.frames,
                    result.width,
                    result.height,
                    if per_frame > 0.0 { 1000.0 / per_frame } else { 0.0 },
                    result.first_nonzero_y,
                    result.width * result.height,
                    result.hash,
                );
                if matches!(preference, DecodePreference::Auto)
                    && hw_tag == Some(DecoderBackend::Hardware)
                    && !report.hardware_available
                {
                    eprintln!("unexpected hardware backend without hardware availability");
                    std::process::exit(1);
                }
            }
            Err(e) => println!("{name}: failed: {e}"),
        }
    }
}
