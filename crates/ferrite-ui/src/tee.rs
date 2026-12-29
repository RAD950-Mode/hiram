//! The drawing sent to a viewer as commands (LINK-80.1; the RM-08's screen over Bluetooth): the primitives a region's
//! recording keeps ([`crate::canvas::Record`]: fills, texts, icons, regions) go into the screen mirror's stream as ops
//! of their own, and the PC draws them with this crate ([`View`]). A screen is about 1 KB this way, against the 10 to
//! 25 KB its pixels take (measured on nine of the RM-08's screens, Dec 24, 2026).
//!
//! The ops follow the pixel ones (`at32_usbd::screen`: `00`-`C2`), which still carry what is drawn pixel by pixel (an
//! SSTV picture). Numbers are little endian; places are i16, colours RGB565 before the theme:
//!
//! | Byte | Op |
//! | --- | --- |
//! | `C3` ver(u8) w h look | the head: [`VERSION`], the screen's size and [`LOOK`]; before the first command after a SYNC |
//! | `C4` x y w h c | fill; with [`PLAIN`] in w never as an outline (DISP-18) |
//! | `C5` / `C6` x y w h r c | rounded fill / rounded frame |
//! | `C7` x baseline y0 y1 fg bg font(u8) n(u8) text | text, of which the rows y0..y1 |
//! | `C8` x y m1(u8) c1 m2(u8) c2 bg | icon masks ([`MASKS`]; `FF` none) |
//! | `C9` x y w h bg | a region: filled, and all to its end cut to it |
//! | `CA` | the end of a region |
//! | `CB` x y c bg 128 bytes | an APRS symbol's 16 x 16 icon, 4-bit grey |
//! | `CC` x y r c | circle |
//! | `CD` y0 y1 | only the rows y0..y1 from here |
//! | `CE` theme(u8) hue(u8) | the theme from here |
//! | `E0`-`FF` | a fill near the last one: only what changed, by the byte's bits: 1 its step in x from the last fill's x (i8), 2 y, 4 w, 8 h (u8 each), 16 the colour. A graph's bars take 2 to 4 bytes |
//! | `CF` x y w h | a region drawn over what is there: as `C9` without the fill |
//!
//! A SYNC ends every region and gives all rows back.
//!
//! The two ends may be different releases. The head says what the radio draws with, and a viewer that draws anything
//! else reads no commands ([`View::unfit`]): it asks for the pixels (`SUBSCRIBE`'s flag `PIXELS`), right on every
//! release, only slower. So a wrong picture is never shown for a right one. What to raise when:
//! - an op added or changed: [`VERSION`];
//! - a font, an icon, the theme or how a shape is drawn: [`LOOK`] (the test `the_look_is_pinned` says when);
//! - [`FONTS`] and [`MASKS`] only grow at the end: a number is never given to another font.

use crate::assets::*;
use crate::canvas::Record;
use crate::font4::{Font4, Mask4};

/// The first command's byte: a recording's op, added to it.
pub const BASE: u8 = 0xC4;
const HEAD: u8 = 0xC3;
/// The ops' version.
pub const VERSION: u8 = 1;
/// What the same ops look like: a hash of a picture with every font's every character, the icons, the shapes and the
/// themes in it (`the_look_is_pinned`).
pub const LOOK: u16 = 0xF486;
const BAND: u8 = BASE + 5;
const END: u8 = BASE + 6;
#[cfg(feature = "std")]
const ICON: u8 = BASE + 7;
const CLIP: u8 = 0xCD;
const THEME: u8 = 0xCE;
const OVER: u8 = 0xCF;
const NEAR: u8 = 0xE0;
/// In a fill's width: thin fills joined, each too thin for the night theme's outline: nor is the joined one.
const PLAIN: u16 = 0x4000;
/// The longest op kept: an icon (139), a text of 100 bytes (a line is at most 53 characters).
const MAX: usize = 144;

/// The RT-950 Pro's small fonts: not in the RM-08's image, which draws none of them (naming one here links it).
const SMALL: bool = cfg!(not(target_os = "none")) || !crate::fonts::LARGE;
const fn small(f: &'static Font4) -> Option<&'static Font4> {
    if SMALL {
        Some(f)
    } else {
        None
    }
}

/// The fonts in a stream, by number, the same on every radio.
pub static FONTS: [Option<&Font4>; 16] = [
    Some(&UI_16),
    Some(&UI_16B),
    Some(&UI_18B),
    Some(&UI_20B),
    Some(&crate::fonts::ICON_LABEL),
    Some(&DIG_17),
    Some(&DIG_26),
    Some(&DIG_28),
    Some(&DIG_46),
    Some(&DIG_58),
    Some(&NAME_22),
    Some(&NAME_26),
    Some(&WORD_40),
    small(&UI_12),
    small(&UI_14),
    small(&UI_15B),
];
pub static MASKS: [&Mask4; 3] = [&ICON_LOCK, &ICON_GPS, &ICON_BT];

/// The radio's end: one op at a time put together here, then into the ring whole.
pub struct Tee {
    buf: [u8; MAX],
    n: usize,
    over: bool,
    /// Drawing under a command already sent (its own fills, a region's bands): nothing more goes for it.
    mute: bool,
    /// The rows wanted, and as the viewer has them (None: say them).
    rows: (i32, i32),
    clip: Option<(i32, i32)>,
    theme: Option<(u8, u8)>,
    /// The open regions, the innermost in bit 0: whether each one's start went.
    open: u32,
    last: Near,
    /// Fills not sent yet (x, y, w, h, colour), none over the other: the ones beside each join it. Two, for a graph
    /// whose columns are a bar and the background above it. No width: none.
    held: [[u16; 5]; 2],
}

/// The last fill, both ends the same: x, y, w, h, colour, and its step in x.
#[derive(Clone, Copy, Default)]
struct Near {
    v: [u16; 5],
    step: i8,
}

impl Default for Tee {
    fn default() -> Self {
        Self::new()
    }
}

impl Tee {
    pub const fn new() -> Self {
        Tee { buf: [0; MAX], n: 0, over: false, mute: false, rows: (0, i16::MAX as i32), clip: None, theme: None, open: 0, last: Near { v: [0; 5], step: 0 }, held: [[0; 5]; 2] }
    }

    /// The stream started over (a SYNC went): the viewer has no region, no rows and no theme.
    pub fn synced(&mut self) {
        (self.clip, self.theme, self.open, self.last, self.held) = (None, None, 0, Near { v: [0; 5], step: 0 }, [[0; 5]; 2]);
    }

    /// The rows the viewer gets from here (`y0 <= y < y1`).
    pub fn rows(&mut self, y0: i32, y1: i32) {
        self.rows = (y0, y1.min(i16::MAX as i32));
    }

    pub fn mute(&mut self, on: bool) {
        self.mute = on;
    }

    pub fn muted(&self) -> bool {
        self.mute
    }

    /// The waiting op isn't sent.
    pub fn fail(&mut self) {
        self.over = true;
    }

    fn i(&self, at: usize) -> i32 {
        i16::from_le_bytes([self.buf[at], self.buf[at + 1]]) as i32
    }

    /// The held fills go to `out`: their rows.
    #[inline(never)]
    fn release(&mut self, out: &mut dyn FnMut(&[u8]) -> bool) -> Option<(i32, i32)> {
        let mut rows = None;
        for v in core::mem::take(&mut self.held) {
            if v[2] != 0 {
                let mut f = v;
                if v[2] > 2 && v[3] > 2 && crate::theme::outlined(v[4]) {
                    f[2] |= PLAIN;
                }
                self.fill(f, out);
                rows = join(rows, Some((v[1] as i32, v[1] as i32 + v[3] as i32)));
            }
        }
        rows
    }

    /// `f` joins a held fill beside it, or takes a free place; false when neither, or when it's over a held one.
    fn hold(&mut self, f: [u16; 5]) -> bool {
        let over = |h: &[u16; 5]| f[0] < h[0] + h[2] && h[0] < f[0] + f[2] && f[1] < h[1] + h[3] && h[1] < f[1] + f[3];
        if self.held.iter().any(over) {
            return false;
        }
        if let Some(h) = self.held.iter_mut().find(|h| h[2] != 0 && h[0] + h[2] == f[0] && h[1] == f[1] && h[3..] == f[3..]) {
            h[2] += f[2];
            return true;
        }
        let free = self.held.iter_mut().find(|h| h[2] == 0);
        free.map(|h| *h = f).is_some()
    }

    /// Everything waiting goes ([`Tee::flush`], and the fill held for the ones beside it).
    pub fn finish(&mut self, out: &mut dyn FnMut(&[u8]) -> bool) -> Option<(i32, i32)> {
        let a = self.flush(out);
        join(a, self.release(out))
    }

    /// The waiting op goes to `out`, if it touches the rows wanted. Its rows (`y0 <= y < y1`; a text's or an icon's a
    /// little more), when one was there.
    pub fn flush(&mut self, out: &mut dyn FnMut(&[u8]) -> bool) -> Option<(i32, i32)> {
        let n = core::mem::take(&mut self.n);
        if n == 0 || core::mem::take(&mut self.over) {
            return None;
        }
        let op = self.buf[0];
        if op == END {
            let rows = self.release(out);
            if self.open & 1 != 0 {
                out(&[END]);
            }
            self.open >>= 1;
            return rows;
        }
        let y = self.i(3);
        let (y0, y1) = match op - BASE {
            0..=2 | 5 | 11 => (y, y + self.i(7)),
            3 => (y - 64, y + 20),
            8 => (y - self.i(5), y + self.i(5) + 1),
            _ => (y, y + 16),
        };
        let mut held = None;
        // nothing to draw (a graph's column with no bar): not sent, and the held fills stay held
        let empty = op == BASE && (self.i(5) <= 0 || self.i(7) <= 0);
        let mut go = !empty && y1 > self.rows.0 && y0 < self.rows.1;
        if go {
            let theme = (crate::theme::get(), crate::theme::color());
            let v: [i32; 5] = core::array::from_fn(|k| self.i(1 + 2 * k));
            if op != BASE || self.theme != Some(theme) || self.clip != Some(self.rows) {
                held = self.release(out);
            } else if let Some(f) = self.fill_cut(v) {
                // a graph's bars: cut to the rows, those of one height and colour are one fill
                if !self.hold(f) {
                    held = self.release(out);
                    self.hold(f);
                }
                return join(held, Some((y0, y1)));
            } else {
                held = self.release(out);
            }
            if self.theme.is_none() {
                let ([a, b], [c, d], [e, f]) = ((crate::panel::W as u16).to_le_bytes(), (crate::panel::H as u16).to_le_bytes(), LOOK.to_le_bytes());
                go = out(&[HEAD, VERSION, a, b, c, d, e, f]);
            }
            if go && self.theme != Some(theme) {
                go = out(&[THEME, theme.0, theme.1]);
                self.theme = Some(theme);
            }
            if go && self.clip != Some(self.rows) {
                let ([a, b], [c, d]) = ((self.rows.0 as i16).to_le_bytes(), (self.rows.1 as i16).to_le_bytes());
                go = out(&[CLIP, a, b, c, d]);
                self.clip = Some(self.rows);
            }
            if go && op == BASE {
                go = self.fill(v.map(|a| a as u16), out);
            } else {
                go = go && out(&self.buf[..n]);
            }
        }
        if op == BAND || op == OVER {
            self.open = self.open << 1 | go as u32;
        }
        join(held, Some((y0, y1)))
    }

    /// A fill cut to the screen's top and left and the rows wanted; None for one the theme draws as an outline, or
    /// with nothing left.
    fn fill_cut(&self, [x, y, w, h, c]: [i32; 5]) -> Option<[u16; 5]> {
        let (a, b) = (y.max(self.rows.0).max(0), (y + h).min(self.rows.1));
        let x0 = x.max(0);
        ((w <= 2 || h <= 2 || !crate::theme::outlined(c as u16)) && a < b && x + w > x0).then(|| [x0 as u16, a as u16, (x + w - x0) as u16, (b - a) as u16, c as u16])
    }

    /// A fill, as what changed since the last one when that says it.
    fn fill(&mut self, v: [u16; 5], out: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        let dx = v[0].wrapping_sub(self.last.v[0]) as i16;
        let near = dx as i8 as i16 == dx && v[1..4].iter().all(|&a| a < 256);
        let was = core::mem::replace(&mut self.last, Near { v, step: if near { dx as i8 } else { 0 } });
        if !near {
            let mut o = [BASE; 11];
            for (o, v) in o[1..].as_chunks_mut::<2>().0.iter_mut().zip(v) {
                *o = v.to_le_bytes();
            }
            return out(&o);
        }
        let (mut o, mut n) = ([NEAR; 7], 1);
        for (k, b) in [dx as u8, v[1] as u8, v[2] as u8, v[3] as u8].into_iter().enumerate() {
            if if k == 0 { was.step != dx as i8 } else { was.v[k] != v[k] } {
                o[0] |= 1 << k;
                o[n] = b;
                n += 1;
            }
        }
        if was.v[4] != v[4] {
            o[0] |= 16;
            o[n..n + 2].copy_from_slice(&v[4].to_le_bytes());
            n += 2;
        }
        out(&o[..n])
    }

    /// The next op's bytes (the first [`Tee::flush`]ed before it).
    pub fn put(&mut self, b: &[u8]) {
        if self.n + b.len() > MAX {
            self.over = true;
            return;
        }
        self.buf[self.n..self.n + b.len()].copy_from_slice(b);
        self.n += b.len();
    }
}

fn join(a: Option<(i32, i32)>, b: Option<(i32, i32)>) -> Option<(i32, i32)> {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
        _ => a.or(b),
    }
}

/// A font's or a mask's number in the stream; 255 when it has none (nothing is drawn for it).
pub fn font_id(f: &Font4) -> u8 {
    FONTS.iter().position(|&x| x.is_some_and(|x| core::ptr::eq(x, f))).map_or(255, |i| i as u8)
}
pub fn mask_id(m: &Mask4) -> u8 {
    MASKS.iter().position(|&x| core::ptr::eq(x, m)).map_or(255, |i| i as u8)
}

/// A panel that takes a region's drawing as commands alone, no pixels: what is drawn under [`crate::panel::Panel::tee`].
/// `.1`: pixels came too (an SSTV picture): the region has to go as pixels.
pub(crate) struct Only<'a>(pub &'a mut dyn Record, pub bool);

impl crate::panel::Panel for Only<'_> {
    fn window(&mut self, _: i32, _: i32, _: i32, _: i32) {}
    fn push(&mut self, _: u16, _: u32) {
        self.1 = true;
    }
    fn push_buf(&mut self, _: &[u16]) {
        self.1 = true;
    }
    fn offscreen(&self) -> bool {
        true
    }
    fn rec(&mut self) -> Option<&mut dyn Record> {
        Some(self.0)
    }
}

#[cfg(feature = "std")]
pub use view::View;

#[cfg(feature = "std")]
mod view {
    use super::*;
    use crate::gfx::Gfx;
    use crate::panel::{Panel, H, W};
    use std::vec::Vec;

    const SYNC: [u8; 4] = [0xC2, b'S', b'Y', b'N'];

    /// The PC's end: the stream's bytes in, the picture out ([`View::px`], W x H).
    pub struct View {
        cut: Cut,
        cache: [u16; 64],
        last: u16,
        op: Vec<u8>,
        synced: bool,
        hunt: usize,
        /// The theme, and the regions open.
        theme: (u8, u8),
        near: Near,
        regions: Vec<(i32, i32, i32, i32)>,
        /// SYNCs seen.
        pub syncs: u32,
        /// The stream's head came and is ours: its commands can be drawn.
        fit: bool,
        unfit: bool,
    }

    /// The picture, drawn into inside a box.
    struct Cut {
        px: Vec<u16>,
        win: (i32, i32, i32, i32),
        at: (i32, i32),
        /// x0, y0, x1, y1 (exclusive).
        clip: (i32, i32, i32, i32),
        rows: (i32, i32),
        dirty: Option<(i32, i32, i32, i32)>,
    }

    impl Cut {
        /// Pixels sent as pixels: cut on the radio already.
        fn raw(&mut self, c: u16, n: u32) {
            let was = (self.clip, self.rows);
            (self.clip, self.rows) = (ALL, (0, H));
            self.push(c, n);
            (self.clip, self.rows) = was;
        }
    }

    impl Panel for Cut {
        fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
            (self.win, self.at) = ((x0, y0, x1, y1), (x0, y0));
        }
        fn push(&mut self, c: u16, n: u32) {
            let (cx0, cy0, cx1, cy1) = self.clip;
            for _ in 0..n {
                let (x, y) = self.at;
                if x >= cx0.max(0) && x < cx1.min(W) && y >= cy0.max(self.rows.0).max(0) && y < cy1.min(self.rows.1).min(H) {
                    self.px[(y * W + x) as usize] = c;
                    let d = self.dirty.unwrap_or((x, y, x, y));
                    self.dirty = Some((d.0.min(x), d.1.min(y), d.2.max(x), d.3.max(y)));
                }
                let (x0, y0, x1, y1) = self.win;
                self.at = if x >= x1 { (x0, if y >= y1 { y0 } else { y + 1 }) } else { (x + 1, y) };
            }
        }
        fn push_buf(&mut self, px: &[u16]) {
            px.iter().for_each(|&c| self.push(c, 1));
        }
    }

    const ALL: (i32, i32, i32, i32) = (0, 0, W, H);

    impl Default for View {
        fn default() -> Self {
            Self::new()
        }
    }

    impl View {
        pub fn new() -> Self {
            let cut = Cut { px: std::vec![0; (W * H) as usize], win: (0, 0, W - 1, H - 1), at: (0, 0), clip: ALL, rows: (0, H), dirty: None };
            View { cut, cache: [0; 64], last: 0, op: Vec::new(), synced: false, hunt: 0, theme: (0, 0), near: Near::default(), regions: Vec::new(), syncs: 0, fit: false, unfit: false }
        }

        pub fn px(&self) -> &[u16] {
            &self.cut.px
        }

        /// What changed since the last call: x0, y0, x1, y1, inclusive.
        pub fn take_dirty(&mut self) -> Option<(i32, i32, i32, i32)> {
            self.cut.dirty.take()
        }

        /// Bytes were lost: nothing more is read until the next SYNC.
        pub fn resync(&mut self) {
            (self.synced, self.hunt) = (false, 0);
            self.op.clear();
        }

        /// The radio's commands aren't this viewer's (another version, screen or look): nothing of them was drawn.
        /// Ask for the pixels.
        pub fn unfit(&self) -> bool {
            self.unfit
        }

        pub fn feed(&mut self, bytes: &[u8]) {
            let was = (crate::theme::get(), crate::theme::color());
            crate::theme::set(self.theme.0);
            crate::theme::set_color(self.theme.1);
            for &b in bytes {
                self.byte(b);
            }
            crate::theme::set(was.0);
            crate::theme::set_color(was.1);
        }

        /// Commands that can't be read.
        fn lost(&mut self) {
            self.unfit = true;
            self.resync();
        }

        fn sync(&mut self) {
            (self.cache, self.last) = ([0; 64], 0);
            (self.cut.clip, self.cut.rows) = (ALL, (0, H));
            self.near = Near::default();
            self.regions.clear();
            self.syncs += 1;
            self.fit = false;
        }

        fn byte(&mut self, b: u8) {
            if !self.synced {
                self.hunt = if b == SYNC[self.hunt] { self.hunt + 1 } else { (b == SYNC[0]) as usize };
                if self.hunt == SYNC.len() {
                    (self.synced, self.hunt) = (true, 0);
                    self.sync();
                }
                return;
            }
            self.op.push(b);
            let need = match self.op[0] {
                0x00..=0x7F | END => 1,
                0x80..=0xBF => 2,
                0xC0 | THEME => 3,
                0xC1 | OVER | 0xCC => 9,
                0xC2 => 4,
                HEAD => 8,
                0xC4 | BAND => 11,
                0xC5 | 0xC6 => 13,
                0xC7 => 15 + self.op.get(14).map_or(0, |&n| n as usize),
                0xC8 => 13,
                ICON => 9 + crate::aprs_sym::ICON,
                CLIP => 5,
                b @ NEAR..=0xFF => 1 + (b & 15).count_ones() as usize + (b >> 4 & 1) as usize * 2,
                _ => 1,
            };
            if self.op.len() < need {
                return;
            }
            let o = core::mem::take(&mut self.op);
            self.run(&o);
        }

        fn run(&mut self, o: &[u8]) {
            let u = |at: usize| u16::from_le_bytes([o[at], o[at + 1]]);
            let i = |at: usize| u(at) as i16 as i32;
            if o[0] == HEAD {
                self.fit = o[1] == VERSION && (i(2), i(4)) == (W, H) && u(6) == LOOK;
            }
            if o[0] >= HEAD && !self.fit {
                // not ours, or no head came: to the next SYNC, since the ops' lengths may differ too
                return self.lost();
            }
            let p = &mut self.cut;
            match o[0] {
                HEAD => {}
                b @ 0..=0x3F => {
                    self.last = self.cache[b as usize];
                    p.raw(self.last, 1);
                }
                b @ 0x40..=0x7F => p.raw(self.last, (b & 0x3F) as u32 + 1),
                b @ 0x80..=0xBF => p.raw(self.last, ((b as u32 & 0x3F) << 8 | o[1] as u32) + 1),
                0xC0 => {
                    let c = u(1);
                    let (r, g, b) = ((c >> 11) as usize, (c >> 5 & 63) as usize, (c & 31) as usize);
                    self.cache[(r * 3 + g * 5 + b * 7) & 63] = c;
                    self.last = c;
                    p.raw(c, 1);
                }
                0xC1 => p.window(i(1), i(3), i(5), i(7)),
                0xC2 if o == SYNC => self.sync(),
                0xC4 => {
                    self.near = Near { v: core::array::from_fn(|k| u(1 + 2 * k)), step: 0 };
                    let (x, w) = (i(1), (u(5) & !PLAIN) as i16 as i32);
                    if u(5) & 0xC000 == PLAIN {
                        (0..w).for_each(|k| p.fill(x + k, i(3), 1, i(7), u(9)));
                    } else {
                        p.fill(x, i(3), i(5), i(7), u(9));
                    }
                }
                b @ NEAR..=0xFF => {
                    let mut at = 1;
                    let l = &mut self.near;
                    for k in 0..4 {
                        if b >> k & 1 != 0 {
                            if k == 0 {
                                l.step = o[at] as i8;
                            } else {
                                l.v[k] = o[at] as u16;
                            }
                            at += 1;
                        }
                    }
                    if b & 16 != 0 {
                        l.v[4] = u(at);
                    }
                    l.v[0] = l.v[0].wrapping_add(l.step as u16);
                    let v = l.v.map(|a| a as i16 as i32);
                    p.fill(v[0], v[1], v[2], v[3], l.v[4]);
                }
                0xC5 => p.fill_r(i(1), i(3), i(5), i(7), i(9), u(11)),
                0xC6 => p.frame_r(i(1), i(3), i(5), i(7), i(9), u(11)),
                0xC7 => {
                    if let Some(&Some(f)) = FONTS.get(o[13] as usize) {
                        p.text4_rows(i(1), i(3), &o[15..], f, u(9), u(11), i(5), i(7));
                    }
                }
                0xC8 => {
                    if let Some(m) = MASKS.get(o[5] as usize) {
                        p.mask4(i(1), i(3), m, u(6), MASKS.get(o[8] as usize).map(|&m| (m, u(9))), u(11));
                    }
                }
                BAND | OVER => {
                    let (x, y, w, h) = (i(1), i(3), i(5), i(7));
                    if self.regions.len() == 32 {
                        return self.lost(); // the radio counts 32 deep at most: garbage
                    }
                    self.regions.push(p.clip);
                    let c = p.clip;
                    p.clip = (c.0.max(x), c.1.max(y), c.2.min(x + w), c.3.min(y + h));
                    if o[0] == BAND {
                        p.fill(x, y, w, h, u(9));
                    }
                }
                END => {
                    if let Some(c) = self.regions.pop() {
                        p.clip = c;
                    }
                }
                ICON => crate::gfx::sym_icon_px(p, i(1), i(3), o[9..].try_into().unwrap(), u(5), u(7)),
                0xCC => p.circle(i(1), i(3), i(5), u(7)),
                CLIP => p.rows = (i(1), i(3)),
                THEME => {
                    self.theme = (o[1], o[2]);
                    crate::theme::set(o[1]);
                    crate::theme::set_color(o[2]);
                }
                _ => self.lost(), // not an op
            }
        }
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use crate::panel::{H, W};
    use std::vec::Vec;

    fn head(ver: u8, w: i32, look: u16) -> Vec<u8> {
        let mut v = std::vec![0xC2, b'S', b'Y', b'N', HEAD, ver];
        [w as u16, H as u16, look].iter().for_each(|a| v.extend(a.to_le_bytes()));
        v
    }

    fn op(v: &mut Vec<u8>, op: u8, a: &[i32]) {
        v.push(op);
        a.iter().for_each(|&a| v.extend((a as i16).to_le_bytes()));
    }

    /// The guide's example (SCREEN-STREAM.md) is a stream this viewer takes, and draws what the guide says: after a
    /// change to [`VERSION`] or [`LOOK`], its bytes need the new one too.
    #[test]
    fn the_guides_example() {
        if (W, H) != (320, 240) {
            return; // the guide's stream is a 320 x 240 screen's
        }
        let g = include_str!("../SCREEN-STREAM.md");
        let hex = g.split("```hex").nth(1).unwrap().split("```").next().unwrap();
        let s: Vec<u8> = hex.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        let mut v = View::new();
        v.feed(&s);
        assert!(!v.unfit(), "the head in the guide isn't this release's");
        let (red, c) = (v.px()[(20 * W + 10) as usize], |x: i32, y: i32| v.px()[(y * W + x) as usize]);
        assert_ne!(red, 0);
        for (x, y, on) in [(9, 20, false), (109, 69, true), (110, 20, false), (109, 70, false), (115, 20, true), (214, 44, true), (215, 44, false), (115, 45, false)] {
            assert_eq!(c(x, y), if on { red } else { 0 }, "{x},{y}");
        }
    }

    /// LINK-80.2: [`LOOK`] is what this code draws: every font's every character, the icons, the shapes, in every theme.
    /// It fails after a change to any of them: put the number it says in [`LOOK`], so an older viewer asks for pixels
    /// and draws no wrong picture. (All inside 240 x 240: the same on every radio's screen.)
    #[test]
    fn the_look_is_pinned() {
        let mut hash = 0x811C_9DC5u32;
        for theme in [(0u8, 0u8), (1, 0), (2, 0), (2, 1)] {
            for page in 0..=FONTS.len() as u8 {
                let mut s = head(VERSION, W, LOOK);
                s.extend([THEME, theme.0, theme.1]);
                op(&mut s, BASE, &[0, 0, 240, 240, 0x18E3]);
                if let Some(Some(f)) = FONTS.get(page as usize) {
                    let all: Vec<char> = f.codes.chunks(2).flat_map(|c| (c[0]..=c[0] + c[1]).filter_map(|c| char::from_u32(c as u32))).collect();
                    let mut pictures = |s: &[u8]| add(&mut hash, s);
                    for (i, c) in all.chunks(3).enumerate() {
                        let t: std::string::String = c.iter().collect();
                        op(&mut s, 0xC7, &[(i % 2) as i32 * 120, 80, 0, 240, 0xFFFF, 0x18E3]);
                        s.extend([page, t.len() as u8]);
                        s.extend(t.bytes());
                        pictures(&s);
                    }
                } else {
                    for (k, r) in [0, 3, 8, 40].into_iter().enumerate() {
                        op(&mut s, 0xC5, &[4, 4 + 30 * k as i32, 90, 26, r, 0x07E0]);
                        op(&mut s, 0xC6, &[100, 4 + 30 * k as i32, 90, 26, r, 0xFD20]);
                        op(&mut s, 0xCC, &[60 + 40 * k as i32, 170, 4 + 6 * k as i32, 0xF800]);
                    }
                    for m in 0..MASKS.len() as u8 {
                        op(&mut s, 0xC8, &[200, 4 + 20 * m as i32]);
                        s.extend([m, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]);
                    }
                    op(&mut s, 0xCB, &[200, 100, 0xFFFFu16 as i16 as i32, 0]);
                    s.extend((0..128u32).map(|i| (i * 37) as u8));
                    add(&mut hash, &s);
                }
            }
        }
        let look = (hash ^ hash >> 16) as u16;
        assert!(look == LOOK, "the picture changed: LOOK is now {look:#06X}");
    }

    fn add(hash: &mut u32, s: &[u8]) {
        let mut v = View::new();
        v.feed(s);
        assert!(!v.unfit());
        for y in 0..240 {
            for x in 0..240 {
                for b in v.px()[(y * W + x) as usize].to_le_bytes() {
                    *hash = (*hash ^ b as u32).wrapping_mul(0x0100_0193);
                }
            }
        }
    }

    /// LINK-80.2: commands from a radio that draws otherwise aren't drawn at all, and the viewer says so; pixels,
    /// which it then asks for, always are.
    #[test]
    fn another_releases_commands_are_not_drawn() {
        let mut fill = Vec::new();
        op(&mut fill, BASE, &[0, 0, 9, 9, 0x1234]);
        let bare = head(VERSION, W, LOOK)[..4].to_vec();
        for (h, ok) in [(head(VERSION, W, LOOK), true), (head(VERSION + 1, W, LOOK), false), (head(VERSION, W + 1, LOOK), false), (head(VERSION, W, LOOK ^ 1), false), (bare.clone(), false)] {
            let mut v = View::new();
            v.feed(&[&h[..], &fill].concat());
            assert_eq!((v.unfit(), v.px()[0]), (!ok, if ok { 0x1234 } else { 0 }), "{h:02X?}");
            let mut px = bare.clone();
            op(&mut px, 0xC1, &[0, 0, 1, 1]);
            px.extend([0xC0, 0x78, 0x56]);
            v.feed(&px);
            assert_eq!(v.px()[0], 0x5678);
        }
    }

    /// The numbers never move: an older viewer's font 7 is this one's.
    #[test]
    fn the_fonts_keep_their_numbers() {
        let line: Vec<u8> = FONTS.iter().map(|f| f.unwrap().line_h).collect();
        assert_eq!(line, [22, 22, 25, 27, 17, 24, 35, 38, 61, 78, 30, 35, 48, 17, 20, 21]);
    }
}
