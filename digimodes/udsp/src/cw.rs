//! Keyed-tone Morse (MCW) decoder: a repeater's CW ID in FM audio. The tone (400-1200 Hz) and the speed (about
//! 5-30 WPM) are found by themselves; Farnsworth spacing reads as ordinary spacing.
//!
//! - **Front:** the input is taken down to 8 kHz (a 3:1 average at 24 kHz) and cut into 10 ms blocks; a bank of
//!   [`Goertzel`] filters 50 Hz apart measures each block's power at every candidate tone.
//! - **Tone lock:** a bin holding two fifths of the block's energy or more for three blocks running (within one
//!   bin) is the tone. Only that bin keys the decoder after, so speech, whose harmonics glide from bin to bin,
//!   rarely gets through: a key-down whose strongest bin wanders off the tone for a third of its blocks is
//!   thrown away.
//! - **Keying:** the locked bin's level (log2) against the key-down level (following it, fades too) and the
//!   key-up level (the noise between, averaged): key-down above three eighths of the way from one to the other,
//!   with hysteresis, and only while the bin holds 30 % of the energy.
//! - **Timing:** the first elements are kept raw until they show what a dot is: marks of two lengths (one at
//!   least twice another) and a gap no longer than half again the shortest element (the gap inside a
//!   character); after that the dot length follows the marks. A mark under two dots is a dot, a gap of two dots
//!   or more ends the character (sent as soon as the gap gets that long), and a gap 5/3 of the usual character
//!   gap (and 5 dots or more) is a word space: the ratio holds with Farnsworth's stretched gaps too.
//! - **Not Morse:** a mark over 4.2 dots (or 1.2 s), a mark or gap in the no-man's-land between one and three
//!   dots (1.6 to 2.4), or a pattern that is no character drops that character; two in a row drop the lock. 5 s
//!   with no key-down ends the string: the next one finds tone and speed afresh.
//! - **A string's start:** its first three characters are held until all three have come with nothing wrong
//!   between; anything wrong before then drops them and the lock. Speech can make a character or two.
//!
//! Cost: 17 filters (204 B) and about 70 B of state; per input sample one add, per third sample 17 multiply-adds.

use crate::goertzel::Goertzel;
use crate::log::log2_q8;

/// The rate the filters run at.
pub const WORK_HZ: u32 = 8_000;
/// Samples (at [`WORK_HZ`]) a block: 10 ms.
pub const BLOCK: u32 = 80;
/// The lowest tone looked for, and the filters' spacing (Hz).
pub const LOW_HZ: u32 = 400;
pub const STEP_HZ: u32 = 50;
/// Filters from [`LOW_HZ`] to 1200 Hz.
pub const BINS: usize = 17;

/// A bin's share of the block's energy (Q16) to count towards a lock, and to key down once locked.
const LOCK_SHARE: u32 = 65536 * 2 / 5;
const ON_SHARE: u32 = 65536 * 30 / 100;
/// Blocks running for a lock.
const LOCK_BLOCKS: u8 = 3;
/// The block energy (sum of squares at 8 kHz) under which nothing locks: about 64 counts RMS.
const MIN_ENERGY: u64 = BLOCK as u64 * 64 * 64;
/// Hysteresis either side of the threshold (1.5 dB), and the contrast needed at all (6 dB), log2 Q8 (85 a dB).
const HYST: i32 = 128;
const MIN_SPREAD: i32 = 512;
/// The longest mark (1.2 s: a dash at 5 WPM is 0.72 s) and the gap that ends a string (5 s: a word gap at 5 WPM Farnsworth is 3.7 s), in blocks.
const MAX_MARK: u16 = 120;
const IDLE: u16 = 500;
/// Raw elements kept before the dot length is known.
const RAW: usize = 16;
/// No lock.
const NONE: u8 = 0xFF;

/// The Morse patterns, as `1 << len | bits` (the first element the highest bit, a dash 1), up to six elements.
pub static MORSE: [u8; 128] = table();

const CODES: &[(&[u8], u8)] = &[
    (b".-", b'A'), (b"-...", b'B'), (b"-.-.", b'C'), (b"-..", b'D'), (b".", b'E'), (b"..-.", b'F'),
    (b"--.", b'G'), (b"....", b'H'), (b"..", b'I'), (b".---", b'J'), (b"-.-", b'K'), (b".-..", b'L'),
    (b"--", b'M'), (b"-.", b'N'), (b"---", b'O'), (b".--.", b'P'), (b"--.-", b'Q'), (b".-.", b'R'),
    (b"...", b'S'), (b"-", b'T'), (b"..-", b'U'), (b"...-", b'V'), (b".--", b'W'), (b"-..-", b'X'),
    (b"-.--", b'Y'), (b"--..", b'Z'), (b"-----", b'0'), (b".----", b'1'), (b"..---", b'2'), (b"...--", b'3'),
    (b"....-", b'4'), (b".....", b'5'), (b"-....", b'6'), (b"--...", b'7'), (b"---..", b'8'), (b"----.", b'9'),
    (b"-..-.", b'/'), (b"..--..", b'?'), (b"-...-", b'='), (b".-.-.", b'+'), (b"-....-", b'-'), (b".-.-.-", b'.'),
    (b"--..--", b','),
];

const fn table() -> [u8; 128] {
    let mut t = [0u8; 128];
    let mut i = 0;
    while i < CODES.len() {
        let (p, c) = CODES[i];
        let mut v = 1usize;
        let mut j = 0;
        while j < p.len() {
            v = v << 1 | (p[j] == b'-') as usize;
            j += 1;
        }
        t[v] = c;
        i += 1;
    }
    t
}

/// A character's pattern as dots and dashes (b'.', b'-') into `out`; its length, 0 for none. For tests and tools.
pub fn pattern(c: u8, out: &mut [u8; 6]) -> usize {
    let Some(v) = MORSE.iter().position(|&m| m == c.to_ascii_uppercase() && m != 0) else { return 0 };
    let n = 7 - (v as u8).leading_zeros() as usize;
    for (i, o) in out.iter_mut().enumerate().take(n) {
        *o = if v >> (n - 1 - i) & 1 != 0 { b'-' } else { b'.' };
    }
    n
}

/// A bin's power as a share of the block's energy `e`, Q16 (as [`Goertzel::fraction`], in u64: a block's power is
/// at most (80 x 32767)^2, so times 2^17 it still fits).
#[inline(never)]
fn share(pw: u64, e: u64) -> u32 {
    if e == 0 {
        return 0;
    }
    (pw.min(1 << 46) * 2 * 65536 / (BLOCK as u64 * e)).min(65536) as u32
}

pub struct Decoder {
    /// The 3:1 (rate / 8 kHz) step.
    step: u8,
    k: u8,
    acc: i32,
    bins: [Goertzel; BINS],
    n: u8,
    energy: u64,
    lock: u8,
    cand: u8,
    cand_n: u8,
    hi: i32,
    lo: i32,
    on: bool,
    /// Blocks in the current mark or gap.
    run: u16,
    /// Blocks of the current mark whose strongest bin was off the tone.
    stray: u16,
    /// The dot, Q4 blocks; 0 until known.
    dot: u16,
    /// The usual character gap (blocks); 0 until one is seen this string.
    cgap: u16,
    /// The character so far, `1 << len | bits`.
    pat: u16,
    raw: [u16; RAW],
    nraw: u8,
    /// A character sent this string (a word space may follow).
    any: bool,
    bad: u8,
    /// A string's first characters, held until [`CLEAN`] have come with nothing wrong between (then `held` is
    /// [`OPEN`] and characters go straight out).
    first: [u8; 4],
    held: u8,
}

/// Characters a string needs, none wrong between, before any is sent: speech can make one or two.
const CLEAN: usize = 3;
/// `held` once the string is open.
const OPEN: u8 = 0xFF;

impl Decoder {
    /// A decoder for audio at `rate_hz`, a multiple of 8 kHz (24 kHz: the radio's decoder rate).
    pub fn new(rate_hz: u32) -> Self {
        let bins = core::array::from_fn(|i| Goertzel::new((LOW_HZ + i as u32 * STEP_HZ) * 1000, WORK_HZ));
        Decoder {
            step: (rate_hz / WORK_HZ).max(1) as u8,
            k: 0,
            acc: 0,
            bins,
            n: 0,
            energy: 0,
            lock: NONE,
            cand: NONE,
            cand_n: 0,
            hi: 0,
            lo: 0,
            on: false,
            run: 0,
            stray: 0,
            dot: 0,
            cgap: 0,
            pat: 1,
            raw: [0; RAW],
            nraw: 0,
            any: false,
            bad: 0,
            first: [0; 4],
            held: 0,
        }
    }

    /// The tone locked, Hz (None while it looks for one).
    pub fn tone_hz(&self) -> Option<u32> {
        (self.lock != NONE).then(|| LOW_HZ + self.lock as u32 * STEP_HZ)
    }

    /// The speed found, WPM (a dot is 1.2 s / WPM); None until known.
    pub fn wpm(&self) -> Option<u32> {
        (self.dot != 0).then(|| 120 * 16 / self.dot as u32)
    }

    /// A block of samples; each character decoded (A-Z, 0-9, punctuation, b' ' between words) to `out`.
    pub fn feed(&mut self, x: &[i16], out: &mut dyn FnMut(u8)) {
        for &s in x {
            self.acc += s as i32;
            self.k += 1;
            if self.k < self.step {
                continue;
            }
            let v = (self.acc / self.step as i32) as i16;
            self.acc = 0;
            self.k = 0;
            for g in &mut self.bins {
                g.push(v);
            }
            self.energy += (v as i32 * v as i32) as u64;
            self.n += 1;
            if self.n as u32 == BLOCK {
                self.block(out);
            }
        }
    }

    /// The carrier gone: the character in progress is sent, and the decoder starts afresh.
    pub fn finish(&mut self, out: &mut dyn FnMut(u8)) {
        if self.on {
            self.mark_end(self.run, out);
        }
        self.flush(out);
        self.end_char(out);
        self.reset_string();
    }

    #[inline(never)]
    fn block(&mut self, out: &mut dyn FnMut(u8)) {
        let (mut best, mut bp) = (0usize, 0u64);
        let mut p = [0u64; BINS];
        for (i, g) in self.bins.iter_mut().enumerate() {
            p[i] = g.power();
            if p[i] > bp {
                (best, bp) = (i, p[i]);
            }
            g.reset();
        }
        let e = self.energy;
        self.energy = 0;
        self.n = 0;
        let share = |pw: u64| share(pw, e);
        if self.lock == NONE {
            if share(bp) >= LOCK_SHARE && e >= MIN_ENERGY {
                if self.cand != NONE && (best as i32 - self.cand as i32).abs() <= 1 {
                    self.cand_n += 1;
                } else {
                    self.cand_n = 1;
                }
                self.cand = best as u8;
                if self.cand_n >= LOCK_BLOCKS {
                    self.lock = best as u8;
                    self.hi = log2_q8(bp + 1);
                    self.lo = self.hi - 20 * 85;
                    self.on = true;
                    self.run = self.cand_n as u16;
                    self.stray = 0;
                }
            } else {
                self.cand = NONE;
                self.cand_n = 0;
            }
            return;
        }
        let l = self.lock as usize;
        let lv = log2_q8(p[l] + 1);
        let spread = self.hi - self.lo;
        let thr = self.lo + spread * 3 / 8;
        let key = if spread < MIN_SPREAD {
            false
        } else if self.on {
            lv >= thr - HYST
        } else {
            lv > thr + HYST && share(p[l]) >= ON_SHARE
        };
        // then the levels: the key-down one follows the tone (fades too), the key-up one averages the noise
        // between (its dips would set it too low, and noise would key)
        if lv > self.hi {
            self.hi = lv;
        } else if key {
            self.hi += (lv - self.hi) / 4;
        }
        if !key {
            self.lo += (lv - self.lo) / 8;
        }
        if key == self.on {
            self.run = self.run.saturating_add(1);
            if key {
                self.stray += ((best as i32 - l as i32).abs() > 1) as u16;
                if self.run > MAX_MARK {
                    self.reset_string(); // a steady tone, not Morse
                }
            } else {
                self.gap_tick(out);
            }
            return;
        }
        if self.on {
            self.mark_end(self.run, out);
        } else {
            self.gap_end(self.run, out);
        }
        self.on = key;
        self.run = 1;
        self.stray = (key && (best as i32 - l as i32).abs() > 1) as u16;
    }

    fn mark_end(&mut self, m: u16, out: &mut dyn FnMut(u8)) {
        if self.stray * 3 > m {
            return self.wrong(out); // its strongest bin wandered: speech, not a keyed tone
        }
        if self.dot == 0 {
            self.keep(m, out);
        } else {
            self.mark(m, out);
        }
    }

    fn gap_end(&mut self, g: u16, out: &mut dyn FnMut(u8)) {
        if self.dot == 0 {
            if self.nraw != 0 {
                self.keep(g, out);
            }
        } else {
            self.gap(g, out);
        }
    }

    /// While the key is up: the character ends once the gap reaches two dots; the string after [`IDLE`].
    fn gap_tick(&mut self, out: &mut dyn FnMut(u8)) {
        let g = self.run;
        if self.dot != 0 && g as u32 * 16 >= 2 * self.dot as u32 {
            self.end_char(out);
        }
        if g >= IDLE {
            self.flush(out);
            self.end_char(out);
            self.reset_string();
        }
    }

    /// A raw element (marks and gaps alternate, a mark first) until the dot is known.
    fn keep(&mut self, d: u16, out: &mut dyn FnMut(u8)) {
        self.raw[self.nraw as usize] = d;
        self.nraw += 1;
        let (mn, mx) = self.marks();
        let u = self.raw[..self.nraw as usize].iter().copied().min().unwrap_or(1) as u32;
        if self.nraw % 2 == 0 && d as u32 > 12 * u {
            self.nraw = 0; // a gap too long to be inside an ID's first character or two: start again
            return;
        }
        if mx as u32 > 8 * mn as u32 {
            // a glitch, or a mark too long for the ones before: start again from this mark
            self.raw[0] = d;
            self.nraw = 1;
            return;
        }
        if mx >= 2 * mn && self.short_gap() {
            self.flush(out);
        } else if self.nraw as usize == RAW {
            self.reset_string(); // marks all alike for 8 of them: not an ID (speech's syllables, a beeping)
        }
    }

    /// A raw gap no longer than half again the shortest element: the gap inside a character, one dot. Speech's
    /// syllables have their marks of two lengths too, but every gap longer than a mark.
    fn short_gap(&self) -> bool {
        let r = &self.raw[..self.nraw as usize];
        let u = r.iter().copied().min().unwrap_or(0) as u32;
        r.iter().skip(1).step_by(2).any(|&g| 2 * g as u32 <= 3 * u)
    }

    /// The shortest and longest raw marks (the even elements).
    fn marks(&self) -> (u16, u16) {
        self.raw[..self.nraw as usize].iter().step_by(2).fold((u16::MAX, 0), |(a, b), &v| (a.min(v), b.max(v)))
    }

    /// The raw elements read with the dot they show (the average of those within half again of the shortest),
    /// once the marks are of two lengths and a gap is a dot long: marks all alike (an "E", a courtesy beep, speech's syllables) read as
    /// nothing.
    fn flush(&mut self, out: &mut dyn FnMut(u8)) {
        if self.dot != 0 || self.nraw == 0 {
            return;
        }
        let (mmn, mmx) = self.marks();
        let morse = mmx >= 2 * mmn && self.short_gap();
        let n = self.nraw as usize;
        self.nraw = 0;
        if !morse {
            return;
        }
        let mn = self.raw[..n].iter().copied().min().unwrap_or(1).max(1) as u32;
        let (mut sum, mut cnt) = (0u32, 0u32);
        for &v in &self.raw[..n] {
            if 2 * v as u32 <= 3 * mn {
                sum += v as u32;
                cnt += 1;
            }
        }
        self.dot = (sum * 16 / cnt.max(1)).max(16) as u16;
        for i in 0..n {
            let d = self.raw[i];
            if i % 2 == 0 {
                self.mark(d, out);
            } else {
                self.gap(d, out);
            }
            if self.dot == 0 {
                return; // dropped as not Morse meanwhile
            }
        }
    }

    fn mark(&mut self, m: u16, out: &mut dyn FnMut(u8)) {
        let m16 = m as u32 * 16;
        let dot = self.dot as u32;
        if m > MAX_MARK || m16 * 5 > 21 * dot || (m16 * 5 > 8 * dot && m16 * 5 < 12 * dot) {
            return self.wrong(out);
        }
        let dash = m16 >= 2 * dot;
        let one = if dash { m16 / 3 } else { m16 };
        self.dot = ((3 * dot + one) / 4).max(16) as u16;
        self.pat = self.pat << 1 | dash as u16;
        if self.pat >= 1 << 8 {
            self.pat = 1 << 8; // too long for any character: read as none at its end
        }
    }

    fn gap(&mut self, g: u16, out: &mut dyn FnMut(u8)) {
        let dot = self.dot as u32;
        let g16 = g as u32 * 16;
        if g16 * 5 > 8 * dot && g16 * 5 < 12 * dot {
            return self.wrong(out); // neither one dot nor three
        }
        if g16 < 2 * dot {
            return; // between a character's elements
        }
        self.end_char(out);
        let g = g as u32;
        if self.cgap == 0 {
            self.cgap = g as u16;
        } else if g * 3 >= self.cgap as u32 * 5 && g * 16 >= 5 * dot {
            if self.any {
                self.send(b' ', out);
                self.any = false;
            }
        } else {
            let c = self.cgap as u32;
            self.cgap = if g < c { (c + g) / 2 } else { (3 * c + g) / 4 } as u16;
        }
    }

    fn end_char(&mut self, out: &mut dyn FnMut(u8)) {
        if self.pat == 1 {
            return;
        }
        let c = MORSE.get(self.pat as usize).copied().unwrap_or(0);
        self.pat = 1;
        if c == 0 {
            return self.wrong(out);
        }
        self.bad = 0;
        self.any = true;
        self.send(c, out);
    }

    /// A character (or word space) out, or held while the string is new.
    fn send(&mut self, c: u8, out: &mut dyn FnMut(u8)) {
        if self.held == OPEN {
            return out(c);
        }
        self.first[self.held as usize] = c;
        self.held += 1;
        let chars = self.first[..self.held as usize].iter().filter(|&&c| c != b' ').count();
        if chars >= CLEAN || self.held as usize == self.first.len() {
            self.first[..self.held as usize].iter().for_each(|&c| out(c));
            self.held = OPEN;
        }
    }

    /// A character that isn't Morse: dropped; two running, or one before the string is open, and the lock goes.
    fn wrong(&mut self, _out: &mut dyn FnMut(u8)) {
        self.pat = 1;
        self.bad += 1;
        if self.bad >= 2 || self.held != OPEN {
            self.reset_string();
        }
    }

    fn reset_string(&mut self) {
        self.lock = NONE;
        self.cand = NONE;
        self.cand_n = 0;
        self.on = false;
        self.run = 0;
        self.stray = 0;
        self.dot = 0;
        self.cgap = 0;
        self.pat = 1;
        self.nraw = 0;
        self.any = false;
        self.bad = 0;
        self.held = 0;
    }
}
