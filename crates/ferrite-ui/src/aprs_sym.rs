//! APRS-3.3 (ferrite#593): the APRS symbols' icons, read from their SPI part ([`ferrite_core::part::SYMBOLS`]), our own
//! set (tools/aprs-symbols). 16x16, 4-bit grey: drawn in the caller's colour like a mask, so every theme has them.
//! Without the part (missing, another build's, damaged), or for a symbol the set leaves empty, nothing is drawn and
//! the caller shows its text tag.
//!
//! Body: a header (`APSY`, version 1, size 16, 4 bits, 2 tables, 94 codes, 128 bytes an icon, 4 zero bytes), then
//! the primary table's icons (code `!` first), then the alternate table's; an icon is 16 rows of 8 bytes, the left
//! pixel in the high nibble.

use ferrite_core::part;

/// The icons' size, pixels.
pub const SIZE: i32 = 16;
/// The body's header.
pub const HEADER: usize = 16;
/// An icon's bytes.
pub const ICON: usize = 128;
/// Codes a table: `!` (0x21) to `~` (0x7E).
pub const CODES: usize = 94;

/// Where `code`'s icon on the primary or alternate table is in the body; None outside the codes.
pub fn offset(alternate: bool, code: u8) -> Option<u32> {
    let i = (code as usize).checked_sub(0x21).filter(|&i| i < CODES)?;
    Some((HEADER + (alternate as usize * CODES + i) * ICON) as u32)
}

/// The icon's pixels into `buf`: false when there is none to draw (no good part, outside the codes, an empty icon).
pub fn read(alternate: bool, code: u8, buf: &mut [u8; ICON]) -> bool {
    let Some(off) = offset(alternate, code) else { return false };
    part::ok(&part::SYMBOLS) && part::read_body(&part::SYMBOLS, off, buf) && buf.iter().any(|&b| b != 0)
}

/// Whether the icon would draw (the caller chooses between it and its text tag).
pub fn has(alternate: bool, code: u8) -> bool {
    read(alternate, code, &mut [0; ICON])
}

/// The body's header, as the packer writes it (host builds).
pub fn header() -> [u8; HEADER] {
    let mut h = [0u8; HEADER];
    h[..4].copy_from_slice(b"APSY");
    h[4..8].copy_from_slice(&[1, SIZE as u8, 4, 2]);
    h[8..10].copy_from_slice(&(CODES as u16).to_le_bytes());
    h[10..12].copy_from_slice(&(ICON as u16).to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    /// APRS-3.3: the icons' places follow the header, the primary table first, `!` to `~`; nothing outside.
    #[test]
    fn icon_offsets() {
        assert_eq!(offset(false, b'!'), Some(16));
        assert_eq!(offset(false, b'~'), Some(16 + 93 * 128));
        assert_eq!(offset(true, b'!'), Some(16 + 94 * 128));
        assert_eq!(offset(true, b'~'), Some(16 + 187 * 128));
        assert_eq!(offset(false, b' '), None);
        assert_eq!(offset(true, 0x7F), None);
        assert_eq!(&header()[..4], b"APSY");
        assert_eq!(16 + 188 * 128, offset(true, b'~').unwrap() as usize + ICON);
    }
}
