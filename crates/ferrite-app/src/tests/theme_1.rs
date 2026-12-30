//! Things remembered by their place in a list (a row, an index, the active slot) while the list moves under them:
//! Console or Pocket delete or add one, a packet comes in, the slot goes to another channel. What OK, Delete, Send or
//! Undo acts on is the thing that was picked, or nothing.

use super::*;
use crate::chan::{Channel, ChannelStore, NO_ZONE};
use crate::slot::Item;
use ferrite_core::freq::{mhz, Freq10};
use crate::data::{Data, Draft, Op};
use crate::screens::browse::{Browse, Mode};
use crate::screens::gps::{Gps, Page as GpsPage};
use crate::screens::lists::Cursor;
use crate::screens::nav::Dest;
use crate::screens::scanlists::{Page, ScanLists};
use crate::slotctl::{SlotChange, Tune};
use ferrite_ui::text::Buf;

/// The records `s` has of `n`, by name.
fn all<X>(n: u16, f: impl Fn(u16) -> Option<X>) -> Vec<X> {
    (0..n).filter_map(f).collect()
}

fn on_first(t: &mut T) -> (u16, u16) {
    let (a, b) = (t.s.zone_at(0, 0).unwrap(), t.s.zone_at(0, 1).unwrap());
    t.app.set_channel(0, 0, 0, &t.s);
    t.wait(100);
    (a.num, b.num)
}

fn contacts(t: &T) -> Vec<String> {
    all(t.s.contacts(), |i| t.s.contact(i)).iter().map(|c| String::from_utf8_lossy(c.call.as_bytes()).into_owned()).collect()
}

fn option(t: &mut T, label: &str) {
    t.hold(Key::Menu);
    let Screen::Options(o) = t.screen() else { panic!("no options: {:?}", t.screen()) };
    let i = crate::screens::opts::rows(o.of).iter().position(|r| r.0 == label).expect("the row");
    t.knob(i as i8);
}

// ---- contacts ----

/// APRS-40, MENU-23: Delete asked for a contact, and Console adds one before it in the list while the question is up:
/// OK deleted the one that had moved into its row.
#[test]
fn a_contact_added_meanwhile_isnt_the_one_deleted() {
    let mut t = T::new();
    t.open(Dest::Contacts);
    t.knob(1);
    let was = contacts(&t);
    option(&mut t, "Delete");
    t.tap(Key::Menu); // asks
    // (the sample keeps them in the order they came: the first goes and comes back at the end)
    let first = t.s.contact(0).unwrap();
    assert!(t.s.request(Op::DeleteContact(first.call)));
    t.wait(100);
    t.tap(Key::Menu);
    let left: Vec<_> = was.iter().filter(|c| **c != was[0] && **c != was[1]).cloned().collect();
    assert_eq!(contacts(&t), left, "{} deleted", was[1]);
}

/// APRS-40: the contact itself goes while its options are up: nothing else is deleted or written to.
#[test]
fn a_contact_gone_deletes_no_other() {
    let mut t = T::new();
    t.open(Dest::Contacts);
    option(&mut t, "Delete");
    t.tap(Key::Menu);
    assert!(t.s.request(Op::DeleteContact(t.s.contact(0).unwrap().call)));
    let left = contacts(&t);
    t.wait(100);
    t.tap(Key::Menu);
    t.wait(100);
    assert_eq!(contacts(&t), left);
}

// ---- waypoints ----

fn waypoints(t: &T) -> Vec<String> {
    all(t.s.waypoints(), |i| t.s.waypoint(i)).iter().map(|c| String::from_utf8_lossy(c.name.as_bytes()).into_owned()).collect()
}

/// GPS-10.2, MENU-23: a waypoint deleted from Console (or one added, which goes on top) while Delete is asked for another.
#[test]
fn the_waypoint_asked_about_is_deleted() {
    for go in [false, true] {
        let mut t = T::new();
        t.open(Dest::Waypoints);
        t.knob(1);
        if go {
            t.tap(Key::Menu);
        }
        let was = waypoints(&t);
        option(&mut t, "Delete");
        t.tap(Key::Menu);
        assert!(t.s.request(Op::DeleteWaypoint(0)));
        t.wait(100);
        t.tap(Key::Menu);
        assert_eq!(waypoints(&t), was[2..], "Go page: {go}");
    }
}

/// GPS-11: the way to a waypoint keeps to that waypoint when Console adds or deletes others (the arrow turned to the next
/// one in the list); deleted itself, the list is back.
#[test]
fn going_to_a_waypoint_stays_on_it() {
    let mut t = T::new();
    t.open(Dest::Waypoints);
    t.knob(2);
    t.tap(Key::Menu);
    let was = waypoints(&t);
    let there = |t: &T| match t.screen() {
        Screen::Gps(Gps { page: GpsPage::Go, cur }) => t.s.waypoint(cur.sel).map(|w| String::from_utf8_lossy(w.name.as_bytes()).into_owned()),
        _ => None,
    };
    assert!(t.s.request(Op::DeleteWaypoint(0)));
    t.wait(100);
    assert_eq!(there(&t).as_ref(), Some(&was[2]));
    let p = crate::data::Pos { lat: 100_000_000, lon: 200_000_000 };
    assert!(t.s.request(Op::AddWaypoint(p, Buf::from(&b"NEWONE"[..]))));
    t.wait(100);
    assert_eq!(there(&t).as_ref(), Some(&was[2]));
    let i = waypoints(&t).iter().position(|w| *w == was[2]).unwrap();
    assert!(t.s.request(Op::DeleteWaypoint(i as u16)));
    t.wait(100);
    assert_eq!(t.name(), "Waypoints");
}

// ---- range presets ----

/// Each range preset's name, start, end and step.
fn presets(t: &T) -> Vec<(String, Freq10, Freq10, u8)> {
    all(t.s.presets() as u16, |i| t.s.preset(i as u8)).iter().map(|p| (String::from_utf8_lossy(p.name.as_bytes()).into_owned(), p.start, p.end, p.step)).collect()
}

/// MENU-23: Delete asked for a range preset while Console deletes one before it: OK deleted the next one.
#[test]
fn the_range_asked_about_is_deleted() {
    let mut t = T::new();
    t.open(Dest::RangePresets);
    t.knob(1);
    let was = presets(&t);
    t.tap(Key::Star);
    assert_eq!(t.name(), "Confirm");
    assert!(t.s.request(Op::DeletePreset(0)));
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(presets(&t), was[2..]);
    // the one asked about goes by itself: OK deletes nothing
    t.knob(1);
    t.tap(Key::Star);
    assert!(t.s.request(Op::DeletePreset(1)));
    let left = presets(&t);
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(presets(&t), left);
}

/// SCAN-4, MENU-31: a range's editor, its name being typed and its edge being typed stay on that range.
#[test]
fn a_range_edited_is_the_one_opened() {
    for (row, what) in [(3, "the knob"), (0, "the name"), (1, "the start")] {
        let mut t = T::new();
        t.open(Dest::RangePresets);
        t.knob(1);
        t.tap(Key::Menu);
        for _ in 0..row {
            t.tap(Key::Down);
        }
        if row < 3 {
            t.tap(Key::Menu);
        }
        let was = presets(&t);
        assert!(t.s.request(Op::DeletePreset(0)));
        t.wait(100);
        match row {
            0 => {
                t.app.text.set(b"MINE");
                t.tap(Key::Menu);
            }
            1 => {
                let Screen::Entry(mut e) = t.screen() else { panic!() };
                e = crate::screens::entry::Entry::with_freq(e.to, was[1].1 + 10_000);
                t.app.screen = Screen::Entry(e);
                t.tap(Key::Menu);
            }
            _ => t.knob(1),
        }
        let now = presets(&t);
        assert_ne!(now[0], was[1], "{what}: changed");
        assert_eq!(now[1..], was[2..], "{what}: the others as they were");
    }
}

/// MENU-23: # makes a new range and opens it, whichever place it takes: with an earlier one deleted it takes that one's,
/// and the last range (one of the user's) opened as the new one, to be renamed and changed.
#[test]
fn a_new_range_opens_itself() {
    let mut t = T::new();
    t.open(Dest::RangePresets);
    assert!(t.s.request(Op::DeletePreset(0)));
    t.wait(100);
    t.tap(Key::Hash);
    let Screen::ScanLists(ScanLists { page: Page::Edit(0), cur }) = t.screen() else { panic!("{:?}", t.screen()) };
    assert_eq!(t.s.preset(cur.sel as u8).unwrap().name.as_bytes(), b"New range");
}

// ---- messages ----

fn messages(t: &T) -> Vec<String> {
    all(t.s.messages(), |i| t.s.message(i)).iter().map(|m| std::format!("{} {}", String::from_utf8_lossy(m.peer.as_bytes()), String::from_utf8_lossy(m.text.as_bytes()))).collect()
}

/// A conversation of three from one station, open.
fn chat() -> T {
    let mut t = T::new();
    for m in [&b"one"[..], b"two", b"three"] {
        t.s.hear_message(b"VE3AAA", m);
    }
    t.open(Dest::AprsMessages);
    t.wait(200);
    t.tap(Key::Menu);
    t.wait(200);
    assert_eq!(t.app.chat.n, 3, "{:?}", t.screen());
    t
}

/// APRS-46.1, APRS-61.6: Delete asked for the newest message, and another comes in before OK: the new one, not read yet,
/// was deleted.
#[test]
fn a_message_come_in_meanwhile_isnt_deleted() {
    let mut t = chat();
    option(&mut t, "Delete message");
    t.tap(Key::Menu);
    t.s.hear_message(b"VE3AAA", b"four");
    t.wait(100);
    t.tap(Key::Menu);
    let l = messages(&t);
    assert!(l.contains(&"VE3AAA four".into()), "{l:?}");
    assert!(!l.contains(&"VE3AAA three".into()), "{l:?}");
}

/// APRS-46.1: the message asked about was deleted from Console or Pocket meanwhile: OK deleted the next one.
#[test]
fn a_message_gone_deletes_no_other() {
    let mut t = chat();
    option(&mut t, "Delete message");
    t.tap(Key::Menu);
    let i = messages(&t).iter().position(|m| m == "VE3AAA three").unwrap();
    assert!(t.s.request(Op::DeleteMessage(i as u16)));
    let left = messages(&t);
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(messages(&t), left);
}

/// APRS-61.8: a station's messages deleted from Console while Delete chat is asked for it: OK deleted another station's
/// whole conversation.
#[test]
fn a_chat_gone_deletes_no_other() {
    let mut t = T::new();
    t.s.hear_message(b"VE3BBB", b"keep me");
    t.s.hear_message(b"VE3AAA", b"one");
    t.open(Dest::AprsMessages);
    t.wait(200);
    let d = t.s.data();
    let row = (0..t.app.chat.rows()).find(|&r| matches!(crate::screens::chat::row_at(&t.app, r), Some(crate::screens::chat::At::Station(i)) if d.message(i).unwrap().peer.as_bytes() == b"VE3AAA")).unwrap();
    t.knob(row as i8);
    option(&mut t, "Delete chat");
    t.tap(Key::Menu);
    assert!(t.s.request(Op::DeleteFrom(Buf::from(&b"VE3AAA"[..]))));
    let left = messages(&t);
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(messages(&t), left);
}

// ---- compose's address book ----

/// APRS-38: a station in the address book is picked and one before it goes (or comes) as OK is pressed: the message went
/// to the next one in the list.
#[test]
fn the_address_book_keeps_the_station_picked() {
    let mut t = T::new();
    t.s.request(Op::Draft(Draft::default()));
    t.open(Dest::Compose);
    t.knob(1);
    let call = t.s.contact(1).unwrap().call;
    assert!(t.s.request(Op::DeleteContact(t.s.contact(0).unwrap().call)));
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(t.s.draft().to.as_bytes(), call.as_bytes());
}

// ---- the APRS station page ----

/// APRS-3.1, APRS-41: the station on its page has left the heard list: Message, Save contact and Save waypoint take no
/// other station.
#[test]
fn a_station_gone_is_no_other() {
    let mut t = T::new();
    t.open(Dest::AprsHeard);
    t.tap(Key::Menu);
    let Screen::Aprs(a) = t.screen() else { panic!() };
    // (its place in the list now another station's: the sample's never leave it)
    t.app.screen = Screen::Aprs(crate::screens::aprs::Aprs { call: 1, ..a });
    t.wait(100);
    t.shows("No such station");
    option(&mut t, "Message");
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Contacts / nothing selected");
}

// ---- the channel browser ----

/// A zone's list on its second channel, its actions open on `mode`.
fn actions(t: &mut T, mode: Mode) -> (Channel, Channel) {
    let (a, b) = (t.s.zone_at(0, 0).unwrap(), t.s.zone_at(0, 1).unwrap());
    t.open(Dest::Browse);
    let top = match mode {
        Mode::Move => b.zone,
        Mode::Renumber => b.num,
        _ => 0,
    };
    t.app.screen = Screen::Browse(Browse { view: 0, zone: 0, cur: Cursor { sel: 1, top }, mode });
    t.wait(100);
    (a, b)
}

/// CHAN-13, C10: a channel's actions are open and Console deletes one before it: Delete, Skip and Rename took the next
/// channel.
#[test]
fn a_channels_actions_stay_on_it() {
    let mut t = T::new();
    let (a, b) = actions(&mut t, Mode::Actions(7));
    t.s.request(Op::DeleteChannel(a.num));
    t.wait(100);
    t.tap(Key::Menu);
    let Screen::Confirm(c) = t.screen() else { panic!("{:?}", t.screen()) };
    assert_eq!(c.ask, crate::screens::confirm::Ask::DeleteChannel(b.num));

    let mut t = T::new();
    let (a, b) = actions(&mut t, Mode::Actions(5));
    let next = t.s.zone_at(0, 2).unwrap();
    t.s.request(Op::DeleteChannel(a.num));
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!((t.s.get(b.num).unwrap().skip(), t.s.get(next.num).unwrap().skip()), (!b.skip(), next.skip()));
}

/// EDIT-5: a new number is being picked for a channel and Console deletes one before it: another channel got the number.
#[test]
fn a_number_picked_goes_to_its_channel() {
    let mut t = T::new();
    let (a, b) = actions(&mut t, Mode::Renumber);
    t.s.request(Op::DeleteChannel(a.num));
    t.wait(100);
    let Screen::Browse(s) = t.screen() else { panic!() };
    t.app.screen = Screen::Browse(Browse { cur: Cursor { top: 3000, ..s.cur }, ..s });
    t.tap(Key::Menu);
    assert_eq!(t.s.get(3000).map(|c| c.rx), Some(b.rx));
    assert!(t.s.get(b.num).is_none());
}

/// EDIT-5, EDIT-8: a stored channel given another number in its editor, and one before it deleted meanwhile: BACK is on that
/// channel's actions, not on the ones of the channel now in its row.
#[test]
fn a_number_changed_in_the_editor_is_followed() {
    use crate::screens::chedit::ChEdit;
    let mut t = T::new();
    let (a, b) = actions(&mut t, Mode::Actions(5));
    let mut num = b.num;
    for cell in 3..15 {
        t.app.open_screen(Screen::ChEdit(ChEdit { cell, num: Some(b.num) }));
        t.wait(100);
        t.knob(1);
        t.wait(100);
        let Screen::ChEdit(e) = t.screen() else { panic!("{:?}", t.screen()) };
        num = e.num.unwrap();
        if num != b.num {
            break;
        }
        t.tap(Key::Exit);
    }
    assert_ne!(num, b.num);
    t.s.request(Op::DeleteChannel(a.num));
    t.wait(100);
    t.tap(Key::Exit);
    t.wait(100);
    let Screen::Browse(s) = t.screen() else { panic!("{:?}", t.screen()) };
    assert!(s.acting(), "its actions are still up");
    assert_eq!(t.s.zone_at(0, s.cur.sel).map(|c| c.num), Some(num));
}

/// The channel itself deleted meanwhile: its actions close, none for the one now in its row.
#[test]
fn a_channel_gone_closes_its_actions() {
    let mut t = T::new();
    let (_, b) = actions(&mut t, Mode::Actions(5));
    let next = t.s.zone_at(0, 2).unwrap();
    t.s.request(Op::DeleteChannel(b.num));
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(t.s.get(next.num), Some(next));
}

/// CHAN-15: in Nearby the list is sorted again as you move: the actions stay on the channel they were opened on.
#[test]
fn nearbys_actions_stay_on_the_channel() {
    let mut t = T::new();
    let v = crate::screens::browse::nearby_view(&t.s, &mut t.app);
    t.app.open(Dest::Browse);
    t.app.screen = Screen::Browse(Browse { mode: Mode::Actions(7), ..v });
    t.wait(100);
    let num = t.app.near_list.nums()[0];
    let first = t.app.near_list.nums()[1];
    // the second one is where we are now
    t.s.apply(crate::chan::ChanWrite::Pos { num: first, pos: t.s.fix().map(|f| f.pos) });
    t.s.apply(crate::chan::ChanWrite::Pos { num, pos: Some(crate::data::Pos { lat: 0, lon: 0 }) });
    t.wait(100);
    t.tap(Key::Menu);
    match t.screen() {
        Screen::Confirm(c) => assert_eq!(c.ask, crate::screens::confirm::Ask::DeleteChannel(num)),
        s => assert!(matches!(s, Screen::Browse(Browse { mode: Mode::List, .. })), "{s:?}"),
    }
}

/// CHAN-22: a channel is moved to a zone deleted while it was being picked: it went to a zone that isn't there, so to no
/// list but All.
#[test]
fn a_move_to_a_deleted_zone_is_refused() {
    let mut t = T::new();
    let (_, b) = actions(&mut t, Mode::Move);
    let last = t.s.zones() - 1;
    let Screen::Browse(s) = t.screen() else { panic!() };
    t.app.screen = Screen::Browse(Browse { cur: Cursor { top: last, ..s.cur }, ..s });
    t.s.request(Op::DeleteZone(last));
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(t.s.get(b.num).unwrap().zone, b.zone);
}

// ---- the active slot's channel ----

/// EDIT-1, EDIT-5: a channel's name or frequency is being typed when the slot goes to another channel (Pocket steps it,
/// or a scan on it ends on one): OK wrote them to the other channel.
#[test]
fn a_name_typed_never_goes_to_another_channel() {
    for freq in [false, true] {
        let mut t = T::new();
        let (a, b) = on_first(&mut t);
        let was = (t.s.get(a), t.s.get(b));
        t.hold(Key::Slot);
        assert_eq!(t.name(), "Channel editor");
        if freq {
            t.app.open(Dest::Entry(0));
            let to = crate::screens::entry::EntryFor::ChannelFreq;
            t.app.screen = Screen::Entry(crate::screens::entry::Entry::with_freq(to, mhz(146)));
        } else {
            crate::screens::text::open(&mut t.app, crate::screens::text::TextFor::ChannelName, &t.s);
            t.app.text.set(b"MINE");
        }
        t.wait(100);
        t.app.slot_tune(0, Tune::Step(1), &t.s).unwrap();
        t.wait(100);
        t.tap(Key::Menu);
        t.wait(100);
        assert_eq!((t.s.get(a), t.s.get(b)), was, "frequency: {freq}");
    }
}

/// MENU-20: a setting's editor is open and the slot goes to another channel: BACK put the first channel's value on it.
#[test]
fn a_value_put_back_stays_on_its_channel() {
    let mut t = T::new();
    let (_, b) = on_first(&mut t);
    let set = |t: &T, p: u8| {
        let c = t.s.get(b).unwrap();
        t.s.apply(crate::chan::ChanWrite::Put { ch: Channel { cfg: crate::slot::SlotCfg { power: p, ..c.cfg }, ..c }, from: None });
    };
    let p = (t.app.slots[0].cfg().power + 1) % 3;
    set(&t, p);
    t.open(Dest::value(Item::Power));
    t.app.slot_tune(0, Tune::Step(1), &t.s).unwrap();
    t.wait(100);
    t.tap(Key::Exit);
    t.wait(100);
    assert_eq!(t.s.get(b).unwrap().cfg.power, p);
}

/// The same with the active slot changed from Pocket: the channel editor's name goes to no other slot's channel.
#[test]
fn a_name_typed_never_goes_to_another_slot() {
    let mut t = T::new();
    let (a, b) = on_first(&mut t);
    t.app.set_channel(1, 0, 1, &t.s);
    let was = (t.s.get(a), t.s.get(b));
    t.hold(Key::Slot);
    crate::screens::text::open(&mut t.app, crate::screens::text::TextFor::ChannelName, &t.s);
    t.app.text.set(b"MINE");
    t.wait(100);
    t.app.slot_apply(1, &SlotChange { active: true, ..Default::default() }, &t.s).unwrap();
    t.wait(100);
    t.tap(Key::Menu);
    t.wait(100);
    assert_eq!((t.s.get(a), t.s.get(b)), was);
}

// ---- saving a channel ----

/// VFO-9, CHAN-22: hold 9's form picks the first free number; Console writes a channel there before OK: it was
/// overwritten.
#[test]
fn a_number_taken_meanwhile_isnt_overwritten() {
    let mut t = T::new();
    t.open(Dest::SaveChannel);
    t.tap(Key::Down);
    let Screen::Save(s) = t.screen() else { panic!("{:?}", t.screen()) };
    let theirs = Channel { num: s.num, rx: mhz(146) + 94_000, ..t.s.zone_at(0, 0).unwrap() };
    t.s.apply(crate::chan::ChanWrite::Put { ch: theirs, from: None });
    t.wait(100);
    t.tap(Key::Down);
    t.tap(Key::Down);
    t.tap(Key::Menu);
    assert_eq!(t.s.get(s.num), Some(theirs));
}

/// The zone it would go to deleted meanwhile: it goes to none, not to one that isn't there.
#[test]
fn a_channel_isnt_saved_to_a_deleted_zone() {
    let mut t = T::new();
    t.open(Dest::SaveChannel);
    t.tap(Key::Down);
    let last = t.s.zones() - 1;
    let Screen::Save(s) = t.screen() else { panic!("{:?}", t.screen()) };
    t.app.screen = Screen::Save(crate::screens::save::Save { zone: last, row: 3, ..s });
    t.s.request(Op::DeleteZone(last));
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(t.s.get(s.num).map(|c| c.zone), Some(NO_ZONE));
}
