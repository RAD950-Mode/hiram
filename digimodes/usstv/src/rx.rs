//! The receiver: audio samples in, image lines out. A quadrature discriminator gives the frequency each sample; the
//! VIS header (read from 1 ms averages) names the mode and when the image starts; each frame's pixels are averaged
//! into [`WIDTH`] bins as they arrive; the sync pulses' times, fitted with a straight line, correct the line
//! period for the sender's clock (slant) and keep the frames in step.

use crate::color::{rgb565, to_rgb};
use crate::math::{atan2, clamp_u8};
use crate::mode::{Chan, Layout, Mode, Seg, BLACK_HZ, LEADER_HZ, SYNC_HZ, VIS_ONE_HZ, VIS_ZERO_HZ, WHITE_HZ, WIDTH};
use core::f32::consts::TAU;

/// Where the decoded image goes.
pub trait Sink {
    fn start(&mut self, mode: &'static Mode);
    /// Line `y` (0 at the top), RGB565.
    fn line(&mut self, y: u16, px: &[u16; WIDTH]);
    /// The image ended: all its frames (`complete`), or the signal went.
    fn end(&mut self, complete: bool);
}

const BOX: usize = 16;
/// The end of a scan that runs straight into a tone (a sync, a porch, Robot 36's separator) is left out, this long
/// (µs): the filters smear the tone back into its last pixels, a green edge on every line where the sync's 1200 Hz
/// follows Robot 36's colour (Nov 22, 2026: the right edge 53 levels off on a clean Robot 36 loop; 63 to 24 with
/// this, and Martin M1 7.2 to 3.3, Scottie S1 9.3 to 3.5, PD90 11.9 to 9.0). Those pixels repeat the last one before
/// (`Acc::levels` fills gaps from the left).
const SYNC_GUARD_US: f32 = 600.0;

/// A second-order section (RBJ's cookbook, transposed direct form II).
#[derive(Clone, Copy)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    /// Low-pass (`high` false) or high-pass at `hz`, quality `q`; sine and cosine from the table.
    fn new(rate: u32, hz: u32, q: f32, high: bool) -> Biquad {
        let step = (((hz as u64) << 32) / rate as u64) as u32;
        let (sn, cs) = (crate::math::sin_at(step) as f32 / 32767.0, crate::math::sin_at(step.wrapping_add(1 << 30)) as f32 / 32767.0);
        let alpha = sn / (2.0 * q);
        let a0 = 1.0 + alpha;
        let (b0, b1) = if high { ((1.0 + cs) / 2.0, -(1.0 + cs)) } else { ((1.0 - cs) / 2.0, 1.0 - cs) };
        Biquad { b: [b0 / a0, b1 / a0, b0 / a0], a: [-2.0 * cs / a0, (1.0 - alpha) / a0], z: [0.0; 2] }
    }

    #[inline]
    fn step(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The discriminator: the frequency of each sample.
pub struct Demod {
    rate: f32,
    osc: (f32, f32),
    rot: (f32, f32),
    n: u32,
    l1: usize,
    l2: usize,
    b1: [(f32, f32); BOX],
    b2: [(f32, f32); BOX],
    s1: (f32, f32),
    s2: (f32, f32),
    i1: usize,
    i2: usize,
    prev: (f32, f32),
    /// The band the tones are in (1-2.5 kHz), ahead of the mixer: a receiver whose audio clips (black's ADC at 3 kHz
    /// deviation, Nov 16, 2026) gives square waves, whose harmonics fell where the running sums don't reject them.
    band: [Biquad; 3],
}

impl Demod {
    pub fn new(rate: u32) -> Demod {
        // the mixer's step from the sine table (0.3 Hz at most off): no series at run time
        let step = (LEADER_HZ as u64 * (1u64 << 32) / rate as u64) as u32;
        let (c, s) = (crate::math::sin_at(step.wrapping_add(1 << 30)) as f32 / 32767.0, crate::math::sin_at(step) as f32 / 32767.0);
        // two running sums: nulls at 3 and 4 kHz from the centre, where the mixer's image falls
        let l1 = ((rate + 1500) / 3000).clamp(2, BOX as u32) as usize;
        let l2 = ((rate + 2000) / 4000).clamp(2, BOX as u32) as usize;
        Demod { rate: rate as f32, osc: (1.0, 0.0), rot: (c, s), n: 0, l1, l2, b1: [(0.0, 0.0); BOX], b2: [(0.0, 0.0); BOX], s1: (0.0, 0.0), s2: (0.0, 0.0), i1: 0, i2: 0, prev: (0.0, 0.0), band: [
            Biquad::new(rate, 1000, 0.707, true),
            Biquad::new(rate, 2500, 0.541, false),
            Biquad::new(rate, 2500, 1.307, false),
        ] }
    }

    /// The filters' delay, samples.
    pub fn delay(&self) -> f32 {
        (self.l1 - 1) as f32 / 2.0 + (self.l2 - 1) as f32 / 2.0
    }

    /// One sample in, its frequency (Hz) out.
    pub fn step(&mut self, x: i16) -> f32 {
        let mut x = x as f32;
        for b in &mut self.band {
            x = b.step(x);
        }
        let z = (x * self.osc.0, -x * self.osc.1);
        let (c, s) = self.osc;
        self.osc = (c * self.rot.0 - s * self.rot.1, c * self.rot.1 + s * self.rot.0);
        self.n += 1;
        if self.n.is_multiple_of(1024) {
            // keep the oscillator on the unit circle
            let m = self.osc.0 * self.osc.0 + self.osc.1 * self.osc.1;
            let k = 1.5 - 0.5 * m;
            self.osc = (self.osc.0 * k, self.osc.1 * k);
        }
        let o = self.b1[self.i1];
        self.b1[self.i1] = z;
        self.i1 = (self.i1 + 1) % self.l1;
        self.s1 = (self.s1.0 + z.0 - o.0, self.s1.1 + z.1 - o.1);
        let y = self.s1;
        let o = self.b2[self.i2];
        self.b2[self.i2] = y;
        self.i2 = (self.i2 + 1) % self.l2;
        self.s2 = (self.s2.0 + y.0 - o.0, self.s2.1 + y.1 - o.1);
        let z = self.s2;
        let p = self.prev;
        self.prev = z;
        // z times the conjugate of the last: its angle is the phase step
        let d = (z.0 * p.0 + z.1 * p.1, z.1 * p.0 - z.0 * p.1);
        LEADER_HZ as f32 + atan2(d.1, d.0) * self.rate / TAU
    }
}

/// A pixel's level from its frequency.
fn level(f: f32) -> u8 {
    clamp_u8((f - BLACK_HZ as f32) * 255.0 / (WHITE_HZ - BLACK_HZ) as f32)
}

/// SSTV-2.5: a sample at the sync's 1200 Hz, for a mode picked by hand until it locks: below black (1500) and no
/// lower than 900. An open squelch's noise, de-emphasized by the receiver, reads mostly low: as "below black" alone
/// a picked mode locked onto it (Dec 8, 2026, black: 4-line pictures of nothing). Once locked, anything below black
/// counts, which keeps a noisy sync.
fn is_sync(f: f32) -> bool {
    f < (SYNC_HZ + BLACK_HZ) as f32 / 2.0 && f > SYNC_LOW_HZ
}

/// [`is_sync`]'s floor: 300 Hz under the sync, as far as black is above it.
const SYNC_LOW_HZ: f32 = (SYNC_HZ - (BLACK_HZ - SYNC_HZ)) as f32;

fn near(f: f32, hz: u16, tol: f32) -> bool {
    crate::math::abs(f - hz as f32) < tol
}

/// 1 ms bins kept: a header is read when its stop bit ends, 264 ms after its first bit's middle.
const BINS: usize = 272;

/// Per-frame pixels: four channels ([`slot`]) by [`WIDTH`], each its samples' levels summed (the high 12 bits) and
/// how many (the low 4), in one u16: a pixel is 13 samples at the most at 24 kHz (PD90's 532 us, the slant's 1.5 %
/// with it), and 15 of 255 fit. At a higher rate a pixel is the mean of its first 15. [`Acc::levels`] turns a
/// channel's sums into its levels where they are.
///
/// Robot 36 has no second luma: that channel keeps the even frame's luma (high byte) and R-Y (low) for the odd one.
struct Acc([[u16; WIDTH]; 4]);

/// A pixel's samples, counted in an [`Acc`]'s low bits.
const COUNT: u16 = 15;
/// The second luma's channel; Robot 36's kept even frame.
const KEEP: usize = 3;

fn slot(c: Chan) -> usize {
    match c {
        Chan::R | Chan::Y => 0,
        Chan::G | Chan::Ry => 1,
        Chan::B | Chan::By => 2,
        Chan::Y2 => 3,
    }
}

impl Acc {
    /// Ready for a frame of `layout`; what Robot 36 keeps stays.
    fn clear(&mut self, layout: Layout) {
        let n = if layout == Layout::Robot { KEEP } else { 4 };
        for c in &mut self.0[..n] {
            c.fill(0);
        }
    }

    /// One sample's level into a pixel.
    #[inline(always)]
    fn add(&mut self, s: usize, x: usize, level: u8) {
        let p = &mut self.0[s][x];
        if *p & COUNT != COUNT {
            *p += ((level as u16) << 4) + 1;
        }
    }

    /// A channel's sums to its levels, gaps filled from the left (or the right at the start).
    fn levels(&mut self, s: usize) {
        let c = &mut self.0[s];
        let mut last = None;
        for x in 0..WIDTH {
            if let Some(v) = (c[x] >> 4).checked_div(c[x] & COUNT) {
                c[x] = v;
                if last.is_none() {
                    c[..x].fill(v);
                }
                last = Some(v);
            } else if let Some(v) = last {
                c[x] = v;
            }
        }
    }
}

/// A straight line through (frame, sync centre) points, kept as running means and co-moments of the centre's
/// deviation from the mode's nominal period: small numbers, so f32 holds them (no soft-float doubles on the radio).
#[derive(Clone, Copy, Default)]
struct Fit {
    n: f32,
    mx: f32,
    my: f32,
    sxx: f32,
    sxy: f32,
}

impl Fit {
    fn add(&mut self, x: f32, y: f32) {
        self.n += 1.0;
        let dx = x - self.mx;
        self.mx += dx / self.n;
        let dy = y - self.my;
        self.my += dy / self.n;
        self.sxx += dx * (x - self.mx);
        self.sxy += dx * (y - self.my);
    }

    /// The deviation per frame (slope) and at frame 0; with one point (or all at one frame) the mean, flat.
    fn line(&self) -> (f32, f32) {
        let b = if self.sxx > 0.0 { self.sxy / self.sxx } else { 0.0 };
        (b, self.my - b * self.mx)
    }
}

struct Img {
    mode: &'static Mode,
    frame: u16,
    /// The frame's start: a whole sample index and a fraction.
    start: u32,
    frac: f32,
    /// Samples a frame, and per µs (from the fit).
    period: f32,
    per_us: f32,
    /// The current segment and where it starts and ends in the frame, samples.
    seg: usize,
    seg_start: f32,
    seg_end: f32,
    /// The sync's window in the frame, samples, and what was seen in it.
    win: (f32, f32),
    sync_n: u32,
    sync_sum: f32,
    /// The fit of the sync centres (samples from `t0`) against the frame: see [`Fit`].
    t0: u32,
    fit: Fit,
    missed: u16,
    /// A forced mode before its first sync: the run of sync-low samples so far.
    hunt: Option<u32>,
    /// Robot 36: the separator's frequency this frame (1500 Hz even, 2300 odd), and frames in a row that
    /// disagreed with the count.
    sep: (f32, u32),
    sep_bad: u8,
    /// SSTV-2.7: the lock was lost: the frame due next and where it was due (sample), while the next sync is
    /// looked for anywhere ([`Img::hunt`]).
    lost: Option<(u16, u32)>,
    /// Started by [`Decoder::force`], not a VIS: until two syncs are confirmed (the fit has two points; one can be
    /// the header's tones in a sync window) it gives no lines and gives way to a header (SSTV-2.5).
    forced: bool,
}

/// SSTV-2.2: syncs fitted before the line period follows them: three, so a sender's clock off by a percent (1.5 ms
/// a Robot 36 frame) is followed before its sync leaves the window (four let +0.8 % walk out of it; two fitted a
/// noisy picture's sync times badly: Dec 8, 2026).
const FIT_MIN: f32 = 3.0;

/// SSTV-2.7: syncs missed in a row, the line timing known, before the next one is looked for anywhere.
const RESYNC_MISSES: u16 = 2;

/// The receiver.
pub struct Decoder {
    rate: u32,
    demod: Demod,
    n: u32,
    bin_len: u32,
    bin_acc: f32,
    bin_cnt: u32,
    /// The last 1 ms bins' frequencies in 10 Hz steps (a byte each: half a KB less of the decoder; the VIS's
    /// tones are 100 Hz off its threshold, and a bit is the mean of 20).
    bins: [u8; BINS],
    nb: u32,
    low_run: u32,
    vis_at: Option<u32>,
    img: Option<Img>,
    acc: Acc,
    /// The image last given: its mode and how many lines it had.
    pub last: Option<(&'static Mode, u16, bool)>,
}

impl Decoder {
    /// [`Decoder::new`] written into `slot` where it lives, field by field, the big arrays zeroed there: built by
    /// value, the decoder (8 KB) was put together on the stack and copied over, whatever the caller did (ferrite's
    /// SAFE-8.3, its decoder slot; the copy sat on top of any frame the DSP task's interrupt preempted).
    pub fn init(slot: &mut core::mem::MaybeUninit<Decoder>, rate: u32) -> &mut Decoder {
        use core::ptr::addr_of_mut;
        let p = slot.as_mut_ptr();
        // SAFETY: every field is written once below before `assume_init_mut`; the arrays are integers, valid as zero
        // bytes; each pointer is to a field of `slot`, which we hold exclusively.
        unsafe {
            addr_of_mut!((*p).rate).write(rate);
            addr_of_mut!((*p).demod).write(Demod::new(rate));
            addr_of_mut!((*p).n).write(0);
            addr_of_mut!((*p).bin_len).write(rate / 1000);
            addr_of_mut!((*p).bin_acc).write(0.0);
            addr_of_mut!((*p).bin_cnt).write(0);
            addr_of_mut!((*p).bins).write_bytes(0, 1);
            addr_of_mut!((*p).nb).write(0);
            addr_of_mut!((*p).low_run).write(0);
            addr_of_mut!((*p).vis_at).write(None);
            addr_of_mut!((*p).img).write(None);
            addr_of_mut!((*p).acc).write_bytes(0, 1);
            addr_of_mut!((*p).last).write(None);
            slot.assume_init_mut()
        }
    }

    pub fn new(rate: u32) -> Decoder {
        Decoder {
            rate,
            demod: Demod::new(rate),
            n: 0,
            bin_len: rate / 1000,
            bin_acc: 0.0,
            bin_cnt: 0,
            bins: [0; BINS],
            nb: 0,
            low_run: 0,
            vis_at: None,
            img: None,
            acc: Acc([[0; WIDTH]; 4]),
            last: None,
        }
    }

    /// An image is being received: its mode and frame.
    pub fn receiving(&self) -> Option<(&'static Mode, u16)> {
        self.img.as_ref().map(|i| (i.mode, i.frame))
    }

    /// Stops the image being received (it ends incomplete).
    pub fn stop(&mut self, sink: &mut impl Sink) {
        if self.img.take().is_some() {
            sink.end(false);
        }
    }

    /// Starts a mode without its VIS (the sender left it out, or it was missed): the image starts at the next sync.
    pub fn force(&mut self, mode: &'static Mode, sink: &mut impl Sink) {
        self.stop(sink);
        // a frame start placed now; the first syncs found put it right (the fit takes over after four)
        self.begin(mode, self.n, sink);
        if let Some(i) = self.img.as_mut() {
            (i.hunt, i.forced) = (Some(0), true);
        }
    }

    pub fn feed(&mut self, samples: &[i16], sink: &mut impl Sink) {
        for &x in samples {
            let f = self.demod.step(x);
            self.sample(f, sink);
            self.n = self.n.wrapping_add(1);
        }
    }

    fn sample(&mut self, f: f32, sink: &mut impl Sink) {
        // 1 ms bins for the VIS
        self.bin_acc += f;
        self.bin_cnt += 1;
        if self.bin_cnt == self.bin_len {
            let m = self.bin_acc / self.bin_cnt as f32;
            (self.bin_acc, self.bin_cnt) = (0.0, 0);
            self.bin(m, sink);
        }
        if self.img.is_some() {
            self.pixel(f, sink);
        }
    }

    fn bin(&mut self, m: f32, sink: &mut impl Sink) {
        let b = self.nb;
        self.bins[b as usize % BINS] = (m / 10.0) as u8; // saturates: under 0 and over 2550 Hz are no VIS tone
        self.nb = b.wrapping_add(1);
        let at = |k: u32| self.bins[k as usize % BINS] as f32 * 10.0 + 5.0;
        if near(m, SYNC_HZ, 120.0) {
            self.low_run += 1;
        } else {
            self.low_run = 0;
        }
        // a start bit: 20 ms of 1200 Hz (the break is only 10) after mostly leader
        if self.low_run == 20 && self.vis_at.is_none() && b >= 140 {
            let s = b - 19;
            let lead = (s - 120..s - 20).filter(|&k| near(at(k), LEADER_HZ, 150.0)).count();
            // SSTV-2.5: a mode picked by hand with no sync confirmed yet isn't busy: the sender's header places the
            // picture (its start bit, 30 ms of 1200 Hz, otherwise reads as a line's sync and every line after is
            // misplaced: Bob LB5JJ, Dec 8, 2026)
            let busy = self.img.as_ref().is_some_and(|i| i.missed < 3 && !(i.forced && i.fit.n < 2.0));
            if lead >= 70 && !busy {
                self.vis_at = Some(s);
            }
        }
        if let Some(s) = self.vis_at {
            if b.wrapping_sub(s) >= 299 {
                self.vis_at = None;
                let bit = |k: u32| {
                    let c = s + 30 * (k + 1);
                    let m = (c + 5..c + 25).map(at).sum::<f32>() / 20.0;
                    m < (VIS_ONE_HZ + VIS_ZERO_HZ) as f32 / 2.0
                };
                let mut code = 0u8;
                for k in 0..7 {
                    code |= (bit(k) as u8) << k;
                }
                let parity_ok = (code.count_ones() % 2 == 1) == bit(7);
                if let (true, Some(mode)) = (parity_ok, Mode::by_vis(code)) {
                    // the start bit's edge is about half a bin before its first whole bin
                    let edge = s * self.bin_len - self.bin_len / 2;
                    let start = edge + 300 * self.bin_len;
                    self.stop(sink);
                    self.begin(mode, start, sink);
                }
            }
        }
    }

    fn begin(&mut self, mode: &'static Mode, image_start: u32, sink: &mut impl Sink) {
        let per_us = self.rate as f32 / 1e6;
        let start = image_start + (mode.lead_us() as f32 * per_us) as u32;
        let period = mode.frame_us() as f32 * per_us;
        let mut img = Img { mode, frame: 0, start, frac: 0.0, period, per_us, seg: 0, seg_start: 0.0, seg_end: 0.0, win: (0.0, 0.0), sync_n: 0, sync_sum: 0.0, t0: start, fit: Fit::default(), missed: 0, hunt: None, sep: (0.0, 0), sep_bad: 0, lost: None, forced: false };
        Self::layout(&mut img);
        self.acc.0.iter_mut().for_each(|c| c.fill(0));
        self.img = Some(img);
        sink.start(mode);
    }

    /// The frame's first segment and its sync window, at the current period.
    fn layout(i: &mut Img) {
        let segs = i.mode.frame(i.frame);
        i.seg = 0;
        i.seg_start = 0.0;
        i.seg_end = segs[0].us() as f32 * i.per_us;
        let (at, len) = i.mode.sync();
        let w = (len as f32 / 2.0).min(5000.0);
        i.win = ((at as f32 - w) * i.per_us, (at as f32 + len as f32 + w) * i.per_us);
        i.sync_n = 0;
        i.sync_sum = 0.0;
        i.sep = (0.0, 0);
    }

    fn pixel(&mut self, f: f32, sink: &mut impl Sink) {
        let Some(i) = self.img.as_mut() else { return };
        if let Some(run) = i.hunt {
            // a forced mode: the first sync places the frames; a lost lock (SSTV-2.7): the next sync places them
            // again, at the frame the time since says
            if let Some((frame, due)) = i.lost {
                if self.n.wrapping_sub(due) as f32 > 12.0 * i.period {
                    // SSTV-2.4: 12 frames' time without a sync: the signal went
                    self.last = Some((i.mode, i.mode.lines_of(frame.saturating_sub(1)).end, false));
                    self.img = None;
                    sink.end(false);
                    return;
                }
            }
            let (at, len) = i.mode.sync();
            let low = is_sync(f);
            if low {
                i.hunt = Some(run + 1);
            } else if run as f32 >= 0.7 * len as f32 * i.per_us {
                let centre = self.n as f32 - run as f32 / 2.0;
                // the start of the frame this sync belongs to
                let this = centre - (at as f32 + len as f32 / 2.0) * i.per_us;
                let mut start = this + i.period;
                if let Some((frame, due)) = i.lost.take() {
                    // frames since the one due: this sync's frame, then the next one is decoded
                    let since = (this - due as f32) / i.period;
                    let k = if since > -0.5 { (since + 0.5) as u16 } else { 0 };
                    i.frame = frame.saturating_add(k).saturating_add(1);
                    if i.frame >= i.mode.frames {
                        self.last = Some((i.mode, i.mode.lines_of(i.mode.frames - 1).end, false));
                        self.img = None;
                        sink.end(false);
                        return;
                    }
                    if k == 0 && since < -0.5 {
                        start = this; // a slip back: the sync is the due frame's own
                        i.frame = frame;
                    }
                    i.missed = 0;
                    // The slant fitted before the slip is kept only while it holds: a lock lost again before
                    // its own syncs were fitted had the wrong one (a slip among a picture's first syncs reads
                    // as slant, up to a percent; kept, it walked every new lock out of the sync window in two
                    // frames, short of the three a fit needs, for the rest of the picture: ferrite#173).
                    if i.fit.n < FIT_MIN {
                        i.period = i.mode.frame_us() as f32 * self.rate as f32 / 1e6;
                        i.per_us = self.rate as f32 / 1e6;
                    }
                }
                // the sync times are counted from the new start: the points fitted before it aren't its
                i.fit = Fit::default();
                (i.start, i.frac, i.t0, i.hunt) = (start as u32, start - (start as u32) as f32, start as u32, None);
                Self::layout(i);
                self.acc.clear(i.mode.layout);
            } else {
                i.hunt = Some(0);
            }
            return;
        }
        let d = self.n.wrapping_sub(i.start) as i32;
        if d < 0 && d > -(1 << 30) {
            return; // before the frame (the VIS's stop bit)
        }
        let rel = d as f32 - i.frac;
        if rel < 0.0 {
            return;
        }
        if rel >= i.period {
            return self.end_frame(sink);
        }
        let segs = i.mode.frame(i.frame);
        while rel >= i.seg_end && i.seg + 1 < segs.len() {
            i.seg += 1;
            i.seg_start = i.seg_end;
            i.seg_end += segs[i.seg].us() as f32 * i.per_us;
        }
        if i.mode.layout == Layout::Robot && i.seg == 3 {
            i.sep = (i.sep.0 + f, i.sep.1 + 1);
        }
        if let Seg::Scan(ch, _) = segs[i.seg] {
            let x = ((rel - i.seg_start) / (i.seg_end - i.seg_start) * WIDTH as f32) as usize;
            let next = segs.get(i.seg + 1).or_else(|| i.mode.frame(i.frame.wrapping_add(1)).first());
            let into_tone = matches!(next, Some(Seg::Tone(..)));
            let guarded = into_tone && rel >= i.seg_end - SYNC_GUARD_US * i.per_us;
            if x < WIDTH && !guarded {
                let s = slot(ch);
                self.acc.add(s, x, level(f));
            }
        }
        // a mode picked by hand, before it is locked, takes only a true sync (noise reads low); after that, anything
        // below black, which keeps a noisy sync
        let sync = if i.forced && i.fit.n < 2.0 { is_sync(f) } else { f < (SYNC_HZ + BLACK_HZ) as f32 / 2.0 };
        if rel >= i.win.0 && rel < i.win.1 && sync {
            i.sync_n += 1;
            i.sync_sum += rel;
        }
    }

    fn end_frame(&mut self, sink: &mut impl Sink) {
        let Some(mut i) = self.img.take() else { return };
        let (at, len) = i.mode.sync();
        let nominal = i.mode.frame_us() as f32 * self.rate as f32 / 1e6;
        // the frame's start, samples from t0 (it can be before t0 after a Robot 36 recount)
        let rel_start = i.start.wrapping_sub(i.t0) as i32 as f32 + i.frac;
        // the sync's centre, if most of it was seen: its deviation from the nominal period goes into the fit
        if i.sync_n as f32 >= 0.6 * len as f32 * i.per_us {
            let x = i.frame as f32;
            let y = rel_start + i.sync_sum / i.sync_n as f32 - nominal * x;
            // a point far off the fit (noise in the window) is left out
            let (b, a) = i.fit.line();
            if i.fit.n < 4.0 || crate::math::abs(y - (a + b * x)) < 0.02 * nominal {
                i.fit.add(x, y);
                i.missed = 0;
            } else {
                i.missed += 1;
            }
        } else {
            i.missed += 1;
        }
        // Robot 36: two frames in a row whose separator says the other parity: the count is a frame out (a forced
        // start, or a missed frame); move it on and fit again (the line's constant takes up the offset)
        if i.mode.layout == Layout::Robot && i.sep.1 > 0 {
            let m = i.sep.0 / i.sep.1 as f32;
            let odd = m > LEADER_HZ as f32;
            if crate::math::abs(m - LEADER_HZ as f32) > 200.0 && odd != (i.frame % 2 == 1) {
                i.sep_bad += 1;
                if i.sep_bad >= 2 && i.frame + 1 < i.mode.frames {
                    i.frame += 1;
                    i.fit = Fit::default();
                    i.sep_bad = 0;
                }
            } else {
                i.sep_bad = 0;
            }
        }
        if !(i.forced && i.fit.n < 2.0) {
            self.emit(&i, sink);
        }
        let next = i.frame + 1;
        // a forced mode's lock that keeps missing (Scottie's starting sync taken for a frame's): hunt again. Its
        // frames are counted from the first sync found, so the count goes on from here.
        if i.forced && i.missed >= 3 && i.fit.n < 4.0 && next < i.mode.frames {
            (i.frame, i.hunt, i.missed) = (next, Some(0), 0);
            Self::layout(&mut i);
            self.acc.clear(i.mode.layout);
            self.img = Some(i);
            return;
        }
        // SSTV-2.7: the timing known and its syncs missed: a slip (lost samples, a fade); look for the next sync
        // anywhere instead of where the old timing says. The timing is known from four fitted syncs, or, before
        // them, from the header (ferrite#173: a slip in a picture's first three frames went the forced mode's way
        // above, which kept the fit's points from before the slip against a new origin and counted no frame for
        // the time lost: lines many frames apart, every later line a few frames early, no end at the last line).
        let known = i.fit.n >= 4.0 || !i.forced && i.missed >= 3;
        if i.missed >= RESYNC_MISSES && known && next < i.mode.frames {
            let due = i.start.wrapping_add((i.frac + i.period) as u32);
            (i.lost, i.hunt, i.missed) = (Some((next, due)), Some(0), RESYNC_MISSES.max(3));
            self.acc.clear(i.mode.layout);
            self.img = Some(i);
            return;
        }
        if next >= i.mode.frames || i.missed >= 12 { // SSTV-2.4: 12 frames in a row without a sync
            self.last = Some((i.mode, i.mode.lines_of(i.frame).end, next >= i.mode.frames));
            sink.end(next >= i.mode.frames);
            return;
        }
        // where the next frame starts: from the fit, or one period on
        let centre = (at as f32 + len as f32 / 2.0) * self.rate as f32 / 1e6;
        let rel_next = if i.fit.n >= FIT_MIN {
            let (mut b, a) = i.fit.line();
            if crate::math::abs(b) > 0.015 * nominal {
                b = 0.0;
            }
            let period = nominal + b;
            i.period = period;
            i.per_us = period / i.mode.frame_us() as f32;
            nominal * next as f32 + a + b * next as f32 - centre * period / nominal
        } else if i.fit.n >= 1.0 {
            // too few to fit: the point seen, at the period already known (nominal at first; after a resync the
            // slant fitted before it, SSTV-2.7)
            let b = i.period - nominal;
            let a = i.fit.my - b * i.fit.mx;
            nominal * next as f32 + a + b * next as f32 - centre * i.period / nominal
        } else {
            rel_start + i.period
        };
        let whole = libm_floor(rel_next);
        i.frame = next;
        i.start = i.t0.wrapping_add(whole as i32 as u32);
        i.frac = rel_next - whole;
        Self::layout(&mut i);
        self.acc.clear(i.mode.layout);
        self.img = Some(i);
    }

    /// The frame's lines out. Its sums become its levels where they are (every way on from here clears them).
    fn emit(&mut self, i: &Img, sink: &mut impl Sink) {
        let layout = i.mode.layout;
        for s in 0..if layout == Layout::Robot { KEEP } else { 4 } {
            self.acc.levels(s);
        }
        let [c0, c1, c2, c3] = &mut self.acc.0;
        let mut px = [0u16; WIDTH];
        let f = i.frame;
        match layout {
            Layout::Rgb => {
                for x in 0..WIDTH {
                    px[x] = rgb565(c0[x] as u8, c1[x] as u8, c2[x] as u8);
                }
                sink.line(f, &px);
            }
            Layout::Robot if f.is_multiple_of(2) => {
                for x in 0..WIDTH {
                    c3[x] = c0[x] << 8 | c1[x];
                }
            }
            Layout::Robot => {
                for y in [f - 1, f] {
                    for x in 0..WIDTH {
                        let luma = if y == f { c0[x] } else { c3[x] >> 8 };
                        let (r, g, b) = to_rgb(luma as u8, c3[x] as u8, c2[x] as u8);
                        px[x] = rgb565(r, g, b);
                    }
                    sink.line(y, &px);
                }
            }
            Layout::Pd => {
                let lines = i.mode.lines_of(f);
                let one = lines.len() == 1;
                for y in lines.clone() {
                    for x in 0..WIDTH {
                        let luma = if one {
                            (c0[x] + c3[x]) / 2
                        } else if y == lines.start {
                            c0[x]
                        } else {
                            c3[x]
                        };
                        let (r, g, b) = to_rgb(luma as u8, c1[x] as u8, c2[x] as u8);
                        px[x] = rgb565(r, g, b);
                    }
                    sink.line(y, &px);
                }
            }
        }
    }
}

/// floor for f32 without libm.
fn libm_floor(x: f32) -> f32 {
    let t = x as i32 as f32;
    if t > x { t - 1.0 } else { t }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mode::{Seg, MODES};

    /// SSTV-2.2: at 24 kHz a pixel's samples, the widest slant (1.5 %) with them, fit an [`Acc`]'s count and sum.
    #[test]
    fn a_pixel_fits_its_sum() {
        for m in MODES {
            for s in m.even.iter().chain(m.odd) {
                if let Seg::Scan(_, us) = *s {
                    let n = us as f32 * 1.015 * 0.024 / WIDTH as f32;
                    assert!(n + 1.0 < COUNT as f32, "{}: {n} samples a pixel", m.name);
                }
            }
        }
        let mut a = Acc([[0; WIDTH]; 4]);
        for _ in 0..40 {
            a.add(1, 7, 255);
        }
        for v in [10, 20, 31] {
            a.add(1, 9, v);
        }
        a.levels(1);
        assert_eq!((a.0[1][0], a.0[1][7], a.0[1][8], a.0[1][9], a.0[1][319]), (255, 255, 255, 20, 20));
    }
}
