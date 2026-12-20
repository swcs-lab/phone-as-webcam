//! Pure handshake planning: format auto-selection and the ordered `0x11` /
//! `0x0b` frames sent after a `0x0a` format list.

use std::fmt;

use phone_as_webcam_proto::{
    Codec,
    FormatEntry,
    FormatList,
    FormatSelect,
    Frame,
    HostConstants,
    ProtoError,
};

/// Preferred auto-selected formats in priority order.
pub const PREFERRED_FORMATS: [(u32, u32, f32); 2] = [(1280, 720, 30.0), (640, 480, 30.0)];

const FPS_EPSILON: f32 = 0.005;

/// Why no `0x0b` format selection could be planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    /// The `0x0a` list has zero entries.
    EmptyFormatList,
    /// Explicit `--width/--height/--fps` values are unusable.
    InvalidOverride,
    /// No advertised entry has nonzero dimensions and a valid frame rate.
    NoUsableFormat,
    /// A frame failed typed encoding (for example an invalid fps).
    InvalidSelect(ProtoError),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyFormatList => write!(f, "format list (0x0a) has zero entries"),
            Self::InvalidOverride => {
                write!(
                    f,
                    "explicit format override is invalid (need nonzero size and finite fps > 0)"
                )
            }
            Self::NoUsableFormat => write!(
                f,
                "format list (0x0a) has no usable entry (nonzero size, finite fps > 0)"
            ),
            Self::InvalidSelect(err) => write!(f, "could not encode handshake frame: {err}"),
        }
    }
}

impl std::error::Error for PlanError {}

/// Whether `fps` matches `target` within a small float tolerance.
#[must_use]
pub fn fps_matches(fps: f32, target: f32) -> bool {
    fps.is_finite() && target.is_finite() && (fps - target).abs() <= FPS_EPSILON
}

/// Whether a format entry is usable in a `0x0b` selection.
#[must_use]
pub fn entry_usable(entry: &FormatEntry) -> bool {
    entry.width > 0 && entry.height > 0 && entry.fps.is_finite() && entry.fps > 0.0
}

/// Choose the format for `0x0b`.
///
/// - An empty `0x0a` list is always [`PlanError::EmptyFormatList`], even when
///   an explicit override was supplied.
/// - An explicit override wins over auto-selection (after validating it).
/// - Auto-selection prefers `1280x720@30`, then `640x480@30`, then the first
///   usable entry in wire order.
///
/// # Errors
///
/// Returns [`PlanError`] when the list is empty, the override is invalid, or
/// no advertised entry is usable.
pub fn choose_format(
    list: &FormatList,
    explicit: Option<FormatEntry>,
) -> Result<FormatEntry, PlanError> {
    if list.formats.is_empty() {
        return Err(PlanError::EmptyFormatList);
    }
    if let Some(entry) = explicit {
        return if entry_usable(&entry) {
            Ok(entry)
        } else {
            Err(PlanError::InvalidOverride)
        };
    }
    for (width, height, target_fps) in PREFERRED_FORMATS {
        if let Some(found) = list.formats.iter().find(|entry| {
            entry.width == width && entry.height == height && fps_matches(entry.fps, target_fps)
        }) {
            return Ok(*found);
        }
    }
    list.formats
        .iter()
        .copied()
        .find(entry_usable)
        .ok_or(PlanError::NoUsableFormat)
}

/// Ordered handshake frames plus the chosen format.
#[derive(Debug, Clone, PartialEq)]
pub struct HandshakePlan {
    /// Selected width/height/fps.
    pub chosen: FormatEntry,
    /// `0x11` host constants `{12, 17}` (always sent first).
    pub host_constants: Frame,
    /// `0x0b` format selection (always sent second, and only once).
    pub format_select: Frame,
}

impl HandshakePlan {
    /// Frames to transmit in wire order: `0x11`, then `0x0b`.
    #[must_use]
    pub fn tx_frames(&self) -> [&Frame; 2] {
        [&self.host_constants, &self.format_select]
    }
}

/// Plan the `0x11` + `0x0b` handshake after a `0x0a` format list.
///
/// # Errors
///
/// Returns [`PlanError`] when format selection fails or a frame cannot be
/// encoded.
pub fn plan_handshake(
    list: &FormatList,
    explicit: Option<FormatEntry>,
    codec: Codec,
    audio_enable: bool,
) -> Result<HandshakePlan, PlanError> {
    let chosen = choose_format(list, explicit)?;
    let select = FormatSelect::new(audio_enable, codec, chosen.width, chosen.height, chosen.fps)
        .map_err(PlanError::InvalidSelect)?;
    let host_constants = HostConstants::DEFAULT
        .to_frame()
        .map_err(PlanError::InvalidSelect)?;
    let format_select = select.to_frame().map_err(PlanError::InvalidSelect)?;
    Ok(HandshakePlan {
        chosen,
        host_constants,
        format_select,
    })
}

#[cfg(test)]
mod tests {
    use phone_as_webcam_proto::{
        FormatSelect,
        MSG_FORMAT_SELECT,
        MSG_HOST_CONSTANTS,
    };

    use super::*;

    fn list(entries: &[(u32, u32, f32)]) -> FormatList {
        FormatList::new(
            1,
            entries
                .iter()
                .map(|&(width, height, fps)| FormatEntry::new(width, height, fps))
                .collect(),
        )
    }

    #[test]
    fn prefers_720p30_even_when_listed_later() {
        let formats = list(&[
            (640, 480, 30.0),
            (1920, 1080, 30.0),
            (1280, 720, 30.0),
            (640, 480, 15.0),
        ]);
        let chosen = choose_format(&formats, None).expect("format chosen");
        assert_eq!(chosen, FormatEntry::new(1280, 720, 30.0));
    }

    #[test]
    fn falls_back_to_480p30() {
        let formats = list(&[
            (1920, 1080, 30.0),
            (1280, 720, 60.0),
            (640, 480, 30.0),
            (320, 240, 30.0),
        ]);
        let chosen = choose_format(&formats, None).expect("format chosen");
        assert_eq!(chosen, FormatEntry::new(640, 480, 30.0));
    }

    #[test]
    fn falls_back_to_first_usable_entry() {
        let formats = list(&[(320, 240, 15.0), (1280, 720, 60.0), (640, 480, 25.0)]);
        let chosen = choose_format(&formats, None).expect("format chosen");
        assert_eq!(chosen, FormatEntry::new(320, 240, 15.0));
    }

    #[test]
    fn preferred_match_needs_30fps_tolerance() {
        let formats = list(&[(1280, 720, 29.97), (1280, 720, 30.0)]);
        let chosen = choose_format(&formats, None).expect("format chosen");
        assert_eq!(chosen.fps, 30.0);

        let formats = list(&[(1280, 720, 29.97), (640, 480, 30.0)]);
        let chosen = choose_format(&formats, None).expect("format chosen");
        assert_eq!(chosen, FormatEntry::new(640, 480, 30.0));
    }

    #[test]
    fn unusable_entries_are_skipped_in_auto_mode() {
        let formats = list(&[(1280, 720, f32::NAN), (0, 0, 30.0), (640, 480, 30.0)]);
        let chosen = choose_format(&formats, None).expect("format chosen");
        assert_eq!(chosen, FormatEntry::new(640, 480, 30.0));

        let only_bad = list(&[(1280, 720, f32::INFINITY), (640, 480, 0.0)]);
        assert_eq!(
            choose_format(&only_bad, None),
            Err(PlanError::NoUsableFormat)
        );
    }

    #[test]
    fn explicit_override_wins() {
        let formats = list(&[(1280, 720, 30.0)]);
        let chosen = choose_format(&formats, Some(FormatEntry::new(800, 600, 25.0)))
            .expect("override chosen");
        assert_eq!(chosen, FormatEntry::new(800, 600, 25.0));
    }

    #[test]
    fn explicit_override_is_validated() {
        let formats = list(&[(1280, 720, 30.0)]);
        for bad in [
            FormatEntry::new(0, 720, 30.0),
            FormatEntry::new(1280, 0, 30.0),
            FormatEntry::new(1280, 720, 0.0),
            FormatEntry::new(1280, 720, -30.0),
            FormatEntry::new(1280, 720, f32::NAN),
            FormatEntry::new(1280, 720, f32::INFINITY),
        ] {
            assert_eq!(
                choose_format(&formats, Some(bad)),
                Err(PlanError::InvalidOverride),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn empty_format_list_is_always_an_error() {
        let empty = FormatList::new(1, Vec::new());
        assert_eq!(choose_format(&empty, None), Err(PlanError::EmptyFormatList));
        assert_eq!(
            choose_format(&empty, Some(FormatEntry::new(1280, 720, 30.0))),
            Err(PlanError::EmptyFormatList)
        );
        assert_eq!(
            plan_handshake(&empty, None, Codec::H264, true),
            Err(PlanError::EmptyFormatList)
        );
    }

    #[test]
    fn plan_sends_host_constants_before_format_select() {
        let formats = list(&[(640, 480, 30.0), (1280, 720, 30.0)]);
        let plan = plan_handshake(&formats, None, Codec::H264, true).expect("plan");
        assert_eq!(plan.chosen, FormatEntry::new(1280, 720, 30.0));

        let frames = plan.tx_frames();
        assert_eq!(frames[0].msg_type, MSG_HOST_CONSTANTS);
        assert_eq!(frames[1].msg_type, MSG_FORMAT_SELECT);

        // 0x11 payload: { u32 12, u32 17 } little-endian.
        assert_eq!(
            frames[0].encode().expect("encodes"),
            vec![0x0c, 0x00, 0x00, 0x11, 12, 0, 0, 0, 17, 0, 0, 0]
        );
        let constants = HostConstants::from_frame(frames[0]).expect("0x11 decodes");
        assert_eq!(constants, HostConstants::DEFAULT);
        assert_eq!((constants.first, constants.second), (12, 17));

        let select = FormatSelect::from_frame(frames[1]).expect("0x0b decodes");
        assert_eq!(
            select,
            FormatSelect::new(true, Codec::H264, 1280, 720, 30.0).expect("valid")
        );
        assert_eq!(frames[1].total_len(), 24);
    }

    #[test]
    fn plan_respects_codec_audio_and_override() {
        let formats = list(&[(1280, 720, 30.0)]);
        let plan = plan_handshake(
            &formats,
            Some(FormatEntry::new(1920, 1080, 60.0)),
            Codec::Hevc,
            false,
        )
        .expect("plan");
        assert_eq!(plan.chosen, FormatEntry::new(1920, 1080, 60.0));
        let select = FormatSelect::from_frame(&plan.format_select).expect("0x0b decodes");
        assert!(!select.audio_enable);
        assert_eq!(select.codec, Codec::Hevc);
        assert_eq!(
            (select.width, select.height, select.fps),
            (1920, 1080, 60.0)
        );
    }
}
