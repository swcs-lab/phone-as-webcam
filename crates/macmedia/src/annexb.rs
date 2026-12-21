//! Pure-safe Annex B scanning for H.264/HEVC access units: NAL unit splitting,
//! parameter-set extraction, and conversion to 4-byte length-prefixed NALs for
//! CoreMedia/VideoToolbox sample buffers.

use crate::VideoCodec;

/// Maximum accepted length-prefixed sample payload size.
pub(crate) const MAX_SAMPLE_BYTES: usize = 64 * 1024 * 1024;

/// Latest parameter-set NAL units, stored as raw NAL payloads without Annex B
/// start codes (the form CoreMedia's parameter-set constructors expect).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParamSets {
    pub(crate) vps: Option<Vec<u8>>,
    pub(crate) sps: Option<Vec<u8>>,
    pub(crate) pps: Option<Vec<u8>>,
}

impl ParamSets {
    /// Replace only the fields present in `other`. Returns true when any
    /// cached parameter set changed.
    pub(crate) fn merge(&mut self, other: &Self) -> bool {
        let mut changed = false;
        if let Some(vps) = &other.vps {
            if self.vps.as_ref() != Some(vps) {
                self.vps = Some(vps.clone());
                changed = true;
            }
        }
        if let Some(sps) = &other.sps {
            if self.sps.as_ref() != Some(sps) {
                self.sps = Some(sps.clone());
                changed = true;
            }
        }
        if let Some(pps) = &other.pps {
            if self.pps.as_ref() != Some(pps) {
                self.pps = Some(pps.clone());
                changed = true;
            }
        }
        changed
    }
}

/// Summary of the NAL units found in one Annex B access unit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UnitInfo {
    /// Number of non-empty Annex B NAL units found.
    pub(crate) nal_count: usize,
    pub(crate) has_vcl: bool,
    /// True when the unit contains a random-access/IDR VCL NAL.
    pub(crate) has_idr: bool,
    pub(crate) param_sets: ParamSets,
}

struct NalUnit {
    /// Index of the first byte of the NAL payload (after the start code).
    header_start: usize,
    /// Index just past the last byte of the NAL payload.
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
        // Strip trailing_zero_8bits between NAL units so a parameter set
        // followed by a 4-byte start code normalizes identically every time.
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

fn raw_nal(data: &[u8], unit: &NalUnit) -> Vec<u8> {
    data[unit.header_start..unit.end].to_vec()
}

/// Scan one access unit: extract parameter sets and classify VCL/IRAP NALs.
pub(crate) fn scan_unit(codec: VideoCodec, data: &[u8]) -> UnitInfo {
    let units = scan_nal_units(codec, data);
    let mut info = UnitInfo {
        nal_count: units.len(),
        ..UnitInfo::default()
    };
    for unit in &units {
        match codec {
            VideoCodec::H264 => match unit.nal_type {
                5 => {
                    info.has_vcl = true;
                    info.has_idr = true;
                }
                1..=4 => info.has_vcl = true,
                7 => info.param_sets.sps = Some(raw_nal(data, unit)),
                8 => info.param_sets.pps = Some(raw_nal(data, unit)),
                _ => {}
            },
            VideoCodec::Hevc => match unit.nal_type {
                32 => info.param_sets.vps = Some(raw_nal(data, unit)),
                33 => info.param_sets.sps = Some(raw_nal(data, unit)),
                34 => info.param_sets.pps = Some(raw_nal(data, unit)),
                0..=31 => {
                    info.has_vcl = true;
                    // BLA_W_LP..CRA_NUT (16..=21).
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

fn is_payload_nal(codec: VideoCodec, nal_type: u8) -> bool {
    match codec {
        // Include VCL (1..=5) and SEI (6); exclude SPS/PPS/AUD and others.
        VideoCodec::H264 => (1..=6).contains(&nal_type),
        // Include VCL (<32) and prefix/suffix SEI (39/40); exclude VPS, SPS,
        // PPS, AUD and other non-VCL NALs.
        VideoCodec::Hevc => nal_type < 32 || nal_type == 39 || nal_type == 40,
    }
}

/// Convert non-parameter-set NAL units to a 4-byte big-endian length-prefixed
/// AVCC/HVCC payload suitable for a VideoToolbox sample buffer.
pub(crate) fn to_length_prefixed(codec: VideoCodec, data: &[u8]) -> Result<Vec<u8>, &'static str> {
    let units = scan_nal_units(codec, data);
    let mut out = Vec::new();
    for unit in &units {
        if !is_payload_nal(codec, unit.nal_type) {
            continue;
        }
        let len = unit
            .end
            .checked_sub(unit.header_start)
            .ok_or("invalid NAL unit bounds")?;
        if len == 0 {
            continue;
        }
        let len_u32 = u32::try_from(len).map_err(|_| "NAL unit exceeds 4 GiB length prefix")?;
        let new_len = out
            .len()
            .checked_add(4)
            .and_then(|n| n.checked_add(len))
            .ok_or("sample buffer size overflow")?;
        if new_len > MAX_SAMPLE_BYTES {
            return Err("sample buffer exceeds maximum size");
        }
        out.reserve(new_len - out.len());
        out.extend_from_slice(&len_u32.to_be_bytes());
        out.extend_from_slice(&data[unit.header_start..unit.end]);
    }
    Ok(out)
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
        assert_eq!(cfg.nal_count, 2);
        assert!(!cfg.has_vcl && !cfg.has_idr);
        assert_eq!(cfg.param_sets.sps.as_deref(), Some(&sps[..]));
        assert_eq!(cfg.param_sets.pps.as_deref(), Some(&pps[..]));

        let idr_unit = scan_unit(VideoCodec::H264, &annexb(&[&sps, &pps, &idr]));
        assert!(idr_unit.has_vcl && idr_unit.has_idr);
        let p_unit = scan_unit(VideoCodec::H264, &annexb(&[&trail]));
        assert!(p_unit.has_vcl && !p_unit.has_idr);
        assert!(p_unit.param_sets.sps.is_none());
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
        assert_eq!(cfg.param_sets.vps.as_deref(), Some(&vps[..]));
        assert_eq!(cfg.param_sets.sps.as_deref(), Some(&sps[..]));
        assert_eq!(cfg.param_sets.pps.as_deref(), Some(&pps[..]));

        let idr_unit = scan_unit(VideoCodec::Hevc, &annexb(&[&idr]));
        assert!(idr_unit.has_vcl && idr_unit.has_idr);
        let trail_unit = scan_unit(VideoCodec::Hevc, &annexb(&[&trail]));
        assert!(trail_unit.has_vcl && !trail_unit.has_idr);
    }

    #[test]
    fn three_byte_start_codes_truncated_and_garbage_are_safe() {
        let sei = [0, 0, 1, 0x06, 0x05];
        let info = scan_unit(VideoCodec::H264, &sei);
        assert_eq!(info.nal_count, 1);
        assert!(!info.has_vcl && !info.has_idr);

        let trunc = [0, 0, 0, 1, 0x40];
        let info = scan_unit(VideoCodec::Hevc, &trunc);
        assert_eq!(info.nal_count, 0);
        assert!(!info.has_vcl && info.param_sets == ParamSets::default());

        let garbage = scan_unit(VideoCodec::H264, &[1, 2, 3, 4]);
        assert_eq!(garbage.nal_count, 0);
        assert_eq!(scan_unit(VideoCodec::Hevc, &[]), UnitInfo::default());

        let consecutive = [0, 0, 0, 1, 0, 0, 1, 0x28, 0x01, 0xaf];
        let info = scan_unit(VideoCodec::Hevc, &consecutive);
        assert!(info.has_vcl && info.has_idr);

        assert_eq!(
            to_length_prefixed(VideoCodec::H264, &[1, 2, 3, 4]).unwrap(),
            Vec::<u8>::new()
        );
        assert_eq!(
            to_length_prefixed(VideoCodec::Hevc, &[]).unwrap(),
            Vec::<u8>::new()
        );
    }

    #[test]
    fn trailing_zero_bytes_are_not_part_of_nal() {
        let with_zeros = [
            0, 0, 0, 1, 0x42, 0x01, 0x01, 0, // SPS + trailing_zero_8bits
            0, 0, 0, 1, 0x44, 0x01, 0xc0, 0, // PPS + trailing zero
        ];
        let scan = scan_unit(VideoCodec::Hevc, &with_zeros);
        assert_eq!(
            scan.param_sets.sps.as_deref(),
            Some(&[0x42, 0x01, 0x01][..])
        );
        assert_eq!(
            scan.param_sets.pps.as_deref(),
            Some(&[0x44, 0x01, 0xc0][..])
        );

        let empty = scan_unit(VideoCodec::Hevc, &[0, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(empty.nal_count, 0);
        assert!(!empty.has_vcl);
        assert!(empty.param_sets.sps.is_none());
    }

    #[test]
    fn parameter_sets_merge_replaces_only_present_fields() {
        let mut cached = ParamSets::default();
        let sps_only = scan_unit(VideoCodec::Hevc, &annexb(&[&[0x42, 0x01, 0x01]])).param_sets;
        assert!(cached.merge(&sps_only));
        assert!(!cached.merge(&sps_only));
        assert!(cached.sps.is_some() && cached.vps.is_none() && cached.pps.is_none());

        let rest = scan_unit(
            VideoCodec::Hevc,
            &annexb(&[&[0x40, 0x01, 0x0c], &[0x44, 0x01, 0xc0]]),
        )
        .param_sets;
        assert!(cached.merge(&rest));
        assert_eq!(cached.vps.as_deref(), Some(&[0x40, 0x01, 0x0c][..]));
        assert_eq!(cached.pps.as_deref(), Some(&[0x44, 0x01, 0xc0][..]));
    }

    #[test]
    fn length_prefixed_filters_parameter_sets_and_aud() {
        let sps = [0x67u8, 0x64, 0x00, 0x0a];
        let pps = [0x68u8, 0xee, 0x06];
        let sei = [0x06u8, 0x05, 0x01, 0xaa, 0xbb];
        let idr = [0x65u8, 0xb8, 0x40, 0x11];
        let aud = [0x09u8, 0xf0];
        let data = annexb(&[&aud, &sps, &pps, &sei, &idr]);
        let out = to_length_prefixed(VideoCodec::H264, &data).unwrap();
        let mut expected = Vec::new();
        for nal in [&sei[..], &idr[..]] {
            expected.extend_from_slice(&u32::try_from(nal.len()).unwrap().to_be_bytes());
            expected.extend_from_slice(nal);
        }
        assert_eq!(out, expected);

        let vps = [0x40u8, 0x01, 0x0c];
        let hevc_seq = [0x42u8, 0x01, 0x01];
        let hevc_pic = [0x44u8, 0x01, 0xc0];
        let hsei = [0x4eu8, 0x01, 0x05, 0x02];
        let hvcl = [0x02u8, 0x01, 0xd0, 0x33];
        let haud = [0x46u8, 0x01, 0x50];
        let hdata = annexb(&[&haud, &vps, &hevc_seq, &hevc_pic, &hsei, &hvcl]);
        let hout = to_length_prefixed(VideoCodec::Hevc, &hdata).unwrap();
        let mut expected = Vec::new();
        for nal in [&hsei[..], &hvcl[..]] {
            expected.extend_from_slice(&u32::try_from(nal.len()).unwrap().to_be_bytes());
            expected.extend_from_slice(nal);
        }
        assert_eq!(hout, expected);
    }

    #[test]
    fn three_byte_start_code_length_prefix_works() {
        let idr = [0x65u8, 0xb8, 0x40];
        let mut data = vec![0, 0, 1];
        data.extend_from_slice(&idr);
        let out = to_length_prefixed(VideoCodec::H264, &data).unwrap();
        assert_eq!(&out[..4], &[0, 0, 0, 3]);
        assert_eq!(&out[4..], &idr);
    }
}
