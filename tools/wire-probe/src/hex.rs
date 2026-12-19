//! Hex formatting helpers shared by summaries.

/// Format up to `max` leading bytes as lowercase, space-separated hex pairs.
#[must_use]
pub fn hex_prefix(bytes: &[u8], max: usize) -> String {
    bytes
        .iter()
        .take(max)
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bounded_prefix() {
        assert_eq!(hex_prefix(&[], 8), "");
        assert_eq!(hex_prefix(&[0x00, 0x01, 0xab], 8), "00 01 ab");
        assert_eq!(hex_prefix(&[0xde, 0xad, 0xbe, 0xef], 2), "de ad");
    }
}
