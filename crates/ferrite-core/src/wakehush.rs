//! The wrong tone's wake (DISP-15.10, ferrite#902): a slot with a receive tone whose squelch opens for another
//! station's carrier, with another tone or none, wakes the screen the first few times (the frequency is shared,
//! worth knowing), then no more. The slot still shows the signal; only the wake stops. The right tone always wakes
//! it, and a slot without a receive tone is never hushed.
//!
//! The count, per slot: each carrier that closes again without the slot's tone heard once while it was open is one
//! wrong-tone signal. Hushed once [`FREE`] have been heard and [`FREE_MS`] has passed since the first, whichever is
//! later. It starts afresh when the slot's frequency or receive tone changes, when the right tone is heard, and after
//! [`QUIET_MS`] with no carrier at all. The Radio task runs one per slot and publishes the answer
//! ([`crate::msg::LiveAll::hushed`], a bit per slot).

use crate::freq::Freq10;

/// DISP-15.10: wrong-tone signals that still wake the screen.
pub const FREE: u8 = 3;
/// DISP-15.10: and for this long after the first of them (ms).
pub const FREE_MS: u32 = 60_000;
/// DISP-15.10: this long with no carrier at all starts the count afresh (ms).
pub const QUIET_MS: u32 = 30 * 60_000;

/// One slot's count (16 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hush {
    /// The frequency and receive tone the count is for: a change starts it afresh.
    freq: Freq10,
    tone: u16,
    /// Wrong-tone signals heard (saturating).
    count: u8,
    /// A carrier is open now, and whether the right tone was heard on it.
    open: bool,
    right: bool,
    /// When the first wrong-tone signal ended, and when a carrier was last heard (ms).
    first: u32,
    last: u32,
}

impl Hush {
    pub const fn new() -> Self {
        Hush { freq: 0, tone: 0, count: 0, open: false, right: false, first: 0, last: 0 }
    }

    /// One receive tick for the slot: `freq` and `rx_tone` its own now (0: no receive tone), `open` its squelch
    /// (the carrier, whatever tone), `toned` its receive tone heard. True when this signal must not wake the screen.
    #[inline(never)] // in .slow_text (memory.x): once a tick per slot, off any interrupt path
    pub fn tick(&mut self, now: u32, freq: Freq10, rx_tone: u16, open: bool, toned: bool) -> bool {
        let quiet = self.count != 0 && now.wrapping_sub(self.last) >= QUIET_MS;
        if (freq, rx_tone) != (self.freq, self.tone) || rx_tone == 0 || quiet {
            *self = Hush { freq, tone: rx_tone, ..Hush::new() };
        }
        if rx_tone == 0 {
            return false;
        }
        if open {
            if !self.open {
                (self.open, self.right) = (true, false);
            }
            if toned {
                (self.right, self.count) = (true, 0);
            }
            self.last = now;
        } else if self.open {
            self.open = false;
            if !self.right {
                if self.count == 0 {
                    self.first = now;
                }
                self.count = self.count.saturating_add(1);
            }
        }
        open && !toned && self.count >= FREE && now.wrapping_sub(self.first) >= FREE_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: Freq10 = 14_652_000;
    const T100: u16 = 1000;

    /// Runs one carrier on `h` from `t` for `ms`, ticking every 50 ms; whether any tick said hushed, and whether
    /// all did (after its first tick).
    fn carrier(h: &mut Hush, t: u32, ms: u32, tone: u16, toned: bool) -> (bool, bool) {
        let (mut any, mut all) = (false, true);
        let mut x = t;
        while x < t + ms {
            let q = h.tick(x, F, tone, true, toned);
            any |= q;
            all &= q || x == t;
            x += 50;
        }
        h.tick(t + ms, F, tone, false, false);
        (any, all)
    }

    /// DISP-15.10: a wrong-tone carrier wakes the screen the first few times and for the first minute, then no more.
    #[test]
    fn wrong_tone_wakes_the_first_few_times_then_not() {
        let mut h = Hush::new();
        // every 10 s: within the first minute, all wake, however many
        for k in 0..6 {
            assert!(!carrier(&mut h, k * 10_000, 3_000, T100, false).0, "signal {k}: within the minute it wakes");
        }
        assert!(carrier(&mut h, 64_000, 3_000, T100, false).1, "past the minute and three signals: hushed");
        // slow: one every 5 min still wakes three times
        let mut h = Hush::new();
        for k in 0..3 {
            assert!(!carrier(&mut h, k * 300_000, 3_000, T100, false).0, "slow signal {k} wakes");
        }
        assert!(carrier(&mut h, 900_000, 3_000, T100, false).1, "the fourth is hushed");
    }

    /// Hushed: past the first few and the first minute.
    fn hushed() -> Hush {
        let mut h = Hush::new();
        for k in 0..4 {
            carrier(&mut h, k * 30_000, 2_000, T100, false);
        }
        h
    }

    /// DISP-15.10: the right tone always wakes it (once the chip hears it), and starts the count afresh.
    #[test]
    fn right_tone_always_wakes_and_resets() {
        let mut h = hushed();
        let t = 200_000;
        assert!(h.tick(t, F, T100, true, false), "a new carrier, its tone not heard yet: no wake");
        assert!(!h.tick(t + 200, F, T100, true, true), "the tone heard: it wakes");
        h.tick(t + 3_000, F, T100, false, false);
        assert!(!carrier(&mut h, t + 10_000, 2_000, T100, false).0, "afresh: a wrong tone wakes again");
    }

    /// DISP-15.10: a new frequency or receive tone starts afresh, and so does a long quiet time; a short one doesn't.
    #[test]
    fn starts_afresh() {
        let mut h = hushed();
        assert!(!h.tick(200_000, F + 1_250, T100, true, false), "another frequency");
        let mut h = hushed();
        assert!(!h.tick(200_000, F, 885, true, false), "another receive tone");
        let mut h = hushed(); // its last carrier heard at 91.95 s
        let t = 92_000;
        assert!(h.tick(t + QUIET_MS - 1_000, F, T100, true, false), "not yet quiet long enough");
        h.tick(t + QUIET_MS, F, T100, false, false);
        assert!(!h.tick(t + 2 * QUIET_MS + 1_000, F, T100, true, false), "quiet long enough: afresh");
    }

    /// DISP-15.10: no receive tone: never hushed, whatever it hears.
    #[test]
    fn no_tone_never_hushed() {
        let mut h = Hush::new();
        for k in 0..20 {
            assert!(!carrier(&mut h, k * 10_000, 3_000, 0, false).0);
        }
    }
}
