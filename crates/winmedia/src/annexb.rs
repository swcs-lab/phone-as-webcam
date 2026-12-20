//! Pure-safe Annex B scanning for H.264/HEVC access units: parameter-set
//! extraction, sequence-header construction, and VCL/IRAP detection.

use crate::VideoCodec;

/// Latest parameter-set NAL units, each stored with a canonical 4-byte Annex B
/// start code (`00 00 00 01`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParamSets {
    pub(crate) vps: Option<Vec<u8>>,
    pub(crate) sps: Option<Vec<u8>>,
    pub(crate) pps: Option<Vec<u8>>,
}

impl ParamSets {
    /// Replace only the fields that are present in `other`.
    pub(crate) fn merge(&mut self, other: &Self) {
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

    /// Build the `MF_MT_MPEG_SEQUENCE_HEADER` blob (Annex B, 4-byte start
    /// codes) when the mandatory parameter sets are present: SPS + PPS for
    /// H.264, VPS (when seen) + SPS + PPS for HEVC.
    pub(crate) fn sequence_header(&self, codec: VideoCodec) -> Option<Vec<u8>> {
        let sps = self.sps.as_ref()?;
        let pps = self.pps.as_ref()?;
        let mut out = Vec::new();
        if matches!(codec, VideoCodec::Hevc) {
            if let Some(vps) = &self.vps {
                out.extend_from_slice(vps);
            }
        }
        out.extend_from_slice(sps);
        out.extend_from_slice(pps);
        Some(out)
    }
}

/// Summary of the NAL units found in one Annex B access unit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UnitInfo {
    pub(crate) has_vcl: bool,
    /// True when the unit contains a random-access/IDR VCL NAL, which is
    /// marked as a clean point on the Media Foundation input sample.
    pub(crate) has_idr: bool,
    pub(crate) param_sets: ParamSets,
}

struct NalUnit {
    /// Index of the first byte of the NAL payload (after the start code).
    header_start: usize,
    /// Index of the start of the next start code, or EOF.
    end: usize,
    nal_type: u8,
}

/// Locate every non-empty Annex B NAL unit in `data`.
fn scan_nal_units(codec: VideoCodec, data: &[u8]) -> Vec<NalUnit> {
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let n = data.len();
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
    let mut units = Vec::with_capacity(starts.len());
    for (idx, &(_start, header_start)) in starts.iter().enumerate() {
        let raw_end = starts.get(idx + 1).map_or(n, |&(next, _)| next);
        if header_start >= raw_end {
            continue;
        }
        // Strip `trailing_zero_8bits` between NAL units so a parameter set
        // followed by a 4-byte start code (whose leading zero belongs to the
        // start code, not the NAL) normalizes identically every time.
        let mut end = raw_end;
        while end > header_start && data[end - 1] == 0 {
            end -= 1;
        }
        if end <= header_start {
            continue;
        }
        let nal_type = match codec {
            VideoCodec::H264 => data[header_start] & 0x1f,
            VideoCodec::Hevc => {
                // HEVC NAL units need the 2-byte NAL header to derive the type.
                if header_start + 2 > end {
                    continue;
                }
                (data[header_start] >> 1) & 0x3f
            }
        };
        units.push(NalUnit {
            header_start,
            end,
            nal_type,
        });
    }
    units
}

fn normalized_nal(data: &[u8], unit: &NalUnit) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + unit.end.saturating_sub(unit.header_start));
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(&data[unit.header_start..unit.end]);
    out
}

/// Scan one access unit: extract parameter sets and classify VCL/IRAP NALs.
pub(crate) fn scan_unit(codec: VideoCodec, data: &[u8]) -> UnitInfo {
    let mut info = UnitInfo::default();
    for unit in scan_nal_units(codec, data) {
        match codec {
            VideoCodec::H264 => match unit.nal_type {
                5 => {
                    info.has_vcl = true;
                    info.has_idr = true;
                }
                1..=4 => info.has_vcl = true,
                7 => info.param_sets.sps = Some(normalized_nal(data, &unit)),
                8 => info.param_sets.pps = Some(normalized_nal(data, &unit)),
                _ => {}
            },
            VideoCodec::Hevc => match unit.nal_type {
                32 => info.param_sets.vps = Some(normalized_nal(data, &unit)),
                33 => info.param_sets.sps = Some(normalized_nal(data, &unit)),
                34 => info.param_sets.pps = Some(normalized_nal(data, &unit)),
                0..=31 => {
                    info.has_vcl = true;
                    // BLA_W_LP..CRA_NUT (16..=21) match the host's IDR/random
                    // access classification.
                    if (16..=21).contains(&unit.nal_type) {
                        info.has_idr = true;
                    }
                }
                _ => {}
            },
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    fn annexb(nals: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for nal in nals {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
        }
        out
    }

    #[test]
    fn h264_param_sets_and_vcl_classification() {
        let sps = [0x67u8, 0x64, 0x00, 0x0a];
        let pps = [0x68u8, 0xee, 0x06];
        let idr = [0x65u8, 0xb8, 0x40];
        let trail = [0x41u8, 0xe2, 0x10];
        let cfg = scan_unit(VideoCodec::H264, &annexb(&[&sps, &pps]));
        assert!(!cfg.has_vcl && !cfg.has_idr);
        assert_eq!(
            cfg.param_sets.sps.as_deref(),
            Some(&[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x0a][..])
        );
        let seq = cfg.param_sets.sequence_header(VideoCodec::H264).unwrap();
        assert_eq!(seq.len(), 8 + 7);

        let idr_unit = scan_unit(VideoCodec::H264, &annexb(&[&sps, &pps, &idr]));
        assert!(idr_unit.has_vcl && idr_unit.has_idr);
        let p_unit = scan_unit(VideoCodec::H264, &annexb(&[&trail]));
        assert!(p_unit.has_vcl && !p_unit.has_idr);
        assert!(p_unit
            .param_sets
            .sequence_header(VideoCodec::H264)
            .is_none());
    }

    #[test]
    fn hevc_vps_sps_pps_and_irap_detection() {
        let vps = [0x40u8, 0x01, 0x0c];
        let sps = [0x42u8, 0x01, 0x01];
        let pps = [0x44u8, 0x01, 0xc0];
        let idr = [0x28u8, 0x01, 0xaf]; // IDR_N_LP (20)
        let trail = [0x02u8, 0x01, 0xd0]; // TRAIL_R (1)
        let cfg = scan_unit(VideoCodec::Hevc, &annexb(&[&vps, &sps, &pps]));
        assert!(!cfg.has_vcl);
        assert!(cfg.param_sets.vps.is_some());
        let seq = cfg.param_sets.sequence_header(VideoCodec::Hevc).unwrap();
        assert_eq!(seq.len(), 7 + 7 + 7);

        let idr_unit = scan_unit(VideoCodec::Hevc, &annexb(&[&idr]));
        assert!(idr_unit.has_vcl && idr_unit.has_idr);
        let trail_unit = scan_unit(VideoCodec::Hevc, &annexb(&[&trail]));
        assert!(trail_unit.has_vcl && !trail_unit.has_idr);
    }

    #[test]
    fn three_byte_start_codes_truncated_and_garbage_are_safe() {
        // 3-byte start code + SEI only: no VCL, no parameter sets.
        let sei = [0, 0, 1, 0x06, 0x05];
        let info = scan_unit(VideoCodec::H264, &sei);
        assert!(!info.has_vcl && !info.has_idr);
        // Truncated HEVC header (only one byte after the start code) is skipped.
        let trunc = [0, 0, 0, 1, 0x40];
        let info = scan_unit(VideoCodec::Hevc, &trunc);
        assert!(!info.has_vcl && info.param_sets == ParamSets::default());
        // Non-Annex-B garbage and empty data never panic.
        assert_eq!(
            scan_unit(VideoCodec::H264, &[1, 2, 3, 4]),
            UnitInfo::default()
        );
        assert_eq!(scan_unit(VideoCodec::Hevc, &[]), UnitInfo::default());
        // Consecutive start codes skip the empty NAL.
        let data = [0, 0, 0, 1, 0, 0, 1, 0x28, 0x01, 0xaf];
        let info = scan_unit(VideoCodec::Hevc, &data);
        assert!(info.has_vcl && info.has_idr);
    }

    #[test]
    fn trailing_zero_bytes_before_start_codes_are_not_part_of_nal() {
        // SPS followed by one extra zero byte before a 4-byte start code and
        // PPS, plus a trailing zero after the final NAL.
        let with_zeros = [
            0, 0, 0, 1, 0x42, 0x01, 0x01, 0, // SPS + trailing_zero_8bits
            0, 0, 0, 1, 0x44, 0x01, 0xc0, 0, // PPS + trailing zero
        ];
        let scan = scan_unit(VideoCodec::Hevc, &with_zeros);
        assert_eq!(
            scan.param_sets.sps.as_deref(),
            Some(&[0, 0, 0, 1, 0x42, 0x01, 0x01][..])
        );
        assert_eq!(
            scan.param_sets.pps.as_deref(),
            Some(&[0, 0, 0, 1, 0x44, 0x01, 0xc0][..])
        );
        // Normalizing the same parameter sets without trailing zeros gives
        // the identical sequence header (no spurious MFT reconfiguration).
        let clean = scan_unit(
            VideoCodec::Hevc,
            &annexb(&[&[0x42, 0x01, 0x01], &[0x44, 0x01, 0xc0]]),
        );
        assert_eq!(
            scan.param_sets.sequence_header(VideoCodec::Hevc),
            clean.param_sets.sequence_header(VideoCodec::Hevc)
        );
        // A NAL consisting only of zero bytes is ignored.
        let empty = scan_unit(VideoCodec::Hevc, &[0, 0, 0, 1, 0, 0, 0, 0]);
        assert!(!empty.has_vcl && empty.param_sets.sequence_header(VideoCodec::Hevc).is_none());
    }

    #[test]
    fn parameter_sets_merge_replaces_only_present_fields() {
        let mut cached = ParamSets::default();
        let sps_only = scan_unit(VideoCodec::Hevc, &annexb(&[&[0x42, 0x01, 0x01]])).param_sets;
        cached.merge(&sps_only);
        assert!(cached.sps.is_some() && cached.vps.is_none() && cached.pps.is_none());
        assert!(cached.sequence_header(VideoCodec::Hevc).is_none());
        let rest = scan_unit(
            VideoCodec::Hevc,
            &annexb(&[&[0x40, 0x01, 0x0c], &[0x44, 0x01, 0xc0]]),
        )
        .param_sets;
        cached.merge(&rest);
        let header = cached.sequence_header(VideoCodec::Hevc).unwrap();
        assert!(header.windows(4).any(|w| w == [0, 0, 0, 1]));
        // VPS comes first, then SPS, then PPS.
        assert_eq!(&header[..7], &[0, 0, 0, 1, 0x40, 0x01, 0x0c]);
    }
}
