//! Opus packet summary for `0x07` audio frames (first byte / TOC inspection).

/// Parsed fields of an Opus packet's TOC byte.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpusInfo {
    /// Table of contents byte (`packet[0]`).
    pub toc: u8,
    /// TOC configuration number (`toc >> 3`, 0..=31).
    pub config: u8,
    /// Stereo flag (`(toc >> 2) & 1`).
    pub stereo: bool,
    /// Frame-count code (`toc & 3`).
    pub code: u8,
    /// Coding mode: `silk`, `hybrid`, or `celt`.
    pub mode: &'static str,
    /// Audio bandwidth: `nb`, `mb`, `wb`, `swb`, or `fb`.
    pub bandwidth: &'static str,
    /// Duration of one Opus frame in milliseconds.
    pub duration_ms: f32,
    /// Human-readable frame-count code name.
    pub frame_code: &'static str,
}

/// Inspect an Opus packet; returns `None` for an empty packet.
#[must_use]
pub fn parse_opus_packet(packet: &[u8]) -> Option<OpusInfo> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    let stereo = (toc >> 2) & 1 != 0;
    let code = toc & 3;
    let (mode, bandwidth) = match config {
        0..=3 => ("silk", "nb"),
        4..=7 => ("silk", "mb"),
        8..=11 => ("silk", "wb"),
        12..=13 => ("hybrid", "swb"),
        14..=15 => ("hybrid", "fb"),
        16..=19 => ("celt", "nb"),
        20..=23 => ("celt", "wb"),
        24..=27 => ("celt", "swb"),
        _ => ("celt", "fb"),
    };
    let duration_ms = if config < 12 {
        [10.0_f32, 20.0, 40.0, 60.0][usize::from(config % 4)]
    } else if config < 16 {
        [10.0_f32, 20.0][usize::from(config % 2)]
    } else {
        [2.5_f32, 5.0, 10.0, 20.0][usize::from(config % 4)]
    };
    let frame_code = match code {
        0 => "one_frame",
        1 => "two_frames_equal",
        2 => "two_frames_different",
        _ => "arbitrary_frames",
    };
    Some(OpusInfo {
        toc,
        config,
        stereo,
        code,
        mode,
        bandwidth,
        duration_ms,
        frame_code,
    })
}

/// One-line description of an Opus packet: TOC, mode/bandwidth/duration, and
/// packet length. Empty packets report `toc=none`.
#[must_use]
pub fn describe_opus_packet(packet: &[u8]) -> String {
    let Some(info) = parse_opus_packet(packet) else {
        return format!("toc=none packet_len={}", packet.len());
    };
    format!(
        "toc=0x{:02x} config={} mode={} bandwidth={} duration_ms={} stereo={} code={}({}) packet_len={}",
        info.toc,
        info.config,
        info.mode,
        info.bandwidth,
        info.duration_ms,
        info.stereo,
        info.code,
        info.frame_code,
        packet.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silk_narrowband_10ms_mono_single_frame() {
        let info = parse_opus_packet(&[0x00, 0xaa]).expect("toc parses");
        assert_eq!(info.toc, 0x00);
        assert_eq!(info.config, 0);
        assert!(!info.stereo);
        assert_eq!(info.code, 0);
        assert_eq!(info.mode, "silk");
        assert_eq!(info.bandwidth, "nb");
        assert_eq!(info.duration_ms, 10.0);
        assert_eq!(info.frame_code, "one_frame");
        let text = describe_opus_packet(&[0x00]);
        assert!(text.contains("toc=0x00"), "{text}");
        assert!(text.contains("mode=silk"), "{text}");
        assert!(text.contains("bandwidth=nb"), "{text}");
        assert!(text.contains("duration_ms=10"), "{text}");
        assert!(text.contains("stereo=false"), "{text}");
        assert!(text.contains("code=0(one_frame)"), "{text}");
        assert!(text.contains("packet_len=1"), "{text}");
    }

    #[test]
    fn hybrid_fullband_20ms_stereo() {
        // config 15 (hybrid FB 20 ms), stereo bit set, code 0 -> 0x7C.
        let info = parse_opus_packet(&[0x7c]).expect("toc parses");
        assert_eq!(info.config, 15);
        assert!(info.stereo);
        assert_eq!(info.mode, "hybrid");
        assert_eq!(info.bandwidth, "fb");
        assert_eq!(info.duration_ms, 20.0);
        assert_eq!(info.code, 0);
        let text = describe_opus_packet(&[0x7c]);
        assert!(text.contains("toc=0x7c"), "{text}");
        assert!(text.contains("mode=hybrid"), "{text}");
        assert!(text.contains("bandwidth=fb"), "{text}");
        assert!(text.contains("stereo=true"), "{text}");
    }

    #[test]
    fn celt_fullband_20ms_arbitrary_frames() {
        // config 31 (CELT FB 20 ms), mono, code 3 -> 0xFB.
        let info = parse_opus_packet(&[0xfb, 1, 2, 3]).expect("toc parses");
        assert_eq!(info.config, 31);
        assert_eq!(info.mode, "celt");
        assert_eq!(info.bandwidth, "fb");
        assert_eq!(info.duration_ms, 20.0);
        assert_eq!(info.code, 3);
        assert_eq!(info.frame_code, "arbitrary_frames");
        let text = describe_opus_packet(&[0xfb]);
        assert!(text.contains("code=3(arbitrary_frames)"), "{text}");
        assert!(text.contains("packet_len=1"), "{text}");
    }

    #[test]
    fn celt_narrowband_2_5ms() {
        let info = parse_opus_packet(&[0x80]).expect("toc parses");
        assert_eq!(info.config, 16);
        assert_eq!(info.mode, "celt");
        assert_eq!(info.bandwidth, "nb");
        assert_eq!(info.duration_ms, 2.5);
    }

    #[test]
    fn two_frame_codes() {
        assert_eq!(
            parse_opus_packet(&[0x01]).unwrap().frame_code,
            "two_frames_equal"
        );
        assert_eq!(
            parse_opus_packet(&[0x02]).unwrap().frame_code,
            "two_frames_different"
        );
    }

    #[test]
    fn empty_packet_is_reported() {
        assert!(parse_opus_packet(&[]).is_none());
        let text = describe_opus_packet(&[]);
        assert_eq!(text, "toc=none packet_len=0");
    }

    #[test]
    fn every_config_has_known_mode_and_duration() {
        for config in 0u8..=31 {
            let toc = config << 3;
            let info = parse_opus_packet(&[toc]).expect("toc parses");
            assert!(info.duration_ms > 0.0, "config {config}");
            assert!(info.duration_ms <= 60.0, "config {config}");
            assert_ne!(info.mode, "unknown", "config {config}");
            assert_ne!(info.bandwidth, "unknown", "config {config}");
        }
    }
}
