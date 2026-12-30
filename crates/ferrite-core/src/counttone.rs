//! The frequency counter's tone (manual chapter 22, TSRCH-17, TSRCH-18; ferrite#775): the counter's reading rounded
//! to the channel it must be, then that chip tuned there with its sub-tone detectors in scan, as tone search does.
//! A chip can't count and read a tone at once, so the counter takes turns: count, read the tone, count again. One
//! carrier's tone is looked for at most [`TRIES`] times; it is asked again once the carrier has gone.

use crate::freq::{mhz, Freq10};
use crate::tonegen::{counter_chip, COUNTER_SHOW_MS};
use crate::tonesearch::Search;

/// In `ModeLive::Probe`'s tone, for the counter: looked for and none heard (0: not known yet). No tone word is 1.
pub const NONE: u16 = 1;
/// The longest one look for a tone takes.
pub const LOOK_MS: u32 = 1_500;
/// The detector goes on this long into a look, not with the tuning: switched on while the chip still settled, its first
/// result was off and held for over half a second (88.5 Hz read as 91.5 on the bench, Dec 22, 2026). It locks about
/// 0.3 s later.
pub const SETTLE_MS: u32 = 250;
/// A look ends once the squelch has been shut this long (the detectors and the squelch settle in it too).
pub const GONE_MS: u32 = 400;
/// Looks at one carrier before it counts as having no tone.
pub const TRIES: u8 = 2;

fn air(f: Freq10) -> bool {
    (mhz(108)..mhz(137)).contains(&f)
}

/// TSRCH-17: the channel a counter reading is of (10 Hz units; the reading is off by the transmitter's error and
/// the chip's, a few hundred Hz): the airband's 25/3 kHz raster, else 2.5 kHz below 300 MHz; from 300 MHz the nearer
/// of the 5 and 6.25 kHz rasters (446.00625 beside 446.005), 5 kHz when it is as near.
pub fn channel(f: Freq10) -> Freq10 {
    let near = |step: u32| (f + step / 2) / step * step;
    if air(f) {
        let k = (f * 3 + 1_250) / 2_500;
        (k * 5_000 + 3) / 6
    } else if f < mhz(300) {
        near(250)
    } else {
        let (a, b) = (near(500), near(625));
        if b.abs_diff(f) < a.abs_diff(f) { b } else { a }
    }
}

/// A look under way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub chip: u8,
    /// The counter's reading (as read) and its level, shown meanwhile.
    pub raw: Freq10,
    pub rssi: i16,
    /// The channel tuned.
    pub ch: Freq10,
    /// The detector is on ([`Follow::settled`]).
    on: bool,
    from: u32,
    heard: u32,
}

/// The counter's tone, between and during the looks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Follow {
    look: Option<Look>,
    pub search: Search,
    /// The carrier last looked at: its channel, the tone (0 none found), the looks so far, when it was last counted.
    last: Option<(Freq10, u16, u8, u32)>,
    /// The last look ended with the carrier gone: the reading still on screen isn't looked at, only a new one.
    gone: bool,
}

impl Follow {
    pub fn look(&self) -> Option<Look> {
        self.look
    }

    /// When the last look's carrier was last there: the reading on screen is as old as that.
    pub fn there(&self) -> Option<u32> {
        self.last.map(|l| l.3)
    }

    /// The counter shows `raw` at `now`: the look to start (tune its chip), if this carrier's tone isn't known yet.
    /// `fresh`: counted now, not a reading still on screen ([`COUNTER_SHOW_MS`]), whose carrier may be gone: such a
    /// one doesn't put off [`Follow::quiet`], and isn't looked at after a look that found its carrier gone.
    pub fn counted(&mut self, raw: Freq10, rssi: i16, fresh: bool, now: u32) -> Option<Look> {
        self.gone &= !fresh;
        if self.gone {
            return None;
        }
        let ch = channel(raw);
        let chip = counter_chip(raw)?;
        let (tone, tries, at) = match self.last {
            Some((f, t, n, at)) if f == ch => (t, n, if fresh { now } else { at }),
            _ => (0, if air(ch) { TRIES } else { 0 }, now), // AM: no tone squelch there
        };
        self.last = Some((ch, tone, tries, at));
        if tone != 0 || tries >= TRIES {
            return None;
        }
        self.last = Some((ch, 0, tries + 1, now));
        self.search = Search::new();
        self.look = Some(Look { chip, raw, rssi, ch, on: false, from: now, heard: now });
        self.look
    }

    /// Nothing counted at `now`: the carrier is forgotten once it has been gone [`COUNTER_SHOW_MS`].
    pub fn quiet(&mut self, now: u32) {
        if self.last.is_some_and(|l| now.wrapping_sub(l.3) >= COUNTER_SHOW_MS) {
            self.last = None;
        }
    }

    /// True once in a look, [`SETTLE_MS`] in: switch the detector on.
    pub fn settled(&mut self, now: u32) -> bool {
        match &mut self.look {
            Some(l) if !l.on && now.wrapping_sub(l.from) >= SETTLE_MS => {
                l.on = true;
                true
            }
            _ => false,
        }
    }

    /// One tick of the look: `carrier` the noise squelch, `word` the tone word read. True when it is over: the
    /// counter counts again.
    pub fn step(&mut self, carrier: bool, word: Option<u16>, now: u32) -> bool {
        let Some(l) = &mut self.look else { return true };
        if !l.on {
            self.search = Search::new();
        } else {
            self.search.step(carrier, word);
        }
        if carrier {
            l.heard = now;
        }
        let found = self.search.found;
        if found == 0 && now.wrapping_sub(l.heard) < GONE_MS && now.wrapping_sub(l.from) < LOOK_MS {
            return false;
        }
        let heard = l.heard;
        self.gone = found == 0 && now.wrapping_sub(heard) >= GONE_MS;
        self.look = None;
        if let Some(last) = &mut self.last {
            (last.1, last.3) = (found, if self.gone { heard } else { now });
        }
        true
    }

    /// What goes with the reading `raw`: its tone, [`NONE`], or 0 while it isn't known.
    pub fn tone(&self, raw: Freq10) -> u16 {
        match self.last {
            Some((f, t, n, _)) if f == channel(raw) && self.look.is_none() => {
                if t != 0 { t } else if n >= TRIES { NONE } else { 0 }
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TSRCH-17 (ferrite#775): a reading a few hundred Hz off copies as the channel, not as read.
    #[test]
    fn readings_round_to_channels() {
        for (raw, ch) in [
            (14_652_027, 14_652_000), // 146.52027, as heard
            (14_651_961, 14_652_000),
            (15_534_730, 15_534_750), // 155.3475
            (16_242_518, 16_242_500), // marine's 12.5 kHz
            (22_350_040, 22_350_000),
            (44_600_655, 44_600_625), // PMR446 channel 1
            (44_647_460, 44_647_500),
            (46_256_290, 46_256_250), // FRS 1
            (44_000_020, 44_000_000),
            (11_800_850, 11_800_833), // 8.33 kHz
            (12_150_030, 12_150_000),
            (11_801_640, 11_801_667),
        ] {
            assert_eq!(channel(raw), ch, "{raw}");
            assert_eq!(channel(ch), ch, "a channel stays itself");
        }
    }

    const F: Freq10 = 14_652_027;

    /// TSRCH-18: a carrier counted is looked at once; the tone found stays with it, on every later reading of that
    /// channel, and it isn't looked at again.
    #[test]
    fn a_carriers_tone_is_read_once() {
        let mut f = Follow::default();
        let l = f.counted(F, -40, true, 1_000).expect("a look");
        assert_eq!((l.chip, l.ch, l.raw), (0, 14_652_000, F));
        assert_eq!(f.tone(F), 0, "not known yet");
        assert!(f.settled(1_290));
        assert!(!f.step(true, None, 1_300) && !f.step(true, Some(1000), 1_310), "one read isn't enough");
        assert!(f.step(true, Some(1000), 1_320), "two agree");
        assert_eq!(f.tone(F), 1000);
        assert_eq!(f.counted(F - 60, -40, true, 2_600), None, "the same channel");
        assert_eq!(f.tone(F - 60), 1000);
        assert_eq!(f.tone(44_600_625), 0, "another frequency has its own");
    }

    /// TSRCH-18: what the detector reads as it settles isn't the tone (88.5 Hz read as 91.5 on the bench).
    #[test]
    fn settling_reads_dont_count() {
        let mut f = Follow::default();
        f.counted(F, -40, true, 1_000);
        for t in (1_010..1_000 + SETTLE_MS).step_by(10) {
            assert!(!f.settled(t) && !f.step(true, Some(915), t), "{t}");
        }
        assert!(f.settled(1_250) && !f.settled(1_250), "switched on once");
        assert!(!f.step(true, Some(885), 1_250) && f.step(true, Some(885), 1_260));
        assert_eq!(f.tone(F), 885);
    }

    /// TSRCH-18: no tone after two looks says so; the carrier gone 2 s and back is looked at again.
    #[test]
    fn none_after_two_looks() {
        let mut f = Follow::default();
        let mut now = 0;
        for n in 0..TRIES {
            assert!(f.counted(F, -40, true, now).is_some(), "look {n}");
            let from = now;
            while !f.step(true, None, now) {
                now += 10;
            }
            assert_eq!(now - from, LOOK_MS);
            assert_eq!(f.tone(F), if n + 1 == TRIES { NONE } else { 0 });
        }
        assert_eq!(f.counted(F, -40, true, now), None);
        f.quiet(now + COUNTER_SHOW_MS - 1);
        assert_eq!(f.tone(F), NONE);
        f.quiet(now + COUNTER_SHOW_MS);
        assert!(f.counted(F, -40, true, now + COUNTER_SHOW_MS).is_some(), "a new carrier");
    }

    /// TSRCH-18: unkeyed during the look, it ends early; the airband (AM) is never looked at.
    #[test]
    fn gone_or_am_ends_it() {
        let mut f = Follow::default();
        f.counted(F, -40, true, 0);
        assert!(!f.step(true, None, 100) && !f.step(false, None, 100 + GONE_MS - 1));
        assert!(f.step(false, None, 100 + GONE_MS));
        let mut f = Follow::default();
        assert_eq!(f.counted(12_150_030, -40, true, 0), None);
        assert_eq!(f.tone(12_150_030), NONE);
    }
}
