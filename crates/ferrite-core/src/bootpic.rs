//! The owner's boot picture in the SPI flash (BOOT-20): one full-screen picture Ferrite Console writes over the
//! cable, shown after the logo screen with Boot screen (0 7 3 3) at Picture. Shared by the radio, the simulator and
//! the host tests, as Console's writer follows the same layout.
//!
//! At [`crate::layout::BOOT_PICTURE`]: an SPI part's 32-byte header ([`part::header`]: magic `FPIC`, format 1, no
//! build ID, so an update keeps the picture; the body's length and CRC-32), then the body: 1 (RGB565), 0, width u16,
//! height u16, 0 u16, then the rows, top to bottom, two bytes a pixel, all little-endian. Console writes the body
//! first, reads it back, and writes the header last: a transfer cut anywhere leaves no picture.

use crate::layout::BOOT_PICTURE;
use crate::part::{self, Kind};

/// The picture as an SPI part with no build ID (not one of [`part::KINDS`]: the update file never carries it).
pub const KIND: Kind = Kind { magic: *b"FPIC", file: "boot-picture.bin", slot: BOOT_PICTURE };
/// Bytes before the body's rows.
pub const HEAD: usize = 8;
const RGB565: u8 = 1;

const _: () = assert!(BOOT_PICTURE.start >= part::LOGO.slot.end && BOOT_PICTURE.end <= crate::layout::SCREENS.end);
const _: () = assert!(part::HEADER + HEAD + 2 * 240 * 320 <= (BOOT_PICTURE.end - BOOT_PICTURE.start) as usize);

/// Reads the flash: false when it can't.
type Read<'a> = &'a mut dyn FnMut(u32, &mut [u8]) -> bool;

/// The body's first bytes for a `w` x `h` picture.
pub fn head(w: u16, h: u16) -> [u8; HEAD] {
    let ([w0, w1], [h0, h1]) = (w.to_le_bytes(), h.to_le_bytes());
    [RGB565, 0, w0, w1, h0, h1, 0, 0]
}

/// A `w` x `h` picture is stored, by its headers alone (BOOT-20.2): enough for the menu, as the header is written
/// last, once the body read back right.
pub fn stored(w: u16, h: u16, read: Read) -> bool {
    let (mut p, mut b) = ([0u8; part::HEADER], [0u8; HEAD]);
    let len = HEAD as u32 + 2 * w as u32 * h as u32;
    read(BOOT_PICTURE.start, &mut p)
        && part::check_header(&KIND, &p, "").is_some_and(|(n, _)| n == len)
        && read(BOOT_PICTURE.start + part::HEADER as u32, &mut b)
        && b == head(w, h)
}

/// The stored picture is whole: [`stored`], and its CRC holds (all of it read: about 0.15 s on the radio).
pub fn good(w: u16, h: u16, read: Read) -> bool {
    stored(w, h, read) && part::check(&KIND, "", read).is_some()
}

/// Row `y` of a picture `w` wide.
pub const fn row_addr(w: u16, y: u16) -> u32 {
    BOOT_PICTURE.start + (part::HEADER + HEAD) as u32 + y as u32 * w as u32 * 2
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn image(w: u16, h: u16) -> Vec<u8> {
        let mut body = head(w, h).to_vec();
        body.extend((0..w as usize * h as usize * 2).map(|i| ((i * 7) >> 3) as u8));
        let mut v = part::header(&KIND, "", &body).to_vec();
        v.extend(body);
        v
    }

    fn both(img: &[u8], w: u16, h: u16) -> (bool, bool) {
        let mut rd = |a: u32, b: &mut [u8]| {
            assert!(a >= BOOT_PICTURE.start && a + b.len() as u32 <= BOOT_PICTURE.end, "only the picture's own flash");
            let at = (a - BOOT_PICTURE.start) as usize;
            b.iter_mut().enumerate().for_each(|(i, x)| *x = img.get(at + i).copied().unwrap_or(0xFF));
            true
        };
        (stored(w, h, &mut rd), good(w, h, &mut rd))
    }

    /// BOOT-20.1: blank flash, a picture cut half way, one whose header isn't written yet, another screen's, and a
    /// flipped bit anywhere are no picture.
    #[test]
    fn only_a_whole_picture_is_good() {
        for (w, h) in [(240, 320), (320, 240)] {
            let img = image(w, h);
            assert_eq!(both(&img, w, h), (true, true));
            assert_eq!(both(&img, h, w), (false, false), "the other radio's shape");
            assert_eq!(both(&[], w, h), (false, false), "blank");
            assert_eq!(both(&img[..img.len() / 2], w, h), (true, false), "cut: the CRC tells");
            let mut early = img.clone();
            early[..part::HEADER].fill(0xFF);
            assert_eq!(both(&early, w, h), (false, false), "the body written, the header not yet");
            for at in (0..img.len()).step_by(1499) {
                let mut bad = img.clone();
                bad[at] ^= 0x20;
                assert!(!both(&bad, w, h).1, "a flipped bit at {at}");
            }
        }
        assert!(!good(240, 320, &mut |_, _| false), "a flash that doesn't answer");
    }
}
