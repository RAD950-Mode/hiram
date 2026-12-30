//! The event log (chapters 24 and 27): every source's row and detail, SAME headers decoded, the filter, Go, and
//! the wrapped message. The sample's log has APRS, pager and SAME events; the rest come from a store of their own.

use super::*;
use crate::chan::{Channel, ChannelStore, Name};
use crate::data::{Data, Event, Fix, Pos, Src};
use crate::screens::log::Log;
use ferrite_core::freq::mhz;
use ferrite_ui::text::Buf;

/// A store with only these events (and the sample's fix, for distances).
pub(super) struct Events {
    pub(super) ev: Vec<Event>,
    fix: Option<Fix>,
}

impl Data for Events {
    /// Changes with what it holds, as the store's does with each write (the inbox counts its pages once per
    /// version, INBOX-6.2).
    fn version(&self) -> u32 {
        self.ev.iter().fold(self.ev.len() as u32, |h, e| h.wrapping_mul(31).wrapping_add(e.id ^ e.part as u32))
    }
    fn events(&self) -> u16 {
        self.ev.len() as u16
    }
    fn event(&self, i: u16) -> Option<Event> {
        self.ev.get(i as usize).copied()
    }
    fn fix(&self) -> Option<Fix> {
        self.fix
    }
}

impl ChannelStore for Events {
    fn zones(&self) -> crate::chan::ZoneId {
        0
    }
    fn zone_name(&self, _: crate::chan::ZoneId) -> Option<Name> {
        None
    }
    fn zone_len(&self, _: crate::chan::ZoneId) -> u16 {
        0
    }
    fn zone_at(&self, _: crate::chan::ZoneId, _: u16) -> Option<Channel> {
        None
    }
    fn count(&self) -> u16 {
        0
    }
    fn data(&self) -> &dyn Data {
        self
    }
}

fn ev(src: Src, id: u32, x: u16, y: u16, freq: u32, name: &str, text: &str, pos: Option<Pos>) -> Event {
    Event { part: 0, src, ago_s: 300, freq, slot: 1, unread: true, id, x, y, pos, name: Buf::from(name.as_bytes()), text: Buf::from(text.as_bytes()) }
}

pub(super) fn store() -> Events {
    let near = Pos { lat: 454_300_000, lon: -756_900_000 };
    Events {
        ev: std::vec![
            ev(Src::Dsc, 316_001_234, 3, 0, mhz(156) + 52_500, "", "Distress: sinking", Some(near)),
            ev(Src::Ais, 316_005_678, 270, 125, mhz(161) + 97_500, "MAPLE LEAF", "", Some(near)),
            ev(Src::Dtmf, 0, 0, 0, mhz(146) + 52_000, "", "*79#", None),
            ev(Src::Selcall, 12345, 0, 0, 0, "ZVEI", "12345", None),
            ev(Src::Gps, 0, 0, 0, 0, "Club shack", "Arrived, 40 m", None),
            ev(Src::Same, 0, 0, 0, mhz(162) + 55_000, "", "ZCZC-CIV-CEM-035001+0130-2761410-KOTT/NWS-", None),
            ev(Src::Same, 0, 0, 0, mhz(162) + 55_000, "", "ZCZC-EAS-XYZ-035001-035003-035005+0200-2761410-KOTT/NWS-", None),
            ev(Src::Same, 0, 0, 0, mhz(162) + 55_000, "", "ZCZC-PEP-EAN-035001", None),
            ev(Src::Same, 0, 0, 0, mhz(162) + 55_000, "", "ZCZC-ABC-RWT-035001+0010-27614", None),
            ev(Src::Pocsag, 1_234_567, 1200, 3, mhz(439) + 98_750, "", "AVERYLONGWORDWITHOUTANYSPACESTHATCANNOTWRAPATALLONONELINEOFTHEBOX", None),
        ],
        fix: Sample::sample_fix(),
    }
}

/// Opens the log on `st` and the detail of event `i`.
pub(super) fn detail(t: &mut T, st: &Events, i: u16) {
    t.app.screen = Screen::Log(Log { cur: crate::screens::lists::Cursor { sel: i, top: i.saturating_sub(3) }, detail: true, ..Log::new() });
    t.app.render(&mut t.fb, &t.live, &t.dev, st);
}

/// INBOX-6, INBOX-8: each source's row (who, what) in the list.
#[test]
fn rows_for_every_source() {
    let mut t = T::new();
    let st = store();
    t.open(Dest::EventLog);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    for want in ["MMSI 316001234", "MAPLE LEAF", "270\u{b0} \u{b7} 12.5 kn", "*79#", "Slot B", "ZVEI 12345"] {
        assert!(s.contains(want), "{want:?} in {s}");
    }
}

/// DEC-22: a page's row in Pages shows its capcode as the number alone (the tag says POCSAG); the detail names it.
#[test]
fn dec_22_page_row_capcode_alone() {
    let mut t = T::new();
    let st = store();
    t.open(Dest::Pages);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    assert!(s.contains("1234567") && !s.contains("Capcode"), "{s}");
    detail(&mut t, &st, 9);
    let s = t.texts_in(&st);
    assert!(s.contains("Capcode 1234567"), "{s}");
}

/// INBOX-8: DSC's detail: the category first (red for distress), the MMSI and call, the position with its
/// distance and bearing from here.
#[test]
fn dsc_detail() {
    let mut t = T::new();
    let st = store();
    t.open(Dest::EventLog);
    detail(&mut t, &st, 0);
    let s = t.texts_in(&st);
    for want in ["Marine DSC", "Distress", "316001234", "Distress: sinking", "Position", "Distance"] {
        assert!(s.contains(want), "{want:?} in {s}");
    }
    assert!(t.px(50, 80, ferrite_ui::gfx::RED) > 10, "distress in red");
}

/// INBOX-8: AIS, DTMF, Selcall and waypoint arrivals each name their fields.
#[test]
fn other_details() {
    let mut t = T::new();
    let st = store();
    t.open(Dest::EventLog);
    for (i, wants) in [
        (1, &["AIS position", "Vessel", "MAPLE LEAF", "Course"][..]),
        (2, &["DTMF sequence", "Sequence", "*79#", "Slot"][..]),
        (3, &["Selcall", "Format", "ZVEI", "Unit", "Sent"][..]),
        (4, &["Waypoint arrival", "Waypoint", "Club shack", "Arrival", "Arrived, 40 m"][..]),
    ] {
        detail(&mut t, &st, i);
        let s = t.texts_in(&st);
        for want in wants {
            assert!(s.contains(want), "{want:?} in {s}");
        }
    }
}

/// WX-11: a SAME header decoded: who sent it (civil authority, broadcast station, primary entry point), the
/// event (by code, else "Alert"), the areas, how long it lasts (minutes, hours, both), when it was issued.
#[test]
fn same_details() {
    let mut t = T::new();
    let st = store();
    t.open(Dest::EventLog);
    for (i, wants) in [
        // (the RM-08's 16 px rows: the event's name on two lines)
        (5, &["Weather alert (SAME)", if ferrite_ui::fonts::LARGE { "Civil Emergency" } else { "Civil Emergency Message" }, "Civil authority", "1 h 30", "14:10 UTC, day 276"][..]),
        (6, &["Broadcast station", "Alert", "035001 and 2 more", "2 h"][..]),
        (7, &["Primary entry point", "Emergency Action", "Notification"][..]),
        (8, &["Required Weekly Test", "10 min"][..]),
    ] {
        detail(&mut t, &st, i);
        let s = t.texts_in(&st);
        for want in wants {
            assert!(s.contains(want), "{want:?} in {s}");
        }
        assert!(!s.contains("and 0 more"), "one area is named alone: {s}");
    }
}

/// A word longer than the line is cut where it fits rather than lost.
#[test]
fn long_word_wraps() {
    let mut t = T::new();
    let st = store();
    t.open(Dest::EventLog);
    detail(&mut t, &st, 9);
    let s = t.texts_in(&st);
    assert!(s.contains("AVERYLONGWORD"), "{s}");
    // where the line is full: 224 px on the RT-950, 304 on a landscape screen
    let next = if ferrite_ui::panel::W > ferrite_ui::panel::H { " ATALLONONE" } else { " TCANNOTWRAP" };
    assert!(ferrite_ui::fonts::LARGE || s.contains(next), "the rest on the next line: {s}"); // (the RM-08: as many lines as fit)
}

/// INBOX-9, INBOX-10: \u{25c0} from every source goes to the last source (none here: "other sources"); in a detail
/// \u{25c0}\u{25b6} step the events; # with no frequency does nothing.
#[test]
fn filter_step_and_go() {
    let mut t = T::new();
    t.open(Dest::EventLog);
    t.tap(Key::Left); // the last source: GPS
    assert!(matches!(t.screen(), Screen::Log(l) if l.filter == Src::ALL.len() as u8));
    t.shows(by_radio!("Left and right: other sources", rm08 = "BAND: other sources"));
    t.tap(Key::Right); // every source again
    t.tap(Key::Menu); // the newest's detail
    t.tap(Key::Right);
    assert!(matches!(t.screen(), Screen::Log(l) if l.detail && l.cur.sel == 1));
    t.tap(Key::Left);
    assert!(matches!(t.screen(), Screen::Log(l) if l.cur.sel == 0));
    // the sample's SAME event, opened from the list
    t.tap(Key::Right);
    t.tap(Key::Right);
    t.shows("Severe Thunderstorm");
    t.shows("Warning");
    t.shows("Weather service");
    // an event without a frequency: # does nothing
    let st = store();
    detail(&mut t, &st, 3);
    let f = t.app.slot(t.app.active).freq();
    t.tap_in(Key::Hash, &st);
    assert_eq!(t.app.slot(t.app.active).freq(), f);
}

/// A long page of `text` from capcode `id` as the log stores it (DEC-4.5): parts newest first, then the first record.
fn long_page(id: u32, text: &[u8]) -> Vec<Event> {
    let mut ev: Vec<Event> = text
        .chunks(64)
        .enumerate()
        .map(|(k, c)| {
            let mut e = ev(Src::Pocsag, id, 1200, 3, mhz(439) + 98_750, "", "", None);
            e.text = Buf::from(c);
            if k == 0 {
                e.part = crate::data::PART_LONG;
            } else {
                (e.part, e.unread) = (k as u8, false);
            }
            e
        })
        .collect();
    ev.reverse();
    ev
}

/// 150 characters of words, the last one "END150".
fn page_words() -> Vec<u8> {
    let mut t = Vec::new();
    let mut k = 0;
    while t.len() < 143 {
        t.extend_from_slice(std::format!("WORD{k:02} ").as_bytes());
        k += 1;
    }
    t.truncate(143);
    t.extend_from_slice(b" END150");
    t
}

fn ev_dtmf() -> Event {
    ev(Src::Dtmf, 0, 0, 0, mhz(146) + 52_000, "", "*79#", None)
}

/// DEC-4.5: a long page shows as one row in Pages and the event log (one unread), and its detail shows the whole
/// text, read from its later parts, with another event logged between them.
#[test]
fn dec_4_5_long_page_one_row_whole_text() {
    let mut t = T::new();
    let text = page_words();
    assert_eq!(text.len(), 150);
    let mut ev = long_page(1_234_567, &text);
    ev.insert(1, ev_dtmf()); // logged between its parts
    let st = Events { ev, fix: None };
    t.open(Dest::Pages);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    assert!(s.contains("1 event \u{b7} 1 new") && !s.contains("END150"), "one row: {s}");
    t.open(Dest::EventLog);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    assert!(s.contains("2 events \u{b7} 2 new"), "the page and the DTMF event: {s}");
    detail(&mut t, &st, 3);
    let s = t.texts_in(&st);
    // DEC-4.5: the whole text (the RM-08's 16 px lines: as many as fit above the hints)
    assert!(s.contains("WORD00") && (ferrite_ui::fonts::LARGE || s.contains("WORD12") && s.contains("END150")), "the whole text: {s}");
    // 240 characters, the most a page keeps, fit under the detail's rows
    let mut text: Vec<u8> = page_words()[..143].to_vec();
    while text.len() < 233 {
        text.extend_from_slice(b" MORE");
    }
    text.truncate(233);
    text.extend_from_slice(b" END240");
    assert_eq!(text.len(), 240);
    let mut ev = long_page(1_234_567, &text);
    ev[3].name = Buf::from(b"Fire hall 3"); // a named capcode: the most rows (its capcode one of them)
    let st = Events { ev, fix: None };
    detail(&mut t, &st, 3);
    let s = t.texts_in(&st);
    assert!(s.contains("WORD00") && (ferrite_ui::fonts::LARGE || s.contains("END240")), "the whole text: {s}");
    assert!(s.contains("1200 \u{b7} function 3 (D)") && !s.contains("Function"), "baud and function on one row: {s}");
}

/// DEC-4.5: parts left behind when the log has dropped their page's first record (it wraps a sector at a time,
/// oldest first) show nowhere: no row in the event log or Pages, no page among the messages; a first record whose
/// parts are gone shows its first 64 characters.
#[test]
fn dec_4_5_orphan_parts_not_shown() {
    let mut t = T::new();
    let text = page_words();
    let mut orphans = long_page(7_777, &text);
    orphans.pop(); // its first record dropped
    let mut ev = std::vec![ev_dtmf()];
    ev.extend(orphans);
    let st = Events { ev, fix: None };
    t.open(Dest::Pages);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    assert!(s.contains("Nothing logged") && !s.contains("7777"), "no page: {s}");
    t.open(Dest::EventLog);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    assert!(s.contains("1 event") && !s.contains("WORD"), "the DTMF event alone: {s}");
    t.open(Dest::AprsMessages);
    t.app.render(&mut t.fb, &t.live, &t.dev, &st);
    let s = t.texts_in(&st);
    assert!(s.contains("No messages"), "no page among the messages: {s}");
    // a first record alone: its 64 characters
    let st = Events { ev: long_page(1_234_567, &text).split_off(2), fix: None };
    t.open(Dest::EventLog);
    detail(&mut t, &st, 0);
    let s = t.texts_in(&st);
    assert!(s.contains("WORD00") && !s.contains("END150"), "{s}");
}
