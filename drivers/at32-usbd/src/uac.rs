//! The RM-08's USB sound card (USB Audio Class 1, LINK-78): 16 kHz mono 16-bit each way. This is the sample path, with
//! no registers in it (here rather than in ferrite-core so the RT-950 Pro's build never sees it); the descriptors and
//! endpoints are [`crate::desc`]'s and [`crate::device`]'s, the glue the RM-08's link task's.
//!
//! - **Radio to PC** (the receive audio the decoders hear, PA2 through ADC1): the DSP task's 24 kHz decoder samples
//!   (`ferrite_core::audio::Decim`'s output, already low-passed to about 5 kHz) are taken to 16 kHz by [`To16k`] (2:3: each
//!   third input passed through, a cubic half-band point between the other two), scaled by the stream's
//!   gain (LINK-13.8's `ferrite_core::rxlevel::Agc`), silent while nothing is heard, and queued in a [`Ring`] the USB
//!   interrupt empties one isochronous packet a millisecond.
//! - **Asynchronous** (the radio's sample clock is its crystal's, the host's frame clock its own): each packet carries
//!   15, 16 or 17 samples, chosen by [`Pacer`] from the ring's level, so over time the packets carry exactly what the
//!   ADC made. A host takes the varying size as UAC1's asynchronous source allows; no feedback endpoint is needed for
//!   an IN stream.
//! - **PC to radio** (LINK-13.2, the remote head's mic): every packet counted ([`OutStats`]); only while a remote
//!   key-up plays it ([`TxGate`]) are its samples queued, in a [`Ring`] of [`TX_RING`] (16 ms, 512 B) the DSP task
//!   empties into DAC1 through [`TxPlay`]: a [`TX_TARGET`] prebuffer (8 ms), a sample dropped or repeated now and
//!   then when the ring's level drifts from it (the endpoint is adaptive: the host's 16 kHz against the radio's
//!   crystal), 16 to 48 kHz by [`To48k`], the level scaled and clamped. Silence while the ring is short. Nothing
//!   here keys the transmitter: audio arriving never does (no VOX from USB); keying is the link's `KEY` alone.

use core::sync::atomic::{AtomicU16, AtomicU32, Ordering::*};

/// The stream's rate each way.
pub const RATE_HZ: u32 = 16_000;
/// Samples in a nominal 1 ms packet.
pub const FRAME: usize = (RATE_HZ / 1000) as usize;
/// The most samples a packet carries (the endpoints' wMaxPacketSize is twice this).
pub const MAX_FRAME: usize = FRAME + 1;
/// Bytes in the largest packet.
pub const MAX_PACKET: usize = 2 * MAX_FRAME;
const _: () = assert!(MAX_PACKET == crate::desc::AUDIO_PACKET);

/// 24 kHz to 16 kHz: of each three inputs, the first is an output, and the point halfway between the second and third
/// another, interpolated from the four inputs around it (a cubic half-band step, taps -1 9 9 -1 over 16; 0.5 dB
/// down at 5 kHz where a plain mean of the two is 2 dB down and leaves an image). One input of delay.
/// Never -32768: a receiver may use 0x8000 to mark an empty slot (the remote head does), so the stream never sends it.
#[derive(Debug, Clone, Copy, Default)]
pub struct To16k {
    phase: u8,
    h: [i16; 4],
}

impl To16k {
    pub const fn new() -> Self {
        To16k { phase: 0, h: [0; 4] }
    }

    pub fn push(&mut self, x: i16, mut out: impl FnMut(i16)) {
        self.h = [self.h[1], self.h[2], self.h[3], x];
        let [a, b, c, d] = self.h.map(|v| v as i32);
        match self.phase {
            // halfway between the inputs two and one back (the last triple's second and third)
            0 => out(((9 * (b + c) - a - d + 8) >> 4).clamp(-32767, 32767) as i16),
            // the input one back (this triple's first)
            1 => out(self.h[2]),
            _ => {}
        }
        self.phase = (self.phase + 1) % 3;
    }
}

/// Samples between one producer (the DSP task) and one consumer (the USB interrupt), lock free: each side moves only
/// its own index. `N` a power of two. Full: the newest are dropped (counted); empty: the consumer gets silence.
pub struct Ring<const N: usize> {
    buf: [AtomicU16; N],
    head: AtomicU32,
    tail: AtomicU32,
    /// Samples the producer found no room for.
    pub dropped: AtomicU32,
    /// Samples the consumer wanted and didn't find (sent as silence).
    pub short: AtomicU32,
}

impl<const N: usize> Default for Ring<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Ring<N> {
    const OK: () = assert!(N.is_power_of_two());

    pub const fn new() -> Self {
        #[allow(clippy::let_unit_value)]
        let _ = Self::OK;
        Ring {
            buf: [const { AtomicU16::new(0) }; N],
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            dropped: AtomicU32::new(0),
            short: AtomicU32::new(0),
        }
    }

    /// Samples waiting.
    pub fn level(&self) -> usize {
        self.head.load(Acquire).wrapping_sub(self.tail.load(Acquire)) as usize
    }

    /// The producer's side.
    pub fn push(&self, x: i16) {
        let h = self.head.load(Relaxed);
        if h.wrapping_sub(self.tail.load(Acquire)) as usize >= N {
            self.dropped.fetch_add(1, Relaxed);
            return;
        }
        self.buf[h as usize % N].store(x as u16, Relaxed);
        self.head.store(h.wrapping_add(1), Release);
    }

    /// The consumer's side: the next sample, or `None`.
    pub fn pop(&self) -> Option<i16> {
        let t = self.tail.load(Relaxed);
        if t == self.head.load(Acquire) {
            return None;
        }
        let x = self.buf[t as usize % N].load(Relaxed) as i16;
        self.tail.store(t.wrapping_add(1), Release);
        Some(x)
    }

    /// The consumer's side: everything waiting dropped (a stream starting).
    pub fn clear(&self) {
        self.tail.store(self.head.load(Acquire), Release);
    }
}

/// The DSP task's samples come eight milliseconds at a time (128 at 16 kHz); the interrupt takes about 16 each
/// millisecond. The ring is kept near this level, so it neither runs dry before the next block nor fills.
pub const TARGET: usize = 192;
/// The ring's size: 64 ms.
pub const RING: usize = 1024;

/// How many samples each packet carries: [`FRAME`] at the [`TARGET`] level, one more or one fewer as the level's
/// average (taken over about 64 packets, so the eight-millisecond saw tooth of the DSP task's blocks averages out)
/// sits above or below it. Until the ring first reaches [`TARGET`] (a stream starting) packets carry silence.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pacer {
    /// The level's average, x64.
    avg: u32,
    primed: bool,
}

impl Pacer {
    pub const fn new() -> Self {
        Pacer { avg: (TARGET as u32) << 6, primed: false }
    }

    /// The samples the next packet carries from the ring (0 while not primed: send [`FRAME`] of silence), given the
    /// ring's level now.
    pub fn next(&mut self, level: usize) -> usize {
        if !self.primed {
            if level < TARGET {
                return 0;
            }
            self.primed = true;
        }
        self.avg = self.avg - (self.avg >> 6) + level as u32;
        let a = (self.avg >> 6) as usize;
        if a > TARGET + FRAME {
            MAX_FRAME
        } else if a + FRAME < TARGET {
            FRAME - 1
        } else {
            FRAME
        }
    }
}

/// One IN packet: up to [`MAX_FRAME`] samples, little-endian, from `ring` as `pacer` says. Its length in bytes.
pub fn fill<const N: usize>(ring: &Ring<N>, pacer: &mut Pacer, out: &mut [u8; MAX_PACKET]) -> usize {
    let n = pacer.next(ring.level());
    let take = if n == 0 { FRAME } else { n };
    for i in 0..take {
        let x = if n == 0 {
            0
        } else {
            ring.pop().unwrap_or_else(|| {
                ring.short.fetch_add(1, Relaxed);
                0
            })
        };
        out[2 * i..2 * i + 2].copy_from_slice(&x.to_le_bytes());
    }
    2 * take
}

/// What came from the PC (LINK-13.2: every packet counted, whether a key-up plays it or not): packets, bytes and the
/// loudest sample of the last packet, for a readback.
pub struct OutStats {
    pub packets: AtomicU32,
    pub bytes: AtomicU32,
    pub peak: AtomicU16,
}

impl Default for OutStats {
    fn default() -> Self {
        Self::new()
    }
}

impl OutStats {
    pub const fn new() -> Self {
        OutStats { packets: AtomicU32::new(0), bytes: AtomicU32::new(0), peak: AtomicU16::new(0) }
    }

    /// One OUT packet (16-bit little-endian samples).
    pub fn packet(&self, b: &[u8]) {
        self.packets.fetch_add(1, Relaxed);
        self.bytes.fetch_add(b.len() as u32, Relaxed);
        let p = b.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c).unsigned_abs()).max().unwrap_or(0);
        self.peak.store(p, Relaxed);
    }
}

// ---- PC to radio: the remote head's mic into the transmitter (LINK-13.2) ----

/// The transmit ring's size: 256 samples, 16 ms at 16 kHz (512 B of RAM: the RM-08's stack is short; issue #521).
pub const TX_RING: usize = 256;
/// The level the transmit ring is kept near: 128 samples, 8 ms. Playing starts (and starts again after running
/// dry) only once this much is queued, so the host's packets, a millisecond apart and sometimes bunched, never
/// leave the DAC short while the DSP task takes 43 at a time (a 2.7 ms half at 48 kHz).
pub const TX_TARGET: usize = 128;
/// How far the level's average may drift from [`TX_TARGET`] before a sample is dropped or repeated: 2 ms.
const TX_SLACK: usize = 32;
/// At most one sample dropped or repeated in this many inputs (8 ms): 0.8 %, far more than two crystals differ by,
/// and rare enough not to be heard.
const TX_EVERY: u16 = 128;

/// 16 kHz to 48 kHz: three outputs per input, the input itself and the points a third and two thirds of the way to
/// the next, each from the four inputs around it (4-point Lagrange: taps -5 60 30 -4 over 81, and their mirror,
/// here in Q8). Two inputs of delay (125 us). Smooth enough that the images (above 13 kHz for voice) are well down,
/// and the transmitter's own audio filters take the rest.
#[derive(Debug, Clone, Copy, Default)]
pub struct To48k {
    h: [i16; 4],
}

impl To48k {
    pub const fn new() -> Self {
        To48k { h: [0; 4] }
    }

    /// One 16 kHz input in; three 48 kHz outputs, two inputs late.
    pub fn push(&mut self, x: i16) -> [i16; 3] {
        self.h = [self.h[1], self.h[2], self.h[3], x];
        let [a, b, c, d] = self.h.map(|v| v as i32);
        let at = |w: [i32; 4]| ((w[0] * a + w[1] * b + w[2] * c + w[3] * d + 128) >> 8).clamp(-32767, 32767) as i16;
        [self.h[1].max(-32767), at([-16, 190, 95, -13]), at([-13, 95, 190, -16])]
    }
}

/// The OUT stream's way into the transmit ring: its samples are queued only between [`TxGate::start`] and
/// [`TxGate::stop`] (the DSP task's playback during a remote key-up); otherwise they are dropped, so nothing the
/// host sends at other times ever reaches the DAC, nor waits to be played at the next key-up.
pub struct TxGate {
    on: core::sync::atomic::AtomicBool,
}

impl Default for TxGate {
    fn default() -> Self {
        Self::new()
    }
}

impl TxGate {
    pub const fn new() -> Self {
        TxGate { on: core::sync::atomic::AtomicBool::new(false) }
    }

    /// The consumer's side, before its first [`TxPlay::next`]: the ring emptied, then the gate opened.
    pub fn start<const N: usize>(&self, ring: &Ring<N>) {
        ring.clear();
        self.on.store(true, Release);
    }

    /// The consumer's side: the gate shut (what is still queued is never played: the next start empties it).
    pub fn stop(&self) {
        self.on.store(false, Release);
    }

    pub fn is_on(&self) -> bool {
        self.on.load(Acquire)
    }

    /// The producer's side (the USB interrupt): one OUT packet, 16-bit little-endian samples, queued if open.
    pub fn packet<const N: usize>(&self, ring: &Ring<N>, b: &[u8]) {
        if !self.is_on() {
            return;
        }
        for c in b.as_chunks::<2>().0 {
            ring.push(i16::from_le_bytes(*c));
        }
    }
}

/// The DSP task's side of the transmit ring: one 48 kHz sample at a time for DAC1. Silence until the ring first
/// holds [`TX_TARGET`] (the prebuffer), and again from the moment it runs dry until it holds that much again (an
/// underrun never plays stale or partial audio); a sample dropped or repeated when the level's average (over about
/// 16 ms) sits [`TX_SLACK`] off the target, at most one each [`TX_EVERY`] inputs. Each input is scaled by `gain`
/// (Q15) and every output clamped to +-`peak`.
#[derive(Debug, Clone, Copy)]
pub struct TxPlay {
    up: To48k,
    out: [i16; 3],
    at: u8,
    primed: bool,
    /// The level's average, x256.
    avg: u32,
    since: u16,
    last: i16,
    gain: i32,
    peak: i16,
    /// Samples dropped and repeated for the drift; times the ring ran dry while playing.
    pub dropped: u16,
    pub repeated: u16,
    pub dry: u16,
}

impl TxPlay {
    pub const fn new(gain: i32, peak: i16) -> Self {
        TxPlay { up: To48k::new(), out: [0; 3], at: 3, primed: false, avg: 0, since: 0, last: 0, gain, peak, dropped: 0, repeated: 0, dry: 0 }
    }

    /// The next 48 kHz sample, full scale 32767 (at most `peak`).
    pub fn next<const N: usize>(&mut self, ring: &Ring<N>) -> i16 {
        if self.at >= 3 {
            let x = self.input(ring);
            self.out = self.up.push(x);
            self.at = 0;
        }
        let y = self.out[self.at as usize];
        self.at += 1;
        y.clamp(-self.peak, self.peak)
    }

    /// The next 16 kHz input, scaled: 0 while not primed.
    fn input<const N: usize>(&mut self, ring: &Ring<N>) -> i16 {
        let level = ring.level();
        if !self.primed {
            if level < TX_TARGET {
                return 0;
            }
            (self.primed, self.avg, self.since) = (true, (TX_TARGET as u32) << 8, 0);
        }
        self.avg = self.avg - (self.avg >> 8) + level as u32;
        self.since = self.since.saturating_add(1);
        if self.since >= TX_EVERY {
            let a = (self.avg >> 8) as usize;
            if a > TX_TARGET + TX_SLACK && level > 1 {
                let _ = ring.pop(); // the host runs fast: one dropped
                (self.since, self.dropped) = (0, self.dropped.wrapping_add(1));
            } else if a + TX_SLACK < TX_TARGET {
                (self.since, self.repeated) = (0, self.repeated.wrapping_add(1));
                return self.last; // the host runs slow: the last one again
            }
        }
        match ring.pop() {
            Some(x) => {
                self.last = ((x as i32 * self.gain) >> 15).clamp(-32767, 32767) as i16;
                self.last
            }
            None => {
                ring.short.fetch_add(1, Relaxed);
                (self.primed, self.last, self.dry) = (false, 0, self.dry.wrapping_add(1));
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_thirds_the_rate_and_the_shape_kept() {
        let mut r = To16k::new();
        let mut out = Vec::new();
        for i in 0..2400 {
            // a 1 kHz sine at 24 kHz
            let x = (10_000.0 * (2.0 * core::f64::consts::PI * 1000.0 * i as f64 / 24_000.0).sin()) as i16;
            r.push(x, |y| out.push(y));
        }
        assert_eq!(out.len(), 1600);
        // compared with the same sine at 16 kHz (one input late: output k is at input 1.5 (k - 1)): within the
        // interpolation's error
        let worst = out
            .iter()
            .enumerate()
            .skip(4)
            .map(|(k, &y)| {
                let t = 1.5 * (k as f64 - 1.0);
                (y as f64 - 10_000.0 * (2.0 * core::f64::consts::PI * 1000.0 * t / 24_000.0).sin()).abs()
            })
            .fold(0.0, f64::max);
        assert!(worst < 20.0, "{worst}");
        // a 5 kHz tone (the decoders' top) keeps its level on the in-between points
        let mut r = To16k::new();
        let mut out = Vec::new();
        for i in 0..2400 {
            let x = (10_000.0 * (2.0 * core::f64::consts::PI * 5000.0 * i as f64 / 24_000.0).sin()) as i16;
            r.push(x, |y| out.push(y));
        }
        let worst = out
            .iter()
            .enumerate()
            .skip(4)
            .map(|(k, &y)| {
                let t = 1.5 * (k as f64 - 1.0);
                (y as f64 - 10_000.0 * (2.0 * core::f64::consts::PI * 5000.0 * t / 24_000.0).sin()).abs()
            })
            .fold(0.0, f64::max);
        assert!(worst < 700.0, "{worst}"); // the mean was 2,100 off
        let mut dc = To16k::new();
        let mut d = Vec::new();
        for _ in 0..12 {
            dc.push(-1234, |y| d.push(y));
        }
        assert_eq!(d.len(), 8);
        assert_eq!(d[2..], [-1234; 6]);
    }

    #[test]
    fn ring_in_order_drops_the_newest_and_counts() {
        let r = Ring::<8>::new();
        assert_eq!(r.pop(), None);
        for i in 0..10 {
            r.push(i);
        }
        assert_eq!(r.level(), 8);
        assert_eq!(r.dropped.load(Relaxed), 2);
        assert_eq!((0..8).map(|_| r.pop().unwrap()).collect::<Vec<_>>(), (0..8).collect::<Vec<i16>>());
        r.push(-5);
        r.clear();
        assert_eq!(r.level(), 0);
    }

    /// The DSP task's 128 samples each 8 ms against a host taking a packet each ms, with the radio's clock 0.1 %
    /// fast or slow: the ring settles near its target, never empties nor fills, and the packets carry it all.
    #[test]
    fn the_pacer_follows_either_clock() {
        for ppm in [-1000i64, 0, 1000] {
            let ring = Ring::<RING>::new();
            let mut p = Pacer::new();
            let (mut made, mut sent_samples, mut silent) = (0i64, 0usize, 0usize);
            let mut pkt = [0u8; MAX_PACKET];
            let mut lo = usize::MAX;
            let mut hi = 0;
            for ms in 0..60_000i64 {
                // samples the radio has made by now, in blocks of 128
                let due = (ms * 16 * (1_000_000 + ppm) / 1_000_000) / 128 * 128;
                while made < due {
                    ring.push(1);
                    made += 1;
                }
                let n = fill(&ring, &mut p, &mut pkt) / 2;
                if pkt[..2 * n].iter().all(|&b| b == 0) {
                    silent += 1;
                } else {
                    sent_samples += n;
                }
                if ms > 5_000 {
                    lo = lo.min(ring.level());
                    hi = hi.max(ring.level());
                }
            }
            assert_eq!(ring.short.load(Relaxed), 0, "{ppm}: ran dry");
            assert_eq!(ring.dropped.load(Relaxed), 0, "{ppm}: overflowed");
            assert!(lo > 16 && hi < RING - 16, "{ppm}: {lo}..{hi}");
            assert!(silent < 30, "{ppm}: {silent} silent packets while priming");
            assert!((made as usize - sent_samples) < RING, "{ppm}");
        }
    }

    #[test]
    fn out_stats() {
        let s = OutStats::new();
        s.packet(&[0x10, 0x00, 0x00, 0x80]);
        assert_eq!(s.packets.load(Relaxed), 1);
        assert_eq!(s.bytes.load(Relaxed), 4);
        assert_eq!(s.peak.load(Relaxed), 32768);
    }

    fn sine(hz: f64, rate: f64, amp: f64, i: usize) -> f64 {
        amp * (2.0 * core::f64::consts::PI * hz * i as f64 / rate).sin()
    }

    /// LINK-13.2: three times the rate, the shape kept (two inputs late: output k is at input k / 3 - 2).
    #[test]
    fn to48k_three_times_the_rate_and_the_shape_kept() {
        for (hz, bound) in [(300.0, 10.0), (1000.0, 40.0), (3000.0, 600.0)] {
            let mut u = To48k::new();
            let mut out = Vec::new();
            for i in 0..1600 {
                out.extend(u.push(sine(hz, 16_000.0, 10_000.0, i) as i16));
            }
            assert_eq!(out.len(), 4800);
            let worst = out
                .iter()
                .enumerate()
                .skip(12)
                .map(|(k, &y)| (y as f64 - 10_000.0 * (2.0 * core::f64::consts::PI * hz * (k as f64 / 3.0 - 2.0) / 16_000.0).sin()).abs())
                .fold(0.0, f64::max);
            assert!(worst < bound, "{hz} Hz: {worst}");
        }
        // DC through unchanged; full scale never past 32767
        let mut u = To48k::new();
        let mut d = Vec::new();
        for _ in 0..8 {
            d.extend(u.push(-1234));
        }
        assert_eq!(d[12..], [-1234; 12]);
        let mut u = To48k::new();
        for x in [32767, -32768, 32767, -32768, 32767, -32768] {
            assert!(u.push(x).iter().all(|&y| y != i16::MIN));
        }
    }

    /// LINK-13.2: the OUT stream reaches the ring only while the gate is open (a remote key-up playing); what came
    /// before is never played, nor what is left when it shuts.
    #[test]
    fn tx_gate_passes_only_while_open() {
        let ring = Ring::<TX_RING>::new();
        let gate = TxGate::new();
        let pkt: Vec<u8> = (1..=16i16).flat_map(|x| x.to_le_bytes()).collect();
        gate.packet(&ring, &pkt);
        assert_eq!(ring.level(), 0, "closed: dropped");
        gate.start(&ring);
        gate.packet(&ring, &pkt);
        assert_eq!(ring.level(), 16);
        assert_eq!(ring.pop(), Some(1));
        gate.stop();
        gate.packet(&ring, &pkt);
        assert_eq!(ring.level(), 15, "shut: nothing more");
        gate.start(&ring);
        assert_eq!(ring.level(), 0, "a start empties what was left");
    }

    /// LINK-13.2: silence until the prebuffer is in; silence (never stale or partial audio) from an underrun until
    /// it is in again; the level scaled and clamped.
    #[test]
    fn tx_play_prebuffers_and_is_silent_on_underrun() {
        let ring = Ring::<TX_RING>::new();
        let mut p = TxPlay::new(32767, 4000);
        for _ in 0..TX_TARGET - 1 {
            ring.push(20_000);
        }
        assert!((0..300).all(|_| p.next(&ring) == 0), "short of the prebuffer: silence");
        assert_eq!(ring.level(), TX_TARGET - 1, "nothing taken");
        ring.push(20_000);
        let played: Vec<i16> = (0..3 * TX_TARGET).map(|_| p.next(&ring)).collect();
        assert!(played.iter().all(|&y| y.abs() <= 4000), "clamped to the peak");
        assert!(played.contains(&4000));
        // the ring now dry: silence, counted, and it stays silent until the prebuffer is in again
        let after: Vec<i16> = (0..60).map(|_| p.next(&ring)).collect();
        assert!(after[after.len() - 30..].iter().all(|&y| y == 0), "{after:?}");
        assert_eq!(p.dry, 1);
        for _ in 0..TX_TARGET / 2 {
            ring.push(1000);
        }
        assert!((0..300).all(|_| p.next(&ring) == 0), "half the prebuffer: still silent");
        for _ in 0..TX_TARGET / 2 {
            ring.push(1000);
        }
        let back: Vec<i16> = (0..60).map(|_| p.next(&ring)).collect();
        assert_eq!(back[back.len() - 1], 999, "unity gain (32767 / 32768): the samples as sent");
        // gain: half
        let ring = Ring::<TX_RING>::new();
        let mut p = TxPlay::new(16384, 32767);
        for _ in 0..TX_TARGET {
            ring.push(-8000);
        }
        let y: Vec<i16> = (0..30).map(|_| p.next(&ring)).collect();
        assert_eq!(y[y.len() - 1], -4000);
    }

    /// LINK-13.2: the host's 1 ms packets of 16 against the DSP task's 128-sample halves at 48 kHz, the host's clock
    /// 0.1 % fast or slow, or exact: the ring settles near its target and never runs dry nor fills after the
    /// prebuffer, by dropping or repeating a sample now and then (none at all when the clocks agree).
    #[test]
    fn tx_play_follows_either_clock() {
        for ppm in [-1000i64, 0, 1000] {
            let ring = Ring::<TX_RING>::new();
            let gate = TxGate::new();
            gate.start(&ring);
            let mut p = TxPlay::new(32767, 32767);
            let pkt: Vec<u8> = (0..16).flat_map(|_| 100i16.to_le_bytes()).collect();
            let (mut sent, mut dac) = (0i64, 0i64);
            let (mut lo, mut hi) = (usize::MAX, 0);
            // 60 s in steps of 1/3 ms (16 samples at 48 kHz): the host's packets each of its ms, the DAC's halves of 128
            for step in 0..180_000i64 {
                let host_ms = step * (1_000_000 + ppm) / 3_000_000;
                while sent < host_ms {
                    gate.packet(&ring, &pkt);
                    sent += 1;
                }
                let due = step * 16 / 128 * 128;
                while dac < due {
                    p.next(&ring);
                    dac += 1;
                }
                if step > 15_000 {
                    lo = lo.min(ring.level());
                    hi = hi.max(ring.level());
                }
            }
            assert_eq!(p.dry, 0, "{ppm}: ran dry");
            assert_eq!(ring.dropped.load(Relaxed), 0, "{ppm}: overflowed");
            assert!(lo > 32 && hi < TX_RING - 32, "{ppm}: {lo}..{hi}");
            if ppm == 0 {
                assert_eq!((p.dropped, p.repeated), (0, 0));
            } else {
                // 0.1 % of the 960,000 inputs is 960 samples to take up
                let n = if ppm > 0 { p.dropped } else { p.repeated };
                assert!((700..1300).contains(&n), "{ppm}: {} dropped, {} repeated", p.dropped, p.repeated);
            }
        }
    }
}
