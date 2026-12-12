//! International Morse Code encoder & decoder (`no_std`, zero allocation).
//!
//! Each Morse pattern is packed into a single `u8` using a leading `1` sentinel bit:
//! bits below the sentinel represent elements from MSB to LSB (`0` = dit, `1` = dah).
//! Examples:
//! - `E` (`.`):     `0b0000_0010` (`len = 1`, `0`)
//! - `T` (`-`):     `0b0000_0011` (`len = 1`, `1`)
//! - `A` (`.-`):    `0b0000_0101` (`len = 2`, `01`)
//! - `N` (`-.`):    `0b0000_0110` (`len = 2`, `10`)
//! - `5` (`.....`): `0b0010_0000` (`len = 5`, `00000`)
//! - `0` (`-----`): `0b0011_1111` (`len = 5`, `11111`)

/// Packed Morse code pattern with leading sentinel bit (`0` = invalid / word space).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Pattern(pub u8);

impl Pattern {
    pub const EMPTY: Self = Self(1);

    /// Number of dit/dah elements (`0..=7`).
    #[inline]
    pub const fn len(self) -> u8 {
        if self.0 <= 1 {
            0
        } else {
            (7 - self.0.leading_zeros()) as u8
        }
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Push a single element (`false` = dit, `true` = dah). Returns `None` on overflow (>7 elements).
    #[inline]
    pub const fn push(self, dah: bool) -> Option<Self> {
        if self.0 == 0 || (self.0 & 0x80) != 0 {
            return None;
        }
        Some(Self((self.0 << 1) | (dah as u8)))
    }

    /// Return element `idx` (`0..self.len()`): `false` = dit, `true` = dah.
    #[inline]
    pub const fn elem(self, idx: u8) -> bool {
        let len = self.len();
        debug_assert!(idx < len);
        let shift = len - 1 - idx;
        ((self.0 >> shift) & 1) != 0
    }
}

/// Table of `(ASCII byte, packed Pattern)` covering A-Z, 0-9, punctuation, and common CW prosigns.
const TABLE: &[(u8, u8)] = &[
    // Letters A-Z
    (b'A', 0b0000_0101), // .-
    (b'B', 0b0001_1000), // -...
    (b'C', 0b0001_1010), // -.-.
    (b'D', 0b0000_1100), // -..
    (b'E', 0b0000_0010), // .
    (b'F', 0b0001_0010), // ..-.
    (b'G', 0b0000_1110), // --.
    (b'H', 0b0001_0000), // ....
    (b'I', 0b0000_0100), // ..
    (b'J', 0b0001_0111), // .---
    (b'K', 0b0000_1101), // -.-
    (b'L', 0b0001_0100), // .-..
    (b'M', 0b0000_0111), // --
    (b'N', 0b0000_0110), // -.
    (b'O', 0b0000_1111), // ---
    (b'P', 0b0001_0110), // .--.
    (b'Q', 0b0001_1101), // --.-
    (b'R', 0b0000_1010), // .-.
    (b'S', 0b0000_1000), // ...
    (b'T', 0b0000_0011), // -
    (b'U', 0b0000_1001), // ..-
    (b'V', 0b0001_0001), // ...-
    (b'W', 0b0000_1011), // .--
    (b'X', 0b0001_1001), // -..-
    (b'Y', 0b0001_1011), // -.--
    (b'Z', 0b0001_1100), // --..
    // Digits 0-9
    (b'0', 0b0011_1111), // -----
    (b'1', 0b0010_1111), // .----
    (b'2', 0b0010_0111), // ..---
    (b'3', 0b0010_0011), // ...--
    (b'4', 0b0010_0001), // ....-
    (b'5', 0b0010_0000), // .....
    (b'6', 0b0011_0000), // -....
    (b'7', 0b0011_1000), // --...
    (b'8', 0b0011_1100), // ---..
    (b'9', 0b0011_1110), // ----.
    // Punctuation & prosigns
    (b'/', 0b0011_0010), // -..-.
    (b'?', 0b0100_1100), // ..--..
    (b'.', 0b0101_0101), // .-.-.-
    (b',', 0b0111_0011), // --..--
    (b'-', 0b0110_0001), // -....-
    (b'=', 0b0011_0001), // -...- (<BT>)
    (b'+', 0b0010_1010), // .-.-. (<AR>)
    (b'@', 0b0101_1010), // .--.-.
    (b'(', 0b0011_0110), // -.--. (<KN>)
    (b')', 0b0110_1101), // -.--.-
    (b':', 0b0111_1000), // ---...
    (b';', 0b0110_1010), // -.-.-.
    (b'\'', 0b0101_1110), // .----.
    (b'"', 0b0101_0010), // .-..-.
    (b'!', 0b0110_1011), // -.-.--
    (b'*', 0b0100_0101), // ...-.- (<SK>)
];

/// Encode an ASCII character (case-insensitive) into a packed Morse [`Pattern`].
/// Returns `None` for spaces or unsupported characters.
pub fn encode_char(ch: u8) -> Option<Pattern> {
    let up = ch.to_ascii_uppercase();
    for &(c, pat) in TABLE {
        if c == up {
            return Some(Pattern(pat));
        }
    }
    None
}

/// Decode a packed Morse [`Pattern`] into an uppercase ASCII byte.
/// Returns `None` if the pattern is not in the standard table.
pub fn decode_pattern(pat: Pattern) -> Option<u8> {
    if pat.0 <= 1 {
        return None;
    }
    for &(c, p) in TABLE {
        if p == pat.0 {
            return Some(c);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_table_entries() {
        for &(ch, raw) in TABLE {
            let pat = encode_char(ch).expect("should encode");
            assert_eq!(pat.0, raw);
            assert_eq!(decode_pattern(pat), Some(ch));
            assert_eq!(encode_char(ch.to_ascii_lowercase()), Some(pat));
        }
    }

    #[test]
    fn push_and_read_elements() {
        // 'C' = -.-.
        let mut p = Pattern::EMPTY;
        p = p.push(true).unwrap();
        p = p.push(false).unwrap();
        p = p.push(true).unwrap();
        p = p.push(false).unwrap();
        assert_eq!(p.len(), 4);
        assert!(p.elem(0));
        assert!(!p.elem(1));
        assert!(p.elem(2));
        assert!(!p.elem(3));
        assert_eq!(decode_pattern(p), Some(b'C'));
    }
}
