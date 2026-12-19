//! Video access-unit inspection: Annex B vs length-prefixed NAL framing and
//! NAL type classification for H.264 / HEVC.

use phone_as_webcam_proto::Codec;

use crate::hex::hex_prefix;

/// Maximum number of NAL units listed in one summary line.
pub const MAX_LISTED_NALS: usize = 16;
const PREFIX_LEN: usize = 8;

/// Detected framing of an encoded access unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// Annex B byte stream with `00 00 01` / `00 00 00 01` start codes.
    AnnexB,
    /// Sequence of 4-byte big-endian length-prefixed NAL units (AVCC/HVCC
    /// style, length size 4).
    LengthPrefixed,
    /// No access-unit bytes.
    Empty,
    /// Neither Annex B nor a valid 4-byte length-prefixed NAL chain.
    Unknown,
}

/// One parsed NAL unit, capped in size for summary display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NalInfo {
    /// NAL type when the NAL header is valid for the configured codec.
    pub nal_type: Option<u8>,
    /// NAL payload length in bytes (start code / length prefix excluded).
    pub len: usize,
}

/// Presence flags for important parameter-set / keyframe NAL types.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PacketFlags {
    /// Any NAL looked like an IDR/IRAP keyframe slice.
    pub keyframe: bool,
    /// Any NAL looked like SPS (H.264 type 7 / HEVC type 33).
    pub sps: bool,
    /// Any NAL looked like PPS (H.264 type 8 / HEVC type 34).
    pub pps: bool,
}

impl PacketFlags {
    fn observe(&mut self, codec: Codec, nal_type: u8) {
        if is_keyframe(codec, nal_type) {
            self.keyframe = true;
        }
        if is_sps(codec, nal_type) {
            self.sps = true;
        }
        if is_pps(codec, nal_type) {
            self.pps = true;
        }
    }
}

/// Result of inspecting one `0x08` access unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPacketInfo {
    /// Detected packet framing.
    pub framing: Framing,
    /// First NAL units in wire order (at most [`MAX_LISTED_NALS`]).
    pub nals: Vec<NalInfo>,
    /// More NAL units were present than listed.
    pub more_nals: bool,
    /// Parameter-set / keyframe flags across all parsed NALs.
    pub flags: PacketFlags,
    /// First bytes of the access unit (for unknown-framing diagnostics).
    pub prefix: Vec<u8>,
}

/// Parse an H.264 NAL header byte into its type (1..=23, forbidden bit 0).
#[must_use]
pub const fn h264_nal_type(header: u8) -> Option<u8> {
    if header & 0x80 != 0 {
        return None;
    }
    let nal_type = header & 0x1f;
    if nal_type == 0 || nal_type > 23 {
        None
    } else {
        Some(nal_type)
    }
}

/// Parse a 2-byte HEVC NAL header into its type (0..=47, forbidden bit 0,
/// nonzero temporal id).
#[must_use]
#[allow(clippy::verbose_bit_mask)] // `& 0x07 == 0` is clearer than trailing_zeros() here
pub const fn hevc_nal_type(first: u8, second: u8) -> Option<u8> {
    if first & 0x80 != 0 || second & 0x07 == 0 {
        return None;
    }
    let nal_type = (first >> 1) & 0x3f;
    if nal_type > 47 {
        None
    } else {
        Some(nal_type)
    }
}

/// Extract the NAL type from a NAL unit for the configured codec.
#[must_use]
pub fn nal_type_of(codec: Codec, unit: &[u8]) -> Option<u8> {
    match codec {
        Codec::H264 => unit.first().copied().and_then(h264_nal_type),
        Codec::Hevc => match unit {
            [first, second, ..] => hevc_nal_type(*first, *second),
            _ => None,
        },
    }
}

/// Whether `nal_type` denotes a keyframe/random-access slice for `codec`.
#[must_use]
pub const fn is_keyframe(codec: Codec, nal_type: u8) -> bool {
    match codec {
        Codec::H264 => nal_type == 5,
        // BLA (16..=18), IDR (19, 20), and CRA (21) are IRAP pictures.
        Codec::Hevc => nal_type >= 16 && nal_type <= 21,
    }
}

/// Whether `nal_type` is SPS for `codec`.
#[must_use]
pub const fn is_sps(codec: Codec, nal_type: u8) -> bool {
    match codec {
        Codec::H264 => nal_type == 7,
        Codec::Hevc => nal_type == 33,
    }
}

/// Whether `nal_type` is PPS for `codec`.
#[must_use]
pub const fn is_pps(codec: Codec, nal_type: u8) -> bool {
    match codec {
        Codec::H264 => nal_type == 8,
        Codec::Hevc => nal_type == 34,
    }
}

/// Short lower-case NAL type label used in summaries.
#[must_use]
pub const fn nal_label(codec: Codec, nal_type: u8) -> &'static str {
    match codec {
        Codec::H264 => match nal_type {
            1 => "non_idr",
            2..=4 => "slice_part",
            5 => "idr",
            6 => "sei",
            7 => "sps",
            8 => "pps",
            9 => "aud",
            10 => "eoseq",
            11 => "eostream",
            12 => "filler",
            _ => "nal",
        },
        Codec::Hevc => match nal_type {
            0..=9 => "trail",
            16..=18 => "bla",
            19 => "idr_w_radl",
            20 => "idr_n_lp",
            21 => "cra",
            32 => "vps",
            33 => "sps",
            34 => "pps",
            35 => "aud",
            36 => "eob",
            37 => "eos",
            39 => "sei_prefix",
            40 => "sei_suffix",
            _ => "nal",
        },
    }
}

fn split_annex_b_units(data: &[u8]) -> Vec<&[u8]> {
    let mut units = Vec::new();
    let mut nal_start: Option<usize> = None;
    let mut index = 0usize;
    while index + 2 < data.len() {
        if data[index] == 0 && data[index + 1] == 0 && data[index + 2] == 1 {
            if let Some(start) = nal_start {
                let mut end = index;
                // A zero byte immediately before `00 00 01` is the leading zero
                // of a 4-byte start code (or trailing_zero_8bits).
                if end > start && data[end - 1] == 0 {
                    end -= 1;
                }
                if end > start {
                    units.push(&data[start..end]);
                }
            }
            index += 3;
            nal_start = Some(index);
        } else {
            index += 1;
        }
    }
    if let Some(start) = nal_start {
        if start < data.len() {
            units.push(&data[start..]);
        }
    }
    units
}

fn annex_b_info(data: &[u8], codec: Codec, prefix: Vec<u8>) -> VideoPacketInfo {
    let mut nals = Vec::new();
    let mut more_nals = false;
    let mut flags = PacketFlags::default();
    for unit in split_annex_b_units(data) {
        let nal_type = nal_type_of(codec, unit);
        if nals.len() < MAX_LISTED_NALS {
            nals.push(NalInfo {
                nal_type,
                len: unit.len(),
            });
        } else {
            more_nals = true;
        }
        if let Some(nal_type) = nal_type {
            flags.observe(codec, nal_type);
        }
    }
    VideoPacketInfo {
        framing: Framing::AnnexB,
        nals,
        more_nals,
        flags,
        prefix,
    }
}

/// Strictly parse a chain of 4-byte big-endian length-prefixed NAL units.
/// Returns `None` unless the whole buffer is a valid chain with valid NAL
/// headers for `codec`.
fn parse_length_prefixed(data: &[u8], codec: Codec) -> Option<(Vec<NalInfo>, bool, PacketFlags)> {
    if data.len() < 5 {
        return None;
    }
    let mut offset = 0usize;
    let mut nals = Vec::new();
    let mut more_nals = false;
    let mut flags = PacketFlags::default();
    while offset < data.len() {
        let length_end = offset.checked_add(4)?;
        let length_bytes: [u8; 4] = data.get(offset..length_end)?.try_into().ok()?;
        let len = usize::try_from(u32::from_be_bytes(length_bytes)).ok()?;
        let start = length_end;
        let end = start.checked_add(len)?;
        if len == 0 || end > data.len() {
            return None;
        }
        let unit = data.get(start..end)?;
        let nal_type = nal_type_of(codec, unit)?;
        if nals.len() < MAX_LISTED_NALS {
            nals.push(NalInfo {
                nal_type: Some(nal_type),
                len,
            });
        } else {
            more_nals = true;
        }
        flags.observe(codec, nal_type);
        offset = end;
    }
    if nals.is_empty() {
        return None;
    }
    Some((nals, more_nals, flags))
}

fn length_prefixed_info(
    nals: Vec<NalInfo>,
    more_nals: bool,
    flags: PacketFlags,
    prefix: Vec<u8>,
) -> VideoPacketInfo {
    VideoPacketInfo {
        framing: Framing::LengthPrefixed,
        nals,
        more_nals,
        flags,
        prefix,
    }
}

/// Inspect one encoded access unit (the bytes after `pts_seconds` in `0x08`).
///
/// Classification order:
/// 1. `00 00 00 01` prefix -> Annex B.
/// 2. `00 00 01` prefix -> if the whole buffer also forms a strict 4-byte
///    length-prefixed chain (possible when a NAL length is `0x000001XX`),
///    classify as length-prefixed; otherwise Annex B (3-byte start code).
/// 3. Otherwise a strict 4-byte length-prefixed chain -> length-prefixed.
/// 4. Otherwise unknown.
#[must_use]
pub fn analyze_video_packet(data: &[u8], codec: Codec) -> VideoPacketInfo {
    let prefix: Vec<u8> = data.iter().take(PREFIX_LEN).copied().collect();
    if data.is_empty() {
        return VideoPacketInfo {
            framing: Framing::Empty,
            nals: Vec::new(),
            more_nals: false,
            flags: PacketFlags::default(),
            prefix,
        };
    }
    if data.starts_with(&[0, 0, 0, 1]) {
        return annex_b_info(data, codec, prefix);
    }
    if data.starts_with(&[0, 0, 1]) {
        if let Some((nals, more_nals, flags)) = parse_length_prefixed(data, codec) {
            return length_prefixed_info(nals, more_nals, flags, prefix);
        }
        return annex_b_info(data, codec, prefix);
    }
    if let Some((nals, more_nals, flags)) = parse_length_prefixed(data, codec) {
        return length_prefixed_info(nals, more_nals, flags, prefix);
    }
    VideoPacketInfo {
        framing: Framing::Unknown,
        nals: Vec::new(),
        more_nals: false,
        flags: PacketFlags::default(),
        prefix,
    }
}

/// One-line description of an inspected access unit.
#[must_use]
pub fn format_video_packet_info(info: &VideoPacketInfo, codec: Codec) -> String {
    let framing = match info.framing {
        Framing::AnnexB => "annex-b",
        Framing::LengthPrefixed => "length-prefixed(4B)",
        Framing::Empty => "empty",
        Framing::Unknown => "unknown",
    };
    let nals: Vec<String> = info
        .nals
        .iter()
        .map(|nal| match nal.nal_type {
            Some(nal_type) => format!("{}({}):{}", nal_label(codec, nal_type), nal_type, nal.len),
            None => format!("invalid:{}", nal.len),
        })
        .collect();
    let more = if info.more_nals {
        " more_nals=true"
    } else {
        ""
    };
    format!(
        "framing={framing} prefix={} nals=[{}]{more} keyframe={} sps={} pps={}",
        hex_prefix(&info.prefix, PREFIX_LEN),
        nals.join(", "),
        yes_no(info.flags.keyframe),
        yes_no(info.flags.sps),
        yes_no(info.flags.pps)
    )
}

/// Inspect and describe one encoded access unit.
#[must_use]
pub fn describe_video_packet(data: &[u8], codec: Codec) -> String {
    format_video_packet_info(&analyze_video_packet(data, codec), codec)
}

const fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H264_SPS: &[u8] = &[0x67, 0x42, 0x00, 0x1f, 0xaa, 0xbb];
    const H264_PPS: &[u8] = &[0x68, 0xce, 0x3c, 0x80];
    const H264_IDR: &[u8] = &[0x65, 0x88, 0x84, 0x21, 0xa0, 0x11, 0x22, 0x33];
    const H264_P: &[u8] = &[0x41, 0x9a, 0x01, 0x02, 0x03];

    const HEVC_VPS: &[u8] = &[0x40, 0x01, 0x0c, 0x01, 0xff];
    const HEVC_SPS: &[u8] = &[0x42, 0x01, 0x01, 0x01, 0x60];
    const HEVC_PPS: &[u8] = &[0x44, 0x01, 0xc0, 0xf2];
    const HEVC_IDR: &[u8] = &[0x26, 0x01, 0xaf, 0x08, 0x44];

    fn annex_b(units: &[&[u8]], four_byte: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in units {
            if four_byte {
                out.extend_from_slice(&[0, 0, 0, 1]);
            } else {
                out.extend_from_slice(&[0, 0, 1]);
            }
            out.extend_from_slice(unit);
        }
        out
    }

    fn length_prefixed(units: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in units {
            let len = u32::try_from(unit.len()).expect("test unit fits u32");
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(unit);
        }
        out
    }

    fn listed_types(info: &VideoPacketInfo) -> Vec<Option<u8>> {
        info.nals.iter().map(|nal| nal.nal_type).collect()
    }

    #[test]
    fn h264_annex_b_four_byte_start_codes() {
        let packet = annex_b(&[H264_SPS, H264_PPS, H264_IDR], true);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::AnnexB);
        assert_eq!(listed_types(&info), vec![Some(7), Some(8), Some(5)]);
        assert_eq!(info.nals[0].len, H264_SPS.len());
        assert_eq!(info.nals[2].len, H264_IDR.len());
        assert!(info.flags.keyframe && info.flags.sps && info.flags.pps);
        assert!(!info.more_nals);
        let text = format_video_packet_info(&info, Codec::H264);
        assert!(text.contains("framing=annex-b"), "{text}");
        assert!(text.contains("sps(7)"), "{text}");
        assert!(text.contains("pps(8)"), "{text}");
        assert!(text.contains("idr(5)"), "{text}");
        assert!(text.contains("keyframe=yes"), "{text}");
        assert!(text.contains("sps=yes"), "{text}");
        assert!(text.contains("pps=yes"), "{text}");
        assert!(text.contains("prefix=00 00 00 01"), "{text}");
    }

    #[test]
    fn h264_annex_b_three_byte_start_codes() {
        let packet = annex_b(&[H264_P, H264_P], false);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::AnnexB);
        assert_eq!(listed_types(&info), vec![Some(1), Some(1)]);
        assert!(!info.flags.keyframe && !info.flags.sps && !info.flags.pps);
        let text = describe_video_packet(&packet, Codec::H264);
        assert!(text.contains("framing=annex-b"), "{text}");
        assert!(text.contains("non_idr(1)"), "{text}");
        assert!(text.contains("keyframe=no"), "{text}");
    }

    #[test]
    fn h264_length_prefixed_chain_with_parameter_sets() {
        let packet = length_prefixed(&[H264_SPS, H264_PPS, H264_IDR]);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::LengthPrefixed);
        assert_eq!(listed_types(&info), vec![Some(7), Some(8), Some(5)]);
        assert!(info.flags.keyframe && info.flags.sps && info.flags.pps);
        let text = format_video_packet_info(&info, Codec::H264);
        assert!(text.contains("framing=length-prefixed(4B)"), "{text}");
        assert!(text.contains("prefix=00 00 00 06"), "{text}");
    }

    #[test]
    fn h264_length_prefixed_p_frame_only() {
        let packet = length_prefixed(&[H264_P]);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::LengthPrefixed);
        assert_eq!(listed_types(&info), vec![Some(1)]);
        assert!(!info.flags.keyframe);
    }

    #[test]
    fn avcc_length_300_is_not_mistaken_for_three_byte_annex_b() {
        // A 300-byte NAL has 4-byte length prefix 0x0000012C, which starts
        // with bytes 00 00 01.
        let mut unit = vec![0x41];
        unit.extend(std::iter::repeat(0xaa).take(299));
        let packet = length_prefixed(&[&unit]);
        assert_eq!(&packet[..4], &[0, 0, 1, 0x2c]);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::LengthPrefixed);
        assert_eq!(listed_types(&info), vec![Some(1)]);
        assert_eq!(info.nals[0].len, 300);
        assert!(!info.flags.keyframe);
    }

    #[test]
    fn avcc_prefix_000001_with_idr() {
        // NAL length 0x0000010F (271) starts with 00 00 01; make the NAL an
        // IDR so header bits are type 5.
        let mut unit = vec![0x65];
        unit.extend(std::iter::repeat(0x00).take(270));
        let packet = length_prefixed(&[&unit]);
        assert_eq!(&packet[..4], &[0, 0, 1, 0x0f]);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::LengthPrefixed);
        assert_eq!(listed_types(&info), vec![Some(5)]);
        assert!(info.flags.keyframe);
    }

    #[test]
    fn hevc_annex_b_vps_sps_pps_idr() {
        let packet = annex_b(&[HEVC_VPS, HEVC_SPS, HEVC_PPS, HEVC_IDR], true);
        let info = analyze_video_packet(&packet, Codec::Hevc);
        assert_eq!(info.framing, Framing::AnnexB);
        assert_eq!(
            listed_types(&info),
            vec![Some(32), Some(33), Some(34), Some(19)]
        );
        assert!(info.flags.keyframe && info.flags.sps && info.flags.pps);
        let text = format_video_packet_info(&info, Codec::Hevc);
        assert!(text.contains("vps(32)"), "{text}");
        assert!(text.contains("sps(33)"), "{text}");
        assert!(text.contains("pps(34)"), "{text}");
        assert!(text.contains("idr_w_radl(19)"), "{text}");
    }

    #[test]
    fn hevc_length_prefixed_cra_is_keyframe() {
        let cra = [0x2a_u8, 0x01, 0xaa, 0xbb];
        let packet = length_prefixed(&[&cra]);
        let info = analyze_video_packet(&packet, Codec::Hevc);
        assert_eq!(info.framing, Framing::LengthPrefixed);
        assert_eq!(listed_types(&info), vec![Some(21)]);
        assert!(info.flags.keyframe);
        assert!(!info.flags.sps);
        let text = format_video_packet_info(&info, Codec::Hevc);
        assert!(text.contains("cra(21)"), "{text}");
    }

    #[test]
    fn invalid_nal_headers_are_reported() {
        // H.264 forbidden_zero_bit set -> invalid header.
        let packet = annex_b(&[&[0xe5, 0x01, 0x02]], true);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::AnnexB);
        assert_eq!(listed_types(&info), vec![None]);
        assert!(!info.flags.keyframe);
        let text = format_video_packet_info(&info, Codec::H264);
        assert!(text.contains("invalid:3"), "{text}");
    }

    #[test]
    fn hevc_requires_nonzero_temporal_id() {
        assert_eq!(hevc_nal_type(0x26, 0x00), None);
        assert_eq!(hevc_nal_type(0x26, 0x01), Some(19));
        assert_eq!(h264_nal_type(0x67), Some(7));
        assert_eq!(h264_nal_type(0x00), None);
        assert_eq!(h264_nal_type(0x80), None);
        assert_eq!(nal_type_of(Codec::Hevc, &[0x26]), None);
    }

    #[test]
    fn unknown_truncated_and_empty_packets() {
        let unknown = [0xde, 0xad, 0xbe, 0xef, 0x01];
        let info = analyze_video_packet(&unknown, Codec::H264);
        assert_eq!(info.framing, Framing::Unknown);
        assert_eq!(info.nals, Vec::new());
        assert!(!info.flags.keyframe);
        let text = describe_video_packet(&unknown, Codec::H264);
        assert!(text.contains("framing=unknown"), "{text}");
        assert!(text.contains("prefix=de ad be ef 01"), "{text}");
        assert!(text.contains("keyframe=no"), "{text}");

        let truncated = [0, 0, 0, 10, 0x67, 0x42];
        assert_eq!(
            analyze_video_packet(&truncated, Codec::H264).framing,
            Framing::Unknown
        );

        let empty = analyze_video_packet(&[], Codec::H264);
        assert_eq!(empty.framing, Framing::Empty);
        assert_eq!(empty.nals, Vec::new());
        let text = format_video_packet_info(&empty, Codec::H264);
        assert!(text.contains("framing=empty"), "{text}");
    }

    #[test]
    fn length_prefixed_zero_length_or_trailing_garbage_is_unknown() {
        // Zero-length NAL.
        assert_eq!(
            analyze_video_packet(&[0, 0, 0, 0, 0x67], Codec::H264).framing,
            Framing::Unknown
        );
        // Valid first NAL followed by truncated second length.
        let mut packet = length_prefixed(&[H264_SPS]);
        packet.extend_from_slice(&[0, 0, 0, 9, 0x68]);
        assert_eq!(
            analyze_video_packet(&packet, Codec::H264).framing,
            Framing::Unknown
        );
    }

    #[test]
    fn nal_listing_is_capped_but_flags_cover_all_nals() {
        let mut units: Vec<&[u8]> = vec![H264_P; MAX_LISTED_NALS + 4];
        units.push(H264_IDR);
        let packet = annex_b(&units, true);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::AnnexB);
        assert_eq!(info.nals.len(), MAX_LISTED_NALS);
        assert!(info.more_nals);
        // The IDR is beyond the listed cap but still sets the keyframe flag.
        assert!(info.flags.keyframe);
        let text = format_video_packet_info(&info, Codec::H264);
        assert!(text.contains("more_nals=true"), "{text}");
    }

    #[test]
    fn trailing_zero_byte_handling_for_four_byte_start_codes() {
        // SPS ends with a zero byte and is followed by a 4-byte start code;
        // split must not swallow the start-code zero into the NAL or vice versa.
        let packet = annex_b(&[&[0x67, 0x42, 0x00], H264_PPS], true);
        let info = analyze_video_packet(&packet, Codec::H264);
        assert_eq!(info.framing, Framing::AnnexB);
        assert_eq!(info.nals[0].len, 3);
        assert_eq!(info.nals[1].len, H264_PPS.len());
    }
}
