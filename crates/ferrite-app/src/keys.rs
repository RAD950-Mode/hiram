//! Key presses from key down/up and time (manual chapter 7):
//!
//! - **KEY-3** a short press fires on release, under 700 ms; a long press fires while held, at 700 ms, and the
//!   release after it does nothing. There is no gap between the two (decided Oct 7, 2026).
//! - **KEY-4** the four arrows repeat at 10 per second after 400 ms held; once one has repeated, its release does
//!   nothing. Arrows have no long press.
//!
//! The firmware's input sampler gives key down/up (uradio `keypad` with its own long press switched off); the
//! simulator gives the PC's key down/up. Both go through this one tracker.

use ferrite_core::keys::Key;

/// A release before this is a short press; the long press fires at the same moment (KEY-3: no gap).
pub const SHORT_MS: u32 = LONG_MS;
pub const LONG_MS: u32 = 700;
pub const REPEAT_AFTER_MS: u32 = 400;
pub const REPEAT_MS: u32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Short,
    Long,
    Repeat,
    /// The release after a long press (not after a repeat): only the screen hears it, so the shortcut map can
    /// run its shortcut when the digit comes up (HOME-8).
    LongUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub press: Press,
}

/// What a press of a physical key does ([`logical`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapped {
    /// The press of the key with this job.
    Key(KeyEvent),
    /// Straight to a screen.
    Open(crate::screens::nav::Dest),
    Nothing,
}

/// A press of a physical key as the key with its job: on the RT-950 every key is its own job; on the RM-08, see
/// [`rm08_logical`]. The one place in ferrite-app that tests the radio feature (`ferrite-checks`).
#[cfg(not(feature = "radio-rm08"))]
#[inline(always)]
pub fn logical(e: KeyEvent) -> Mapped {
    Mapped::Key(e)
}

#[cfg(feature = "radio-rm08")]
#[inline(always)]
pub fn logical(e: KeyEvent) -> Mapped {
    rm08_logical(e)
}

/// Home must have shown this long before the RM-08's short EXIT is A/B there ([`KeyTracker::home_exit`]).
pub const HOME_SETTLED_MS: u32 = 1000;

/// The name printed on a key only the RM-08 has (the key test): none on the RT-950, which never sends them.
#[cfg(not(feature = "radio-rm08"))]
#[inline(always)]
pub fn front_name(_k: Key) -> &'static [u8] {
    b""
}

#[cfg(feature = "radio-rm08")]
pub fn front_name(k: Key) -> &'static [u8] {
    match k {
        Key::FrontMenu => b"MENU",
        Key::FrontExit => b"EXIT",
        Key::Push => b"Push",
        Key::Band => b"BAND",
        Key::Dash => b"-", // the fonts have no em dash
        Key::Aprs => b"APRS",
        _ => b"",
    }
}

/// The RM-08's keys (decided Dec 1, 2026: its front panel keeps the holds printed on it). The keys it shares with
/// the RT-950 are their own jobs; its front panel and mic APRS key:
/// - MENU: OK; hold V/M. EXIT: BACK; hold A/B (the printed holds).
/// - The knob's push: OK; hold this screen's options (hold MENU on the RT-950).
/// - BAND: the next band (RIGHT on home); hold radio mode (not yet).
/// - "—": SIDE1 (monitor); hold GPS.
/// - APRS: the messages; hold beacon now (not yet).
pub fn rm08_logical(e: KeyEvent) -> Mapped {
    use crate::screens::nav::Dest;
    let to = |key| Mapped::Key(KeyEvent { key, press: Press::Short });
    match (e.key, e.press) {
        (Key::FrontMenu, Press::Short) => to(Key::Menu),
        (Key::FrontMenu, Press::Long) => to(Key::VfoMem),
        (Key::FrontExit, Press::Short) => to(Key::Exit),
        (Key::FrontExit, Press::Long) => to(Key::Slot),
        (Key::Push, Press::Short | Press::Long | Press::LongUp) => Mapped::Key(KeyEvent { key: Key::Menu, press: e.press }),
        (Key::Band, Press::Short) => to(Key::Right),
        (Key::Dash, Press::Short) => to(Key::Side(1)),
        (Key::Dash, Press::Long) => Mapped::Open(Dest::GpsPosition),
        (Key::Aprs, Press::Short) => Mapped::Open(Dest::AprsMessages),
        (Key::FrontMenu | Key::FrontExit | Key::Push | Key::Band | Key::Dash | Key::Aprs, _) => Mapped::Nothing,
        _ => Mapped::Key(e),
    }
}

#[derive(Clone, Copy)]
struct Held {
    key: Key,
    since: u32,
    /// A long press or repeat has fired, or the key was used as a modifier: the release does nothing.
    fired: bool,
    /// The long press fired (not a modifier use).
    long: bool,
    /// When the next repeat is due.
    next: u32,
    /// Taken by the quick menu (HOME-17): no long press, repeat or release event at all.
    dead: bool,
    /// A screen's note on this hold, gone with its release (BCR-25.1: home's ◀▶ hold stepping bands).
    mark: u8,
}

/// Up to four keys held at once (SIDE2 + an arrow, # held while another key goes down, ...).
pub struct KeyTracker {
    held: [Option<Held>; 4],
    /// The RM-08: when the screen was last seen not home ([`KeyTracker::home_exit`]).
    #[cfg(feature = "radio-rm08")]
    not_home_at: u32,
}

fn repeats(k: Key) -> bool {
    matches!(k, Key::Up | Key::Down | Key::Left | Key::Right)
}

impl KeyTracker {
    pub const fn new() -> Self {
        KeyTracker {
            held: [None; 4],
            #[cfg(feature = "radio-rm08")]
            not_home_at: 0,
        }
    }

    /// The RM-08's short EXIT on home (decided Dec 10, 2026; UI-RULES 1's RM-08 note): the key printed A/B, which as
    /// BACK had nothing to do there, is A/B once home has shown for [`HOME_SETTLED_MS`], so BACK pressed again and
    /// again on the way home never flips the slot. `home`: home is the screen now; with every key and every tick
    /// ([`KeyTracker::note_home`]).
    #[cfg(not(feature = "radio-rm08"))]
    #[inline(always)]
    pub fn home_exit(&mut self, e: KeyEvent, _home: bool, _now: u32) -> KeyEvent {
        e
    }

    #[cfg(feature = "radio-rm08")]
    pub fn home_exit(&mut self, e: KeyEvent, home: bool, now: u32) -> KeyEvent {
        if !home {
            self.not_home_at = now;
            return e;
        }
        if (e.key, e.press) == (Key::Exit, Press::Short) && now.wrapping_sub(self.not_home_at) >= HOME_SETTLED_MS {
            return KeyEvent { key: Key::Slot, press: Press::Short };
        }
        e
    }

    /// Notes the screen at a tick (home or not), for [`KeyTracker::home_exit`].
    #[cfg(not(feature = "radio-rm08"))]
    #[inline(always)]
    pub fn note_home(&mut self, _home: bool, _now: u32) {}

    #[cfg(feature = "radio-rm08")]
    pub fn note_home(&mut self, home: bool, now: u32) {
        if !home {
            self.not_home_at = now;
        }
    }

    pub fn down(&mut self, key: Key, now: u32) {
        if self.is_held(key) {
            return; // the PC's auto-repeat, or a bounce: one press
        }
        if let Some(slot) = self.held.iter_mut().find(|h| h.is_none()) {
            *slot = Some(Held { key, since: now, fired: false, long: false, next: now.wrapping_add(REPEAT_AFTER_MS), dead: false, mark: 0 });
        }
    }

    /// The short press, if this release makes one.
    pub fn up(&mut self, key: Key, now: u32) -> Option<KeyEvent> {
        self.release(key, now).filter(|e| e.press == Press::Short)
    }

    /// The short press, or [`Press::LongUp`] after a long press (a modifier's release gives neither).
    pub fn release(&mut self, key: Key, now: u32) -> Option<KeyEvent> {
        let slot = self.held.iter_mut().find(|h| h.is_some_and(|h| h.key == key))?;
        let h = slot.take()?;
        if h.dead {
            return None;
        }
        if h.fired {
            (h.long && !repeats(key)).then_some(KeyEvent { key, press: Press::LongUp })
        } else {
            (now.wrapping_sub(h.since) < SHORT_MS).then_some(KeyEvent { key, press: Press::Short })
        }
    }

    /// Long presses and repeats that are due by `now`, oldest first. At most two repeats of a key a call, the rest
    /// dropped (KEY-4): given all, a pass whose repeats took longer than their 100 ms each made more due for the
    /// next, longer pass, up to the watchdog's restart (a held arrow in a full Messages list: found by the soak).
    pub fn tick(&mut self, now: u32, mut out: impl FnMut(KeyEvent)) {
        for h in self.held.iter_mut().flatten() {
            if h.dead {
                continue;
            }
            if repeats(h.key) {
                for _ in 0..2 {
                    if (now.wrapping_sub(h.next) as i32) < 0 {
                        break;
                    }
                    h.fired = true;
                    h.next = h.next.wrapping_add(REPEAT_MS);
                    out(KeyEvent { key: h.key, press: Press::Repeat });
                }
                if now.wrapping_sub(h.next) as i32 >= 0 {
                    h.next = now.wrapping_add(REPEAT_MS);
                }
            } else if !h.fired && now.wrapping_sub(h.since) >= LONG_MS {
                h.fired = true;
                h.long = true;
                out(KeyEvent { key: h.key, press: Press::Long });
            }
        }
    }

    /// The held key was used as a modifier (SIDE2 + knob): its release is neither a short press nor the release
    /// after a long press, even when the long press already fired (KEY-22: hold SIDE2 alone is the counter).
    pub fn used(&mut self, key: Key) {
        for h in self.held.iter_mut().flatten().filter(|h| h.key == key) {
            h.fired = true;
            h.long = false;
        }
    }

    /// The held key (`None`: every held key) was taken by the quick menu (HOME-17): it gives no long press, no
    /// repeat and nothing at its release. It still counts as held.
    pub fn kill(&mut self, key: Option<Key>) {
        for h in self.held.iter_mut().flatten() {
            if key.is_none_or(|k| h.key == k) {
                h.dead = true;
            }
        }
    }

    /// The screen's note on the held key's hold (0 when it has none, or the key isn't held).
    pub fn mark(&self, key: Key) -> u8 {
        self.held.iter().flatten().find(|h| h.key == key).map_or(0, |h| h.mark)
    }

    /// Notes `m` on the held key's hold; the next press of it starts at 0.
    pub fn set_mark(&mut self, key: Key, m: u8) {
        for h in self.held.iter_mut().flatten().filter(|h| h.key == key) {
            h.mark = m;
        }
    }

    pub fn is_held(&self, key: Key) -> bool {
        self.held.iter().flatten().any(|h| h.key == key)
    }

    /// Everything released (going home, the lock).
    pub fn clear(&mut self) {
        self.held = [None; 4];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    /// The RM-08's front panel keeps its printed holds (decided Dec 1, 2026); the RT-950's keys pass through.
    #[test]
    fn rm08_keys_do_their_printed_jobs() {
        use crate::screens::nav::Dest;
        let ev = |key, press| KeyEvent { key, press };
        let short = |key| Mapped::Key(ev(key, Press::Short));
        assert_eq!(rm08_logical(ev(Key::FrontMenu, Press::Short)), short(Key::Menu));
        assert_eq!(rm08_logical(ev(Key::FrontMenu, Press::Long)), short(Key::VfoMem), "hold MENU = V/M");
        assert_eq!(rm08_logical(ev(Key::FrontExit, Press::Short)), short(Key::Exit));
        assert_eq!(rm08_logical(ev(Key::FrontExit, Press::Long)), short(Key::Slot), "hold EXIT = A/B");
        assert_eq!(rm08_logical(ev(Key::Push, Press::Long)), Mapped::Key(ev(Key::Menu, Press::Long)), "hold Push = options");
        assert_eq!(rm08_logical(ev(Key::Dash, Press::Long)), Mapped::Open(Dest::GpsPosition), "hold \u{2014} = GPS");
        assert_eq!(rm08_logical(ev(Key::FrontMenu, Press::LongUp)), Mapped::Nothing, "a hold's release does nothing more");
        for k in [Key::Menu, Key::Exit, Key::Up, Key::Side(1), Key::Digit(5), Key::Hash] {
            for p in [Press::Short, Press::Long, Press::Repeat, Press::LongUp] {
                assert_eq!(rm08_logical(ev(k, p)), Mapped::Key(ev(k, p)), "{k:?} {p:?} unchanged");
            }
        }
    }

    /// The RM-08's short EXIT on home (Dec 10, 2026): A/B once home has shown a second, BACK before that (BACK pressed
    /// on the way home never flips the slot); never off home, and only the short press.
    #[cfg(feature = "radio-rm08")]
    #[test]
    fn rm08_exit_on_a_settled_home_is_a_b() {
        let ev = |key, press| KeyEvent { key, press };
        let exit = ev(Key::Exit, Press::Short);
        let mut t = KeyTracker::new();
        assert_eq!(t.home_exit(exit, false, 10_000), exit, "off home: BACK");
        assert_eq!(t.home_exit(exit, true, 10_500), exit, "home 0.5 s: still BACK");
        t.note_home(true, 10_900);
        assert_eq!(t.home_exit(exit, true, 11_000), ev(Key::Slot, Press::Short), "home a second: A/B");
        assert_eq!(t.home_exit(ev(Key::Exit, Press::Long), true, 11_000), ev(Key::Exit, Press::Long), "a hold is not");
        assert_eq!(t.home_exit(ev(Key::Menu, Press::Short), true, 11_000), ev(Key::Menu, Press::Short));
        t.note_home(false, 12_000);
        assert_eq!(t.home_exit(exit, true, 12_400), exit, "back home 0.4 s: BACK");
    }

    fn run(t: &mut KeyTracker, from: u32, to: u32) -> Vec<KeyEvent> {
        let mut v = Vec::new();
        for ms in (from..=to).step_by(10) {
            t.tick(ms, |e| v.push(e));
        }
        v
    }

    #[test]
    fn short_fires_on_release_under_700() {
        let mut t = KeyTracker::new();
        t.down(Key::Menu, 0);
        assert!(run(&mut t, 0, 690).is_empty(), "nothing while held");
        assert_eq!(t.up(Key::Menu, 699), Some(KeyEvent { key: Key::Menu, press: Press::Short }));
        t.down(Key::Menu, 1000);
        run(&mut t, 1000, 1700);
        assert_eq!(t.up(Key::Menu, 1700), None, "700 ms is a long press, not short");
    }

    #[test]
    fn long_fires_while_held_at_700() {
        let mut t = KeyTracker::new();
        t.down(Key::Slot, 0);
        assert!(run(&mut t, 0, 690).is_empty());
        assert_eq!(run(&mut t, 700, 700), [KeyEvent { key: Key::Slot, press: Press::Long }]);
        assert!(run(&mut t, 710, 3000).is_empty(), "once");
        assert_eq!(t.up(Key::Slot, 3000), None, "the release after a long press does nothing");
    }

    #[test]
    fn release_after_long_is_long_up() {
        let mut t = KeyTracker::new();
        t.down(Key::Digit(5), 0);
        run(&mut t, 0, 800);
        assert_eq!(t.release(Key::Digit(5), 800), Some(KeyEvent { key: Key::Digit(5), press: Press::LongUp }));
        t.down(Key::Side(2), 1000);
        t.used(Key::Side(2));
        assert_eq!(t.release(Key::Side(2), 1100), None, "a modifier's release is nothing");
        t.down(Key::Up, 2000);
        run(&mut t, 2000, 2600);
        assert_eq!(t.release(Key::Up, 2600), None, "nor after repeats");
        // KEY-22: SIDE2 held past 700 ms and then used with the knob: its release is nothing either.
        t.down(Key::Side(2), 3000);
        run(&mut t, 3000, 3800);
        t.used(Key::Side(2));
        assert_eq!(t.release(Key::Side(2), 3900), None, "a modifier after its long press");
    }

    #[test]
    fn no_gap_between_short_and_long() {
        let mut t = KeyTracker::new();
        t.down(Key::Hash, 0);
        assert!(run(&mut t, 0, 600).is_empty());
        assert_eq!(t.up(Key::Hash, 600), Some(KeyEvent { key: Key::Hash, press: Press::Short }), "600 ms is short");
        t.down(Key::Hash, 1000);
        assert_eq!(run(&mut t, 1000, 1700), [KeyEvent { key: Key::Hash, press: Press::Long }]);
    }

    #[test]
    fn arrows_repeat_at_10_per_second_after_400() {
        let mut t = KeyTracker::new();
        t.down(Key::Up, 0);
        assert!(run(&mut t, 0, 390).is_empty());
        let v = run(&mut t, 400, 1390);
        assert_eq!(v.len(), 10, "400..1390 ms: 10 repeats");
        assert!(v.iter().all(|e| e.press == Press::Repeat && e.key == Key::Up));
        assert_eq!(t.up(Key::Up, 1400), None, "no extra step on release");
        t.down(Key::Down, 2000);
        assert_eq!(t.up(Key::Down, 2100), Some(KeyEvent { key: Key::Down, press: Press::Short }));
    }

    /// KEY-4: a pass that came late gives two repeats, not all it missed, and the next ones are 100 ms apart again.
    #[test]
    fn a_late_pass_gives_two_repeats() {
        let mut t = KeyTracker::new();
        t.down(Key::Up, u32::MAX - 1000); // across the milliseconds' wrap
        assert_eq!(run(&mut t, 4000, 4000).len(), 2);
        assert!(run(&mut t, 4010, 4090).is_empty());
        assert_eq!(run(&mut t, 4100, 5090).len(), 10);
    }

    /// HOME-17: a key taken by the quick menu gives nothing more: no long press, no repeat, nothing at its release.
    #[test]
    fn killed_keys_give_nothing() {
        let mut t = KeyTracker::new();
        t.down(Key::Up, 0);
        t.down(Key::Star, 0);
        t.kill(Some(Key::Up));
        assert_eq!(run(&mut t, 0, 1000), [KeyEvent { key: Key::Star, press: Press::Long }], "no repeats for UP");
        assert!(t.is_held(Key::Up));
        assert_eq!(t.release(Key::Up, 1000), None);
        t.kill(None);
        assert_eq!(t.release(Key::Star, 1100), None, "not even the release after a long press");
        t.down(Key::Ptt(0), 2000);
        t.kill(Some(Key::Ptt(0)));
        assert_eq!(t.release(Key::Ptt(0), 2100), None, "no short press");
    }

    #[test]
    fn two_keys_held() {
        let mut t = KeyTracker::new();
        t.down(Key::Side(2), 0);
        t.down(Key::Up, 50);
        t.down(Key::Up, 60); // auto-repeat from the PC: ignored
        assert!(t.is_held(Key::Side(2)));
        assert_eq!(t.up(Key::Up, 100).map(|e| e.key), Some(Key::Up));
        assert!(!t.is_held(Key::Up));
        assert_eq!(run(&mut t, 700, 700), [KeyEvent { key: Key::Side(2), press: Press::Long }]);
    }
}
