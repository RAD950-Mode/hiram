//! 4-bit fonts and masks (`tools/mkassets.py` generates them into `assets.rs`).
//!
//! A font holds only the characters it is generated with (English: printable ASCII plus the few symbols the UI
//! draws), as runs of consecutive code points beside the glyphs (four bytes a run, not two a character: ASCII is
//! one run). Lookup walks the runs (ASCII first); a character the font lacks draws as '?'.

/// A glyph in six bytes: about 600 of them are built in. Its pixels are cut to its ink (`tools/fontgen.py`): no
/// blank row or column on any side, `x` and `y` saying where they go from the pen on the baseline.
pub struct Glyph4 {
    /// Offset of the glyph's pixels in `bits` (two pixels per byte).
    pub off: u16,
    /// Width (6 bits), height (6 bits), x (4 bits, signed)
    whx: u16,
    /// Advance (6 bits), y (7 bits, signed)
    ay: u16,
}

impl Glyph4 {
    /// (`assets.rs` builds every glyph with this at compile time: one that doesn't fit its bits doesn't build)
    pub const fn new(off: u16, w: u8, h: u8, x: i8, y: i8, adv: u8) -> Self {
        assert!(w < 64 && h < 64 && adv < 64 && x >= -8 && x < 8 && y >= -64 && y < 64, "a glyph outside its bits");
        Glyph4 { off, whx: w as u16 | (h as u16) << 6 | (x as u16) << 12, ay: adv as u16 | ((y as u16) & 127) << 6 }
    }

    /// How many pixels it has.
    pub const fn pixels(&self) -> usize {
        ((self.whx & 63) * (self.whx >> 6 & 63)) as usize
    }

    /// The same glyph with its pixels at `off`.
    pub const fn moved(&self, off: u16) -> Self {
        Glyph4 { off, whx: self.whx, ay: self.ay }
    }

    #[inline(always)]
    pub fn w(&self) -> i32 {
        (self.whx & 63) as i32
    }

    #[inline(always)]
    pub fn h(&self) -> i32 {
        (self.whx >> 6 & 63) as i32
    }

    #[inline(always)]
    pub fn x(&self) -> i32 {
        (self.whx as i16 >> 12) as i32
    }

    #[inline(always)]
    pub fn y(&self) -> i32 {
        ((self.ay << 3) as i16 >> 9) as i32
    }

    #[inline(always)]
    pub fn adv(&self) -> i32 {
        (self.ay & 63) as i32
    }
}

pub struct Font4 {
    pub line_h: u8,
    pub ascent: u8,
    /// Each glyph's pixels run-length encoded as a [`Mask4`]'s (the big fonts), not two pixels per byte.
    pub rle: bool,
    /// The characters as runs, sorted: pairs of (first code point, how many follow it); the glyphs are in the same
    /// order, run after run.
    pub codes: &'static [u16],
    pub glyphs: &'static [Glyph4],
    /// The pixels, when built in: empty on the radio for a font whose pixels are on the SPI flash (`spi`).
    pub bits: &'static [u8],
    /// Where the pixels are in the name fonts' SPI part (ferrite#463, [`crate::names`]): the channel-name fonts.
    pub spi: Option<SpiBits>,
}

/// A font's pixels in the name fonts' SPI part's body: from byte `at`, `len` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpiBits {
    pub at: u32,
    pub len: u32,
}

impl Font4 {
    /// The glyph for a code point, if the font has it.
    #[cfg_attr(target_os = "none", optimize(speed))] // a hot loop, kept out of the outliner (ferrite#765)
    pub fn glyph(&self, c: u32) -> Option<&Glyph4> {
        self.glyphs.get(self.index(c)?)
    }

    /// Where a code point's glyph is in `glyphs`, if the font has it.
    pub fn index(&self, c: u32) -> Option<usize> {
        let mut i = 0;
        for &[first, n] in self.codes.as_chunks::<2>().0 {
            let k = c.wrapping_sub(first as u32);
            if k < n as u32 {
                return Some(i + k as usize);
            }
            i += n as usize;
        }
        None
    }

    pub fn has(&self, c: char) -> bool {
        self.glyph(c as u32).is_some()
    }
}

/// Glyph windows for drawing a font from the SPI part ([`crate::names`], ferrite#463): per character of a line (the
/// last slot shared by any after [`Win::SLOTS`]), the bytes of its glyph's run-length rows that this band decodes,
/// read in one go. Lives on the stack of one text's band (about 1.1 KB), nothing in RAM for good.
pub struct Win {
    buf: [[u8; Win::BYTES]; Win::SLOTS],
    /// Each slot's first byte, as an offset in the part's body, and how many bytes it holds.
    base: [u32; Win::SLOTS],
    n: [u8; Win::SLOTS],
    /// The band's rows left, this one included (the drawing loop sets it): how much of a glyph to read.
    pub rows: u16,
}

impl Default for Win {
    fn default() -> Self {
        Win { buf: [[0; Win::BYTES]; Win::SLOTS], base: [0; Win::SLOTS], n: [0; Win::SLOTS], rows: 0 }
    }
}

impl Win {
    /// [`Win::default`] in `slot`, zeroed where it lives (SAFE-8.3): `let w = Win::default()` cleared a temporary and
    /// copied its 1 KB over, two windows in the text's frame (2.2 KB) under the deepest drawing path (Dec 21, 2026).
    pub fn zeroed_in(slot: &mut core::mem::MaybeUninit<Win>) -> &mut Win {
        // SAFETY: every field is an integer or an array of them, so all-zero bytes are a valid Win, and the very
        // value `Default` gives (no glyph bytes held, no rows).
        unsafe {
            slot.as_mut_ptr().write_bytes(0, 1);
            slot.assume_init_mut()
        }
    }

    pub const SLOTS: usize = 16;
    /// (half on a small-stack radio, the RM-08: its bands are half as tall, so a band reads half a glyph)
    pub const BYTES: usize = if ferrite_core::model::SMALL_STACK { 32 } else { 64 };
    /// The most bytes one glyph row takes in a font on the part (a test checks it): a window this long always
    /// holds a whole row.
    pub const ROW_MAX: usize = 16;

    /// Decodes the row at byte `pos` of character `k`'s glyph `g` of `f` (a font on the part) into out[..w], with
    /// `rows` of the glyph's `left` rows to decode in this band: `pos` moved to the next row. Reads that band's share of
    /// the glyph's bytes (estimated from the average of its rows left) when the window doesn't hold the row; a row
    /// that runs to the window's end is read again from its start, [`Win::ROW_MAX`] at least. A failed read decodes as empty pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn decode(&mut self, f: &Font4, k: usize, g: &Glyph4, pos: &mut usize, (rows, left): (usize, usize), w: usize, out: &mut [u8], read: fn(u32, &mut [u8]) -> bool) {
        let Some(sb) = f.spi else { return out[..w].fill(0) };
        let k = k.min(Self::SLOTS - 1);
        let end = sb.at + sb.len;
        let at = sb.at + g.off as u32 + *pos as u32;
        // the glyph's bytes: to the next glyph's start (the glyphs are in order)
        let i = (g as *const Glyph4 as usize).wrapping_sub(f.glyphs.as_ptr() as usize) / core::mem::size_of::<Glyph4>();
        let next = f.glyphs.get(i + 1).map_or(sb.len, |n| n.off as u32);
        let glen = next.saturating_sub(g.off as u32);
        for again in [false, true] {
            let (base, n) = (self.base[k], self.n[k] as u32);
            if again || at < base || at >= base + n {
                // the band's rows at the average of the glyph's rows left, and half a row's worth more
                let want = if again { Self::ROW_MAX as u32 } else { 0 }.max((rows as u32 * glen.saturating_sub(*pos as u32)).div_ceil(left.max(1) as u32) + Self::ROW_MAX as u32 / 2);
                let n = end.saturating_sub(at).min(want).min(Self::BYTES as u32) as usize;
                let ok = read(at, &mut self.buf[k][..n]);
                (self.base[k], self.n[k]) = (at, if ok { n as u8 } else { 0 });
            }
            let (base, n) = (self.base[k], self.n[k] as usize);
            let mut q = (at - base) as usize;
            rle_row(&self.buf[k][..n], &mut q, w, out);
            // a row that ends inside the window, or at the font's end, is whole
            if again || q < n || base + n as u32 >= end || n == 0 {
                *pos += q - (at - base) as usize;
                return;
            }
        }
    }
}

/// A 4-bit mask: rows top to bottom, either two pixels per byte or run-length encoded (`rle`, the format
/// `tools/mkassets.py` documents: per row, runs of 0, runs of 15 and literal pixels).
pub struct Mask4 {
    pub w: u8,
    pub h: u8,
    pub rle: bool,
    pub bits: &'static [u8],
}

/// A mask's rows, one at a time, top to bottom: no frame buffer, nothing on the heap. Damaged data reads as
/// empty pixels rather than panicking.
pub struct MaskRows<'a> {
    m: &'a Mask4,
    /// Byte position (RLE) or pixel index (plain).
    pos: usize,
}

impl<'a> MaskRows<'a> {
    pub fn new(m: &'a Mask4) -> Self {
        MaskRows { m, pos: 0 }
    }

    /// The next row's pixels (0-15) into out[..w].
    #[cfg_attr(target_os = "none", optimize(speed))] // a hot loop, kept out of the outliner (ferrite#765)
    pub fn next_row(&mut self, out: &mut [u8]) {
        let w = (self.m.w as usize).min(out.len());
        let bits = self.m.bits;
        let nib = |k: usize| bits.get(k >> 1).map_or(0, |&b| if k & 1 == 0 { b >> 4 } else { b & 15 });
        if !self.m.rle {
            for (i, px) in out[..w].iter_mut().enumerate() {
                *px = nib(self.pos + i);
            }
            self.pos += self.m.w as usize;
            return;
        }
        rle_row(bits, &mut self.pos, w, out);
    }
}

/// One run-length encoded row (the format [`Mask4`] names) from `bits` at byte `pos` into out[..w], `pos` moved
/// to the next row. Damaged data reads as empty pixels.
#[cfg_attr(target_os = "none", optimize(speed))] // a hot loop, kept out of the outliner (ferrite#765)
pub fn rle_row(bits: &[u8], pos: &mut usize, w: usize, out: &mut [u8]) {
    let nib = |k: usize| bits.get(k >> 1).map_or(0, |&b| if k & 1 == 0 { b >> 4 } else { b & 15 });
    let mut x = 0;
    while x < w {
        let Some(&t) = bits.get(*pos) else {
            out[x..w].fill(0);
            return;
        };
        *pos += 1;
        match t >> 6 {
            0 | 1 => {
                let n = ((t & 63) as usize + 1).min(w - x);
                out[x..x + n].fill(if t & 0x40 != 0 { 15 } else { 0 });
                x += n;
            }
            _ => {
                let n = (t & 127) as usize + 1;
                for i in 0..n.min(w - x) {
                    out[x + i] = nib(*pos * 2 + i);
                }
                *pos += n.div_ceil(2);
                x += n.min(w - x);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// SAFE-8.3: the window zeroed in place is the default one.
    #[test]
    fn win_zeroed_in_is_the_default() {
        let d = super::Win::default();
        let mut slot = core::mem::MaybeUninit::uninit();
        let z = super::Win::zeroed_in(&mut slot);
        assert_eq!((z.buf, z.base, z.n, z.rows), (d.buf, d.base, d.n, d.rows));
    }

    use crate::assets::*;

    /// Every font's runs cover its glyphs one for one, in order: each run's characters find their own glyphs, the
    /// character after a run (when not the next run's) none, and the runs' counts add up to the glyphs.
    #[test]
    fn code_runs_index_every_glyph() {
        for f in [&UI_12, &UI_12B, &UI_14, &UI_15B, &NAME_22, &NAME_26, &DIG_17, &DIG_26, &DIG_28, &DIG_46, &WORD_40] {
            let mut i = 0;
            let runs: std::vec::Vec<_> = f.codes.as_chunks::<2>().0.iter().map(|&[a, n]| (a as u32, n as u32)).collect();
            for (k, &(first, n)) in runs.iter().enumerate() {
                assert!(n > 0 && runs.get(k + 1).is_none_or(|&(next, _)| next > first + n), "runs sorted, apart");
                for c in first..first + n {
                    assert_eq!(f.index(c), Some(i));
                    i += 1;
                }
                assert_eq!(f.index(first + n), None);
            }
            assert_eq!(i, f.glyphs.len());
            assert_eq!(f.index(0x1F), None);
        }
        assert_eq!((UI_12.index(' ' as u32), UI_12.index('~' as u32), UI_12.index('\u{2605}' as u32)), (Some(0), Some(94), Some(98)));
        assert!(UI_15B.has('\u{b1}') && !UI_15B.has('\u{2605}') && DIG_46.has('-') && !DIG_46.has(','));
    }

    /// Every glyph is cut to its ink ([`super::Glyph4`]), which is what [`crate::gfx::text4_ink`] goes by: each edge has a lit pixel.
    #[test]
    fn glyphs_are_cut_to_their_ink() {
        use crate::assets::*;
        for f in [&UI_12, &UI_12B, &UI_14, &UI_15B, &UI_16, &UI_16B, &UI_18B, &UI_20B, &NAME_26, &NAME_22, &DIG_17, &DIG_26, &DIG_28, &DIG_46, &DIG_58, &WORD_40] {
            for (i, g) in f.glyphs.iter().enumerate().filter(|(_, g)| g.w() != 0 || g.h() != 0) {
                let (w, h) = (g.w() as usize, g.h() as usize);
                let (mut px, mut pos) = (std::vec::Vec::new(), 0);
                for y in 0..h {
                    let mut row = [0u8; 64];
                    let bits = &f.bits[g.off as usize..];
                    if f.rle {
                        super::rle_row(bits, &mut pos, w, &mut row);
                    } else {
                        (0..w).for_each(|x| row[x] = bits[(y * w + x) / 2] >> (4 * (1 - (y * w + x) % 2)) & 15);
                    }
                    px.push(row);
                }
                let col = |x: usize| px.iter().any(|r| r[x] != 0);
                assert!(w > 0 && h > 0 && col(0) && col(w - 1), "glyph {i}: a blank column");
                assert!(px[0].iter().any(|&p| p != 0) && px[h - 1].iter().any(|&p| p != 0), "glyph {i}: a blank row");
            }
        }
    }
}
