//! Backlight, LEDs, auto key lock and auto power off (decision 63, KEY-20).

use super::*;
use crate::settings::Settings;

fn dev(pct: u8, low: bool) -> Device {
    let mut d = Device { battery_pct: pct, battery_low: low, ..Default::default() };
    if ferrite_core::model::FIXED_SUPPLY {
        // the RM-08's supply in the same colours: above its sense's range normal (green), 11.4 V amber, 10.4 V red
        d.battery_mv = match pct {
            p if p > 80 => ferrite_core::model::SUPPLY_ABOVE,
            p if p > 30 && !low => 11_400,
            _ => 10_400,
        };
    }
    d
}

/// The screen goes dark after the backlight time; the key that wakes it does nothing else; PTT acts at once.
#[test]
fn dark_and_wake() {
    let mut t = T::new();
    t.app.set.backlight = 3; // 15 s: the times below are written for it
    t.wait(16_000);
    assert!(t.app.dark(), "15 s by default");
    let f = t.freq();
    t.tap(Key::Up);
    assert!(!t.app.dark());
    assert_eq!(t.freq(), f, "the waking press only wakes");
    t.tap(Key::Up);
    assert_ne!(t.freq(), f, "the next one acts");
    t.wait(16_000);
    assert!(t.app.dark());
    t.knob(1);
    assert!(!t.app.dark());
    assert_eq!(t.freq(), f + 1_250, "the knob wakes only too");
    // Receiving keeps it lit.
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (true, true);
    t.wait(30_000);
    assert!(!t.app.dark());
    // Never.
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (false, false);
    t.app.set.backlight = 0;
    t.wait(70_000);
    assert!(!t.app.dark());
}

/// LEDs: red TX, green RX; dark: the heartbeat in the battery's colour; DISP-21.1: red, green, red while something is
/// unread, one colour at a time; DISP-21.2: each flash 120 ms.
#[test]
fn led_heartbeat() {
    let mut t = T::new();
    t.app.set.backlight = 3; // 15 s: the times below are written for it
    t.live.tx.keyed = true;
    let l = t.app.leds(&t.live, &dev(90, false));
    assert!(l.red && !l.green);
    t.live.tx.keyed = false;
    (t.live.slots[1].squelch_open, t.live.slots[1].carrier) = (true, true);
    let l = t.app.leds(&t.live, &dev(90, false));
    assert!(l.green && !l.red);
    (t.live.slots[1].squelch_open, t.live.slots[1].carrier) = (false, false);
    assert_eq!(t.app.leds(&t.live, &dev(90, false)), crate::lights::Leds::default(), "lit screen: no heartbeat");
    // Dark: sample a whole 5 s period in 10 ms steps and count the flashes and their colour.
    t.wait(16_000);
    let count = |t: &mut T, d: Device, period: u32| {
        let (mut flashes, mut on, mut colour) = (0, false, (false, false));
        while !t.t.is_multiple_of(period) {
            t.t += 10;
            t.app.tick(t.t, &t.live, &store());
        }
        for _ in 0..period / 10 {
            let l = t.app.leds(&t.live, &d);
            t.t += 10;
            t.app.tick(t.t, &t.live, &store());
            if (l.red || l.green) && !on {
                flashes += 1;
                colour = (l.red, l.green);
            }
            on = l.red || l.green;
        }
        (flashes, colour)
    };
    assert_eq!(count(&mut t, dev(90, false), 5000), (1, (false, true)), "green above 80 %");
    assert_eq!(count(&mut t, dev(50, false), 5000), (1, (true, true)), "yellow: both");
    assert_eq!(count(&mut t, dev(10, true), 5000), (1, (true, false)), "red at the low warning");
    assert_eq!(count(&mut t, dev(25, false), 5000), (1, (true, false)), "SBAR-9.1: red at 30 % and below");
    if !ferrite_core::model::FIXED_SUPPLY {
        // SBAR-9.3 (#658): the power-up reading climbs from low; until it settles only the warning colours it
        let settling = Device { battery_settling: true, ..dev(25, false) };
        assert_eq!(count(&mut t, settling, 5000), (1, (false, true)), "settling: not red from the sagged reading");
        let warned = Device { battery_settling: true, ..dev(10, true) };
        assert_eq!(count(&mut t, warned, 5000), (1, (true, false)), "settling: the warning still red");
    }
    t.app.inbox = 1;
    assert_eq!(count(&mut t, dev(90, false), 2000).0, 3, "three flashes every 2 s while unread");
    let mut seen = std::vec::Vec::new();
    for _ in 0..200 {
        let l = t.app.leds(&t.live, &dev(50, false));
        assert!(!(l.red && l.green), "never both at once");
        if (l.red || l.green) && seen.last() != Some(&(l.red, l.green)) {
            seen.push((l.red, l.green));
        }
        t.t += 10;
        t.app.tick(t.t, &t.live, &store());
    }
    assert_eq!(seen, [(true, false), (false, true), (true, false)], "red, green, red");
    let lit = (0..200).filter(|_| {
        let l = t.app.leds(&t.live, &dev(50, false));
        t.t += 10;
        t.app.tick(t.t, &t.live, &store());
        l.red || l.green
    });
    assert_eq!(lit.count(), 36, "DISP-21.2: three 120 ms flashes in 2 s");
    t.app.set.leds = 1;
    assert_eq!(count(&mut t, dev(90, false), 5000).0, 0, "RX and TX only: no heartbeat");
}

/// KEY-20 (and KEY-15, which names it): the keys lock after the set time without a key; receiving doesn't
/// hold it off. Auto lock is always Keypad, with no popup: * is a locked key at once.
#[test]
fn auto_key_lock() {
    let mut t = T::new();
    t.app.set.auto_lock = 1; // 30 s
    t.app.set.backlight = 0;
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (true, true);
    t.tap(Key::Up);
    t.wait(29_000);
    assert!(!t.app.locked());
    t.wait(2_000);
    assert_eq!(t.app.lock_mode(), Some(crate::settings::Lock::Keypad));
    assert!(t.app.toast.is_none(), "no popup");
    t.tap(Key::Star);
    assert_eq!(t.app.lock_mode(), Some(crate::settings::Lock::Keypad), "* doesn't choose");
    t.hold(Key::Hash);
    assert!(!t.app.locked(), "hold # unlocks");
}

/// Auto power off: a warning 10 s before, any key or a slot receiving starts the time again.
#[test]
fn auto_power_off() {
    let mut t = T::new();
    t.app.set.auto_off = 1; // 30 min
    t.app.set.backlight = 0;
    t.wait(29 * 60_000 + 51_000);
    assert!(t.app.toast.is_some(), "the warning");
    assert!(!t.app.take_power_off());
    t.tap(Key::Up);
    t.wait(29 * 60_000);
    assert!(!t.app.take_power_off(), "the key started it again");
    t.wait(61_000);
    assert!(t.app.take_power_off());
}

/// The keypad light (0 7 4 5).
#[test]
fn keypad_light() {
    let mut t = T::new();
    t.app.set.backlight = 3; // 15 s: the times below are written for it
    assert!(t.app.keypad_lit(), "with the screen");
    t.wait(16_000);
    assert!(!t.app.keypad_lit());
    t.app.set.keypad_light = 3;
    assert!(t.app.keypad_lit(), "always");
    t.app.set.keypad_light = 2;
    t.tap(Key::Up);
    t.tap(Key::Up);
    assert!(t.app.keypad_lit(), "after a key");
    t.wait(6_000);
    assert!(!t.app.keypad_lit());
}

/// DISP-15.1, DISP-15.3, DISP-15.4, DISP-15.5, DISP-15.6: 0 7 4 4 decides whether receive and transmit wake the screen
/// and hold it lit; keys always do. Auto power off still counts them whatever it says. Broadcast FM never wakes it.
#[test]
fn wake_screen_on() {
    let mut t = T::new();
    t.app.set.backlight = 3; // 15 s
    t.app.set.wake_on = 0; // keys
    t.wait(16_000);
    assert!(t.app.dark());
    (t.live.slots[1].squelch_open, t.live.slots[1].carrier) = (true, true);
    t.wait(1_000);
    assert!(t.app.dark(), "keys only: receive leaves it dark");
    (t.live.slots[1].squelch_open, t.live.slots[1].carrier) = (false, false);
    t.app.set.wake_on = 1; // keys and receive (the default)
    assert_eq!(Settings::DEFAULT.wake_on, 1);
    (t.live.slots[1].squelch_open, t.live.slots[1].carrier) = (true, true);
    t.wait(200);
    assert!(!t.app.dark(), "receive wakes it");
    t.wait(30_000);
    assert!(!t.app.dark(), "and holds it lit");
    (t.live.slots[1].squelch_open, t.live.slots[1].carrier) = (false, false);
    t.wait(16_000);
    assert!(t.app.dark());
    t.live.tx.keyed = true; // VOX or a beacon: no key pressed
    t.wait(1_000);
    assert!(t.app.dark(), "keys and receive: transmit doesn't wake it");
    t.app.set.wake_on = 2;
    t.wait(200);
    assert!(!t.app.dark(), "keys, receive and transmit");
    t.live.tx.keyed = false;
    // Broadcast FM never wakes it, nor lights the LED.
    t.wait(16_000);
    assert!(t.app.dark());
    t.live.mode = ferrite_core::msg::ModeLive::Fm { freq: 10_050, ps: [b' '; 8], rt: [0; 64], rssi: 40, snr: 20, stereo: true, pty: 0, heard: true };
    t.wait(1_000);
    assert!(t.app.dark(), "broadcast plays: still dark");
    assert!(!t.app.leds(&t.live, &dev(90, false)).green, "no receive LED for broadcast");
}

/// DISP-15.7: the APRS slot receiving leaves a dark screen dark (auto power off still counts it); a voice slot
/// still wakes it.
#[test]
fn aprs_slot_never_wakes_the_screen() {
    let mut t = T::new();
    t.app.set.backlight = 3; // 15 s
    t.app.set_aprs_mode(true);
    t.wait(16_000);
    assert!(t.app.dark());
    (t.live.slots[2].squelch_open, t.live.slots[2].carrier) = (true, true);
    t.wait(1_000);
    assert!(t.app.dark(), "a packet on C: still dark");
    (t.live.slots[2].squelch_open, t.live.slots[2].carrier) = (false, false);
    t.app.notify_message(b"VA7IF", b"73");
    t.wait(200);
    assert!(!t.app.dark(), "a message to us wakes it");
    t.wait(16_000);
    assert!(t.app.dark());
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (true, true);
    t.wait(200);
    assert!(!t.app.dark(), "voice on A wakes it");
}

/// DISP-15.10 (ferrite#902): a channel with a receive tone, another station on its frequency with another tone: each
/// of its signals wakes the screen the first few times and for the first minute, then none does, though the slot
/// shows it heard (its squelch stays open in the snapshot). The right tone still wakes it, and keys. The Radio
/// task's count ([`ferrite_core::wakehush::Hush`]) is run here as it runs it.
#[test]
fn wrong_tone_stops_waking_the_screen() {
    let mut t = T::new();
    t.app.set.backlight = 3; // 15 s
    let mut hush = ferrite_core::wakehush::Hush::new();
    let (f, tone) = (14_652_000, 1000);
    // 16 s quiet, then one 3 s signal, a snapshot every 100 ms; whether it woke the screen
    let mut now = 0u32;
    let mut signal = |t: &mut T, now: &mut u32, toned: bool| -> bool {
        t.wait(16_000);
        *now += 16_000;
        assert!(t.app.dark());
        let mut woke = false;
        for k in 0..30 {
            let heard = toned && k >= 2; // the chip hears a tone some 200 ms in
            let s = &mut t.live.slots[0];
            (s.squelch_open, s.carrier) = (true, true);
            let h = hush.tick(*now, f, tone, true, heard);
            t.live.hushed = h as u8;
            t.wait(100);
            *now += 100;
            woke |= !t.app.dark();
        }
        let s = &mut t.live.slots[0];
        (s.squelch_open, s.carrier) = (false, false);
        t.live.hushed = hush.tick(*now, f, tone, false, false) as u8;
        woke
    };
    for k in 0..4 {
        assert!(signal(&mut t, &mut now, false), "wrong tone {k}: within the first minute it wakes the screen");
    }
    assert!(!signal(&mut t, &mut now, false), "past the first few and the minute: it doesn't");
    assert!(!signal(&mut t, &mut now, false), "nor the next");
    assert!(signal(&mut t, &mut now, true), "the right tone wakes it");
    assert!(signal(&mut t, &mut now, false), "and starts the count afresh");
    // keys still wake it
    t.wait(16_000);
    t.tap(Key::Up);
    assert!(!t.app.dark());
}

/// DISP-15.6, PWR-17: with keys only waking the screen, a slot receiving still holds auto power off off.
#[test]
fn auto_off_counts_receive_whatever_wakes() {
    let mut t = T::new();
    t.app.set.auto_off = 1; // 30 min
    t.app.set.wake_on = 0;
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (true, true);
    t.wait(31 * 60_000);
    assert!(!t.app.take_power_off());
    assert!(t.app.dark(), "the screen went dark all the same");
}

/// DISP-26: 0 7 4 3 on (the default): a lit screen stays lit through a long transmission, past the timeout; off:
/// the backlight is dark while keyed and back after, the timeout where it was.
#[test]
fn backlight_on_transmit() {
    let mut t = T::new();
    t.app.set.backlight = 3; // 15 s
    const { assert!(Settings::DEFAULT.tx_light) };
    t.wait(5_000);
    t.live.tx.keyed = true;
    t.wait(60_000);
    assert!(!t.app.dark() && t.app.backlight_duty() > 0, "lit through the transmission");
    t.live.tx.keyed = false;
    t.wait(16_000);
    assert!(t.app.dark(), "the timeout runs again after it");
    // Off: dark while keyed, whatever 0 7 4 4 says.
    t.app.set.tx_light = false;
    t.tap(Key::Up);
    assert!(t.app.backlight_duty() > 0);
    t.live.tx.keyed = true;
    t.wait(200);
    assert_eq!(t.app.backlight_duty(), 0, "dark while keyed");
    assert!(!t.app.keypad_lit(), "the keypad light with it");
    t.live.tx.keyed = false;
    t.wait(200);
    assert!(t.app.backlight_duty() > 0, "back at unkey");
}

/// DISP-16.1, DISP-23: 0 7 4 2's levels 1-10 as PWM duty, rising, 10 full on, 0 while dark; night red keeps its own
/// level, and 0 7 4 2 sets the one for the theme in use.
#[test]
fn brightness_levels() {
    use crate::lights::BRIGHTNESS;
    let mut t = T::new();
    t.app.set.backlight = 3;
    let want_def = if ferrite_core::model::MODEL.id == 2 || cfg!(feature = "flavour-hiram") { 10 } else { 7 };
    assert_eq!(Settings::DEFAULT.brightness, want_def);
    assert_eq!(t.app.backlight_duty(), BRIGHTNESS[want_def as usize - 1]);
    assert!(BRIGHTNESS.windows(2).all(|w| w[0] < w[1]) && BRIGHTNESS[9] == 1000 && BRIGHTNESS[0] == 45);
    // Roughly geometric: each step between 1.3 and 1.5 times the last.
    assert!(BRIGHTNESS.windows(2).all(|w| (130..=150).contains(&(w[1] as u32 * 100 / w[0] as u32))));
    assert!(crate::screens::groups::change(&mut t.app, &[7, 4, 2], 5));
    assert_eq!((t.app.set.brightness, t.app.backlight_duty()), (10, 1000), "10 at most");
    // Night red: its own level (3 by default), set apart from the others'.
    t.app.set.theme = crate::settings::NIGHT_RED;
    assert_eq!(t.app.backlight_duty(), BRIGHTNESS[2]);
    assert!(crate::screens::groups::change(&mut t.app, &[7, 4, 2], -5));
    assert_eq!((t.app.set.brightness_night, t.app.set.brightness), (1, 10), "1 at least; the day level untouched");
    t.app.set.theme = 0;
    assert_eq!(t.app.backlight_duty(), 1000);
    t.wait(16_000);
    assert_eq!(t.app.backlight_duty(), 0, "dark");
}

/// DISP-22, DISP-22.1: the keypad light, when lit, at the screen's level (night red's in night red) on its half
/// curve; 0 when off, and lit at that level while the screen is dark with "always".
#[test]
fn keypad_light_dims_with_the_screen() {
    use crate::lights::{BRIGHTNESS, KEYPAD_MAX};
    let half = |d: u16| (d as u32 * KEYPAD_MAX as u32 / 1000) as u16;
    let mut t = T::new();
    t.app.set.backlight = 3;
    t.app.set.keypad_light = 1;
    assert_eq!(t.app.keypad_duty(), half(t.app.backlight_duty()));
    assert!(crate::screens::groups::change(&mut t.app, &[7, 4, 2], -3));
    let i = t.app.set.brightness as usize - 1;
    assert_eq!((t.app.keypad_duty(), t.app.backlight_duty()), (half(BRIGHTNESS[i]), BRIGHTNESS[i]));
    t.app.set.theme = crate::settings::NIGHT_RED;
    assert_eq!(t.app.keypad_duty(), half(BRIGHTNESS[t.app.set.brightness_night as usize - 1]));
    t.app.set.theme = 0;
    t.app.set.keypad_light = 0;
    assert_eq!(t.app.keypad_duty(), 0, "off");
    t.app.set.keypad_light = 3;
    t.wait(16_000);
    assert_eq!((t.app.backlight_duty(), t.app.keypad_duty()), (0, half(BRIGHTNESS[i])), "always: lit while the screen is dark");
    t.app.set.keypad_light = 1;
    assert_eq!(t.app.keypad_duty(), 0, "with the screen: dark with it");
    assert_eq!(half(1000), 500, "DISP-22.1: a 50 % top");
}

/// DISP-22: "on key press" lights the keypad for 5 s after any key, the one that woke the screen too.
#[test]
fn keypad_light_on_key_press() {
    let mut t = T::new();
    t.app.set.backlight = 3;
    t.app.set.keypad_light = 2;
    t.wait(16_000);
    assert!(t.app.dark() && !t.app.keypad_lit());
    t.tap(Key::Up); // only wakes the screen
    assert!(!t.app.dark());
    assert!(t.app.keypad_lit(), "the waking key lights it");
    t.wait(5_000);
    assert!(!t.app.keypad_lit(), "5 s after");
    t.knob(1);
    assert!(t.app.keypad_lit(), "the knob too");
}

/// LINK-19, DISP-15.1: a remote key or knob step on a dark screen lights it and acts (the PC or phone can't see the
/// screen is dark); a key on the radio still only wakes it.
#[test]
fn remote_key_wakes_and_acts() {
    use crate::remote::{Press, BY_BT};
    let mut t = T::new();
    t.app.set.backlight = 3;
    t.wait(16_000);
    assert!(t.app.dark());
    let f = t.freq();
    let up = (0..=ferrite_core::link::key::LAST_CODE).find(|&c| ferrite_core::keys::key(c) == Some(Key::Up)).unwrap();
    t.app.remote_press(up, Press::Short, BY_BT, t.t, &store()).unwrap();
    assert!(!t.app.dark(), "lit");
    assert_ne!(t.freq(), f, "and the key acted");
    t.wait(16_000);
    assert!(t.app.dark());
    let f = t.freq();
    t.app.remote_knob(1, t.t, &store()).unwrap();
    assert!(!t.app.dark());
    assert_ne!(t.freq(), f, "the remote knob acts too");
}

/// PWR-26.1: the key that wakes the screen is a reason for the build's speed at once, so the wake's full redraw
/// runs at 120 MHz (judged from the screen's state, not the backlight's duty, which is still 0 as it ramps: on
/// black the wake redraw took 885 ms at 24 MHz, Nov 3, 2026).
#[test]
fn waking_key_raises_the_clock() {
    use ferrite_core::clocktree::why;
    let mut t = T::new();
    t.app.set.backlight = 3;
    t.wait(16_000);
    assert!(t.app.dark());
    assert_eq!(t.app.clock_reasons(&t.live, t.t) & why::INPUT, 0, "dark and idle: no input reason");
    t.tap(Key::Up);
    assert_eq!(t.app.clock_reasons(&t.live, t.t) & why::INPUT, why::INPUT, "the waking key");
}

/// SQL-13.1: level 0 or monitor opens the audio, not the carrier: the green LED and the receive activity that keeps
/// the screen lit go by a carrier (level 0 kept the LED lit and the screen awake on an empty channel).
#[test]
fn an_open_squelch_without_a_carrier_lights_nothing() {
    let mut t = T::new();
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (true, false); // level 0 on an empty channel
    assert!(!t.app.leds(&t.live, &dev(90, false)).green, "no carrier: no green");
    t.live.slots[0].carrier = true;
    assert!(t.app.leds(&t.live, &dev(90, false)).green, "a carrier: green");
}

/// DISP-22.2 (decision 507): the keypad light is off while keyed, any key-up (PTT, a beacon: the live transmit
/// state), whatever 0 7 4 5 says and with the screen held lit (0 7 4 3 on); it comes back at the unkey. Its PWM got
/// into the transmitted audio.
#[test]
fn keypad_light_off_while_keyed() {
    let mut t = T::new();
    t.app.set.tx_light = true; // the screen stays lit through a transmission
    for kl in [1u8, 3] {
        t.app.set.keypad_light = kl;
        t.tap(Key::Up);
        t.wait(100);
        assert!(t.app.keypad_lit() && t.app.keypad_duty() > 0, "lit before ({kl})");
        t.live.tx.keyed = true; // a key-up: PTT, VOX or a beacon alike
        t.wait(100);
        assert!(!t.app.keypad_lit() && t.app.keypad_duty() == 0, "off while keyed ({kl})");
        t.live.tx.keyed = false;
        t.wait(100);
        assert!(t.app.keypad_lit() && t.app.keypad_duty() > 0, "back after the unkey ({kl})");
    }
}

/// Hiram headless digital/array screens (RAD950 FT8/WSPR, Phased Node) allow the backlight to time out
/// normally even with open HF squelch and automated TX slots, while any physical key press still wakes it.
#[cfg(feature = "flavour-hiram")]
#[test]
fn hiram_headless_digital_screens_allow_backlight_timeout() {
    let mut t = T::new();
    t.app.set.backlight = 3; // 15 s
    t.app.set.wake_on = 2;   // RX + TX
    t.app.set.tx_light = true;
    t.open(crate::screens::nav::Dest::Rad950);
    assert!(matches!(t.app.screen(), crate::screens::Screen::Rad950(_)));
    t.live.slots[0].squelch_open = true;
    t.live.slots[0].carrier = true;
    t.wait(10_000);
    t.live.tx.keyed = true;
    t.wait(6_000);
    assert!(t.app.dark(), "RAD950 FT8/WSPR screen goes dark after 15 s despite open squelch & TX");
    t.live.tx.keyed = false;
    t.tap(Key::Up);
    assert!(!t.app.dark(), "physical key wakes the screen immediately");

    #[cfg(not(feature = "hiram-sat-flight"))]
    {
        t.open(crate::screens::nav::Dest::Phased);
        assert!(matches!(t.app.screen(), crate::screens::Screen::Phased(_)));
        t.wait(16_000);
        assert!(t.app.dark(), "Phased Node screen goes dark after 15 s despite open squelch");
    }
}
