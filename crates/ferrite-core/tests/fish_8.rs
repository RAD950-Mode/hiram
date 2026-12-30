//! The frequency counter and its tone (TSRCH-10.3, TSRCH-18) run together as the Radio task's counter tick does.

use ferrite_core::counttone::{Follow, NONE};
use ferrite_core::freq::Freq10;
use ferrite_core::tonegen::CounterPair;

const F: Freq10 = 14_652_027;

/// The counter with both chips: a carrier on [`F`] counted every 200 ms while it is there and no look is on.
#[derive(Default)]
struct Counter {
    pair: CounterPair,
    tone: Follow,
    now: u32,
    looks: u32,
}

impl Counter {
    /// `ms` of ticks with the carrier there or not; `word` the tone it carries.
    fn run(&mut self, ms: u32, carrier: bool, word: Option<u16>) {
        for _ in 0..ms / 10 {
            self.now += 10;
            let now = self.now;
            if let Some(l) = self.tone.look() {
                self.tone.settled(now);
                if self.tone.step(carrier, word.filter(|_| carrier), now) {
                    self.pair.touch(l.chip, self.tone.there().unwrap_or(now));
                }
                continue;
            }
            if carrier && now % 200 == 0 {
                self.pair.reading(0, F, -40, now);
            }
            match self.pair.shown(now) {
                Some((f, rssi)) => self.looks += self.tone.counted(f, rssi, self.pair.fresh(now), now).is_some() as u32,
                None => self.tone.quiet(now),
            }
        }
    }
    /// The tone on screen, None with nothing on screen.
    fn shows(&self) -> Option<u16> {
        self.pair.shown(self.now).map(|(f, _)| self.tone.tone(f))
    }
}

/// TSRCH-18: a transmitter keyed for a moment (half a second), then again 3 s later for longer, has its tone
/// read: the first look found it gone. The second look was spent on the reading still on screen, with no one
/// transmitting, "No tone heard" came up, and stayed for the next key-up.
#[test]
fn a_short_key_up_doesnt_use_up_the_looks() {
    let mut c = Counter::default();
    c.run(500, true, Some(1000));
    assert_eq!((c.looks, c.shows()), (1, Some(0)), "counted, being looked at");
    c.run(1_000, false, None);
    assert_eq!(c.looks, 1, "nothing there to look at");
    assert_ne!(c.shows(), Some(NONE), "not \"No tone heard\": it was gone before it could be");
    c.run(2_000, false, None);
    assert_eq!(c.shows(), None, "off the screen 2 s after it went");
    c.run(1_500, true, Some(1000));
    assert_eq!(c.shows(), Some(1000));
}

/// TSRCH-18: a carrier's tone is asked again once it has been gone 2 s: another station on the channel, keyed 3 s
/// after the first, gets its own tone. The first's stayed for 4 s.
#[test]
fn the_next_station_has_its_own_tone() {
    let mut c = Counter::default();
    c.run(3_000, true, Some(1000));
    assert_eq!(c.shows(), Some(1000));
    c.run(3_000, false, None);
    c.run(1_500, true, Some(1230));
    assert_eq!(c.shows(), Some(1230));
}

/// TSRCH-18: with no tone, two looks and no more, one after the other.
#[test]
fn no_tone_after_two_looks() {
    let mut c = Counter::default();
    c.run(5_000, true, None);
    assert_eq!((c.looks, c.shows()), (2, Some(NONE)));
}
