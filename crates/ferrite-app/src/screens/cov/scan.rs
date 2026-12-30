//! The scan screen (chapter 14): a band scan and a channel scan as drawn, the hits and the hit list, its keys.

use super::*;
use crate::chan::ChannelStore;
use crate::screens::scan::{self, Scan};
use ferrite_core::freq::mhz;
use ferrite_core::msg::SlotLive;
use ferrite_ui::text::Buf;

const HIT: u32 = mhz(146) + 52_000;

/// A scan running on the active slot (SIDE2 on home), the Radio task saying so.
fn scanning(t: &mut T) -> u8 {
    t.tap(Key::Side(2));
    assert!(matches!(t.screen(), Screen::Scan(_)), "{}", t.name());
    let a = t.app.active;
    t.live.slots[a as usize] = SlotLive { freq: mhz(145) + 50_000, scanning: true, ..Default::default() };
    t.wait(100);
    a
}

/// One more stop on `f`, heard at `rssi`.
fn stop_on(t: &mut T, a: u8, f: u32, rssi: i16) {
    let l = &mut t.live.slots[a as usize];
    (l.freq, l.last_hit, l.hits, l.squelch_open, l.rssi) = (f, f, l.hits + 1, true, rssi);
    l.held = true;
    t.wait(1500);
    t.live.slots[a as usize].squelch_open = false;
    t.wait(100);
    t.live.slots[a as usize].held = false;
    t.wait(100);
}

/// SCAN-7, SCAN-23: a band scan shows its band, the state (scanning, RX while it hears, stopped), and its
/// last hits with how long ago, how long and how strong.
#[test]
fn band_scan_as_drawn() {
    let mut t = T::ready();
    let a = scanning(&mut t);
    t.shows("SCAN \u{b7} VHF");
    t.shows("scanning");
    t.shows("None yet");
    t.shows("Band VHF");
    if !ferrite_ui::widgets::SHORT {
        t.shows("156 MHz"); // the position, its unit whole (the short screen's half-width rows fit it)
    }
    t.reads("hints \"^v\" \"Direction\" \"OK\" \"Hits\" \"SIDE2\" \"Stop\"");
    t.live.slots[a as usize].squelch_open = true;
    t.live.slots[a as usize].rssi = -70;
    t.wait(100);
    t.shows("RX");
    assert!(t.px(25, 117, ferrite_ui::gfx::GREEN) > 50, "the card's border green while it hears");
    t.live.slots[a as usize].squelch_open = false;
    stop_on(&mut t, a, HIT, -70);
    t.shows("146.520");
    t.shows("Last hits");
    t.live.slots[a as usize].scanning = false;
    t.wait(100);
    t.shows("stopped");
}

/// SCAN-7: on the RM-08's half-width rows a band scan's position has its unit ("137 to 156 MHz" lost it).
#[test]
fn band_position_with_its_unit_rm08() {
    if !(ferrite_ui::widgets::SHORT && ferrite_ui::fonts::LARGE) {
        return;
    }
    let mut t = T::ready();
    scanning(&mut t);
    t.shows("Range 137-156 MHz");
}

/// SCAN-16: on a hit, the hint bar offers skip and go on; \u{25b2}\u{25bc} leave it ("Skipped").
#[test]
fn hints_on_a_hit() {
    let mut t = T::ready();
    let a = scanning(&mut t);
    t.live.slots[a as usize].held = true; // stopped on a hit
    t.wait(100);
    t.reads("hints \"*\" \"Skip\" \"^v\" \"Go on\" \"SIDE2\" \"Stop\"");
    t.tap(Key::Up);
    assert_eq!(t.toast(), "Skipped / up");
    t.tap(Key::Hash);
    assert_eq!(t.toast(), "No skip list / * skips it once", "a band scan has no list to keep it in");
    t.live.slots[a as usize].held = false;
    t.tap(Key::Hash);
    assert_eq!(t.toast(), "Nothing to skip / ");
}

/// SCAN-23, SCAN-23.1: OK opens the hits, newest first with their count, length and age; \u{25b2}\u{25bc} move; BACK
/// returns; OK tunes the VFO to one and stops the scan.
#[test]
fn hit_list_tunes_the_vfo() {
    let mut t = T::ready();
    let a = scanning(&mut t);
    stop_on(&mut t, a, HIT, -70);
    stop_on(&mut t, a, mhz(147) + 30_000, -90);
    t.tap(Key::Menu);
    assert!(matches!(t.screen(), Screen::Scan(Scan { list: true, sel: 0, .. })));
    t.shows("Scan hits");
    t.shows("2 of 16");
    t.shows("147.300");
    t.shows("1x");
    t.shows_start(by_radio!("OK tunes the VFO there; hold 9 saves it.", rm08 = "Push: VFO; hold 9 saves it."));
    t.reads("hints \"OK\" \"Tune\" \"Hold 9\" \"Save\" \"BACK\" \"Back\"");
    t.tap(Key::Down);
    assert!(matches!(t.screen(), Screen::Scan(Scan { sel: 1, .. })));
    t.tap(Key::Up);
    t.tap(Key::Up); // wraps
    assert!(matches!(t.screen(), Screen::Scan(Scan { sel: 1, .. })));
    t.knob(1); // KEY-24: the knob moves as \u{25bc} does
    assert!(matches!(t.screen(), Screen::Scan(Scan { sel: 0, .. })));
    t.knob(-1);
    assert!(matches!(t.screen(), Screen::Scan(Scan { sel: 1, .. })));
    t.tap(Key::Digit(5)); // nothing
    t.tap(Key::Exit);
    assert!(matches!(t.screen(), Screen::Scan(Scan { list: false, .. })));
    t.tap(Key::Menu);
    t.tap(Key::Menu); // the newest
    assert_eq!(t.screen(), Screen::Home);
    assert_eq!(t.app.slot(a).freq(), mhz(147) + 30_000);
    assert_eq!(t.toast(), "VFO set / 147.300");
}

/// KEY-23: hold 9 on a hit opens the save form there.
#[test]
fn hit_list_hold_9_saves() {
    let mut t = T::ready();
    let a = scanning(&mut t);
    stop_on(&mut t, a, HIT, -70);
    t.tap(Key::Menu);
    t.hold(Key::Digit(9));
    assert!(matches!(t.screen(), Screen::Save(_)), "{}", t.name());
    assert_eq!(t.app.slot(a).freq(), HIT);
}

/// SCAN-7.1 (decision 513): the Target value always fits its row. The zones added show after one "+", as
/// digits up to four and as a count past that; the zone's name is what gets shortened, never the added part.
#[test]
fn scan_target_fits() {
    use crate::screens::scan::target_text;
    use ferrite_ui::fonts::BODY;
    use ferrite_ui::gfx::text4_width;
    use ferrite_ui::widgets as w;
    let room = crate::screens::scan::target_room();
    let text = |added: u16, name: &str, implicit: bool| {
        let mut b = Buf::<32>::new();
        target_text(added, name.as_bytes(), implicit, &mut b);
        let s = String::from_utf8_lossy(b.as_bytes()).into_owned();
        assert!(text4_width(b.as_bytes(), &BODY) <= room, "{s:?} wider than the row's {room} px");
        s
    };
    // (the RM-08's left half, w::SHORT, leaves "Zone " out; its 16 px half may shorten even a short name)
    let lead = if w::SHORT { "" } else { "Zone " };
    let fits = |s: &str| text4_width(s.as_bytes(), &BODY) <= room;
    let check = |got: String, want: String, tail: &str| {
        if fits(&want) {
            assert_eq!(got, want);
        } else {
            assert!(got.ends_with(tail) && got != want, "{got:?}: the name shortened, {tail:?} kept");
        }
    };
    // ferrite#632: the keys pressed (1-9 zones 1-9, 0 zone 10), shown back as those keys in zone order
    let digits = |ds: &[u8]| ds.iter().fold(0u16, |m, &d| m | 1 << crate::screens::scan::zone_of_digit(d));
    check(text(0, "Simplex", false), std::format!("{lead}Simplex"), "");
    check(text(digits(&[4]), "Simplex", false), std::format!("{lead}Simplex +4"), " +4");
    check(text(digits(&[9, 0, 5, 2]), "Simplex", false), std::format!("{lead}Simplex +2590"), " +2590"); // in zone order, 0 (zone 10) last
    check(text(digits(&[0, 1, 2, 3, 4]), "Simplex", false), std::format!("{lead}Simplex +5 zones"), " +5 zones");
    check(text(0x3FF, "Simplex", false), std::format!("{lead}Simplex +10 zones"), " +10 zones");
    assert_eq!(text(0, "No zone", true), "No zone");
    assert_eq!(text(digits(&[1]), "No zone", true), "No zone +1");
    // a 16-character name of wide letters, against every shape of the added part: whole when it fits, else
    // the name shortened and the added part kept (at least one case has to give way)
    let mut shortened = 0;
    for (added, tail) in [(0, ""), (digits(&[7]), " +7"), (digits(&[1, 3, 5, 8]), " +1358"), (0x3FF, " +10 zones")] {
        let whole = std::format!("{lead}WWWWWWWWWWWWWWWW{tail}");
        let s = text(added, "WWWWWWWWWWWWWWWW", false);
        if fits(&whole) {
            assert_eq!(s, whole);
        } else {
            // (the RM-08's 16 px half: "+10 zones" may leave the name no room at all)
            assert!((ferrite_ui::fonts::LARGE || s.starts_with(&std::format!("{lead}W"))) && s.ends_with(tail) && s != whole, "{s:?}: the name shortened, {tail:?} kept");
            shortened += 1;
        }
    }
    assert!(shortened > 0);
}

/// SCAN-14.1: SIDE2 on a zone mixing CB and other channels says which side the scan takes; a plain zone says
/// nothing.
#[test]
fn mixed_zone_scan_says_which_side() {
    use crate::chan::{channel, Table};
    let cfg = crate::slot::DEFAULT_CFG;
    let mixed = [channel(1, 0, mhz(27) + 5_500, "CB 9", cfg), channel(2, 0, mhz(446) + 625, "PMR 1", cfg)];
    let store = Table { zones: &[b"Mix"], channels: &mixed };
    for (pos, want) in [(0, "CB channels only / "), (1, "CB channels skipped / ")] {
        let mut t = T::ready();
        let a = t.app.active;
        t.app.set_channel(a, 0, pos, &store);
        scan::side2(&mut t.app, &store);
        assert!(matches!(t.screen(), Screen::Scan(_)));
        t.app.tick(t.t + 10, &t.live, &store); // told as its list goes, the next tick
        assert_eq!(t.toast(), want);
    }
    let plain = [channel(1, 0, mhz(446) + 625, "PMR 1", cfg), channel(2, 0, mhz(446) + 13_125, "PMR 2", cfg)];
    let store = Table { zones: &[b"PMR"], channels: &plain };
    let mut t = T::ready();
    let a = t.app.active;
    t.app.set_channel(a, 0, 0, &store);
    scan::side2(&mut t.app, &store);
    t.app.tick(t.t + 10, &t.live, &store);
    assert!(!t.toast().starts_with("CB"), "{}", t.toast());
}

/// SCAN-3, SCAN-7, SCAN-23.2: a channel scan shows its zone (with the zones added), where it is in the zone,
/// the channel it stops on and the hits by channel name; OK on a hit goes to that channel.
#[test]
fn channel_scan_as_drawn() {
    let mut t = T::ready();
    let a = t.app.active;
    t.app.set_channel(a, 0, 0, &t.s);
    let ch = t.s.zone_at(0, 1).expect("a second channel in zone 0");
    let mut zname = Buf::<16>::new();
    zname.set(t.s.zone_name(0).unwrap().as_bytes());
    // the Target row as target_text builds it for the zones added: the name fitted to the row (whole on the
    // RT-950; it gives way in the RM-08's left half), the added zones always whole
    let target = |added: u16| {
        let mut b = Buf::<32>::new();
        crate::screens::scan::target_text(added, zname.as_bytes(), false, &mut b);
        String::from_utf8_lossy(b.as_bytes()).into_owned()
    };
    // ferrite#632: the zones the digit keys add (1-9 zones 1-9, 0 zone 10)
    let keys = |ds: &[u8]| ds.iter().fold(0u16, |m, &d| m | 1 << crate::screens::scan::zone_of_digit(d));
    let zname = String::from_utf8_lossy(zname.as_bytes()).into_owned();
    // (Ferrite XL's 16 px row gives the name way too)
    if !ferrite_ui::widgets::SHORT && !ferrite_ui::fonts::LARGE {
        assert_eq!(target(keys(&[2, 3, 5, 7])), std::format!("Zone {zname} +2357"), "whole on the RT-950");
    }
    scanning(&mut t);
    t.reads("hints \"0-9\" \"Zones\" \"OK\" \"Hits\" \"SIDE2\" \"Stop\"");
    t.shows(&target(0));
    t.shows("-"); // not on one of its channels
    t.tap(Key::Digit(3));
    assert_eq!(t.toast(), "Zone 3 added / no channels in it");
    t.shows(&target(keys(&[3])));
    // SCAN-7.1: the added zones share one "+", in digit order, while there are four or fewer; a fifth turns
    // them into a count, and taking it off again gives the digits back
    for d in [8, 5, 6] {
        t.tap(Key::Digit(d));
    }
    t.shows(&target(keys(&[3, 5, 6, 8])));
    t.tap(Key::Digit(4));
    t.shows(&target(keys(&[3, 4, 5, 6, 8])));
    t.tap(Key::Digit(4));
    t.shows(&target(keys(&[3, 5, 6, 8])));
    for d in [8, 5, 6] {
        t.tap(Key::Digit(d));
    }
    t.tap(Key::Digit(3));
    assert_eq!(t.toast(), "Zone 3 removed / ");
    t.shows(&target(0));
    (t.live.slots[a as usize].chan, t.live.slots[a as usize].hit_chan) = (2, 2);
    stop_on(&mut t, a, ch.rx, -60);
    let name = String::from_utf8_lossy(ch.name()).into_owned();
    t.live.slots[a as usize].squelch_open = true;
    t.wait(100);
    t.shows(&name);
    t.shows(&std::format!("2 of {}", t.s.zone_len(0)));
    t.live.slots[a as usize].held = true;
    t.wait(100);
    t.reads("hints \"*\" \"Skip\" \"#\" \"Skip always\" \"^v\" \"Go on\"");
    t.tap(Key::Menu);
    t.shows(&name);
    t.shows(by_radio!("OK goes to that channel.", rm08 = "Push or MENU: go there."));
    t.tap(Key::Menu);
    assert_eq!(t.screen(), Screen::Home);
    assert_eq!(t.toast(), std::format!("Channel / {name}"));
}

/// SCAN-6: SIDE2 on home while the slot scans stops it.
#[test]
fn side2_again_stops() {
    let mut t = T::ready();
    let a = scanning(&mut t);
    t.tap(Key::Exit); // home; the scan runs on
    assert_eq!(t.screen(), Screen::Home);
    assert!(t.app.scan_mask & 1 << a != 0);
    t.cmds();
    t.tap(Key::Side(2));
    assert!(t.cmds().contains(&RadioCmd::Scan { slot: a, on: false }));
}

/// SCAN-23.1: a stop's length and a hit's age, as short as they read.
#[test]
fn spans_and_ages() {
    let mut b = Buf::<16>::new();
    for (s, want) in [(0, "<1 s"), (14, "14 s"), (190, "3 min")] {
        scan::span(s, &mut b);
        assert_eq!(b.as_bytes(), want.as_bytes());
    }
    for (ms, want) in [(500, "now"), (12_000, "12 s"), (180_000, "3 min"), (7_200_000, "2 h")] {
        scan::ago(ms, &mut b);
        assert_eq!(b.as_bytes(), want.as_bytes());
    }
}

/// SCAN-1.1 (Discord, Dec 21, 2026): BACK on the scan screen goes home with the scan running, and BACK on home
/// opens its scan screen again, the scan untouched (no stop, no restart); on another slot it is still that scan's
/// screen. With nothing scanning, BACK on home stays on home.
#[test]
fn back_on_home_returns_to_the_running_scan() {
    let mut t = T::ready();
    t.tap(Key::Exit);
    assert!(matches!(t.screen(), Screen::Home), "nothing scanning: BACK stays home");
    let a = scanning(&mut t);
    t.tap(Key::Exit);
    assert!(matches!(t.screen(), Screen::Home), "BACK leaves the scan screen");
    assert_ne!(t.app.scan_mask & 1 << a, 0, "the scan keeps running");
    t.cmds();
    t.tap(Key::Exit);
    assert!(matches!(t.screen(), Screen::Scan(Scan { slot, list: false, .. }) if slot == a), "BACK on home: its scan screen");
    assert_ne!(t.app.scan_mask & 1 << a, 0, "still running");
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::Scan { .. })), "no stop or restart sent");
    t.tap(Key::Exit);
    t.tap(Key::Slot);
    assert_ne!(t.app.active, a);
    t.tap(Key::Exit);
    assert!(matches!(t.screen(), Screen::Scan(Scan { slot, .. }) if slot == a), "from another slot: the scan running");
}

/// SCAN-4.1 (ferrite#735): SIDE2 on a VFO on the airband at 8.33 kHz scans the band at 8.33 kHz (its range and step
/// sent before the start, as a range preset's are); at the band's own 25 kHz nothing extra is sent.
#[test]
fn vfo_band_scan_at_the_slots_step() {
    use ferrite_core::msg::{RANGE_HI, RANGE_LO, RANGE_STEP};
    fn sent(step: u8) -> Vec<RadioCmd> {
        let mut t = T::ready();
        let a = t.app.active;
        if t.app.slot(a).on_channel() {
            t.tap(Key::VfoMem);
        }
        t.app.set_vfo(a, mhz(121) + 50_000);
        let mut c = t.app.slot(a).cfg;
        c.step = step;
        t.app.set_vfo_cfg(a, c);
        t.cmds();
        t.tap(Key::Side(2));
        t.cmds()
    }
    let c = sent(crate::slot::STEP_833);
    let range: Vec<_> = c.iter().filter_map(|c| if let RadioCmd::ScanRangeSet { what, f, .. } = *c { Some((what, f)) } else { None }).collect();
    assert_eq!(range, [(RANGE_LO, mhz(108)), (RANGE_HI, mhz(137) - 1), (RANGE_STEP, 833)], "the airband at 8.33 kHz");
    let at = |p: fn(&RadioCmd) -> bool| c.iter().position(p).unwrap();
    assert!(at(|c| matches!(c, RadioCmd::ScanRangeSet { .. })) < at(|c| matches!(c, RadioCmd::Scan { on: true, .. })), "set before the start");
    let step25 = crate::slot::STEPS.iter().position(|s| s.0 == 2_500).unwrap() as u8;
    assert!(!sent(step25).iter().any(|c| matches!(c, RadioCmd::ScanRangeSet { .. })), "25 kHz: the band's own scan");
}

/// SCAN-27: the longest range a preset can have is whole in the scan screen's Range row, on every model (XL's row
/// was 2 px short: "156.000-162.0").
#[test]
fn a_presets_range_is_whole() {
    use ferrite_ui::fonts::{BODY, LARGE};
    // (the RM-08's half row: its label only as wide as it is, 8 px after it)
    let room = if ferrite_ui::widgets::SHORT {
        crate::screens::scan::target_room() + 88 - ferrite_ui::gfx::text4_width(b"Range", &BODY) - 8
    } else {
        ferrite_ui::widgets::kv_value_w(&ferrite_ui::widgets::KV_STATUS, b"Range")
    };
    for (lo, hi) in [(15_602_500, 16_202_500), (10_800_000, 13_700_000), (43_000_000, 44_998_750)] {
        let mut b = Buf::<28>::new();
        crate::screens::scan::range_text(lo, hi, if LARGE { "-" } else { " to " }, &mut b);
        let v = std::str::from_utf8(b.as_bytes()).unwrap();
        assert_eq!(std::str::from_utf8(ferrite_ui::widgets::fit(v.as_bytes(), &BODY, room)), Ok(v), "{room} px");
    }
}
