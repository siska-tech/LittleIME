//! IEEE CRC-32 (reflected, poly 0xEDB88320), table-free.
//!
//! Table-free keeps ~1 KB of const tables out of small builds; dictionary
//! open is a once-per-session cost and a later version can swap in a table if
//! measurements justify it. Not a security primitive.

/// CRC-32 of `data` with initial value `init` (use 0 for "field treated as
/// zero" coverage).
#[must_use]
pub fn crc32_with_init(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

/// Standard CRC-32/ISO-HDLC.
#[must_use]
pub fn crc32(data: &[u8]) -> u32 {
    !crc32_with_init(0xFFFF_FFFF, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        // Standard check value for "123456789".
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0x0000_0000);
    }
}
