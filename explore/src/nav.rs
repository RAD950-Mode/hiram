//! Keys and the knob to page steps and the two exits, as plain logic (tested on the PC).
//!
//! The key names in keypad.md are from stock's code, not checked on a radio, so nothing here depends on them:
//! - a short press (released within [`LONG_MS`]) of **any** front key steps to the next page; the power knob's
//!   push (PE0) steps back;
//! - turning the channel knob steps either way, whatever its counts per click;
//! - **hold the power knob (PE0) [`EXIT_MS`]**: off (PC15 low);
//! - **hold the key on PC1 (EXIT by stock's table) [`EXIT_MS`]**: the stock bootloader;
//! - on the serial page, hold any other front key [`LONG_MS`]: Bluetooth module power on or off (listen only).
//!
//! A key only counts once it has been seen up since start-up ("armed"): the knob is still held from switching on
//! when the image starts, and a pin that isn't a key at all (or is stuck low) must never fire an exit.

/// Key indexes: the five front keys PC0-PC4, then the power knob's push PE0.
pub const KEYS: usize = 6;
pub const PC1: usize = 1;
pub const PE0: usize = 5;
/// Pin and stock's name for each (keypad.md, "L": unchecked).
pub const KEY_PIN: [&str; KEYS] = ["PC0", "PC1", "PC2", "PC3", "PC4", "PE0"];
pub const KEY_NAME: [&str; KEYS] = ["\"-\"", "EXIT", "MENU", "BAND", "PUSH", "KNOB"];

/// A long press: the Bluetooth toggle; shorter is a page step.
pub const LONG_MS: u32 = 1000;
/// The exits' hold.
pub const EXIT_MS: u32 = 2000;
/// The channel knob: counts with no new count for this long make one page step.
pub const KNOB_IDLE_MS: u32 = 120;
/// Or this many counts at once (a click of a 4-count encoder) make one step at once.
pub const KNOB_STEP: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Next,
    Prev,
    ToggleBt,
    PowerOff,
    Bootloader,
}

/// Which exit is being held, for the footer's countdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Off,
    Boot,
}

#[derive(Default)]
pub struct Nav {
    armed: u8,
    down: u8,
    since: [u32; KEYS],
    /// The key's long action already fired: its release is not a page step.
    used: u8,
    enc_last: Option<i32>,
    enc_acc: i32,
    enc_at: u32,
}

impl Nav {
    pub const fn new() -> Self {
        Nav { armed: 0, down: 0, since: [0; KEYS], used: 0, enc_last: None, enc_acc: 0, enc_at: 0 }
    }

    /// Which keys are armed (bit i: key i seen up since start-up).
    pub fn armed(&self) -> u8 {
        self.armed
    }

    /// One poll: `keys` debounced (bit i = key i held down), `enc` the knob's running count. At most one action.
    /// On the Keys page (`keys_page`) the keys and the knob are under test: only a short tap of the power knob (PE0)
    /// steps (to the next page); the two exits work as everywhere.
    pub fn step(&mut self, now: u32, keys: u8, enc: i32, serial_page: bool, keys_page: bool) -> Action {
        let mut act = Action::None;
        for i in 0..KEYS {
            let bit = 1u8 << i;
            let is_down = keys & bit != 0;
            if !is_down {
                if self.down & bit != 0 {
                    // released
                    self.down &= !bit;
                    let held = now.wrapping_sub(self.since[i]);
                    if self.used & bit == 0 && held < LONG_MS && act == Action::None {
                        act = match (i == PE0, keys_page) {
                            (true, true) => Action::Next,
                            (true, false) => Action::Prev,
                            (false, true) => Action::None,
                            (false, false) => Action::Next,
                        };
                    }
                    self.used &= !bit;
                }
                self.armed |= bit;
                continue;
            }
            if self.armed & bit == 0 {
                continue;
            }
            if self.down & bit == 0 {
                self.down |= bit;
                self.since[i] = now;
                continue;
            }
            if self.used & bit != 0 || act != Action::None {
                continue;
            }
            let held = now.wrapping_sub(self.since[i]);
            let fire = match i {
                PE0 if held >= EXIT_MS => Action::PowerOff,
                PC1 if held >= EXIT_MS => Action::Bootloader,
                PE0 | PC1 => Action::None,
                _ if serial_page && held >= LONG_MS => Action::ToggleBt,
                _ => Action::None,
            };
            if fire != Action::None {
                self.used |= bit;
                act = fire;
            }
            // a front key held past a long press without an action is not a page step either
            if held >= LONG_MS && i != PE0 && i != PC1 {
                self.used |= bit;
            }
        }
        // the channel knob
        let last = *self.enc_last.get_or_insert(enc);
        if enc != last {
            self.enc_acc += enc.wrapping_sub(last);
            self.enc_last = Some(enc);
            self.enc_at = now;
        }
        if keys_page {
            self.enc_acc = 0;
        }
        if act == Action::None
            && self.enc_acc != 0
            && (self.enc_acc.abs() >= KNOB_STEP || now.wrapping_sub(self.enc_at) >= KNOB_IDLE_MS)
        {
            act = if self.enc_acc > 0 { Action::Next } else { Action::Prev };
            self.enc_acc = 0;
        }
        act
    }

    /// An exit being held and the ms left to it (for the footer), before it fires.
    pub fn hold(&self, now: u32) -> Option<(Hold, u32)> {
        for (i, h) in [(PE0, Hold::Off), (PC1, Hold::Boot)] {
            let bit = 1u8 << i;
            if self.down & bit != 0 && self.used & bit == 0 {
                let held = now.wrapping_sub(self.since[i]);
                if held >= 300 {
                    return Some((h, EXIT_MS.saturating_sub(held)));
                }
            }
        }
        None
    }
}

/// The exits alone, for the fault path (interrupts off, nothing else running): the same holds on raw pin reads.
#[derive(Default)]
pub struct FaultExits {
    armed: u8,
    since: [Option<u32>; 2],
}

impl FaultExits {
    pub const fn new() -> Self {
        FaultExits { armed: 0, since: [None; 2] }
    }

    /// `knob` and `pc1` true while held down; `now` in ms.
    pub fn step(&mut self, now: u32, knob: bool, pc1: bool) -> Action {
        for (j, (down, act)) in [(knob, Action::PowerOff), (pc1, Action::Bootloader)].into_iter().enumerate() {
            if !down {
                self.armed |= 1 << j;
                self.since[j] = None;
                continue;
            }
            if self.armed & 1 << j == 0 {
                continue;
            }
            let t = *self.since[j].get_or_insert(now);
            if now.wrapping_sub(t) >= EXIT_MS {
                self.since[j] = None;
                self.armed &= !(1 << j);
                return act;
            }
        }
        Action::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_page_only_the_knob_tap_steps() {
        let mut n = Nav::new();
        let mut acts = vec![];
        for t in (0..3000).step_by(10) {
            let keys = if (100..300).contains(&t) { 1 << 2 } else if (1000..1200).contains(&t) { 1 << PE0 } else { 0 };
            let enc = if t >= 500 { 8 } else { 0 };
            let a = n.step(t, keys, enc, false, true);
            if a != Action::None {
                acts.push((t, a));
            }
        }
        assert_eq!(acts, vec![(1200, Action::Next)]);
    }

    fn run(n: &mut Nav, from: u32, to: u32, keys: u8, enc: i32, serial: bool) -> Vec<(u32, Action)> {
        let mut v = Vec::new();
        let mut t = from;
        while t < to {
            let a = n.step(t, keys, enc, serial, false);
            if a != Action::None {
                v.push((t, a));
            }
            t += 10;
        }
        v
    }

    #[test]
    fn held_at_start_never_fires() {
        let mut n = Nav::new();
        // the knob held from switching on, for 5 s: no off, and its release is no page step
        assert!(run(&mut n, 0, 5000, 1 << PE0, 0, false).is_empty());
        assert!(run(&mut n, 5000, 5100, 0, 0, false).is_empty());
        // PC1 stuck low from the start: never the bootloader
        let mut n = Nav::new();
        assert!(run(&mut n, 0, 10_000, 1 << PC1, 0, false).is_empty());
    }

    #[test]
    fn short_presses_step_pages() {
        let mut n = Nav::new();
        run(&mut n, 0, 50, 0, 0, false);
        for i in 0..5 {
            assert!(run(&mut n, 100, 300, 1 << i, 0, false).is_empty());
            assert_eq!(run(&mut n, 300, 320, 0, 0, false), vec![(300, Action::Next)], "key {i}");
        }
        assert!(run(&mut n, 400, 600, 1 << PE0, 0, false).is_empty());
        assert_eq!(run(&mut n, 600, 620, 0, 0, false), vec![(600, Action::Prev)]);
    }

    #[test]
    fn exits_after_two_seconds() {
        let mut n = Nav::new();
        run(&mut n, 0, 50, 0, 0, false);
        let v = run(&mut n, 100, 3000, 1 << PE0, 0, false);
        assert_eq!(v, vec![(2100, Action::PowerOff)]);
        assert!(run(&mut n, 3000, 3100, 0, 0, false).is_empty(), "no page step after the exit");
        let v = run(&mut n, 3100, 6000, 1 << PC1, 0, false);
        assert_eq!(v, vec![(5100, Action::Bootloader)]);
        assert_eq!(n.hold(5000), None);
    }

    #[test]
    fn hold_countdown() {
        let mut n = Nav::new();
        run(&mut n, 0, 50, 0, 0, false);
        run(&mut n, 100, 1100, 1 << PE0, 0, false);
        assert_eq!(n.hold(1100), Some((Hold::Off, 1000)));
    }

    #[test]
    fn bluetooth_toggle_only_on_the_serial_page() {
        let mut n = Nav::new();
        run(&mut n, 0, 50, 0, 0, true);
        assert!(run(&mut n, 100, 2000, 1 << 2, 0, false).is_empty());
        assert!(run(&mut n, 2000, 2100, 0, 0, false).is_empty(), "a long press is no page step");
        assert_eq!(run(&mut n, 2100, 3500, 1 << 2, 0, true), vec![(3100, Action::ToggleBt)]);
        // PC1 never toggles: it is the bootloader's key
        assert_eq!(run(&mut n, 3500, 4000, 0, 0, true), vec![]);
        assert_eq!(run(&mut n, 4000, 5500, 1 << PC1, 0, true), vec![]);
    }

    #[test]
    fn knob_steps_whatever_its_counts_per_click() {
        let mut n = Nav::new();
        assert!(run(&mut n, 0, 50, 0, 0, false).is_empty());
        // 4 counts at once: one step at once
        assert_eq!(run(&mut n, 50, 60, 0, 4, false), vec![(50, Action::Next)]);
        // 2 counts back: one step once the knob rests
        assert_eq!(run(&mut n, 60, 400, 0, 2, false), vec![(180, Action::Prev)]);
        // 1 count: one step
        assert_eq!(run(&mut n, 400, 700, 0, 3, false), vec![(520, Action::Next)]);
    }

    #[test]
    fn fault_exits() {
        let mut f = FaultExits::new();
        // held at the fault: not armed
        for t in (0..5000).step_by(10) {
            assert_eq!(f.step(t, true, true), Action::None);
        }
        assert_eq!(f.step(5000, false, false), Action::None);
        let mut got = None;
        for t in (5010..8000).step_by(10) {
            if let a @ (Action::PowerOff | Action::Bootloader) = f.step(t, false, true) {
                got = Some((t, a));
                break;
            }
        }
        assert_eq!(got, Some((7010, Action::Bootloader)));
    }
}
