//! Low Power Mode (PWR-24, decision 234).

use super::*;
use crate::lpm::{LPM_BACKLIGHT, LPM_COMBO_MS};
use crate::screens::nav::Dest;

/// SIDE1 down, then SIDE2, held `ms`, then both let go.
fn side_combo(t: &mut T, ms: u32) {
    let s = store();
    t.app.key_down(Key::Side(1), t.t, &s);
    t.t += 50;
    t.app.key_down(Key::Side(2), t.t, &s);
    let end = t.t + ms;
    while t.t < end {
        t.t += 10;
        t.app.tick(t.t, &t.live, &s);
    }
    t.app.key_up(Key::Side(2), t.t, &s);
    t.app.key_up(Key::Side(1), t.t, &s);
    t.t += 50;
    t.app.tick(t.t, &t.live, &s);
}

/// PWR-24.2, PWR-24.4, PWR-24.5: 0 7 7 2 On enters (home, Battery Save's cycle, watch to the active slot alone);
/// the overrides apply while in it and none touches a stored setting; Off leaves and everything is as it was. The
/// mode screens are refused, satellite mode too (ferrite#133: it kept both chips awake).
#[test]
fn on_and_off_restore_everything() {
    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode
    }
    let mut t = T::new();
    t.app.set.lpm = 0; // the default is Auto (PWR-24.1); these start from Off
    t.app.set.bt = true;
    t.app.set.gps = crate::settings::GPS_ON;
    t.app.set_aprs_mode(true);
    t.app.set.pocsag_on = true;
    t.app.set.keypad_light = 3; // always
    *t.app.set.brightness_mut() = 10;
    t.wait(200);
    t.cmds();
    let before = *t.app.set;
    t.open(Dest::Group(7));
    assert!(crate::screens::groups::change(&mut t.app, &[7, 7, 2], -1)); // Off -> On (back: Off, Auto, On)
    assert!(t.app.low_power());
    assert_eq!(t.app.screen, Screen::Home, "home on entering");
    let c = t.cmds();
    assert!(c.contains(&RadioCmd::LowPower(true)), "{c:?}");
    assert!(c.contains(&RadioCmd::Watch(0)), "the active slot alone: {c:?}");
    assert!(!t.app.aprs_on() && !t.app.aprs_c() && !t.app.bt_on() && !t.app.gps_cfg().on && !t.app.kiss_on());
    assert_eq!(t.app.pager_slot(&t.live), None);
    assert_eq!(t.app.backlight_duty(), LPM_BACKLIGHT, "at most 25 %");
    assert_eq!(t.app.keypad_duty(), 0);
    assert!(t.app.status_bar(&t.live, &Device::default()).lpm, "SBAR-24");
    assert_eq!(Settings { lpm: 0, ..*t.app.set }, Settings { lpm: 0, ..before }, "nothing stored changed but 0 7 7 2");
    // Scan and the mode screens are refused with a toast.
    t.tap(Key::Side(2));
    assert_eq!(t.app.screen, Screen::Home, "no scan");
    crate::screens::entry::tune_vfo(&mut t.app, 0, ferrite_core::freq::mhz(100) + 50_000);
    t.wait(100);
    assert!(!t.app.radio.fm_on, "no broadcast: a slot in the band doesn't play it (BCR-21)");
    t.app.open(Dest::Crossband);
    assert_eq!(t.app.screen, Screen::Home, "no crossband (two VFOs)");
    t.app.open(Dest::BandScope);
    assert_eq!(t.app.screen, Screen::Home, "no band scope (a sweeping receiver)");
    t.app.open(Dest::Counter);
    assert_eq!(t.app.screen, Screen::Home, "no counter (a listening receiver)");
    t.app.open(Dest::ToneSearch);
    assert_eq!(t.app.screen, Screen::Home, "no tone search (its chip awake throughout, as the counter's; ferrite#142)");
    t.app.open(Dest::Satellites);
    assert_eq!(t.app.screen, Screen::Home, "no satellite mode (both chips awake; ferrite#133)");
    t.app.open(Dest::Group(7));
    assert_ne!(t.app.screen, Screen::Home, "the menus stay");
    t.app.go_home();
    // Off: as before.
    assert!(crate::screens::groups::change(&mut t.app, &[7, 7, 2], 1)); // On -> Off
    assert!(!t.app.low_power());
    let c = t.cmds();
    assert!(c.contains(&RadioCmd::LowPower(false)), "{c:?}");
    assert!(t.app.aprs_on() && t.app.bt_on() && t.app.gps_cfg().on);
    assert_eq!(t.app.backlight_duty(), 1000);
    assert_eq!(*t.app.set, before, "every setting as it was");
}

/// PWR-24.4: SIDE1 + SIDE2 held 1 s leaves (On becomes Off); shorter does nothing; out of the mode the combo does
/// nothing at all; the hold's progress is there for a fill bar.
#[test]
fn side_keys_leave_only() {
    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode
    }
    let mut t = T::new();
    t.app.set.lpm = 0; // the default is Auto (PWR-24.1); these start from Off
    t.app.set.backlight = 0; // never dark: every key acts
    side_combo(&mut t, 1500);
    assert!(!t.app.low_power(), "never enters");
    t.app.set_lpm_mode(1);
    assert!(t.app.low_power());
    side_combo(&mut t, 500);
    assert!(t.app.low_power(), "half a second isn't enough");
    // Half way through a hold, the progress is about half.
    let s = store();
    t.app.key_down(Key::Side(1), t.t, &s);
    t.app.key_down(Key::Side(2), t.t, &s);
    t.t += LPM_COMBO_MS / 2;
    t.app.tick(t.t, &t.live, &s);
    assert!(t.app.lpm_leave_progress().is_some_and(|p| (400..=600).contains(&p)), "{:?}", t.app.lpm_leave_progress());
    t.t += LPM_COMBO_MS / 2 + 20;
    t.app.tick(t.t, &t.live, &s);
    assert!(!t.app.low_power(), "left at 1 s, still held");
    t.app.key_up(Key::Side(2), t.t, &s);
    t.app.key_up(Key::Side(1), t.t, &s);
    assert_eq!(t.app.set.lpm, 0, "On became Off");
    assert_eq!(t.app.lpm_leave_progress(), None);
    assert_eq!(t.app.screen, Screen::Home, "neither key did its own thing (no counter, no scan)");
}

/// PWR-24.3: Auto enters below its level (once per crossing), leaves by itself at 80 %; left by the keys it
/// waits for the battery 10 points above its level; no reading yet does nothing.
/// PWR-24.3, SBAR-9.3 (#658): while the power-up reading settles (it comes in low and climbs) Auto has no reading:
/// a sagged first figure below the level doesn't put the mode in; the settled one decides.
#[test]
fn auto_waits_for_the_settled_reading() {
    if ferrite_core::model::FIXED_SUPPLY {
        return;
    }
    let mut t = T::new();
    t.app.set.lpm = 0;
    t.app.set_lpm_mode(2);
    t.app.battery_shown(12, true);
    t.wait(200);
    assert!(!t.app.low_power(), "settling: no reading for Auto");
    t.app.battery_shown(45, false);
    t.wait(200);
    assert!(!t.app.low_power(), "settled above the level");
    t.app.battery_shown(12, false);
    t.wait(200);
    assert!(t.app.low_power(), "settled below the level: in");
}

#[test]
fn auto_follows_the_battery() {
    if ferrite_core::model::FIXED_SUPPLY {
        return; // the RM-08's Auto reads the supply's volts: auto_follows_the_supply
    }
    let mut t = T::new();
    t.app.set.lpm = 0; // the default is Auto (PWR-24.1); these start from Off
    t.app.set.backlight = 0;
    t.app.set_lpm_mode(2);
    t.wait(200);
    assert!(!t.app.low_power(), "no reading yet");
    t.app.battery(25);
    t.wait(200);
    assert!(!t.app.low_power(), "above 20 %");
    t.app.battery(19);
    t.wait(200);
    assert!(t.app.low_power(), "below 20 %");
    side_combo(&mut t, 1200);
    assert!(!t.app.low_power());
    assert_eq!(t.app.set.lpm, 2, "Auto stays Auto");
    t.app.battery(18);
    t.wait(200);
    assert!(!t.app.low_power(), "not again on the same crossing");
    t.app.battery(29);
    t.wait(200);
    t.app.battery(19);
    t.wait(200);
    assert!(!t.app.low_power(), "29 isn't 10 points above 20");
    t.app.battery(30);
    t.wait(200);
    t.app.battery(19);
    t.wait(200);
    assert!(t.app.low_power(), "back above 30 and down again: a new crossing");
    t.app.battery(79);
    t.wait(200);
    assert!(t.app.low_power(), "79 %: still in");
    t.app.battery(80);
    t.wait(200);
    assert!(!t.app.low_power(), "the charger: out at 80 %");
    // 0 7 7 3's level.
    t.app.set.lpm_below = 40;
    t.app.battery(39);
    t.wait(200);
    assert!(t.app.low_power());
}

/// PWR-24.1, PWR-24.3: the menu turns Off -> Auto -> On (Auto never passes On, which would enter at once and leave
/// the menu); choosing Auto decides from the battery now, also coming back from On (Oct 21, 2026, on black: `set`
/// stepped through On at 32 % and Auto then held the mode until 80 %).
/// PWR-24.1, PWR-24.3: Auto at 20 % is the default; On by hand never leaves by itself (Alex: entered manually, "we
/// dont auto exit it").
#[test]
fn on_by_hand_never_leaves_by_itself() {
    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode
    }
    let mut t = T::new();
    t.app.set.lpm = 0;
    level(&mut t, if ferrite_core::model::FIXED_SUPPLY { 125 } else { 30 });
    t.wait(200);
    t.app.set_lpm_mode(1);
    assert!(t.app.low_power());
    level(&mut t, if ferrite_core::model::FIXED_SUPPLY { 138 } else { 100 });
    t.wait(200);
    assert!(t.app.low_power(), "On by hand: no exit at 80 % or 100 % (13.8 V)");
    #[cfg(feature = "flavour-hiram")]
    assert_eq!(crate::settings::Settings::DEFAULT.lpm, 0, "Off by default in Hiram");
    #[cfg(not(feature = "flavour-hiram"))]
    assert_eq!(crate::settings::Settings::DEFAULT.lpm, 2, "Auto by default");
    let below = if ferrite_core::model::FIXED_SUPPLY { 120 } else { 20 };
    assert_eq!(crate::settings::Settings::DEFAULT.lpm_below, below, "at 20 % (12.0 V)");
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn hiram_auto_lpm_suppressed_on_cable_link_and_refuses_hiram_screens_when_on() {
    if ferrite_core::model::NO_LPM {
        return;
    }
    let mut t = T::new();
    // Auto LPM stays off while USB link is connected, even below 20%
    t.app.set_lpm_mode(2);
    t.app.cable_link = true;
    t.app.battery(15);
    t.wait(200);
    assert!(!t.app.low_power(), "USB cable link suppresses Auto LPM");
    // Unplugging USB allows Auto LPM to engage; plugging back in exits Auto LPM
    t.app.cable_link = false;
    t.wait(200);
    assert!(t.app.low_power(), "Auto LPM engages when unplugged below 20%");
    t.app.cable_link = true;
    t.wait(200);
    assert!(!t.app.low_power(), "Plugging USB back in exits Auto LPM");
    // Manual On still engages even with USB connected, and Hiram RX screens are cleanly refused
    t.app.set_lpm_mode(1);
    assert!(t.app.low_power(), "Manual LPM On still obeys operator");
    for dest in [Dest::Rtssb, Dest::Rtcw, Dest::Rad950, Dest::Phased, Dest::RfiHunter] {
        t.app.open(dest);
        assert_eq!(t.app.screen, Screen::Home, "Hiram screen {dest:?} refused in manual LPM");
    }
    t.app.set_lpm_mode(0);
    assert!(!t.app.low_power());
    t.app.open(Dest::Rtssb);
    assert!(matches!(t.app.screen, Screen::Rtssb(_)), "RTSSB opens once LPM is off");
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn settings_lpm_offset_stable() {
    use crate::persist::{Persist, Sink};
    struct Buf(std::vec::Vec<u8>);
    impl Sink for Buf {
        fn put(&mut self, b: &[u8]) {
            self.0.extend_from_slice(b);
        }
    }
    let mut b0 = Buf(std::vec::Vec::new());
    let mut b1 = Buf(std::vec::Vec::new());
    let s0 = Settings { lpm: 0, ..Settings::DEFAULT };
    let s1 = Settings { lpm: 1, ..Settings::DEFAULT };
    s0.save(&mut b0);
    s1.save(&mut b1);
    assert_eq!(b0.0.len(), b1.0.len());
    let diffs: std::vec::Vec<usize> = (0..b0.0.len()).filter(|&i| b0.0[i] != b1.0[i]).collect();
    assert_eq!(diffs, [306], "hiram_remote.py / web-host.js expect Settings.lpm at byte offset 306");

    let diff_of = |mutate: fn(&mut Settings)| -> std::vec::Vec<usize> {
        let mut a = Buf(std::vec::Vec::new());
        let mut b = Buf(std::vec::Vec::new());
        let s_def = Settings::DEFAULT;
        let mut s_mod = s_def;
        mutate(&mut s_mod);
        s_def.save(&mut a);
        s_mod.save(&mut b);
        (0..a.0.len()).filter(|&i| a.0[i] != b.0[i]).collect()
    };
    let mut s_call = Settings::DEFAULT;
    s_call.set_callsign(b"NQ6N");
    let mut bc = Buf(std::vec::Vec::new());
    s_call.save(&mut bc);
    let call_diffs: std::vec::Vec<usize> = (0..b0.0.len()).filter(|&i| b0.0[i] != bc.0[i]).collect();
    assert_eq!(call_diffs, [0, 1, 2, 3]);
    assert_eq!(diff_of(|s| s.region = 1), [71]);
    assert_eq!(diff_of(|s| s.tz = 5), [74]);
    assert_eq!(diff_of(|s| s.clock = 1), [75]);
    assert_eq!(diff_of(|s| s.clock_gps = !s.clock_gps), [76]);
    assert_eq!(diff_of(|s| s.units = 1), [77]);
    assert_eq!(diff_of(|s| s.bt = !s.bt), [89]);
    assert_eq!(diff_of(|s| s.fixed_on = !s.fixed_on), [253]);
    assert_eq!(diff_of(|s| s.fixed.lat = 0x12345678), [254, 255, 256, 257]);
    assert_eq!(diff_of(|s| s.fixed.lon = 0x12345678), [258, 259, 260, 261]);
    assert_eq!(diff_of(|s| s.aprs_mode = !s.aprs_mode), [304]);
    assert_eq!(diff_of(|s| s.lpm = 1), [306]);
    assert_eq!(diff_of(|s| s.backlight = 1), [338]);
    assert_eq!(diff_of(|s| s.gps = 1), [372]);
    assert_eq!(diff_of(|s| s.key_beep = !s.key_beep), [386]);
    assert_eq!(diff_of(|s| s.alert_tones = !s.alert_tones), [388]);
    assert_eq!(diff_of(|s| s.brightness = 5), [393]);
    assert_eq!(diff_of(|s| s.aprs_mute = !s.aprs_mute), [411]);
    assert_eq!(diff_of(|s| s.tracker = !s.tracker), [418]);
}

#[test]
fn auto_is_chosen_without_passing_on() {
    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode
    }
    let mut t = T::new();
    t.app.set.lpm = 0; // the default is Auto (PWR-24.1); these start from Off
    level(&mut t, if ferrite_core::model::FIXED_SUPPLY { 124 } else { 32 });
    t.wait(200);
    assert!(crate::screens::groups::change(&mut t.app, &[7, 7, 2], 1));
    assert_eq!(t.app.set.lpm, 2, "Off, then Auto");
    assert!(!t.app.low_power(), "32 % is above 20 % (12.4 V above 12.0)");
    assert!(crate::screens::groups::change(&mut t.app, &[7, 7, 2], 1));
    assert_eq!(t.app.set.lpm, 1, "then On");
    assert!(t.app.low_power());
    assert!(crate::screens::groups::change(&mut t.app, &[7, 7, 2], -1));
    assert_eq!(t.app.set.lpm, 2, "back to Auto");
    assert!(!t.app.low_power(), "Auto at 32 %: out");
    assert!(crate::screens::groups::change(&mut t.app, &[7, 7, 2], 1));
    assert!(crate::screens::groups::change(&mut t.app, &[7, 7, 2], 1));
    assert_eq!(t.app.set.lpm, 0, "On, then Off");
}

/// PWR-24.1: an older record (zeros where the two bytes now are) loads as Off and 20 %.
#[test]
fn older_record_reads_off_and_twenty() {
    // the RM-08: 12.0 V (`older_record_reads_twelve_volts`)
    let below = if ferrite_core::model::FIXED_SUPPLY { 120 } else { 20 };
    let mut s = Settings { lpm: 0, lpm_below: 0, ..Settings::DEFAULT };
    s.sanitize();
    assert_eq!((s.lpm, s.lpm_below), (0, below));
    let mut s = Settings { lpm: 7, lpm_below: 35, ..Settings::DEFAULT };
    s.sanitize();
    assert_eq!((s.lpm, s.lpm_below), (0, below));
}

/// PWR-24.8: the active slot's last reception (when it closed, how long, the peak), kept for Low Power Mode's home;
/// another slot's reception doesn't replace it, and a new one on the active slot does.
#[test]
fn last_heard_is_kept() {
    let mut t = T::new();
    t.app.set.lpm = 0;
    let a = t.app.active as usize;
    assert_eq!(t.app.last_rx.2, 0, "nothing heard yet");
    t.live.slots[a].squelch_open = true;
    t.live.slots[a].rssi = -100;
    t.wait(500);
    t.live.slots[a].rssi = -80;
    t.wait(1500);
    t.live.slots[a].squelch_open = false;
    t.wait(100);
    let (slot, from, to, peak) = t.app.last_rx;
    assert_eq!(slot as usize, a);
    assert!(to > from && (1900..=2300).contains(&(to - from)), "about 2 s: {}", to - from);
    assert_eq!(peak, -80, "the peak");
    let other = (a + 1) % 3;
    t.live.slots[other].squelch_open = true;
    t.wait(500);
    t.live.slots[other].squelch_open = false;
    t.wait(100);
    assert_eq!(t.app.last_rx.0 as usize, a, "another slot's reception doesn't replace it");
}

/// Auto's input as this radio has it: the battery % (the RT-950), or the supply in tenths of a volt (the RM-08).
fn level(t: &mut T, x: u8) {
    if ferrite_core::model::FIXED_SUPPLY {
        t.app.supply(x as u16 * 100);
    } else {
        t.app.battery(x);
    }
}

/// PWR-24.3 on a fixed supply (the RM-08): Auto enters below 0 7 7 3's volts (12.0 V by default, once per crossing),
/// leaves by itself at 13.0 V (a charger, a running engine); left by the keys it waits for the supply 0.4 V above its
/// level; 13.8 V never enters.
#[test]
fn auto_follows_the_supply() {
    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode
    }
    if !ferrite_core::model::FIXED_SUPPLY {
        return; // the RT-950's Auto reads the battery %: auto_follows_the_battery
    }
    use crate::lpm::{AUTO_OFF_DV, AUTO_REARM_DV};
    assert_eq!((AUTO_OFF_DV, AUTO_REARM_DV), (130, 4));
    let mut t = T::new();
    t.app.set.lpm = 0;
    t.app.set.backlight = 0;
    t.app.set_lpm_mode(2);
    t.wait(200);
    assert!(!t.app.low_power(), "no reading yet");
    t.app.supply(13_800);
    t.wait(200);
    assert!(!t.app.low_power(), "13.8 V: a supply, never in");
    t.app.supply(12_040);
    t.wait(200);
    assert!(!t.app.low_power(), "12.0 V is not below 12.0");
    t.app.supply(11_940);
    t.wait(200);
    assert!(t.app.low_power(), "11.9 V: below 12.0 V");
    side_combo(&mut t, 1200);
    assert!(!t.app.low_power());
    assert_eq!(t.app.set.lpm, 2, "Auto stays Auto");
    t.app.supply(12_300);
    t.wait(200);
    t.app.supply(11_800);
    t.wait(200);
    assert!(!t.app.low_power(), "12.3 V isn't 0.4 V above 12.0");
    t.app.supply(12_400);
    t.wait(200);
    t.app.supply(11_800);
    t.wait(200);
    assert!(t.app.low_power(), "back to 12.4 V and down again: a new crossing");
    t.app.supply(12_900);
    t.wait(200);
    assert!(t.app.low_power(), "12.9 V: still in (a resting battery)");
    t.app.supply(13_000);
    t.wait(200);
    assert!(!t.app.low_power(), "the charger or the engine: out at 13.0 V");
    // 0 7 7 3's level, and its values on the menu.
    t.app.set.lpm_below = 124;
    t.app.supply(12_300);
    t.wait(200);
    assert!(t.app.low_power());
    assert_eq!(crate::settings::LPM_BELOW_DV.map(|v| v as u32 * 100), [11_000, 11_200, 11_400, 11_600, 11_800, 12_000, 12_200, 12_400]);
}

/// The RM-08's 0 7 7 3: a record with the RT-950's % (or zero, or anything off the 0.2 V steps) reads 12.0 V; a
/// stored voltage stays.
#[test]
fn older_record_reads_twelve_volts() {
    if !ferrite_core::model::FIXED_SUPPLY {
        return;
    }
    for v in [0, 20, 40, 109, 111, 125, 255] {
        let mut s = Settings { lpm_below: v, ..Settings::DEFAULT };
        s.sanitize();
        assert_eq!(s.lpm_below, 120, "{v}");
    }
    for v in crate::settings::LPM_BELOW_DV {
        let mut s = Settings { lpm_below: v, ..Settings::DEFAULT };
        s.sanitize();
        assert_eq!(s.lpm_below, v);
    }
}
