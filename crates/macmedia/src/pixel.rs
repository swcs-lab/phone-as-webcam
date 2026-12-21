//! Pure pixel-layout helpers shared by the VideoToolbox backend and tests.

/// Largest frame dimension accepted from a decoder pixel buffer.
pub(crate) const MAX_DIMENSION: u32 = 16_384;
/// Largest canonical NV12 frame accepted from a decoder pixel buffer.
pub(crate) const MAX_FRAME_BYTES: usize = 512 * 1024 * 1024;

/// Canonical tightly packed NV12 size for `width * height`, or `None` when the
/// dimensions cannot be represented (zero, odd, too large, or overflow).
pub(crate) fn nv12_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return None;
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return None;
    }
    let width_px = usize::try_from(width).ok()?;
    let height_px = usize::try_from(height).ok()?;
    let luma = width_px.checked_mul(height_px)?;
    if luma > MAX_FRAME_BYTES {
        return None;
    }
    let chroma = luma.checked_div(2)?;
    luma.checked_add(chroma)
}

fn clamp_u8(value: i32) -> u8 {
    u8::try_from(value.clamp(0, 255)).unwrap_or(0)
}

/// Convert tightly packed or padded 32-bit BGRA into canonical NV12 using
/// BT.601 limited-range coefficients (matching VideoToolbox's `420v` output).
/// Returns `None` when dimensions or input bounds are invalid.
pub(crate) fn bgra_to_nv12(
    bgra: &[u8],
    width: u32,
    height: u32,
    src_stride: usize,
) -> Option<Vec<u8>> {
    let out_len = nv12_len(width, height)?;
    let width_px = usize::try_from(width).ok()?;
    let height_px = usize::try_from(height).ok()?;
    let row_bytes = width_px.checked_mul(4)?;
    if src_stride < row_bytes {
        return None;
    }
    let last_row = height_px.checked_sub(1)?;
    let required = src_stride.checked_mul(last_row)?.checked_add(row_bytes)?;
    let source_span = src_stride.checked_mul(height_px)?;
    if bgra.len() < required || source_span > MAX_FRAME_BYTES.saturating_mul(2) {
        return None;
    }

    let mut out = vec![0u8; out_len];
    let y_plane_len = width_px.checked_mul(height_px)?;
    let (y_out, uv_out) = out.split_at_mut(y_plane_len);

    for row in 0..height_px {
        let row_start = row.checked_mul(src_stride)?;
        let row_slice = bgra.get(row_start..row_start.checked_add(row_bytes)?)?;
        let y_row_start = row.checked_mul(width_px)?;
        for col in 0..width_px {
            let offset = col.checked_mul(4)?;
            let blue = i32::from(*row_slice.get(offset)?);
            let green = i32::from(*row_slice.get(offset + 1)?);
            let red = i32::from(*row_slice.get(offset + 2)?);
            let luma = ((66 * red + 129 * green + 25 * blue + 128) >> 8) + 16;
            *y_out.get_mut(y_row_start.checked_add(col)?)? = clamp_u8(luma);
        }
    }

    let uv_row_bytes = width_px; // (width / 2) chroma pairs * 2 bytes
    let chroma_rows = height_px / 2;
    let chroma_cols = width_px / 2;
    for crow in 0..chroma_rows {
        let row0 = crow.checked_mul(2)?.checked_mul(src_stride)?;
        let row1 = crow
            .checked_mul(2)?
            .checked_add(1)?
            .checked_mul(src_stride)?;
        let dst_row = crow.checked_mul(uv_row_bytes)?;
        for ccol in 0..chroma_cols {
            let col0 = ccol.checked_mul(8)?;
            let mut blue_sum = 0i32;
            let mut green_sum = 0i32;
            let mut red_sum = 0i32;
            for row_start in [row0, row1] {
                let offset = row_start.checked_add(col0)?;
                for dx in 0..2usize {
                    let idx = offset.checked_add(dx.checked_mul(4)?)?;
                    let slice = bgra.get(idx..idx.checked_add(4)?)?;
                    blue_sum += i32::from(*slice.first()?);
                    green_sum += i32::from(*slice.get(1)?);
                    red_sum += i32::from(*slice.get(2)?);
                }
            }
            let blue = blue_sum / 4;
            let green = green_sum / 4;
            let red = red_sum / 4;
            let cb = ((-38 * red - 74 * green + 112 * blue + 128) >> 8) + 128;
            let cr = ((112 * red - 94 * green - 18 * blue + 128) >> 8) + 128;
            let dst = dst_row.checked_add(ccol.checked_mul(2)?)?;
            *uv_out.get_mut(dst)? = clamp_u8(cb);
            *uv_out.get_mut(dst.checked_add(1)?)? = clamp_u8(cr);
        }
    }

    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_len_validates_dimensions() {
        assert_eq!(nv12_len(2, 2), Some(6));
        assert_eq!(nv12_len(1280, 720), Some(1280 * 720 * 3 / 2));
        assert_eq!(nv12_len(0, 2), None);
        assert_eq!(nv12_len(3, 2), None);
        assert_eq!(nv12_len(2, 3), None);
        assert_eq!(nv12_len(MAX_DIMENSION + 2, 2), None);
    }

    #[test]
    fn bgra_black_and_white_convert_to_limited_range_nv12() {
        // 2x2 BGRA black.
        let black = vec![0u8; 2 * 2 * 4];
        let nv12 = bgra_to_nv12(&black, 2, 2, 8).unwrap();
        assert_eq!(nv12.len(), 6);
        assert_eq!(&nv12[..4], &[16, 16, 16, 16]);
        assert_eq!(&nv12[4..], &[128, 128]);

        // 2x2 BGRA white.
        let mut white = Vec::new();
        for _ in 0..4 {
            white.extend_from_slice(&[255, 255, 255, 255]);
        }
        let nv12 = bgra_to_nv12(&white, 2, 2, 8).unwrap();
        assert_eq!(&nv12[..4], &[235, 235, 235, 235]);
        assert_eq!(&nv12[4..], &[128, 128]);
    }

    #[test]
    fn bgra_red_and_blue_have_expected_chroma() {
        // 2x2 pure red (R=255, G=0, B=0).
        let mut red = Vec::new();
        for _ in 0..4 {
            red.extend_from_slice(&[0, 0, 255, 255]);
        }
        let nv12 = bgra_to_nv12(&red, 2, 2, 8).unwrap();
        // Limited-range BT.601 red: Y~82, U~90, V~240.
        assert!((i32::from(nv12[0]) - 82).abs() <= 1);
        assert!((i32::from(nv12[4]) - 90).abs() <= 2);
        assert!((i32::from(nv12[5]) - 240).abs() <= 1);

        // 2x2 pure blue (R=0, G=0, B=255).
        let mut blue = Vec::new();
        for _ in 0..4 {
            blue.extend_from_slice(&[255, 0, 0, 255]);
        }
        let nv12 = bgra_to_nv12(&blue, 2, 2, 8).unwrap();
        // Limited-range BT.601 blue: Y~41, U~240, V~110.
        assert!((i32::from(nv12[0]) - 41).abs() <= 1);
        assert!((i32::from(nv12[4]) - 240).abs() <= 1);
        assert!((i32::from(nv12[5]) - 110).abs() <= 2);
    }

    #[test]
    fn bgra_honors_row_stride_and_rejects_truncated_buffers() {
        // 2x2 image with 12-byte stride (4 bytes padding after each row).
        // First two pixels of each row are white; padding bytes stay zero.
        let mut data = vec![0u8; 24];
        data[..8].fill(255);
        data[12..20].fill(255);
        let nv12 = bgra_to_nv12(&data, 2, 2, 12).unwrap();
        assert_eq!(&nv12[..4], &[235, 235, 235, 235]);
        assert_eq!(&nv12[4..], &[128, 128]);

        // One byte short of the last row's visible pixels (second row starts
        // at byte 12 and needs 8 bytes).
        assert!(bgra_to_nv12(&data[..19], 2, 2, 12).is_none());
        // Stride smaller than a row.
        assert!(bgra_to_nv12(&data, 2, 2, 4).is_none());
        // Odd dimensions cannot be NV12.
        assert!(bgra_to_nv12(&data, 3, 2, 12).is_none());
    }
}
