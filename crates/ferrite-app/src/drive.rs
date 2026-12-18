//! The RM-08's drive view (0 7 3 5, UI-RULES rule 5's exception): home drawn for driving, the active slot as one
//! big card, the other as a row, C along the bottom ([`crate::screens::home::layout_home::drive`] on the RM-08). Only a drawing of home: its
//! keys are home's. Auto brings it up when the GPS has said the car moves (at least [`ON_KMH`] for [`ON_MS`]) and
//! takes it away when it has said it stopped (under [`OFF_KMH`], or no fix, for [`OFF_MS`]). Kept in the App, not
//! saved: it starts off at every power-on. A portrait screen (the RT-950) never has it; its menu item is greyed.
//!
//! For a passenger: front MENU and EXIT held together on home hide it ([`Drive::hidden`]) until the car next stops
//! (with Always, until the radio is switched off), and bring it back. Not saved either. Two front keys at once, so
//! the driver's hand mic (one key at a time) can't do it by accident, and neither key does its own thing meanwhile.

/// Auto's thresholds: on after 5 s at 10 km/h or more; off after 60 s under 3 km/h or without a fix.
pub const ON_KMH: u16 = 10;
pub const ON_MS: u32 = 5_000;
pub const OFF_KMH: u16 = 3;
pub const OFF_MS: u32 = 60_000;

/// 0 7 3 5's choices, as [`crate::settings::DRIVE_VIEWS`]: Auto, Always, Never.
pub const AUTO: u8 = 0;
pub const ALWAYS: u8 = 1;
pub const NEVER: u8 = 2;

/// [`Drive::bits`]: the speed says otherwise than [`Drive::moving`].
#[cfg(feature = "drive-view")]
const OTHER: u8 = 1;
/// [`Drive::bits`]: hidden by the passenger's MENU + EXIT until the car stops.
#[cfg(feature = "drive-view")]
const HIDDEN: u8 = 2;

/// Auto's state: whether the car moves, whether the speed says otherwise and since when (app time in 0.1 s,
/// wrapping), and whether a passenger hid the view: 4 bytes in all, for the App's RAM budget.
#[cfg(feature = "drive-view")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Drive {
    pub moving: bool,
    bits: u8,
    since: u16,
}

#[cfg(feature = "drive-view")]
impl Drive {
    /// Parked, as at power-on.
    pub const DEFAULT: Drive = Drive { moving: false, bits: 0, since: 0 };

    /// A tick's speed from the GPS fix (None: no fix) at `now` (app ms).
    pub fn step(&mut self, now: u32, speed_kmh: Option<u16>) {
        let other = if self.moving { speed_kmh.is_none_or(|v| v < OFF_KMH) } else { speed_kmh.is_some_and(|v| v >= ON_KMH) };
        if !other {
            self.bits &= !OTHER;
            return;
        }
        let t = (now / 100) as u16;
        if self.bits & OTHER == 0 {
            (self.bits, self.since) = (self.bits | OTHER, t);
        }
        let wait = if self.moving { OFF_MS } else { ON_MS };
        if t.wrapping_sub(self.since) as u32 >= wait / 100 {
            // the car stopped: a passenger's hide is over, the next drive brings the view up again
            self.bits = if self.moving { 0 } else { self.bits & !OTHER };
            self.moving = !self.moving;
        }
    }

    /// Whether 0 7 3 5 at `setting` asks for the drive view now (Auto: while moving), hidden or not.
    pub fn wanted(self, setting: u8) -> bool {
        match setting {
            ALWAYS => true,
            NEVER => false,
            _ => self.moving,
        }
    }

    /// Whether home is drawn as the drive view with 0 7 3 5 at `setting`: wanted and not hidden.
    pub fn shown(self, setting: u8) -> bool {
        self.wanted(setting) && !self.hidden()
    }

    /// A passenger hid it (MENU + EXIT) and the car hasn't stopped since.
    pub fn hidden(self) -> bool {
        self.bits & HIDDEN != 0
    }

    /// MENU + EXIT: hidden, or back.
    pub fn toggle_hidden(&mut self) {
        self.bits ^= HIDDEN;
    }
}

/// Without the drive view (`drive-view` off: the RT-950): nothing kept, never wanted.
#[cfg(not(feature = "drive-view"))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Drive;

#[cfg(not(feature = "drive-view"))]
impl Drive {
    pub const DEFAULT: Drive = Drive;
    pub fn step(&mut self, _now: u32, _speed_kmh: Option<u16>) {}
    pub fn wanted(self, _setting: u8) -> bool {
        false
    }
    pub fn shown(self, _setting: u8) -> bool {
        false
    }
    pub fn hidden(self) -> bool {
        false
    }
    pub fn toggle_hidden(&mut self) {}
}

impl crate::App {
    /// Home is drawn as the drive view now: a landscape screen (a constant: false on the RT-950), not Low Power
    /// Mode's home, and 0 7 3 5 says so (Auto: while moving).
    #[inline(always)]
    pub(crate) fn drive_view(&self) -> bool {
        (const { ferrite_ui::panel::W > ferrite_ui::panel::H }) && self.home_layout() != crate::lpm::HOME_LOW_POWER && self.drive.shown(self.set.drive())
    }

    /// A key went down: front MENU with front EXIT already held (or the other way round) on home while 0 7 3 5 wants
    /// the drive view hides it, or brings it back, for a passenger; neither key does its own thing (hold MENU's V/M,
    /// hold EXIT's A/B) and their releases do nothing. True when it was the combo. A constant false on the RT-950.
    #[inline(always)]
    pub(crate) fn drive_combo_down(&mut self, key: ferrite_core::keys::Key, now: u32) -> bool {
        use ferrite_core::keys::Key;
        if const { ferrite_ui::panel::W <= ferrite_ui::panel::H } {
            return false;
        }
        let other = match key {
            Key::FrontMenu => Key::FrontExit,
            Key::FrontExit => Key::FrontMenu,
            _ => return false,
        };
        if !self.keys.is_held(other)
            || !matches!(self.screen, crate::screens::Screen::Home)
            || self.home_layout() == crate::lpm::HOME_LOW_POWER
            || !self.drive.wanted(self.set.drive())
        {
            return false;
        }
        self.keys.down(key, now);
        self.keys.kill(Some(key));
        self.keys.kill(Some(other));
        self.drive.toggle_hidden();
        if self.drive.hidden() {
            self.show_toast(b"Drive view hidden", by_radio!(b"till you stop", rm08 = b"till stopped"), false);
        } else {
            self.show_toast(b"Drive view back", b"", false);
        }
        true
    }
}

#[cfg(all(test, feature = "drive-view"))]
mod tests {
    use super::*;

    /// Steps `d` once a second from `t0` for `secs` seconds at `speed`; the time after.
    fn run(d: &mut Drive, t0: u32, secs: u32, speed: Option<u16>) -> u32 {
        for i in 0..=secs {
            d.step(t0 + i * 1000, speed);
        }
        t0 + secs * 1000
    }

    #[test]
    fn auto_comes_up_after_five_seconds_moving() {
        let mut d = Drive::DEFAULT;
        let t = run(&mut d, 1000, 4, Some(ON_KMH));
        assert!(!d.moving, "4 s at 10 km/h: not yet");
        d.step(t + 1000, Some(ON_KMH));
        assert!(d.moving, "5 s at 10 km/h: up");
        assert!(d.shown(AUTO));
    }

    #[test]
    fn a_short_burst_does_not_bring_it_up() {
        let mut d = Drive::DEFAULT;
        let t = run(&mut d, 0, 4, Some(30));
        let t = run(&mut d, t + 1000, 3, Some(9));
        run(&mut d, t + 1000, 4, Some(30));
        assert!(!d.moving, "two 4 s bursts with a slow gap between: still parked");
        assert!(!d.shown(AUTO));
    }

    #[test]
    fn auto_goes_after_a_minute_stopped() {
        let mut d = Drive::DEFAULT;
        let t = run(&mut d, 0, 6, Some(50));
        assert!(d.moving);
        // a stop at the lights (under a minute) keeps it
        let t = run(&mut d, t + 1000, 59, Some(0));
        assert!(d.moving, "59 s stopped: still up");
        let t = run(&mut d, t + 1000, 10, Some(40));
        assert!(d.moving);
        // between 3 and 10 km/h, crawling: neither starts nor stops it
        let t = run(&mut d, t + 1000, 120, Some(5));
        assert!(d.moving, "crawling at 5 km/h: still up");
        let t = run(&mut d, t + 1000, 59, Some(2));
        assert!(d.moving);
        d.step(t + 1000, Some(2));
        assert!(!d.moving, "60 s under 3 km/h: gone");
    }

    #[test]
    fn auto_goes_after_a_minute_without_a_fix() {
        let mut d = Drive::DEFAULT;
        let t = run(&mut d, 0, 6, Some(50));
        assert!(d.moving);
        let t = run(&mut d, t + 1000, 59, None);
        assert!(d.moving, "a tunnel under a minute: still up");
        let t = run(&mut d, t + 1000, 2, Some(50));
        let t = run(&mut d, t + 1000, 60, None);
        assert!(!d.moving, "60 s without a fix: gone");
        run(&mut d, t + 1000, 120, None);
        assert!(!d.moving, "no fix never brings it up");
    }

    #[test]
    fn always_and_never() {
        let mut d = Drive::DEFAULT;
        assert!(d.shown(ALWAYS) && !d.shown(NEVER) && !d.shown(AUTO), "parked");
        run(&mut d, 0, 6, Some(50));
        assert!(d.shown(ALWAYS) && !d.shown(NEVER) && d.shown(AUTO), "moving");
    }

    /// HOME-21: hidden until the car stops, the same keys bring it back
    #[test]
    fn hidden_until_the_car_stops() {
        let mut d = Drive::DEFAULT;
        let t = run(&mut d, 0, 6, Some(50));
        d.toggle_hidden();
        assert!(d.wanted(AUTO) && !d.shown(AUTO) && !d.shown(ALWAYS), "hidden while moving");
        let t = run(&mut d, t + 1000, 59, Some(0));
        assert!(d.hidden(), "a stop at the lights: still hidden");
        let t = run(&mut d, t + 1000, 10, Some(40));
        d.toggle_hidden();
        assert!(d.shown(AUTO), "the same keys bring it back");
        d.toggle_hidden();
        let t = run(&mut d, t + 1000, 61, Some(0));
        assert!(!d.moving && !d.hidden(), "a minute stopped: the hide is over");
        run(&mut d, t + 1000, 6, Some(50));
        assert!(d.shown(AUTO), "the next drive: up again");
        assert_eq!(core::mem::size_of::<Drive>(), 4, "the App's RAM budget");
    }
}
