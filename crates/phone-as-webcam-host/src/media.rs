//! Annex B access-unit classification and parameter-set extraction for H.264/HEVC.

use phone_as_webcam_proto::Codec;

/// Role of an encoded `0x08` access unit for stream handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessUnitKind {
    /// Parameter sets only (no VCL slice): e.g. H.264 SPS/PPS or HEVC VPS/SPS/PPS.
    ConfigOnly,
    /// IDR/keyframe access unit (may also contain parameter sets).
    Idr,
    /// Non-IDR VCL access unit (P/B slice).
    NonIdr,
    /// Empty or only non-VCL/non-parameter-set NALs, or non-Annex-B input.
    Other,
}

/// Summary of NAL units found in an Annex B access unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessUnitInfo {
    pub kind: AccessUnitKind,
    pub nal_count: usize,
    pub has_vps: bool,
    pub has_sps: bool,
    pub has_pps: bool,
    pub has_param_sets: bool,
    pub has_idr: bool,
}

impl AccessUnitInfo {
    /// Minimal classification record for callers/tests that already know the kind.
    #[must_use]
    pub const fn simple(kind: AccessUnitKind) -> Self {
        Self {
            kind,
            nal_count: 0,
            has_vps: false,
            has_sps: false,
            has_pps: false,
            has_param_sets: matches!(kind, AccessUnitKind::ConfigOnly),
            has_idr: matches!(kind, AccessUnitKind::Idr),
        }
    }
}

/// Latest parameter-set NAL units (each stored with a 4-byte Annex B start code).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParamSets {
    pub vps: Option<Vec<u8>>,
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
}

impl ParamSets {
    /// Replace fields present in `other` with the newer parameter sets.
    pub fn merge(&mut self, other: Self) {
        if other.vps.is_some() {
            self.vps = other.vps;
        }
        if other.sps.is_some() {
            self.sps = other.sps;
        }
        if other.pps.is_some() {
            self.pps = other.pps;
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.vps.is_none() && self.sps.is_none() && self.pps.is_none()
    }

    /// True when any parameter set present in `other` differs from the cached
    /// set of the same kind. Sets absent from `other` (or not previously
    /// cached) do not count as a difference, so initial configuration and
    /// repeated identical parameter sets do not start a new stream epoch.
    #[must_use]
    pub fn differs_from(&self, other: &Self) -> bool {
        fn differs(cached: Option<&[u8]>, incoming: Option<&[u8]>) -> bool {
            match (cached, incoming) {
                (Some(cached), Some(incoming)) => cached != incoming,
                _ => false,
            }
        }
        differs(self.vps.as_deref(), other.vps.as_deref())
            || differs(self.sps.as_deref(), other.sps.as_deref())
            || differs(self.pps.as_deref(), other.pps.as_deref())
    }

    /// Build the Annex B parameter-set prefix needed to make `info` self-contained.
    /// Parameter sets already present in the unit are not duplicated.
    #[must_use]
    pub fn prefix_for(&self, codec: Codec, info: &AccessUnitInfo) -> Vec<u8> {
        let mut out = Vec::new();
        match codec {
            Codec::H264 => {
                if !info.has_sps {
                    if let Some(sps) = &self.sps {
                        out.extend_from_slice(sps);
                    }
                }
                if !info.has_pps {
                    if let Some(pps) = &self.pps {
                        out.extend_from_slice(pps);
                    }
                }
            }
            Codec::Hevc => {
                if !info.has_vps {
                    if let Some(vps) = &self.vps {
                        out.extend_from_slice(vps);
                    }
                }
                if !info.has_sps {
                    if let Some(sps) = &self.sps {
                        out.extend_from_slice(sps);
                    }
                }
                if !info.has_pps {
                    if let Some(pps) = &self.pps {
                        out.extend_from_slice(pps);
                    }
                }
            }
        }
        out
    }
}

struct NalUnit {
    header_start: usize,
    end: usize,
    nal_type: u8,
}

/// Scan Annex B NAL units. `end` is the start of the next start code (or EOF),
/// so an empty NAL between consecutive start codes is skipped rather than read
/// as a header byte.
fn scan_nal_units(codec: Codec, data: &[u8]) -> Vec<NalUnit> {
    let n = data.len();
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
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
    for idx in 0..starts.len() {
        let header_start = starts[idx].1;
        let end = starts.get(idx + 1).map_or(n, |&(next_start, _)| next_start);
        if header_start >= end {
            continue;
        }
        let nal_type = match codec {
            Codec::H264 => data[header_start] & 0x1f,
            Codec::Hevc => {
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

/// Extract the latest VPS/SPS/PPS NAL units present in an Annex B unit.
#[must_use]
pub fn extract_param_sets(codec: Codec, data: &[u8]) -> ParamSets {
    let mut sets = ParamSets::default();
    for unit in scan_nal_units(codec, data) {
        match (codec, unit.nal_type) {
            (Codec::H264, 7) | (Codec::Hevc, 33) => sets.sps = Some(normalized_nal(data, &unit)),
            (Codec::H264, 8) | (Codec::Hevc, 34) => sets.pps = Some(normalized_nal(data, &unit)),
            (Codec::Hevc, 32) => sets.vps = Some(normalized_nal(data, &unit)),
            _ => {}
        }
    }
    sets
}

/// Classify an Annex B H.264/HEVC access unit.
#[must_use]
pub fn classify_access_unit(codec: Codec, data: &[u8]) -> AccessUnitInfo {
    let units = scan_nal_units(codec, data);
    let mut info = AccessUnitInfo {
        kind: AccessUnitKind::Other,
        nal_count: units.len(),
        has_vps: false,
        has_sps: false,
        has_pps: false,
        has_param_sets: false,
        has_idr: false,
    };
    let mut has_vcl = false;
    for unit in &units {
        match codec {
            Codec::H264 => match unit.nal_type {
                5 => {
                    has_vcl = true;
                    info.has_idr = true;
                }
                1..=4 => has_vcl = true,
                7 => info.has_sps = true,
                8 => info.has_pps = true,
                _ => {}
            },
            Codec::Hevc => match unit.nal_type {
                32 => info.has_vps = true,
                33 => info.has_sps = true,
                34 => info.has_pps = true,
                0..=31 => {
                    has_vcl = true;
                    // IDR_W_RADL=19, IDR_N_LP=20, CRA=21, BLA=16..=18.
                    if (16..=21).contains(&unit.nal_type) {
                        info.has_idr = true;
                    }
                }
                _ => {}
            },
        }
    }
    info.has_param_sets = info.has_vps || info.has_sps || info.has_pps;
    info.kind = if info.nal_count == 0 {
        AccessUnitKind::Other
    } else if has_vcl {
        if info.has_idr {
            AccessUnitKind::Idr
        } else {
            AccessUnitKind::NonIdr
        }
    } else if info.has_param_sets {
        AccessUnitKind::ConfigOnly
    } else {
        AccessUnitKind::Other
    };
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    fn annexb(nalus: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for n in nalus {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(n);
        }
        out
    }

    #[test]
    fn h264_config_idr_and_p() {
        let sps = [0x67u8, 0x64, 0x00, 0x0a];
        let pps = [0x68u8, 0xee, 0x06];
        let idr = [0x65u8, 0xb8, 0x40];
        let p = [0x41u8, 0xe2, 0x10];
        let cfg = annexb(&[&sps, &pps]);
        let c = classify_access_unit(Codec::H264, &cfg);
        assert_eq!(c.kind, AccessUnitKind::ConfigOnly);
        assert!(c.has_sps && c.has_pps && !c.has_vps);
        assert_eq!(c.nal_count, 2);

        let i = classify_access_unit(Codec::H264, &annexb(&[&idr]));
        assert_eq!(i.kind, AccessUnitKind::Idr);
        assert!(i.has_idr && !i.has_param_sets);

        let p = classify_access_unit(Codec::H264, &annexb(&[&p]));
        assert_eq!(p.kind, AccessUnitKind::NonIdr);
        assert!(!p.has_idr);

        let combined = classify_access_unit(Codec::H264, &annexb(&[&sps, &pps, &idr]));
        assert_eq!(combined.kind, AccessUnitKind::Idr);
        assert!(combined.has_param_sets && combined.has_idr);
    }

    #[test]
    fn hevc_config_idr_and_p() {
        let vps = [0x40u8, 0x01, 0x0c];
        let sps = [0x42u8, 0x01, 0x01];
        let pps = [0x44u8, 0x01, 0xc0];
        let idr = [0x26u8, 0x01, 0xaf]; // nal type 19
        let cra = [0x2au8, 0x01, 0xaf]; // nal type 21
        let trail = [0x02u8, 0x01, 0xd0]; // nal type 1
        let cfg = classify_access_unit(Codec::Hevc, &annexb(&[&vps, &sps, &pps]));
        assert_eq!(cfg.kind, AccessUnitKind::ConfigOnly);
        assert!(cfg.has_vps && cfg.has_sps && cfg.has_pps);
        assert_eq!(cfg.nal_count, 3);

        let i = classify_access_unit(Codec::Hevc, &annexb(&[&idr, &idr]));
        assert_eq!(i.kind, AccessUnitKind::Idr);
        assert_eq!(i.nal_count, 2);
        let cra_info = classify_access_unit(Codec::Hevc, &annexb(&[&cra]));
        assert_eq!(cra_info.kind, AccessUnitKind::Idr);

        let p = classify_access_unit(Codec::Hevc, &annexb(&[&trail, &trail]));
        assert_eq!(p.kind, AccessUnitKind::NonIdr);
        assert_eq!(p.nal_count, 2);
    }

    #[test]
    fn handles_three_byte_start_codes_and_empty() {
        let mut data = vec![0, 0, 1, 0x65, 0xaa, 0, 0, 1, 0x41, 0xbb];
        let info = classify_access_unit(Codec::H264, &data);
        assert_eq!(info.kind, AccessUnitKind::Idr);
        assert_eq!(info.nal_count, 2);
        assert_eq!(
            classify_access_unit(Codec::H264, &[]).kind,
            AccessUnitKind::Other
        );
        // SEI only is not a config or VCL unit.
        data = vec![0, 0, 0, 1, 0x06, 0x05];
        assert_eq!(
            classify_access_unit(Codec::H264, &data).kind,
            AccessUnitKind::Other
        );
    }

    #[test]
    fn consecutive_start_codes_and_truncated_hevc_header() {
        // Empty NAL between two start codes followed by a HEVC VPS.
        let data = [0, 0, 0, 1, 0, 0, 1, 0x40, 0x01, 0x0c];
        let info = classify_access_unit(Codec::Hevc, &data);
        assert_eq!(info.kind, AccessUnitKind::ConfigOnly);
        assert_eq!(info.nal_count, 1);
        assert!(info.has_vps);

        let trunc = [0, 0, 0, 1, 0x40];
        let t = classify_access_unit(Codec::Hevc, &trunc);
        assert_eq!(t.kind, AccessUnitKind::Other);
        assert_eq!(t.nal_count, 0);

        // Non-Annex-B bytes are Other.
        let avcc = [0, 0, 0, 5, 0x65, 0xaa, 0xbb, 0xcc, 0xdd];
        assert_eq!(
            classify_access_unit(Codec::H264, &avcc).kind,
            AccessUnitKind::Other
        );
    }

    #[test]
    #[allow(clippy::similar_names)]
    fn parameter_sets_merge_and_prefix_missing_only() {
        let sps = [0x67u8, 0x64, 0x00, 0x0a];
        let pps = [0x68u8, 0xee, 0x06];
        let idr = [0x65u8, 0xb8, 0x40];
        let mut cached = ParamSets::default();
        cached.merge(extract_param_sets(Codec::H264, &annexb(&[&sps])));
        assert!(cached.sps.is_some() && cached.pps.is_none());
        cached.merge(extract_param_sets(Codec::H264, &annexb(&[&pps])));
        assert!(cached.sps.is_some() && cached.pps.is_some());

        let idr_info = classify_access_unit(Codec::H264, &annexb(&[&idr]));
        let prefix = cached.prefix_for(Codec::H264, &idr_info);
        let mut expected = Vec::new();
        expected.extend_from_slice(&[0, 0, 0, 1]);
        expected.extend_from_slice(&sps);
        expected.extend_from_slice(&[0, 0, 0, 1]);
        expected.extend_from_slice(&pps);
        assert_eq!(prefix, expected);

        // IDR carrying only SPS should get only the cached PPS prefix.
        let sps_idr = classify_access_unit(Codec::H264, &annexb(&[&sps, &idr]));
        assert!(sps_idr.has_sps && !sps_idr.has_pps);
        let mut expected_pps = Vec::new();
        expected_pps.extend_from_slice(&[0, 0, 0, 1]);
        expected_pps.extend_from_slice(&pps);
        assert_eq!(cached.prefix_for(Codec::H264, &sps_idr), expected_pps);

        // HEVC VPS/SPS/PPS.
        let hevc_vps = [0x40u8, 0x01, 0x0c];
        let hevc_sps = [0x42u8, 0x01, 0x01];
        let hevc_pps = [0x44u8, 0x01, 0xc0];
        let mut hevc = ParamSets::default();
        hevc.merge(extract_param_sets(
            Codec::Hevc,
            &annexb(&[&hevc_vps, &hevc_sps, &hevc_pps]),
        ));
        assert!(hevc.vps.is_some() && hevc.sps.is_some() && hevc.pps.is_some());
        let hidr = [0x26u8, 0x01, 0xaf];
        let info = classify_access_unit(Codec::Hevc, &annexb(&[&hidr]));
        let prefix = hevc.prefix_for(Codec::Hevc, &info);
        assert!(prefix.windows(4).any(|w| w == [0, 0, 0, 1]));
        assert!(prefix.len() > 12);
    }

    #[test]
    fn param_sets_differs_from_detects_only_changed_present_sets() {
        let sps_a = [0x67u8, 0x64, 0x00, 0x0a];
        let sps_b = [0x67u8, 0x42, 0x00, 0x1e];
        let pps = [0x68u8, 0xee, 0x06];
        let cached = extract_param_sets(Codec::H264, &annexb(&[&sps_a, &pps]));
        assert!(!cached.differs_from(&ParamSets::default()));
        assert!(!cached.differs_from(&extract_param_sets(Codec::H264, &annexb(&[&sps_a]))));
        assert!(cached.differs_from(&extract_param_sets(Codec::H264, &annexb(&[&sps_b]))));
        let changed_pps = [0x68u8, 0xee, 0x3c, 0x80];
        assert!(cached.differs_from(&extract_param_sets(Codec::H264, &annexb(&[&changed_pps]))));
        // HEVC VPS changes are detected too.
        let hevc_vps1 = [0x40u8, 0x01, 0x0c];
        let hevc_vps2 = [0x40u8, 0x01, 0x0c, 0x01];
        let hevc = extract_param_sets(Codec::Hevc, &annexb(&[&hevc_vps1]));
        assert!(hevc.differs_from(&extract_param_sets(Codec::Hevc, &annexb(&[&hevc_vps2]))));
    }
}
