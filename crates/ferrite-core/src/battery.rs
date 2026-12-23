//! The battery percentage (PWR-22): this radio's calibrated gauge (0xF200, [`Gauge`], PWR-20) as the
//! knots of a 2S Li-ion curve, read through a slow average that holds while keyed and briefly after (the pack sags
//! under the PA); the number shown moves a point at a time, only past a deadband, and rises only on a sustained
//! increase (charging) at about a charge's pace, so it never jumps about (PWR-22.4). The warning and the cut-off
//! come from a few seconds' average, so they aren't slowed.
//!
//! The six thresholds (t0 the transmit cut-off .. t5 stock's full icon) keep the percentages a 2S Li-ion pack has
//! at stock's default voltages (6.2, 6.5, 6.8, 7.1, 7.3, 7.7 V), and 8.15 V is 100 % (a full pack at rest under the
//! receiver's load: the charger stops at 8.4 V, but the pack settles to about 8.15 V within minutes); between knots
//! the percentage is linear. So a radio whose calibration moved its thresholds moves its curve with them, about
//! 7.4 V reads half, and the icon's steps (stock's bars, [`bars`]) fall exactly on the thresholds.

use crate::txcal::Gauge;

/// The percentage at t0..t5, then at [`FULL_MV`].
pub const KNOT_PCT: [u8; 7] = [0, 5, 15, 30, 45, 65, 100];
/// A full 2S Li-ion pack at rest under the receiver's load, mV (Alex measured 8.14 V on a full charge, Oct 16, 2026;
/// decision 199). The charger's 8.4 V cut-off isn't where a full pack sits, so it would never read 100. 8.1 V until
/// 0.9.17: packs that weren't full read 100 (ferrite#658), so 8.15 V (decision 601), to be checked in the field.
pub const FULL_MV: u32 = 8150;
/// The reading for [`FULL_MV`] on the 12-bit PA1 scale (48.2 mV per step of the reading >> 4).
const FULL_RAW: u32 = FULL_MV * 160 / 482;
/// PWR-22.2: the 65 % knot (t5) sits at least this far below full: some calibrations (both our radios' factory
/// template, 0xAA: 8.19 V) put stock's full-icon threshold above where a full pack rests, which never read full.
pub const T5_BELOW_FULL_MV: u32 = 150;
/// A new reading is taken at most this often (the Radio task reads PA1 every 2 s).
pub const SAMPLE_MS: u32 = 2_000;
/// Held this long after an unkey: the pack recovers from the transmit sag.
pub const HOLD_MS: u32 = 10_000;
/// PWR-22: the slow average behind the shown percentage takes 1/[`SLOW_DIV`] of each reading's difference (about a
/// minute's time constant at one reading per 2 s): the pack's reading wanders by tens of millivolts with the
/// receiver's load (the speaker's amplifier, the screen light), and near full a point is about 11 mV.
pub const SLOW_DIV: u32 = 32;
/// PWR-22.4: the shown percentage moves only once the slow average's percentage is this many points away from it.
pub const DEADBAND: u8 = 2;
/// PWR-22.4: a fall starts once the slow average has been [`DEADBAND`] points below for this long, then goes on one
/// point per [`FALL_STEP_MS`] while it stays there.
pub const FALL_MS: u32 = 20_000;
pub const FALL_STEP_MS: u32 = 20_000;
/// PWR-22.4: a rise (charging: no charger detect is known on this board, and a charging pack reads the charger's
/// voltage, above where it would rest) starts once the slow average has been [`DEADBAND`] points above for this long,
/// then goes on one point per [`RISE_STEP_MS`], about a real charge's pace, so the number doesn't race to 100 on the
/// charger's 8.4 V.
pub const RISE_MS: u32 = 60_000;
pub const RISE_STEP_MS: u32 = 120_000;
/// PWR-22.3: for this long after the first reading, the shown level follows the few-second average both ways: the
/// first reading is taken under the power-up load (the screen, both chips starting, the boot sound's amplifier) and
/// reads low, and the slow rise then held it there (black, Oct 28, 2026: red at power-up at 51 %).
pub const SETTLE_MS: u32 = 15_000;

/// The percentage for a 12-bit PA1 reading on this gauge: 0 at or below the cut-off, 100 at 8.15 V and over.
pub fn percent(g: &Gauge, raw: u16) -> u8 {
    let raw = raw as u32;
    let mut x = [0u32; 7];
    for (i, t) in g.0[..6].iter().enumerate() {
        x[i] = (*t as u32) << 4;
    }
    x[5] = x[5].min((FULL_MV - T5_BELOW_FULL_MV) * 160 / 482);
    x[6] = FULL_RAW.max(x[5] + 16);
    if raw <= x[0] {
        return 0;
    }
    for i in 0..6 {
        if raw < x[i + 1] {
            let (p0, p1) = (KNOT_PCT[i] as u32, KNOT_PCT[i + 1] as u32);
            // a calibration with thresholds out of order gives a flat step, never a division by zero
            let span = x[i + 1].saturating_sub(x[i]).max(1);
            return (p0 + raw.saturating_sub(x[i]) * (p1 - p0) / span) as u8;
        }
    }
    100
}

/// The status bar icon's fill, 1-4 (SBAR-9): stock's bars, one step less at each threshold from t5 down to t2.
/// The percentages at the thresholds are the knots, so the icon steps where stock's does.
pub fn bars(pct: u8) -> u8 {
    match pct {
        p if p >= KNOT_PCT[5] => 4,
        p if p >= KNOT_PCT[4] => 3,
        p if p >= KNOT_PCT[3] => 2,
        _ => 1,
    }
}

/// SBAR-9.1, DISP-21: the battery's colour by its level, for the bar's icon and the LED heartbeat alike: 0 green
/// above 80 %, 1 yellow (amber) down to 31 %, 2 red at 30 % and below, or at the low warning or cut-off whatever
/// the percentage says (Alex, Oct 22, 2026; decision 239).
pub fn tier(pct: u8, low: bool) -> u8 {
    match pct {
        _ if low => 2,
        p if p > 80 => 0,
        p if p > 30 => 1,
        _ => 2,
    }
}

/// What the battery shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    /// The reading shown (12-bit PA1 scale, averaged).
    pub raw: u16,
    pub pct: u8,
    /// Below the second threshold: the warning (PWR-20).
    pub low: bool,
    /// Below the first: the transmit cut-off (PWR-20).
    pub cutoff: bool,
    /// PWR-22.3, SBAR-9.3: within the settling window after the first reading: `pct` still climbs from the low
    /// power-up reading, so the bar and the Status page show -- in its place (#658).
    pub settling: bool,
}

/// The averages and what they show; fed every UI pass with the latest PA1 reading.
#[derive(Clone, Copy, Debug, Default)]
pub struct Battery {
    /// The few seconds' average, x16 (fractions kept), None before the first reading: the warning and the cut-off.
    avg: Option<u32>,
    /// The slow average ([`SLOW_DIV`]), x256: the percentage.
    slow: u32,
    /// The percentage shown.
    pct: u8,
    last: u32,
    /// Readings wait until this time (keyed, then [`HOLD_MS`]).
    hold_until: Option<u32>,
    /// The way the shown percentage is waiting to move (+1 or -1), and when its next step is due.
    step: Option<(i8, u32)>,
    /// When the first reading came (PWR-22.3's settling window).
    first: Option<u32>,
    /// The settling window has passed: it comes once, not again when the ms clock wraps back onto `first` (49.7 days).
    settled: bool,
    /// 1 at the warning, 2 at the cut-off (PWR-20), from the few seconds' average.
    level: u8,
    /// Since when the few seconds' average has been above what `level` says.
    clear_since: Option<u32>,
}

/// `t` has come by `now` (wrapping ms).
fn due(t: u32, now: u32) -> bool {
    (now.wrapping_sub(t) as i32) >= 0
}

impl Battery {
    /// Takes the reading `raw` (0 = none yet) at `now` ms; `keyed` while any slot transmits.
    pub fn update(&mut self, g: &Gauge, raw: u16, now: u32, keyed: bool) -> Option<Shown> {
        if keyed {
            self.hold_until = Some(now.wrapping_add(HOLD_MS));
            self.step = None;
        }
        let held = self.hold_until.is_some_and(|t| !due(t, now));
        if !held {
            self.hold_until = None;
        }
        if raw != 0 && !held && (self.avg.is_none() || now.wrapping_sub(self.last) >= SAMPLE_MS) {
            self.last = now;
            self.first.get_or_insert(now);
            let settling = self.settling(now);
            let r = (raw as u32) << 4;
            // a few seconds' average: each reading moves it a third of the way (about 5 s at one per 2 s)
            let a = self.avg.map_or(r, |a| (2 * a + r) / 3);
            self.avg = Some(a);
            // the warning and the cut-off come at once, and go once the average has stayed above for RISE_MS (a
            // recovery after a load isn't a charge)
            let v = ((a + 8) >> 4) >> 4;
            let level = if v < g.0[0] as u32 { 2 } else if v < g.0[1] as u32 { 1 } else { 0 };
            if level >= self.level || settling || now.wrapping_sub(*self.clear_since.get_or_insert(now)) >= RISE_MS {
                self.level = level;
                self.clear_since = None;
            }
            if settling {
                // PWR-22.3: the shown level follows the few seconds' average both ways
                self.slow = a << 4;
                self.pct = percent(g, ((self.slow + 128) >> 8) as u16);
                self.step = None;
            } else {
                let a = a << 4;
                self.slow = if a >= self.slow { self.slow + (a - self.slow) / SLOW_DIV } else { self.slow - (self.slow - a) / SLOW_DIV };
                self.walk(percent(g, ((self.slow + 128) >> 8) as u16), now);
            }
        }
        self.avg?;
        let settling = self.settling(now);
        Some(Shown { raw: ((self.slow + 128) >> 8) as u16, pct: self.pct, low: self.level > 0, cutoff: self.level > 1, settling })
    }

    /// PWR-22.3: within the 15 s after the first reading; once past, never again.
    fn settling(&mut self, now: u32) -> bool {
        self.settled |= self.first.is_some_and(|f| now.wrapping_sub(f) >= SETTLE_MS);
        self.first.is_some() && !self.settled
    }

    /// PWR-22.4: the shown percentage takes one point towards `target` (the slow average's) at a time, and only
    /// once `target` has stayed [`DEADBAND`] points or more away (or is 0 or 100): falls after [`FALL_MS`], rises
    /// after [`RISE_MS`].
    fn walk(&mut self, target: u8, now: u32) {
        let p = self.pct;
        // the ends count whatever the deadband: a full pack reaches 100, an empty one 0
        let dir: i8 = if target > p && (target >= p.saturating_add(DEADBAND) || target == 100) {
            1
        } else if target < p && (target.saturating_add(DEADBAND) <= p || target == 0) {
            -1
        } else {
            0
        };
        if dir == 0 {
            self.step = None;
            return;
        }
        let (wait, every) = if dir > 0 { (RISE_MS, RISE_STEP_MS) } else { (FALL_MS, FALL_STEP_MS) };
        match self.step {
            Some((d, at)) if d == dir => {
                if due(at, now) {
                    self.pct = p.saturating_add_signed(dir).min(100);
                    self.step = Some((dir, now.wrapping_add(every)));
                }
            }
            _ => self.step = Some((dir, now.wrapping_add(wait))),
        }
    }
}

#[cfg(test)]
mod tests {

    /// SBAR-9.1: green above 80 %, amber down to 31 %, red at 30 % and below, and red at the low warning or
    /// cut-off whatever the percentage.
    #[test]
    fn colour_tiers() {
        assert_eq!([100, 81, 80, 31, 30, 0].map(|p| tier(p, false)), [0, 0, 1, 1, 2, 2]);
        assert_eq!(tier(90, true), 2);
    }
    use super::*;

    fn raw_mv(mv: u32) -> u16 {
        (mv * 160 / 482) as u16
    }

    /// PWR-22, PWR-22.1: the knots sit on the calibrated thresholds; 0 at the cut-off, about half at 7.4 V, 100 at 8.15 V
    /// (#658: 8.1 V until 0.9.17, which packs short of full reached) and flat above; the percentage never falls as the voltage rises.
    #[test]
    fn percent_on_the_thresholds() {
        let g = Gauge::defaults();
        for (i, t) in g.0[..6].iter().enumerate() {
            assert_eq!(percent(&g, (*t as u16) << 4), KNOT_PCT[i], "t{i}");
        }
        assert_eq!(percent(&g, raw_mv(6000)), 0);
        assert_eq!(percent(&g, raw_mv(8400)), 100);
        assert_eq!(percent(&g, raw_mv(8150)), 100, "a full pack at rest (PWR-22.1)");
        assert!(percent(&g, raw_mv(8110)) < 100, "#658: 8.11 V isn't full (it was, at 8.1 V for 100)");
        assert!(percent(&g, raw_mv(8000)) < 100, "below 8.15 V isn't full");
        assert_eq!(percent(&g, raw_mv(9000)), 100);
        let half = percent(&g, raw_mv(7400));
        assert!((45..=55).contains(&half), "7.4 V: {half}");
        let mut last = 0;
        for r in 1900..3000u16 {
            let p = percent(&g, r);
            assert!(p >= last, "{r}: {p} < {last}");
            last = p;
        }
        // a calibration with its thresholds moved moves the curve: shifted 3 steps up, t3's reading reads 30 %
        let mut c = g;
        for t in &mut c.0[..6] {
            *t += 3;
        }
        assert_eq!(percent(&c, (c.0[3] as u16) << 4), 30);
        assert!(percent(&c, (g.0[3] as u16) << 4) < 30);
        // thresholds out of order don't divide by zero
        let bad = Gauge([0x90, 0x90, 0x80, 0x93, 0x98, 0xA0, 0xBB]);
        for r in (0..4096).step_by(7) {
            assert!(percent(&bad, r) <= 100);
        }
    }

    /// PWR-22.2: a calibration whose full-icon threshold (t5) is above where a full pack rests (both our radios'
    /// template: 0xAA, 8.19 V) still reads a full pack, 8.15 V, as 100 % and four bars; t5 is capped at 8.0 V, and
    /// the warning and cut-off stay on the calibrated thresholds.
    #[test]
    fn a_high_full_threshold_still_reads_full() {
        let g = Gauge([0x7F, 0x85, 0x91, 0x9A, 0xA2, 0xAA, 0xFF]);
        assert_eq!(percent(&g, raw_mv(8150)), 100);
        assert_eq!(bars(percent(&g, raw_mv(8150))), 4);
        assert_eq!(percent(&g, raw_mv(8000)), 65, "the capped t5");
        assert!(percent(&g, raw_mv(7900)) < 65 && percent(&g, raw_mv(7900)) > 45);
        assert_eq!(percent(&g, (0xA2u16) << 4), 45, "t4 as calibrated");
        let mut last = 0;
        for r in 1900..3000u16 {
            let p = percent(&g, r);
            assert!(p >= last, "{r}: {p} < {last}");
            last = p;
        }
    }

    /// SBAR-9, PWR-22: the icon steps at the thresholds, as stock's bars.
    #[test]
    fn bars_step_at_the_thresholds() {
        let g = Gauge::defaults();
        let at = |i: usize, d: i32| bars(percent(&g, (((g.0[i] as i32) << 4) + d) as u16));
        assert_eq!((at(5, 0), at(5, -1)), (4, 3));
        assert_eq!((at(4, 0), at(4, -1)), (3, 2));
        assert_eq!((at(3, 0), at(3, -1)), (2, 1));
        assert_eq!(at(0, -100), 1);
    }

    /// A small deterministic noise source: -1.0..1.0 as -1000..1000.
    struct Noise(u32);
    impl Noise {
        fn next(&mut self) -> i32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((self.0 >> 8) % 2001) as i32 - 1000
        }
    }

    /// A battery settled at `mv` past PWR-22.3's window; returns it and the time.
    fn settled(g: &Gauge, mv: u32) -> (Battery, u32) {
        let mut b = Battery::default();
        let mut t = 0;
        while t <= SETTLE_MS + 4 * SAMPLE_MS {
            b.update(g, raw_mv(mv), t, false);
            t += SAMPLE_MS;
        }
        (b, t)
    }

    /// PWR-22, PWR-22.4 (Discord, 0.9.14: "the numerical battery charge level fluctuates significantly"): readings
    /// wandering ±60 mV around a level, sample to sample and as a load switching every 30 s, move the shown
    /// percentage by 2 points at most over two hours, at the top of the curve (about 11 mV a point) and mid-way.
    #[test]
    fn steady_under_wander() {
        let g = Gauge::defaults();
        for mv in [7950, 7500] {
            for square in [false, true] {
                let (mut b, mut t) = settled(&g, mv);
                let p0 = b.update(&g, raw_mv(mv), t, false).unwrap().pct;
                let (mut lo, mut hi) = (p0, p0);
                let mut n = Noise(mv + square as u32);
                for i in 0..3600 {
                    t += SAMPLE_MS;
                    let d = if square { if i / 15 % 2 == 0 { 60 } else { -60 } } else { n.next() * 60 / 1000 };
                    let p = b.update(&g, raw_mv((mv as i32 + d) as u32), t, false).unwrap().pct;
                    (lo, hi) = (lo.min(p), hi.max(p));
                }
                assert!(hi - lo <= 2, "{mv} mV, square {square}: {lo}..{hi} from {p0}");
            }
        }
    }

    /// PWR-22.4: a real discharge still shows: 8.1 V to 6.5 V over three hours with ±40 mV of noise; the shown
    /// percentage never rises, and stays within 4 points of the curve's for the true voltage.
    #[test]
    fn tracks_a_slow_discharge() {
        let g = Gauge::defaults();
        let (mut b, mut t) = settled(&g, 8100);
        let start = t;
        let mut n = Noise(7);
        let mut last = 100;
        while t - start < 3 * 3600 * 1000 {
            t += SAMPLE_MS;
            let mv = 8100 - (t - start) / (3 * 3600 * 1000 / 1600);
            let s = b.update(&g, raw_mv((mv as i32 + n.next() * 40 / 1000) as u32), t, false).unwrap();
            let want = percent(&g, raw_mv(mv));
            assert!(s.pct <= last, "rose at {mv} mV: {} > {last}", s.pct);
            assert!(s.pct.abs_diff(want) <= 4, "{mv} mV: shows {}, the curve {want}", s.pct);
            last = s.pct;
        }
    }

    /// PWR-22.4: a short dip (10 s, 300 mV: the speaker's amplifier on a loud signal) doesn't show at all.
    #[test]
    fn a_short_dip_does_not_show() {
        let g = Gauge::defaults();
        let (mut b, mut t) = settled(&g, 7500);
        let p0 = b.update(&g, raw_mv(7500), t, false).unwrap().pct;
        for i in 0..60 {
            t += SAMPLE_MS;
            let mv = if (1..=5).contains(&i) { 7200 } else { 7500 };
            assert_eq!(b.update(&g, raw_mv(mv), t, false).unwrap().pct, p0, "at {i}");
        }
    }

    /// PWR-22.4: charging rises, one point at a time and no faster than one per RISE_STEP_MS, so the charger's
    /// 8.4 V doesn't put 100 up at once; it gets there once the pack has been on the charger long enough.
    #[test]
    fn charging_rises_at_a_charge_pace() {
        let g = Gauge::defaults();
        let (mut b, mut t) = settled(&g, 7400);
        let p0 = b.update(&g, raw_mv(7400), t, false).unwrap().pct;
        let start = t;
        let mut last = p0;
        let mut last_step = start;
        while t - start < 4 * 3600 * 1000 {
            t += SAMPLE_MS;
            // the charger's jump, then the climb to its 8.4 V over half an hour
            let mv = (7700 + (t - start) / 2571).min(8400);
            let p = b.update(&g, raw_mv(mv), t, false).unwrap().pct;
            assert!(p >= last, "fell while charging");
            if p > last {
                assert_eq!(p, last + 1, "one point at a time");
                assert!(t - last_step >= RISE_STEP_MS || last == p0, "too fast at {} s", (t - start) / 1000);
                last_step = t;
            }
            if t - start < 10 * 60 * 1000 {
                assert!(p < p0 + 10, "not racing up: {p} after {} s", (t - start) / 1000);
            }
            last = p;
        }
        assert_eq!(last, 100, "full after hours on the charger");
    }

    /// PWR-22.4: off the charger (100 shown, the pack at rest at 7.6 V) the percentage comes down within a quarter
    /// of an hour, a point at a time.
    #[test]
    fn falls_after_the_charger() {
        let g = Gauge::defaults();
        let (mut b, mut t) = settled(&g, 8400);
        assert_eq!(b.update(&g, raw_mv(8400), t, false).unwrap().pct, 100);
        let want = percent(&g, raw_mv(7600));
        let start = t;
        let mut last = 100;
        while t - start < 15 * 60 * 1000 {
            t += SAMPLE_MS;
            let p = b.update(&g, raw_mv(7600), t, false).unwrap().pct;
            assert!(p == last || p + 1 == last, "{last} to {p}");
            last = p;
        }
        assert!(last <= want + DEADBAND, "{last}, the curve {want}");
    }

    /// PWR-22, PWR-20: held while keyed and for HOLD_MS after (the transmit sag doesn't count); the warning and the
    /// cut-off follow the few seconds' average, not the slow one: a pack falling 0.1 V below the cut-off says so
    /// within 16 s, as before PWR-22.4, while the shown percentage is still walking down.
    #[test]
    fn held_while_keyed_and_cutoff_responsive() {
        let g = Gauge::defaults();
        let (mut b, mut t) = settled(&g, 7700);
        let before = b.update(&g, raw_mv(7700), t, false).unwrap();
        t += SAMPLE_MS;
        assert_eq!(b.update(&g, raw_mv(6500), t, true).unwrap(), before);
        for _ in 0..4 {
            t += SAMPLE_MS;
            assert_eq!(b.update(&g, raw_mv(6000), t, false).unwrap(), before, "held after the unkey ({t})");
        }
        t += HOLD_MS;
        let cut = (g.0[0] as u32 * 16 * 482 / 160) - 100;
        let mut s = before;
        for _ in 0..8 {
            t += SAMPLE_MS;
            s = b.update(&g, raw_mv(cut), t, false).unwrap();
        }
        assert!(s.cutoff && s.low, "the cut-off within 16 s: {s:?}");
        assert!(s.pct > 40, "the percentage walks: {s:?}");
        // back up (the load gone): the cut-off clears only after RISE_MS
        let up = t;
        while t - up < RISE_MS {
            t += SAMPLE_MS;
            assert!(b.update(&g, raw_mv(7700), t, false).unwrap().cutoff, "not cleared yet at {} s", (t - up) / 1000);
        }
        t += SAMPLE_MS;
        let s = b.update(&g, raw_mv(7700), t, false).unwrap();
        assert!(!s.cutoff && !s.low, "cleared: {s:?}");
    }

    /// PWR-22.3: a first reading taken under the power-up load (low) doesn't hold: within SETTLE_MS of the first
    /// reading the level follows the average up; after it, rises wait RISE_MS again.
    #[test]
    fn power_up_settles_quickly() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        assert_eq!(b.update(&g, 0, 0, false), None, "nothing before the first reading");
        let low = raw_mv(6900);
        let real = raw_mv(7700);
        assert_eq!(b.update(&g, low, 0, false).unwrap().raw, low, "the sagging first reading shows");
        let mut t = 0;
        let mut shown = low;
        while t < 12_000 {
            t += 2000;
            shown = b.update(&g, real, t, false).unwrap().raw;
        }
        assert!(shown > real - (real - low) / 10, "settled close to the real level within 12 s: {shown} of {real}");
        // after the window, a rise waits RISE_MS again
        t = SETTLE_MS + 4000;
        let before = b.update(&g, real, t, false).unwrap().pct;
        t += 2000;
        assert_eq!(b.update(&g, raw_mv(8100), t, false).unwrap().pct, before, "no rise yet after the window");
    }

    /// PWR-22.3, SBAR-9.3 (#658: "the battery indicator quickly changes from 77 -> 88 -> 95 -> 100", no charger): the
    /// power-up reading sags (7.85 V) and the few-second average climbs to the pack's 8.22 V within the settling
    /// window, through 77, 88 and 95 % as was reported (75 to 99 % since 8.15 V); every one of those readings is marked settling,
    /// so none is shown as a number, and the first one not marked is the settled level.
    #[test]
    fn power_up_climb_is_marked_settling() {
        let g = Gauge::defaults();
        let mut b = Battery::default();
        let mut seen = std::vec::Vec::new();
        let mut t = 0;
        let mut s = b.update(&g, raw_mv(7850), t, false).unwrap();
        while s.settling {
            seen.push(s.pct);
            t += SAMPLE_MS;
            s = b.update(&g, raw_mv(8220), t, false).unwrap();
        }
        // 77, 88, 95, 100 with 0.9.16's 8.1 V for 100 (the report); 75, 85, 92, 96, 99, 100 with 8.15 V
        assert_eq!(&seen[..6], &[75, 85, 92, 96, 99, 100], "the climb, all within the window");
        assert!((SETTLE_MS..SETTLE_MS + SAMPLE_MS).contains(&t), "settled at the window's end: {t} ms");
        assert_eq!(s.pct, 100, "the settled level: 8.22 V is over PWR-22.1's 8.15 V");
        assert!(!b.update(&g, raw_mv(8220), t + 1, false).unwrap().settling, "stays settled");
    }

    /// PWR-22.3, SBAR-9.3: the settling window is the 15 s after the first reading and never again: a radio left on
    /// for 49.7 days (the ms clock wraps to where the first reading was) keeps its number and doesn't show -- again.
    #[test]
    fn settles_once_across_the_clock_wrap() {
        let g = Gauge::defaults();
        let (mut b, mut t) = settled(&g, 7400);
        let pct = b.update(&g, raw_mv(7400), t, false).unwrap().pct;
        for _ in 0..u32::MAX / SAMPLE_MS + 20 {
            t = t.wrapping_add(SAMPLE_MS);
            let s = b.update(&g, raw_mv(7400), t, false).unwrap();
            assert!(!s.settling, "settling again at {t} ms, a clock wrap after power-on");
            assert_eq!(s.pct, pct);
        }
    }

    /// PWR-20: the warning below t1, the cut-off below t0, from the shown reading.
    #[test]
    fn low_and_cutoff() {
        let g = Gauge::defaults();
        let s = |r: u16| Battery::default().update(&g, r, 0, false).unwrap();
        let t = |i: usize| (g.0[i] as u16) << 4;
        assert_eq!((s(t(1)).low, s(t(1) - 1).low), (false, true));
        assert_eq!((s(t(0)).cutoff, s(t(0) - 1).cutoff), (false, true));
        assert_eq!(s(t(0)).pct, 0);
    }
}
