//! Bugs found reading files drawn at random (Dec 29, 2026): the position editor, SSTV's Send, the arrival alarm.

use super::*;
use crate::chan::ChannelStore;
use crate::gpsdata::Arrival;
use crate::screens::gps::Page;
use crate::screens::transmit::sstv_key;
use ferrite_core::freq::mhz;
use ferrite_core::sstv::TEST_CARD;
use ferrite_ui::text::Buf;

/// A radio that transmits, with a callsign.
fn ready() -> T {
    let t = T::ready();
    for &b in b"VE7GPL" {
        t.app.set.callsign.push(b);
    }
    t
}

/// GPS-3: a position typed in minutes or seconds reads back as typed. Kept rounded down and shown rounded down, two
/// values in three came back one less in the last place (45 25.291 typed, 25.290 shown), and less again each time
/// what was shown was typed in.
#[test]
fn a_typed_position_reads_back_as_typed() {
    for (fmt, typed, want) in [(1, "4525291", "45\u{b0}25.291' N"), (1, "8959999", "89\u{b0}59.999' N"), (2, "4525175", "45\u{b0}25'17.5\" N"), (2, "0000001", "00\u{b0}00'00.1\" N"), (0, "4542157", "45.42157\u{b0} N")] {
        let mut t = T::new();
        t.app.set.coord_fmt = fmt;
        t.open(Dest::PositionEntry);
        for d in typed.bytes() {
            t.tap(Key::Digit(d - b'0'));
        }
        t.tap(Key::Down);
        let mut b = Buf::<24>::new();
        crate::screens::lists::coord(t.app.set.fixed.lat, "N", "S", fmt, &mut b);
        // the lists' form has no leading zeros on the degrees
        let shown = std::string::String::from_utf8(b.as_bytes().to_vec()).unwrap();
        assert_eq!(shown.trim_start_matches('0'), want.trim_start_matches('0'), "format {fmt}, {typed} typed");
    }
}

/// GPS-35, GPS-3.1: From GPS keeps the receiver's own fix. The phone's position standing in for one is no fix: kept as
/// the fixed position it went out in beacons, which it never may (decision 388).
#[test]
fn from_gps_refuses_the_phones_position() {
    let mut t = T::new();
    t.open(Dest::PositionEntry);
    t.tap(Key::Up); // the last row, From GPS
    t.s.fix.set(t.s.fix.get().map(|f| crate::data::Fix { phone: true, ..f }));
    t.tap(Key::Menu);
    assert!(!t.app.set.fixed_on, "the phone's position kept as the fixed one");
    assert_eq!(t.toast(), "No GPS fix / wait for a lock");
}

/// SSTV-5.5, TX-9: Send and the sending screen show the frequency the picture goes out on, the repeater's input with
/// an offset set, and the level that keys there (1.25 m: Low). They showed the receive frequency and the level set.
#[test]
fn sstv_shows_what_it_sends_on() {
    use crate::screens::sstv::Sstv;
    let mut t = ready();
    let s = &mut t.app.slots[0];
    (s.vfo_mode, s.vfo) = (true, mhz(224));
    (s.cfg.offset, s.cfg.split, s.cfg.power) = (-160_000, false, 2);
    assert_eq!(crate::screens::transmit::tx_freq(&t.app, 0), mhz(222) + 40_000);
    assert_eq!(Sstv::sends_on(&t.app), (mhz(222) + 40_000, "Low"));
    let (mut a, mut b, mut c) = (Buf::<40>::new(), Buf::<40>::new(), Buf::<40>::new());
    Sstv::info(&t.app, &t.s, Some(0), &mut a, &mut b, &mut c);
    let l = std::string::String::from_utf8(b.as_bytes().to_vec()).unwrap();
    assert!(l.ends_with("on A, 222.400"), "{l}");
}

/// HOME-15.4, SSTV-5.2: a slot turned off doesn't transmit, a picture neither: refused with "Slot A is off".
#[test]
fn sstv_never_sends_on_a_slot_turned_off() {
    let mut t = ready();
    t.open(Dest::Sstv);
    t.app.off = 1;
    t.app.sstv_send(8, TEST_CARD);
    t.cmds();
    assert!(!sstv_key(&mut t.app, 0, 0), "keyed a slot that is off");
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::TransmitData { on: true, .. })));
    assert!(t.toast().starts_with("Slot A is off"), "{}", t.toast());
}

/// GPS-12, GPS-10: # on "Go to" marks a waypoint on top of the list, moving the others down a place. The page went to
/// the new one, and the alarm, still at the old one's place, named the new one on arriving.
#[test]
fn marking_a_waypoint_keeps_the_one_being_gone_to() {
    let mut t = T::new();
    t.open(Dest::Waypoints);
    t.tap(Key::Menu);
    let shown = |t: &T| match t.app.screen() {
        Screen::Gps(g) if g.page == Page::Go => t.s.data().waypoint(g.cur.sel).expect("a waypoint"),
        s => panic!("not Go to: {}", s.name()),
    };
    let to = shown(&t);
    let mut a = Arrival::default();
    a.target(Some(to));
    let n = t.s.data().waypoints();
    t.tap(Key::Hash);
    assert_eq!(t.s.data().waypoints(), n + 1, "marked");
    assert_eq!(shown(&t), to, "still going to the same one");
    a.target(Some(shown(&t)));
    assert_eq!(a.check(to.pos, 100), Some((to, 0)), "and the alarm names it");
}

/// GPS-12: another waypoint in the same place of the list (the first deleted, or moved from Console) is a new target:
/// the alarm rings there, and not at the old position.
#[test]
fn the_alarm_follows_the_waypoint_not_its_place() {
    let t = T::new();
    let (old, new) = (t.s.data().waypoint(0).unwrap(), t.s.data().waypoint(1).unwrap());
    let mut a = Arrival::default();
    a.target(Some(old));
    assert!(a.check(old.pos, 100).is_some());
    a.target(Some(new));
    assert_eq!(a.check(old.pos, 100), None, "not at the one before");
    assert_eq!(a.check(new.pos, 100), Some((new, 0)));
    a.target(Some(new));
    assert_eq!(a.check(new.pos, 100), None, "the same target: once");
}
