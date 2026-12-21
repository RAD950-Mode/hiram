//! 0 7 4 6 Dim and 0 7 4 7 Dark after (DISP-15.8, DISP-15.9, ferrite#346).

use super::*;
use crate::lights::{BRIGHTNESS, DIM_DUTY};

fn ready() -> T {
    let t = T::new();
    t.app.set.backlight = 3; // 15 s: the times below are written for it
    t
}

/// DISP-15.8: off by default, the timeout darkens the screen as before.
#[test]
fn disp_15_8_off_by_default() {
    let mut t = ready();
    assert!(!t.app.set.dim);
    t.wait(16_000);
    assert!(t.app.dark() && !t.app.dimmed());
    assert_eq!(t.app.backlight_duty(), 0);
}

/// DISP-15.8: with Dim on, the timeout dims the screen instead (level 1's duty), and it stays dimmed with Dark after
/// at Never; a key brings full brightness back and only wakes, as from dark; the keypad light goes out with it.
#[test]
fn disp_15_8_dims_and_wakes() {
    let mut t = ready();
    t.app.set.dim = true;
    t.app.set.keypad_light = 1; // with the screen
    let full = t.app.backlight_duty();
    assert_eq!(full, BRIGHTNESS[t.app.set.brightness() as usize - 1], "the default level (7; the RM-08's 10)");
    t.wait(16_000);
    assert!(t.app.dimmed() && !t.app.dark());
    assert_eq!(t.app.backlight_duty(), DIM_DUTY);
    assert!(!t.app.keypad_lit(), "the keys go out");
    t.wait(3_600_000);
    assert!(t.app.dimmed(), "Never: dimmed for good");
    let f = t.freq();
    t.tap(Key::Up);
    assert!(!t.app.dimmed() && !t.app.dark());
    assert_eq!(t.app.backlight_duty(), full);
    assert_eq!(t.freq(), f, "the waking press only wakes");
    // receiving wakes it as it wakes a dark screen (0 7 4 4: keys and RX)
    t.wait(16_000);
    assert!(t.app.dimmed());
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (true, true);
    t.wait(200);
    assert!(!t.app.dimmed());
}

/// DISP-15.9: Dark after (0 7 4 7) takes a dimmed screen dark that much later; a key wakes it to full brightness.
#[test]
fn disp_15_9_dark_after() {
    let mut t = ready();
    t.app.set.dim = true;
    t.app.set.dim_off = 1; // 1 min
    t.wait(16_000);
    assert!(t.app.dimmed());
    t.wait(50_000);
    assert!(t.app.dimmed(), "still under a minute dimmed");
    t.wait(11_000);
    assert!(t.app.dark() && !t.app.dimmed());
    assert_eq!(t.app.backlight_duty(), 0);
    t.wake();
    assert!(!t.app.dimmed());
    assert_eq!(t.app.backlight_duty(), BRIGHTNESS[t.app.set.brightness() as usize - 1]);
}

/// DISP-15.8: a dimmed screen doesn't hold the core's speed: the input reason ends as it does when dark (PWR-26.1).
#[test]
fn disp_15_8_dimmed_never_holds_the_clock() {
    let mut t = ready();
    t.app.set.dim = true;
    t.wait(16_000);
    assert!(t.app.dimmed());
    t.app.last_input = t.t; // as if a key had come just now, without waking
    assert_eq!(t.app.clock_reasons(&t.live, t.t) & ferrite_core::clocktree::why::INPUT, 0);
}

/// DISP-15.8: a dimmed screen gets the LED heartbeat as a dark one does; full brightness stops it.
#[test]
fn disp_15_8_dimmed_heartbeat() {
    let mut t = ready();
    t.app.set.dim = true;
    let dev = Device { battery_pct: 90, ..Device::default() };
    let beats = |t: &mut T| {
        let mut on = 0;
        for _ in 0..50 {
            t.wait(100); // a whole 5 s period
            let l = t.app.leds(&t.live, &dev);
            on += (l.red || l.green) as u32;
        }
        on
    };
    assert_eq!(beats(&mut t), 0, "lit: no heartbeat");
    t.wait(16_000);
    assert!(t.app.dimmed());
    assert!(beats(&mut t) > 0, "dimmed: the heartbeat");
    t.tap(Key::Exit);
    assert!(!t.app.dimmed());
    assert_eq!(beats(&mut t), 0, "woken: none again");
}
