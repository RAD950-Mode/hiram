//! Found by reading (Dec 29, 2026): the event log's weather alerts and its open event, the pass alarm's toast, the
//! map's first drawing.

use super::super::log::Log;
use super::log::{detail, store};
use super::*;
use crate::data::{Data, Event, Src};
use crate::keys::{KeyEvent, Press};
use ferrite_core::msg::SameDecoded;
use ferrite_ui::text::Buf;
use ferrite_core::same::parse;

/// A short press on the screen up, with `st` as the store.
fn press(t: &mut T, key: Key, st: &super::log::Events) {
    let s = t.app.screen;
    s.key(&mut t.app, KeyEvent { key, press: Press::Short }, st);
}

fn decoded(h: &[u8]) -> SameDecoded {
    SameDecoded { header: parse(h).expect("a header"), slot: 2, freq: 16_255_000 }
}

/// INBOX-6, WX-12: a decoded weather alert's record names its event, areas and times in the log. The radio stored the
/// event's code alone where the log reads the whole header: every alert was "Alert", "0 areas", with an empty detail.
#[test]
fn a_decoded_same_alert_reads_whole_in_the_log() {
    let mut t = T::new();
    let mut st = store();
    st.ev = std::vec![Event::same(&decoded(b"ZCZC-WXR-TOR-039173+0130-1591829-KCLE/NWS-"))];
    assert_eq!(st.ev[0].text.as_bytes(), b"ZCZC-WXR-TOR-039173+0130-1591829-KCLE/NWS-", "as it was sent");
    t.open(Dest::EventLog);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    // (the 16 px text's row has no room for how long: the detail below has it)
    let row = if ferrite_ui::fonts::LARGE { "1 area" } else { "1 area \u{b7} 1 h 30" };
    assert!(s.contains("Tornado Warning") && s.contains(row), "{s}");
    detail(&mut t, &st, 0);
    let s = t.texts_in(&st);
    for want in ["Tornado Warning", "039173", "1 h 30", "18:29 UTC, day 159", "KCLE/NWS"] {
        assert!(s.contains(want), "{want:?} in {s}");
    }
}

/// INBOX-6: a header with more areas than the record's 64 characters hold keeps its times and sender, and its count.
#[test]
fn a_same_alert_for_many_areas_keeps_its_count_and_times() {
    let mut h = std::vec::Vec::from(&b"ZCZC-WXR-SVR"[..]);
    for i in 0..31 {
        h.extend_from_slice(std::format!("-{:06}", 39_001 + i).as_bytes());
    }
    h.extend_from_slice(b"+9930-3662359-KCLE/NWS-");
    let e = Event::same(&decoded(&h));
    assert!(e.text.as_bytes().ends_with(b"+9930-3662359-KCLE/NWS-"), "{:?}", std::str::from_utf8(e.text.as_bytes()));
    let mut t = T::new();
    let mut st = store();
    st.ev = std::vec![e];
    t.open(Dest::EventLog);
    detail(&mut t, &st, 0);
    let s = t.texts_in(&st);
    assert!(s.contains("039001 and 30 more") && s.contains("99 h 30"), "{s}");
}

/// WX-12: a record from before (the event's code alone) is named too.
#[test]
fn an_older_same_record_is_named_by_its_code() {
    let mut t = T::new();
    let mut st = store();
    st.ev = std::vec![Event { text: Buf::from(b"TOR"), x: 0, ..Event::same(&decoded(b"ZCZC-WXR-TOR-039173+0130-1591829-KCLE/NWS-")) }];
    t.open(Dest::EventLog);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    assert!(s.contains("Tornado Warning") && !s.contains("0 areas"), "{s}");
}

/// INBOX-7, WX-10: a warning for none of your areas is logged unread, so it counts as unread: reading it took another
/// event's count away.
#[test]
fn a_same_alert_for_elsewhere_counts_in_the_log() {
    let mut t = T::new();
    t.app.settings_mut().set_region(Some(ferrite_core::txplan::Region::Us));
    t.app.settings_mut().same_codes[0] = 51_059;
    let was = t.app.log_unread;
    let a = decoded(b"ZCZC-WXR-TOR-039173+0130-1591829-KCLE/NWS-");
    assert!(!t.app.same_alert(&a.header, a.slot, a.freq), "no alert screen");
    assert!(Event::same(&a).unread);
    assert_eq!(t.app.log_unread, was + 1);
}

/// INBOX-10: an open event stays open when others are logged meanwhile: the page went to the one before it, and # Go
/// tuned to that one's frequency. The knob goes on from it, BACK's list has it selected, and cleared says so.
#[test]
fn an_open_event_stays_while_others_arrive() {
    let mut t = T::new();
    let mut st = store();
    t.open(Dest::EventLog);
    detail(&mut t, &st, 1); // the ship
    assert!(t.texts_in(&st).contains("MAPLE LEAF"));
    let new = Event { src: Src::Dtmf, freq: 14_400_000, text: Buf::from(b"911#"), ..st.ev[2] };
    st.ev.insert(0, new);
    st.ev.insert(0, new);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    assert!(s.contains("MAPLE LEAF") && !s.contains("911#"), "{s}");
    st.ev.insert(0, new);
    // a key before the next drawing: still that event's
    press(&mut t, Key::Hash, &st);
    let a = t.app.active() as usize;
    assert_eq!(t.app.slots[a].freq(), 16_197_500, "Go: the ship's frequency");

    t.open(Dest::EventLog);
    detail(&mut t, &st, 4);
    press(&mut t, Key::Exit, &st);
    assert!(matches!(t.screen(), Screen::Log(Log { cur, detail: false, .. }) if cur.sel == 4), "{:?}", t.screen());
    detail(&mut t, &st, 4);
    st.ev.clear();
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    assert!(t.texts_in(&st).contains("No such event"));
    assert_eq!(st.events(), 0);
}

/// SAT-12: OK answers the pass alarm only while its own toast is up: with another toast in its place, OK opened the
/// pass page instead of doing what it does there.
#[test]
fn ok_on_another_toast_is_not_the_pass_alarms() {
    use ferrite_core::sat::{data::Live, look::Observer};
    const HERE: (i32, i32, i32) = (454_000_000, -757_000_000, 70);
    let sats = || Live::new(crate::sat::SimSats::new(crate::sat::sample()));
    let mut d = sats();
    ferrite_core::sat::data::SatData::tick(&mut d, Some(crate::sat::SIM_T0), Some(Observer::new(HERE.0, HERE.1, HERE.2)), true, u32::MAX);
    let p = ferrite_core::sat::data::SatData::pass(&d, 0).expect("a pass");
    for other in [false, true] {
        let mut t = T::new();
        t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(sats())));
        t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 299)), Some(HERE));
        t.app.sat_set_alarm(p, 2);
        t.wait(100);
        assert!(t.app.sat.toast_at != 0 && t.app.toast_up(), "the alarm");
        if other {
            t.app.show_toast(b"Squelch", b"3", false);
        }
        t.tap(Key::Menu);
        assert_eq!(matches!(t.screen(), Screen::Sat(_)), !other, "{:?}", t.screen());
    }
}

/// SAT-1 (decision 503): a choice changed in the options over the pass list tunes nothing: the downlink of the pass
/// open last came on for a moment. Over a pass page it retunes at once.
#[test]
fn options_over_the_pass_list_tune_nothing() {
    use crate::screens::sat::SatScr;
    use ferrite_core::msg::RadioCmd;
    use ferrite_core::sat::{data::{Live, SatData}, look::Observer};
    const HERE: (i32, i32, i32) = (454_000_000, -757_000_000, 70);
    let sats = || Live::new(crate::sat::SimSats::new(crate::sat::sample()));
    let mut d = sats();
    d.tick(Some(crate::sat::SIM_T0), Some(Observer::new(HERE.0, HERE.1, HERE.2)), true, u32::MAX);
    let p = d.pass(0).expect("a pass");
    let mut t = T::new();
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(sats())));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + 30)), Some(HERE));
    t.open(Dest::Satellites);
    t.wait(1000);
    for list in [true, false] {
        t.app.sat.cur = Some(p); // a pass page was open
        let s = SatScr { opt: 2, ..SatScr::pass_of(&p) };
        t.app.screen = Screen::Sat(if list { SatScr { page: SatScr::LIST.page, ..s } } else { s });
        t.cmds();
        press(&mut t, Key::Menu, &store()); // the uplink's power
        let tuned = t.cmds().iter().any(|c| matches!(c, RadioCmd::SatRx(f) if *f != ferrite_core::msg::SAT_IDLE));
        assert_eq!(tuned, !list);
    }
}
