//! The screen mirror's stream (LINK-80): what the drawing code sends the panel (a window, then pixels row by row),
//! coded small and sent to a PC in [`crate::frame::SCREEN`] reports, where a viewer keeps the picture
//! (`tools/rm08_screen.py`). The firmware draws as it always does; the panel's three calls are also given to an
//! [`Enc`], so the radio holds no frame buffer and no description of what it drew: the PC does all the rendering.
//!
//! The ops, one byte each first (`last` is the colour of the last pixel, `cache` 64 recent colours by [`hash`]):
//!
//! | Byte | Op |
//! | --- | --- |
//! | `00`-`3F` | INDEX: one pixel of `cache[b]` |
//! | `40`-`7F` | RUN: `(b & 0x3F) + 1` pixels of `last` |
//! | `80`-`BF` n | LONG RUN: `((b & 0x3F) << 8 \| n) + 1` pixels of `last` (to 16384) |
//! | `C0` lo hi | COLOR: one pixel of RGB565 `hi:lo`, put in the cache |
//! | `C1` x0 y0 x1 y1 | WINDOW, each u16 LE, inclusive: the next pixels fill it row by row from (x0, y0), wrapping to its top after its last row, as the panel does |
//! | `C2` `S` `Y` `N` | SYNC: the cache all 0, `last` 0; a whole screen follows (the firmware redraws everything) |
//!
//! Pixels outside a window never come. A viewer that starts (or restarts) reads past everything up to the first
//! SYNC: a stream joined part way through an op can't be read, and the four bytes are not found inside one. The
//! panel's own operations are already runs (`push(colour, count)`), the antialiased text's few shades fall in the
//! cache, so a screen is far fewer bytes than its pixels.

/// The ops' first bytes.
pub const OP_COLOR: u8 = 0xC0;
pub const OP_WINDOW: u8 = 0xC1;
pub const SYNC: [u8; 4] = [0xC2, b'S', b'Y', b'N'];
/// The longest op (a WINDOW).
pub const MAX_OP: usize = 9;
/// The longest run one op says.
const LONG: u32 = 1 << 14;

/// The cache slot of an RGB565 colour (QOI's weights).
#[inline(always)]
pub fn hash(c: u16) -> usize {
    let (r, g, b) = ((c >> 11) as usize, (c >> 5 & 63) as usize, (c & 31) as usize);
    (r * 3 + g * 5 + b * 7) & 63
}

/// The coder: the colours the viewer has, so a pixel is one byte where it can be. Each call hands whole ops to
/// `out`, which returns false when it dropped one (the stream is then broken until the next [`Enc::sync`]).
pub struct Enc {
    cache: [u16; 64],
    last: u16,
}

impl Default for Enc {
    fn default() -> Self {
        Self::new()
    }
}

impl Enc {
    pub const fn new() -> Self {
        Self { cache: [0; 64], last: 0 }
    }

    /// Starts the stream over (the viewer's cache emptied too).
    pub fn sync(&mut self, out: &mut impl FnMut(&[u8]) -> bool) -> bool {
        *self = Self::new();
        out(&SYNC)
    }

    pub fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, out: &mut impl FnMut(&[u8]) -> bool) -> bool {
        let w = |v: i32| (v.clamp(0, 0xFFFF) as u16).to_le_bytes();
        let ([a, b], [c, d], [e, f], [g, h]) = (w(x0), w(y0), w(x1), w(y1));
        out(&[OP_WINDOW, a, b, c, d, e, f, g, h])
    }

    /// `count` pixels of `c`.
    pub fn push(&mut self, c: u16, mut count: u32, out: &mut impl FnMut(&[u8]) -> bool) -> bool {
        if count == 0 {
            return true;
        }
        if c != self.last {
            let i = hash(c);
            let ok = if self.cache[i] == c {
                out(&[i as u8])
            } else {
                self.cache[i] = c;
                out(&[OP_COLOR, c as u8, (c >> 8) as u8])
            };
            self.last = c;
            count -= 1;
            if !ok {
                return false;
            }
        }
        while count > 0 {
            let n = count.min(LONG);
            let ok = if n <= 64 { out(&[0x40 | (n - 1) as u8]) } else { out(&[0x80 | ((n - 1) >> 8) as u8, (n - 1) as u8]) };
            if !ok {
                return false;
            }
            count -= n;
        }
        true
    }

    /// Pixels one by one (an icon, a band of a canvas): equal neighbours as runs.
    pub fn pixels(&mut self, px: &[u16], out: &mut impl FnMut(&[u8]) -> bool) -> bool {
        let mut i = 0;
        while i < px.len() {
            let c = px[i];
            let mut n = 1;
            while i + n < px.len() && px[i + n] == c {
                n += 1;
            }
            if !self.push(c, n as u32, out) {
                return false;
            }
            i += n;
        }
        true
    }
}

/// The panel's side of the stream with a strip cut out of it (LINK-80): the panel's calls coded as [`Enc`] codes them,
/// but only the pixels in rows `y0..y1` ([`Coder::rows`]) reach the viewer, each window cut to those rows. So a whole
/// screen can go to the viewer a strip at a time ([`Strips`]), each strip small enough for the radio's ring, while
/// nothing ever waits inside a draw for the link (the bench's reset of Dec 9, 2026: the UI task parked deep in a draw,
/// waiting for room, with the interrupt tasks on top of it on the one stack).
///
/// `out` hands an op to the ring and returns false when it didn't fit: the op is dropped and the coder is lost
/// ([`Coder::lost`]): nothing more goes until [`Coder::sync`], since the viewer's picture (and possibly its colour
/// cache) is now short of what was dropped.
pub struct Coder {
    enc: Enc,
    /// The window as the panel has it (inclusive), and the next pixel's index in it, row by row.
    win: (i32, i32, i32, i32),
    at: u32,
    /// The pixel indices of the window inside the rows wanted (`cut.0 <= i < cut.1`; row-aligned), and whether that
    /// part's WINDOW op has gone.
    cut: (u32, u32),
    sent: bool,
    rows: (i32, i32),
    lost: bool,
    /// Bytes coded since [`Coder::count`] was last read.
    bytes: u32,
}

impl Default for Coder {
    fn default() -> Self {
        Self::new()
    }
}

impl Coder {
    /// Lost until the first [`Coder::sync`]; every row wanted.
    pub const fn new() -> Self {
        Self { enc: Enc::new(), win: (0, 0, -1, -1), at: 0, cut: (0, 0), sent: false, rows: (0, i32::MAX), lost: true, bytes: 0 }
    }

    /// An op didn't fit since the last [`Coder::sync`].
    pub fn lost(&self) -> bool {
        self.lost
    }

    /// Bytes coded since the last call.
    pub fn count(&mut self) -> u32 {
        core::mem::take(&mut self.bytes)
    }

    /// The stream starts over here: SYNC (the colour cache emptied both sides; the viewer keeps its picture), the
    /// coder found again if it fits. Between draws only: the next pixels come after a window call.
    pub fn sync(&mut self, out: &mut impl FnMut(&[u8]) -> bool) -> bool {
        self.lost = !self.enc.sync(out);
        self.sent = false;
        if !self.lost {
            self.bytes += SYNC.len() as u32;
        }
        !self.lost
    }

    /// Another op of the stream, whole (LINK-80.1: a drawing command): false when it didn't go (lost then).
    pub fn raw(&mut self, op: &[u8], out: &mut impl FnMut(&[u8]) -> bool) -> bool {
        !self.lost && self.send(op, out)
    }

    /// Lost now (the ring was emptied under it: a viewer's start): nothing goes until the next [`Coder::sync`].
    pub fn drop_all(&mut self) {
        self.lost = true;
    }

    /// The panel's window's rows, `y0 <= y < y1`: those missed when an op of it is lost.
    pub fn window_rows(&self) -> (i32, i32) {
        (self.win.1, self.win.3 + 1)
    }

    /// The rows the viewer gets from here: `y0 <= y < y1` (empty when `y1 <= y0`). Between draws.
    pub fn rows(&mut self, y0: i32, y1: i32) {
        self.rows = (y0, y1);
        self.cut_window();
    }

    fn cut_window(&mut self) {
        let (x0, y0, x1, y1) = self.win;
        let (a, b) = (y0.max(self.rows.0), y1.min(self.rows.1 - 1));
        let w = (x1 - x0 + 1).max(0) as u32;
        self.cut = if a <= b && w > 0 { ((a - y0) as u32 * w, (b - y0 + 1) as u32 * w) } else { (0, 0) };
        self.sent = false;
    }

    fn send(&mut self, op: &[u8], out: &mut impl FnMut(&[u8]) -> bool) -> bool {
        if !out(op) {
            self.lost = true;
            return false;
        }
        self.bytes += op.len() as u32;
        true
    }

    pub fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.win = (x0, y0, x1, y1);
        self.at = 0;
        self.cut_window();
    }

    /// The part `s..e` of the window's pixels (indices) is the viewer's: its WINDOW op first, once.
    fn open(&mut self, s: u32, out: &mut impl FnMut(&[u8]) -> bool) -> bool {
        if self.sent {
            return true;
        }
        if s != self.cut.0 {
            // part way into the strip with no window sent (a sync in the middle of a window): the viewer can't
            // place these, so the stream is lost until the next sync
            self.lost = true;
            return false;
        }
        let (x0, y0, x1, _) = self.win;
        let w = (x1 - x0 + 1) as u32;
        let (ya, yb) = (y0 + (self.cut.0 / w) as i32, y0 + (self.cut.1 / w) as i32 - 1);
        let mut buf = [0u8; MAX_OP];
        let mut n = 0;
        self.enc.window(x0, ya, x1, yb, &mut |o: &[u8]| {
            buf[..o.len()].copy_from_slice(o);
            n = o.len();
            true
        });
        self.sent = self.send(&buf[..n], out);
        self.sent
    }

    /// The pixels `i..i + n` of the window, of which the viewer gets those in the cut: `f(s, e)` codes `s..e`.
    fn span(&mut self, n: u32, out: &mut impl FnMut(&[u8]) -> bool, mut f: impl FnMut(&mut Enc, u32, u32, &mut dyn FnMut(&[u8]) -> bool) -> bool) {
        let (x0, y0, x1, y1) = self.win;
        let size = ((x1 - x0 + 1).max(0) as u32).saturating_mul((y1 - y0 + 1).max(0) as u32);
        if size == 0 {
            return;
        }
        let mut done = 0;
        while done < n && !self.lost {
            let i = self.at % size;
            let k = (n - done).min(size - i);
            let (s, e) = (i.max(self.cut.0), (i + k).min(self.cut.1));
            if s < e && self.open(s, out) {
                let mut sent = 0u32;
                let mut ok = true;
                let mut sink = |o: &[u8]| {
                    ok = out(o);
                    if ok {
                        sent += o.len() as u32;
                    }
                    ok
                };
                if !f(&mut self.enc, done + s - i, done + e - i, &mut sink) || !ok {
                    self.lost = true;
                }
                self.bytes += sent;
            }
            // past the window's end the panel wraps to its top, and the viewer, having had the whole cut, to the
            // cut's top: the next pixel in the cut is where both expect it
            self.at = (i + k) % size;
            done += k;
        }
    }

    /// `count` pixels of `c`.
    pub fn push(&mut self, c: u16, count: u32, out: &mut impl FnMut(&[u8]) -> bool) {
        if self.lost {
            return;
        }
        self.span(count, out, |enc, s, e, o| enc.push(c, e - s, &mut |b: &[u8]| o(b)));
    }

    /// Pixels one by one.
    pub fn pixels(&mut self, px: &[u16], out: &mut impl FnMut(&[u8]) -> bool) {
        if self.lost {
            return;
        }
        self.span(px.len() as u32, out, |enc, s, e, o| enc.pixels(&px[s as usize..e as usize], &mut |b: &[u8]| o(b)));
    }
}

/// Rows sent again a strip at a time (LINK-80): the whole screen after a viewer's start, or the rows whose drawing
/// didn't fit the ring ([`Strips::missed`]). One strip a UI pass, drawn for the viewer alone and only once the ring
/// has emptied, so a strip fits in it; one that didn't is sent again from a SYNC, half as tall. Meanwhile the panel's
/// own drawing goes to the viewer only for the rows above the round's next one ([`Strips::sent_rows`]): the round's
/// others come with their strip, drawn as they are then, and what it drew elsewhere, or lost, is the next round's.
/// Only those rows, never the whole screen: over Bluetooth that takes seconds, in which a level meter alone lost
/// another op, and the rounds never ended (Dec 24, 2026).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strips {
    /// The next strip's first row (`None`: no round under way).
    next: Option<i32>,
    /// The round's rows: `from <= y < end`.
    from: i32,
    end: i32,
    /// The next strip's height.
    h: i32,
    /// The rows for another round after this one.
    again: Option<(i32, i32)>,
    /// The screen's height.
    rows: i32,
    /// A strip this tall overflowed in this round: none after it grows that tall again (it would only overflow again:
    /// on the bulk endpoint the height swung between too tall and half, a pass each; the remote head, Dec 10, 2026).
    cap: i32,
}

impl Strips {
    /// A first strip's height: a sixth of the screen.
    const FIRST: i32 = 6;

    pub const fn new(rows: i32) -> Self {
        Self { next: None, from: 0, end: rows, h: rows / Self::FIRST, again: None, rows, cap: i32::MAX }
    }

    /// A round of the whole screen now (a viewer's start).
    pub fn start(&mut self) {
        self.again = None;
        self.round(0, self.rows);
    }

    fn round(&mut self, from: i32, end: i32) {
        (self.next, self.from, self.end, self.cap) = (Some(from), from, end, i32::MAX);
    }

    /// No round: the viewer has the whole screen (as far as it was sent).
    pub fn idle(&self) -> bool {
        self.next.is_none()
    }

    /// The rows the panel's own drawing goes to the viewer for: all of them outside a round, those above the next
    /// strip in one.
    pub fn sent_rows(&self) -> (i32, i32) {
        (0, self.next.unwrap_or(self.rows))
    }

    /// The next strip's rows, if a round is under way.
    pub fn strip(&self) -> Option<(i32, i32)> {
        self.next.map(|y| (y, (y + self.h).min(self.end)))
    }

    /// The strip went to the ring whole (`ok`, `bytes` of it) or not: the next one, its height scaled so it would
    /// fill about three quarters of `room`, or the same one again half as tall. A round's end starts the next, if
    /// rows were missed meanwhile.
    pub fn done(&mut self, ok: bool, bytes: u32, room: u32) {
        let Some(y) = self.next else { return };
        if !ok {
            self.cap = self.cap.min(self.h);
            self.h = (self.h / 2).max(1);
            return;
        }
        let y = (y + self.h).min(self.end);
        let scaled = self.h as u32 * (room * 3 / 4) / bytes.max(1);
        self.h = (scaled.min(self.rows as u32) as i32).min(self.cap / 4 * 3).max(1);
        if y < self.end {
            self.next = Some(y);
        } else if let Some((a, b)) = self.again.take() {
            self.round(a, b);
        } else {
            self.next = None;
        }
    }

    /// The panel's drawing of the rows `y0 <= y < y1` didn't reach the viewer: they go again, in this round if it
    /// still comes to them, else in one after it.
    pub fn missed(&mut self, y0: i32, y1: i32) {
        let (y0, y1) = (y0.max(0), y1.min(self.rows));
        if y0 >= y1 {
            return;
        }
        match self.next {
            None => self.round(y0, y1),
            Some(n) if n == self.from => {
                // none of its strips has gone yet: it grows
                (self.from, self.end) = (self.from.min(y0), self.end.max(y1));
                self.next = Some(self.from);
            }
            Some(n) if n <= y0 && y1 <= self.end => {}
            Some(_) => {
                let (a, b) = self.again.unwrap_or((y0, y1));
                self.again = Some((a.min(y0), b.max(y1)));
            }
        }
    }

    /// The panel's drawing opened a window on the rows `y0 <= y < y1`: those below the round's rows aren't sent
    /// ([`Strips::sent_rows`]), so they are missed.
    pub fn drew(&mut self, y0: i32, y1: i32) {
        if self.next.is_some() && y1 > self.end {
            self.missed(y0.max(self.end), y1);
        }
    }

    /// The viewer went: no round.
    pub fn stop(&mut self) {
        (self.next, self.again) = (None, None);
    }
}

#[cfg(test)]
pub struct Dec {
    pub w: usize,
    pub h: usize,
    pub px: [u16; 320 * 320],
    cache: [u16; 64],
    last: u16,
    win: (usize, usize, usize, usize),
    at: (usize, usize),
    op: [u8; MAX_OP],
    n: usize,
    synced: bool,
    /// How far into [`SYNC`] the bytes before the first one have matched.
    hunt: usize,
}

#[cfg(test)]
impl Dec {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: [0; 320 * 320], cache: [0; 64], last: 0, win: (0, 0, w - 1, h - 1), at: (0, 0), op: [0; MAX_OP], n: 0, synced: false, hunt: 0 }
    }

    fn put(&mut self, c: u16, n: u32) {
        let (x0, y0, x1, y1) = self.win;
        for _ in 0..n {
            let (x, y) = self.at;
            if x < self.w && y < self.h {
                self.px[y * self.w + x] = c;
            }
            self.at = if x >= x1 { (x0, if y >= y1 { y0 } else { y + 1 }) } else { (x + 1, y) };
        }
        self.last = c;
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if !self.synced {
                self.hunt = if b == SYNC[self.hunt] { self.hunt + 1 } else { (b == SYNC[0]) as usize };
                if self.hunt == SYNC.len() {
                    (self.synced, self.cache, self.last, self.n) = (true, [0; 64], 0, 0);
                }
                continue;
            }
            self.op[self.n] = b;
            self.n += 1;
            let o = self.op;
            let need = match o[0] {
                0x80..=0xBF => 2,
                OP_COLOR => 3,
                OP_WINDOW => 9,
                0xC2 => 4,
                _ => 1,
            };
            if self.n < need {
                continue;
            }
            self.n = 0;
            let u = |i: usize| u16::from_le_bytes([o[i], o[i + 1]]) as usize;
            match o[0] {
                i @ 0x00..=0x3F => self.put(self.cache[i as usize], 1),
                r @ 0x40..=0x7F => self.put(self.last, (r & 0x3F) as u32 + 1),
                r @ 0x80..=0xBF => self.put(self.last, (((r & 0x3F) as u32) << 8 | o[1] as u32) + 1),
                OP_COLOR => {
                    let c = u16::from_le_bytes([o[1], o[2]]);
                    self.cache[hash(c)] = c;
                    self.put(c, 1);
                }
                OP_WINDOW => {
                    self.win = (u(1), u(3), u(5), u(7));
                    self.at = (u(1), u(3));
                }
                _ if o[..4] == SYNC => (self.cache, self.last) = ([0; 64], 0),
                _ => self.synced = false, // not an op: lost, hunt for the next SYNC
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A panel that draws into a frame buffer as the radio's does, and the same calls coded; the decoder's picture
    /// must be the panel's, pixel for pixel.
    struct Both {
        enc: Enc,
        wire: Vec<u8>,
        truth: Vec<u16>,
        win: (usize, usize, usize, usize),
        at: (usize, usize),
    }

    const W: usize = 320;
    const H: usize = 240;

    impl Both {
        fn new() -> Self {
            let mut b = Self { enc: Enc::new(), wire: Vec::new(), truth: vec![0; W * H], win: (0, 0, W - 1, H - 1), at: (0, 0) };
            let w = &mut b.wire;
            b.enc.sync(&mut |o| {
                w.extend_from_slice(o);
                true
            });
            b
        }
        fn window(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
            (self.win, self.at) = ((x0, y0, x1, y1), (x0, y0));
            let w = &mut self.wire;
            self.enc.window(x0 as i32, y0 as i32, x1 as i32, y1 as i32, &mut |o| {
                w.extend_from_slice(o);
                true
            });
        }
        fn put(&mut self, c: u16) {
            let (x, y) = self.at;
            self.truth[y * W + x] = c;
            let (x0, y0, x1, y1) = self.win;
            self.at = if x >= x1 { (x0, if y >= y1 { y0 } else { y + 1 }) } else { (x + 1, y) };
        }
        fn push(&mut self, c: u16, n: u32) {
            for _ in 0..n {
                self.put(c);
            }
            let w = &mut self.wire;
            self.enc.push(c, n, &mut |o| {
                w.extend_from_slice(o);
                true
            });
        }
        fn pixels(&mut self, px: &[u16]) {
            for &c in px {
                self.put(c);
            }
            let w = &mut self.wire;
            self.enc.pixels(px, &mut |o| {
                w.extend_from_slice(o);
                true
            });
        }
        fn check(&self, wire: &[u8]) {
            let mut d = Box::new(Dec::new(W, H));
            d.feed(wire);
            assert!(d.px[..W * H] == self.truth[..], "the viewer's picture differs");
        }
    }

    /// A pseudo-random sequence (no dependency): xorshift.
    fn rng(s: &mut u32) -> u32 {
        *s ^= *s << 13;
        *s ^= *s >> 17;
        *s ^= *s << 5;
        *s
    }

    #[test]
    fn a_screen_round_trips() {
        let mut b = Both::new();
        b.window(0, 0, W - 1, H - 1);
        b.push(0x0841, (W * H) as u32); // a whole-screen fill: one colour, three runs
        let fill = b.wire.len();
        assert!(fill <= 26, "{fill} bytes for a fill: sync, window, colour, five long runs");
        // text-like: a glyph box of antialiased shades between two colours
        let mut s = 0x1234_5678;
        for g in 0..200usize {
            let (x, y) = (g * 9 % 300, g * 13 % 220);
            b.window(x, y, x + 7, y + 11);
            let px: Vec<u16> = (0..96).map(|_| [0x0000, 0xFFFF, 0x7BEF, 0x39E7, 0xBDF7][(rng(&mut s) % 5) as usize]).collect();
            b.pixels(&px);
        }
        // icons with arbitrary colours, a window that wraps, odd runs
        for _ in 0..50 {
            let (x, y) = ((rng(&mut s) % 300) as usize, (rng(&mut s) % 220) as usize);
            b.window(x, y, x + 15, y + 15);
            for _ in 0..40 {
                b.push(rng(&mut s) as u16, rng(&mut s) % 300);
            }
        }
        b.window(0, 0, W - 1, H - 1);
        b.push(0xF800, 100_000); // longer than the window: wraps to its top
        b.check(&b.wire);
    }

    /// A viewer joining part way through an op reads nothing until the next SYNC, then the picture.
    #[test]
    fn joining_late_waits_for_a_sync() {
        let mut b = Both::new();
        b.window(10, 10, 20, 20);
        b.push(0x1234, 50);
        let mut wire = b.wire[SYNC.len() + 3..].to_vec(); // inside the WINDOW op
        // the restart: SYNC, then the whole screen again
        let mut e = Enc::new();
        let mut again = Vec::new();
        let mut o = |x: &[u8]| {
            again.extend_from_slice(x);
            true
        };
        e.sync(&mut o);
        e.window(0, 0, W as i32 - 1, H as i32 - 1, &mut o);
        e.push(0x0841, (W * H) as u32, &mut o);
        e.window(10, 10, 20, 20, &mut o);
        e.push(0x1234, 50, &mut o);
        wire.extend_from_slice(&again);
        let mut truth = Both::new();
        truth.window(0, 0, W - 1, H - 1);
        truth.push(0x0841, (W * H) as u32);
        truth.window(10, 10, 20, 20);
        truth.push(0x1234, 50);
        truth.check(&wire);
    }

    /// The coder stops at the op its sink refused (the firmware's ring full past its wait).
    #[test]
    fn a_refused_op_stops_the_call() {
        let mut e = Enc::new();
        let mut n = 0;
        assert!(!e.push(0x1234, 1000, &mut |_| {
            n += 1;
            n < 2
        }));
        assert_eq!(n, 2);
    }

    /// The vector `tools/tests/test_rm08_screen.py` decodes too: the same bytes on both sides.
    #[test]
    fn shared_vector() {
        let mut e = Enc::new();
        let mut w = Vec::new();
        let mut o = |x: &[u8]| {
            w.extend_from_slice(x);
            true
        };
        e.sync(&mut o);
        e.window(1, 2, 3, 3, &mut o);
        e.push(0xF800, 5, &mut o);
        e.push(0x07E0, 1, &mut o);
        e.push(0xF800, 1, &mut o);
        assert_eq!(
            w,
            [0xC2, b'S', b'Y', b'N', 0xC1, 1, 0, 2, 0, 3, 0, 3, 0, 0xC0, 0x00, 0xF8, 0x43, 0xC0, 0xE0, 0x07, 0x1D]
        );
    }

    #[test]
    fn one_byte_per_cached_pixel() {
        let mut e = Enc::new();
        let mut w = Vec::new();
        let mut o = |x: &[u8]| {
            w.extend_from_slice(x);
            true
        };
        e.pixels(&[0xAAAA, 0x5555, 0xAAAA, 0x5555, 0xAAAA], &mut o);
        assert_eq!(w.len(), 3 + 3 + 1 + 1 + 1);
    }

    /// What a panel is drawn with, for the strip tests: the truth (a frame buffer as the panel's) or a [`Coder`].
    trait Draw {
        fn window(&mut self, x0: usize, y0: usize, x1: usize, y1: usize);
        fn push(&mut self, c: u16, n: u32);
        fn pixels(&mut self, px: &[u16]);
    }

    impl Draw for Both {
        fn window(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
            Both::window(self, x0, y0, x1, y1)
        }
        fn push(&mut self, c: u16, n: u32) {
            Both::push(self, c, n)
        }
        fn pixels(&mut self, px: &[u16]) {
            Both::pixels(self, px)
        }
    }

    /// A coder into a ring of `room` bytes that nobody empties meanwhile (as a strip drawn into the emptied ring).
    struct Into<'a> {
        coder: &'a mut Coder,
        wire: &'a mut Vec<u8>,
        room: usize,
    }

    impl Draw for Into<'_> {
        fn window(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
            self.coder.window(x0 as i32, y0 as i32, x1 as i32, y1 as i32);
        }
        fn push(&mut self, c: u16, n: u32) {
            let (w, room) = (&mut *self.wire, &mut self.room);
            self.coder.push(c, n, &mut |o| put(w, room, o));
        }
        fn pixels(&mut self, px: &[u16]) {
            let (w, room) = (&mut *self.wire, &mut self.room);
            self.coder.pixels(px, &mut |o| put(w, room, o));
        }
    }

    fn put(w: &mut Vec<u8>, room: &mut usize, o: &[u8]) -> bool {
        if o.len() > *room {
            return false;
        }
        *room -= o.len();
        w.extend_from_slice(o);
        true
    }

    /// A screen as the UI draws one: a background, text-like glyph boxes, icons, a window that wraps; `seed` picks
    /// what is drawn (another seed: the screen changed).
    fn scene(d: &mut dyn Draw, seed: u32) {
        let mut s = seed | 1;
        d.window(0, 0, W - 1, H - 1);
        d.push(0x0841, (W * H) as u32);
        for g in 0..150usize {
            let (x, y) = (g * 9 % 300, g * 13 % 220);
            d.window(x, y, x + 7, y + 11);
            let px: Vec<u16> = (0..96).map(|_| [0x0000, 0xFFFF, 0x7BEF, 0x39E7, 0xBDF7][(rng(&mut s) % 5) as usize]).collect();
            d.pixels(&px);
        }
        for _ in 0..30 {
            let (x, y) = ((rng(&mut s) % 300) as usize, (rng(&mut s) % 220) as usize);
            d.window(x, y, x + 15, y + 15);
            for _ in 0..20 {
                d.push(rng(&mut s) as u16, rng(&mut s) % 300);
            }
        }
        d.window(40, 100, 59, 104);
        d.push(0xF800, 250); // two and a half times the window: wraps to its top
    }

    fn truth(seed: u32) -> Vec<u16> {
        let mut b = Both::new();
        scene(&mut b, seed);
        b.truth
    }

    /// The UI's side of a round, as the firmware runs it: one strip a pass into the emptied ring (`ring` bytes),
    /// SYNC first, the screen drawn whole for it; the viewer decodes what went.
    /// A strip that overflowed caps the round: the height after it stays under it, rather than growing back to what
    /// overflowed (a pass wasted each time); the next round starts without the cap.
    #[test]
    fn an_overflow_caps_the_round() {
        let mut s = Strips::new(320);
        s.start();
        s.done(true, 1000, 16_000); // a sixth (53 rows) made 1 KB: scaled to fill 12 KB, the whole screen's height
        assert_eq!((s.strip(), s.h), (Some((53, 320)), 320));
        s.done(false, 0, 16_000); // too much: half
        assert_eq!((s.strip(), s.h), (Some((53, 213)), 160));
        s.done(true, 4000, 16_000); // fitted: 3x would be 480 rows, but the cap (320 overflowed) holds it to 240
        assert_eq!((s.strip(), s.h), (Some((213, 320)), 240));
        s.start();
        s.h = 53;
        s.done(true, 1000, 16_000);
        assert_eq!(s.h, 320, "a new round: no cap");
    }

    /// The tests' round: strips until none is left.
    fn round(coder: &mut Coder, strips: &mut Strips, dec: &mut Dec, seed: u32, ring: usize) -> usize {
        let mut passes = 0;
        while let Some((y0, y1)) = strips.strip() {
            passes += 1;
            assert!(passes < 1000, "a round that never ends");
            let mut wire = Vec::new();
            let mut room = ring;
            coder.rows(y0, y1);
            coder.count();
            if coder.lost() {
                coder.sync(&mut |o| put(&mut wire, &mut room, o));
            }
            scene(&mut Into { coder, wire: &mut wire, room }, seed);
            let bytes = coder.count();
            strips.done(!coder.lost(), bytes, ring as u32);
            dec.feed(&wire);
        }
        let (a, b) = strips.sent_rows();
        coder.rows(a, b);
        passes
    }

    /// LINK-80, the reset of Dec 9, 2026: a whole screen far larger than the ring (the 2 KB the firmware has) still
    /// reaches the viewer, a strip at a time, with nothing waiting inside a draw: each strip is drawn into the
    /// emptied ring, and one that doesn't fit goes again half as tall. The viewer's old picture (another screen) is
    /// covered everywhere.
    #[test]
    fn a_whole_screen_in_strips_through_a_small_ring() {
        let mut one = Vec::new();
        let mut e = Enc::new();
        e.sync(&mut |o| {
            one.extend_from_slice(o);
            true
        });
        let whole = {
            let mut c = Coder::new();
            let mut w = Vec::new();
            c.rows(0, H as i32);
            c.sync(&mut |o| put(&mut w, &mut usize::MAX.clone(), o));
            scene(&mut Into { coder: &mut c, wire: &mut w, room: usize::MAX }, 7);
            w.len()
        };
        assert!(whole > 4 * 2047, "the scene is {whole} bytes: several rings' worth");
        let mut dec = Box::new(Dec::new(W, H));
        // the viewer shows another screen first
        let mut b = Both::new();
        scene(&mut b, 3);
        dec.feed(&b.wire);
        let (mut coder, mut strips) = (Coder::new(), Strips::new(H as i32));
        strips.start();
        let passes = round(&mut coder, &mut strips, &mut dec, 7, 2047);
        assert!(strips.idle());
        assert!(dec.px[..W * H] == truth(7)[..], "the viewer's picture differs");
        assert!(passes <= 40, "{passes} passes for {whole} bytes");
    }

    /// Outside a round every row goes as the panel draws it, coded as [`Enc`] codes it (a window op only where
    /// pixels follow).
    #[test]
    fn the_coder_with_every_row_is_the_encoder() {
        let mut c = Coder::new();
        let mut w = Vec::new();
        assert!(c.lost(), "lost until the first sync");
        c.rows(0, H as i32);
        c.sync(&mut |o| put(&mut w, &mut usize::MAX.clone(), o));
        assert!(!c.lost());
        scene(&mut Into { coder: &mut c, wire: &mut w, room: usize::MAX }, 11);
        let mut dec = Box::new(Dec::new(W, H));
        dec.feed(&w);
        assert!(dec.px[..W * H] == truth(11)[..]);
        // and about as small (a run past a window's end is split where the window wraps)
        let mut b = Both::new();
        scene(&mut b, 11);
        assert!(w.len() <= b.wire.len() * 102 / 100, "{} against {}", w.len(), b.wire.len());
    }

    /// The panel's drawing that doesn't fit (the ring full): the op dropped, nothing more coded until a sync, and
    /// a round after it puts the viewer right. During a round, the drawing goes only to the rows already sent; a
    /// loss there means one more round.
    #[test]
    fn a_lost_op_is_mended_by_a_round() {
        let (mut coder, mut strips) = (Coder::new(), Strips::new(H as i32));
        let mut dec = Box::new(Dec::new(W, H));
        strips.start();
        round(&mut coder, &mut strips, &mut dec, 5, 2047);
        assert!(dec.px[..W * H] == truth(5)[..]);
        // the screen changes; its drawing overflows the ring
        let mut wire = Vec::new();
        coder.sync(&mut |o| put(&mut wire, &mut usize::MAX.clone(), o));
        scene(&mut Into { coder: &mut coder, wire: &mut wire, room: 600 }, 6);
        assert!(coder.lost());
        let n = wire.len();
        coder.push(0x1234, 5, &mut |o| put(&mut wire, &mut usize::MAX.clone(), o));
        assert_eq!(wire.len(), n, "nothing coded while lost");
        dec.feed(&wire);
        assert!(dec.px[..W * H] != truth(6)[..]);
        strips.missed(0, H as i32);
        assert!(!strips.idle());
        // a strip goes (halved until it fits); then the drawing loses another op: the round ends, and another runs
        while strips.sent_rows().1 == 0 {
            let (y0, y1) = strips.strip().unwrap();
            let mut wire = Vec::new();
            let mut room = 2047;
            coder.rows(y0, y1);
            coder.sync(&mut |o| put(&mut wire, &mut room, o));
            coder.count();
            scene(&mut Into { coder: &mut coder, wire: &mut wire, room }, 6);
            let bytes = coder.count();
            strips.done(!coder.lost(), bytes, 2047);
            dec.feed(&wire);
        }
        strips.missed(0, H as i32);
        // the rest of this round, then a whole round more from the top (the screen changed again meanwhile)
        let rest = H as i32 - strips.sent_rows().1;
        let mut seen_top = false;
        let mut sim = strips;
        while let Some((y0, _)) = sim.strip() {
            seen_top |= y0 == 0;
            sim.done(true, 1000, 2047);
        }
        assert!(rest > 0 && seen_top, "another round from the top after the loss");
        round(&mut coder, &mut strips, &mut dec, 9, 2047);
        assert!(strips.idle());
        assert!(dec.px[..W * H] == truth(9)[..]);
    }

    /// Dec 24, 2026: over Bluetooth a whole screen takes seconds, and a meter redrawn meanwhile lost an op each time:
    /// only the missed rows go again, so the rounds end. Rows still to come in the round aren't missed; those
    /// outside it are the next round's.
    #[test]
    fn only_the_missed_rows_go_again() {
        let mut s = Strips::new(240);
        let end = |s: &mut Strips| {
            let mut got = Vec::new();
            while let Some(r) = s.strip() {
                got.push(r);
                s.done(true, 1000, 1000 * 4 / 3); // the height kept
            }
            (got[0].0, got[got.len() - 1].1)
        };
        s.start();
        assert_eq!(end(&mut s), (0, 240));
        s.missed(100, 120);
        s.missed(90, 101); // before its first strip: one round
        assert_eq!(s.strip().unwrap().0, 90);
        assert_eq!(end(&mut s), (90, 120));
        s.missed(100, 200);
        s.done(true, 1000, 1000 * 4 / 3); // 100..140 went
        s.missed(150, 160); // still to come
        assert_eq!(s.again, None);
        s.drew(150, 160);
        assert_eq!(s.again, None);
        s.drew(190, 210); // the rows below the round aren't sent
        assert_eq!(s.again, Some((200, 210)));
        s.missed(20, 30);
        assert_eq!(s.again, Some((20, 210)));
        while s.end == 200 {
            s.done(true, 1000, 1000 * 4 / 3);
        }
        assert_eq!(end(&mut s), (20, 210));
        assert!(s.idle());
        s.drew(0, 240);
        assert!(s.idle(), "outside a round every row is sent as it is drawn");
    }
}
