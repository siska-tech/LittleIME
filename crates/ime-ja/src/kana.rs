//! Kana utilities: hiragana <-> katakana, classification.

use ime_core::InputMode;

/// Converts one hiragana scalar to its katakana counterpart.
///
/// All kana produced by the romaji table are pre-composed scalars
/// (が = U+304C etc.), so a plain offset in U+3041..=U+3096 is exact.
/// Characters outside the range (ー 、 etc.) pass through unchanged.
#[must_use]
pub fn to_katakana_char(c: char) -> char {
    let v = c as u32;
    if (0x3041..=0x3096).contains(&v) {
        // Range guarantees a valid katakana scalar (0x30A1..=0x30F6).
        char::from_u32(v + 0x60).unwrap_or(c)
    } else {
        c
    }
}

/// Applies the current input mode to a scalar produced by input sources
/// (romaji table output, soft keyboards, paste-like insertion).
#[must_use]
pub fn apply_mode(c: char, mode: InputMode) -> char {
    match mode {
        InputMode::Katakana => to_katakana_char(c),
        _ => c,
    }
}

/// Whether every scalar of `s` is a hiragana (including small/dakuten
/// composed kana) or the long mark ー.
#[must_use]
pub fn is_kana_str(s: &str) -> bool {
    s.chars().all(|c| {
        let v = c as u32;
        (0x3041..=0x3096).contains(&v) || (0x30A1..=0x30FA).contains(&v) || v == 0x30FC
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn katakana_offsets() {
        assert_eq!(to_katakana_char('か'), 'カ');
        assert_eq!(to_katakana_char('が'), 'ガ');
        assert_eq!(to_katakana_char('ぁ'), 'ァ');
        assert_eq!(to_katakana_char('ん'), 'ン');
        assert_eq!(to_katakana_char('ー'), 'ー');
        assert_eq!(to_katakana_char('a'), 'a');
    }

    #[test]
    fn kana_detection() {
        assert!(is_kana_str("かっかってー"));
        assert!(!is_kana_str("かa"));
    }
}
