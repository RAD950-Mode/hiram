//! Bugs found by reading (Dec 2026): \* \* across a slot change, "\* Undo" on another slot or channel, an alert and
//! Low Power Mode while keyed, the event log and ACARS pages while new entries arrive.

use super::*;
use crate::chan::{ChanWrite, ChannelStore, Name, ZoneId};
use crate::data::{Data, Event, Src};
use crate::screens::alert::AlertInfo;
use crate::screens::log::Log;
use crate::screens::nav::Dest;
use ferrite_core::freq::mhz;
use ferrite_ui::text::Buf;

/// HOME-15.1: \* \* turns off the slot the first \* muted. \* on A, ABC, \* on B (muted earlier) within a second turned B
/// off instead of unmuting it.
#[test]
fn star_star_is_one_slots() {
    let mut t = T::new();
    t.app.set.backlight = 0;
    t.app.mute = 0b010; // B muted a while ago
    t.tap(Key::Star); // A muted
    t.tap(Key::Slot);
    assert_eq!(t.app.active(), 1);
    t.tap(Key::Star);
    assert_eq!((t.app.mute, t.app.off), (0b001, 0), "B unmuted, not off");
}

/// HOME-15.3: likewise onto the APRS slot: \* on B, ABC, \* on C turned C off (nothing decoded any more).
#[test]
fn star_star_does_not_reach_the_aprs_slot() {
    if crate::C_DATA_ONLY {
        return; // the RM-08's C is never the active slot
    }
    let mut t = T::new();
    t.app.set.backlight = 0;
    t.app.set_aprs_mode(true);
    t.wait(200);
    t.tap(Key::Slot);
    t.wait(1500);
    let c = t.app.mute & 0b100;
    t.tap(Key::Star); // B muted
    t.tap(Key::Slot);
    assert_eq!(t.app.active(), 2);
    t.tap(Key::Star);
    assert_eq!(t.app.off, 0, "C still listens");
    assert_eq!(t.app.mute & 0b100, c ^ 0b100, "C's mute toggled");
}

/// HOME-15.1: "a later \* only unmutes", a minute later too: the time of the first \* was kept in 16 bits, so a \*
/// 65.5 to 66.5 s after it turned the slot off.
#[test]
fn a_star_a_minute_later_only_unmutes() {
    let mut t = T::new();
    t.app.set.backlight = 0;
    t.tap(Key::Star);
    assert_eq!(t.app.mute, 0b001);
    t.wait(65_700);
    t.tap(Key::Star);
    assert_eq!((t.app.mute, t.app.off), (0, 0), "unmuted, not off");
}

/// EDIT-4, MENU-22: "\* Undo" undoes the change just made. A change on A, ABC, a change on B within 5 s, \*: it put A
/// back and left B's change.
#[test]
fn undo_is_the_slot_changed_last() {
    let mut t = T::new();
    t.open(Dest::Quick);
    let (a0, b0) = (t.app.slot(0).cfg().squelch, t.app.slot(1).cfg().squelch);
    t.app.change(Item::Squelch, 1);
    let a1 = t.app.slot(0).cfg().squelch;
    assert_ne!(a1, a0);
    t.app.go_home();
    t.tap(Key::Slot);
    t.open(Dest::Quick);
    t.app.change(Item::Squelch, 1);
    assert_ne!(t.app.slot(1).cfg().squelch, b0);
    t.tap(Key::Star);
    assert_eq!((t.app.slot(0).cfg().squelch, t.app.slot(1).cfg().squelch), (a1, b0), "B's change undone, A's kept");
}

/// EDIT-4: "\* Undo" is for the channel that was changed. A change on channel 1, home, the knob to the next channel,
/// hold ABC, \* within 5 s: the channel now on the slot was saved over the first one, and its own record removed.
#[test]
fn undo_never_moves_another_channel() {
    let mut t = T::new();
    let st = store();
    t.app.set_channel(0, 0, 0, &st);
    let first = t.app.slot(0).ch.unwrap();
    t.open(Dest::ChannelEdit);
    t.app.change(Item::Squelch, 1);
    t.wait(100);
    while t.app.pop_write().is_some() {}
    t.app.go_home();
    t.knob(1);
    t.wait(100);
    let second = t.app.slot(0).ch.unwrap();
    assert_ne!(second.num, first.num, "the knob went to the next channel");
    t.hold(Key::Slot);
    assert!(matches!(t.app.screen(), Screen::ChEdit(_)), "{:?}", t.app.screen());
    t.tap(Key::Star);
    let w = t.app.pop_write();
    assert!(!matches!(w, Some(ChanWrite::Put { ch, from }) if ch.num == first.num && (from.is_some() || ch.name != first.name)), "{w:?}");
    assert_eq!(t.app.slot(0).ch.unwrap().num, second.num);
}

/// A PTT down on the active slot of a transmit build.
fn keyed() -> T {
    let mut t = T::new();
    t.app.radio.tx_built = true;
    t.app.set_region(Some(ferrite_core::txplan::Region::Us), false);
    t.wait(100);
    t.app.key_down(Key::PTT, t.t, &store());
    assert!(matches!(t.app.screen(), Screen::Transmit(_)), "{:?}", t.app.screen());
    t.live.tx.keyed = true;
    t.wait(500);
    t
}

/// INBOX-12: an alert that arrives while you transmit waits for the unkey. It took the screen at once, and BACK from
/// it later led to a Transmit screen with nothing keyed.
#[test]
fn an_alert_waits_for_the_unkey() {
    let mut t = keyed();
    let mut a = AlertInfo::NONE;
    a.event.set(b"Tornado Warning");
    t.app.raise_alert(&a);
    t.wait(200);
    assert!(matches!(t.app.screen(), Screen::Transmit(_)), "still the Transmit screen: {:?}", t.app.screen());
    t.app.key_up(Key::PTT, t.t, &store());
    t.live.tx.keyed = false;
    t.wait(300);
    assert!(matches!(t.app.screen(), Screen::Alert(_)), "then the alert: {:?}", t.app.screen());
    t.tap(Key::Exit);
    assert!(!matches!(t.app.screen(), Screen::Transmit(_)), "{:?}", t.app.screen());
}

/// TX-30: the timeout still ends a transmission an alert came in on (it ran on the Transmit screen only).
#[test]
fn an_alert_leaves_the_timeout_running() {
    let mut t = keyed();
    t.app.raise_alert(&AlertInfo::NONE);
    t.cmds();
    t.wait(t.app.set.tx_timeout_s() * 1000 + 500);
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::Transmit { on: false, .. })), "timed out");
}

/// PWR-24.3, PWR-22.3, TX-30: Low Power Mode's Auto never comes on during a transmission. Switched on with a low
/// battery and PTT held as the gauge's 15 s of settling end, the radio went home still keyed: no Transmit screen, no
/// timeout there.
#[test]
fn low_power_auto_waits_for_the_unkey() {
    if ferrite_core::model::NO_LPM || ferrite_core::model::FIXED_SUPPLY {
        return;
    }
    let mut t = T::new();
    assert_eq!(t.app.set.lpm, if cfg!(feature = "flavour-hiram") { 0 } else { 2 });
    t.app.set_lpm_mode(2); // Exercise Auto on both builds, including Hiram where it starts off.
    t.app.radio.tx_built = true;
    t.app.set_region(Some(ferrite_core::txplan::Region::Us), false);
    t.app.battery_shown(12, true);
    t.wait(100);
    t.app.key_down(Key::PTT, t.t, &store());
    t.live.tx.keyed = true;
    t.wait(500);
    t.app.battery_shown(12, false);
    t.wait(200);
    assert!(matches!(t.app.screen(), Screen::Transmit(_)), "{:?}", t.app.screen());
    assert!(!t.app.low_power());
    t.app.key_up(Key::PTT, t.t, &store());
    t.live.tx.keyed = false;
    t.wait(200);
    assert!(t.app.low_power(), "in once unkeyed");
}

/// A store with only a log, newest first.
struct Events(Vec<Event>);

impl Data for Events {
    fn version(&self) -> u32 {
        self.0.len() as u32
    }
    fn events(&self) -> u16 {
        self.0.len() as u16
    }
    fn event(&self, i: u16) -> Option<Event> {
        self.0.get(i as usize).copied()
    }
}

impl ChannelStore for Events {
    fn zones(&self) -> ZoneId {
        0
    }
    fn zone_name(&self, _: ZoneId) -> Option<Name> {
        None
    }
    fn zone_len(&self, _: ZoneId) -> u16 {
        0
    }
    fn zone_at(&self, _: ZoneId, _: u16) -> Option<Channel> {
        None
    }
    fn count(&self) -> u16 {
        0
    }
    fn data(&self) -> &dyn Data {
        self
    }
}

fn dtmf(text: &str, freq: u32) -> Event {
    Event { part: 0, src: Src::Dtmf, ago_s: 9, freq, slot: 0, unread: true, id: 0, x: 0, y: 0, pos: None, name: Buf::new(), text: Buf::from(text.as_bytes()) }
}

/// INBOX-7, INBOX-10: an event's page stays on that event when another arrives, and # tunes the one shown. It kept its
/// place in the list, so the page changed to a neighbour under the reader and Go tuned that one.
#[test]
fn an_open_event_stays_open_as_others_arrive() {
    let mut st = Events(std::vec![dtmf("22", mhz(146) + 52_000), dtmf("11", mhz(147) + 12_000)]);
    let mut t = T::new();
    t.app.set.backlight = 0;
    let mut fb = FrameBuffer::new();
    let dev = Device::default();
    t.app.screen = Screen::Log(Log::new());
    t.app.render(&mut fb, &t.live, &dev, &st);
    let tap = |t: &mut T, k: Key, st: &Events| {
        t.app.key_down(k, t.t, st);
        t.app.key_up(k, t.t + 50, st);
        t.t += 100;
        t.app.tick(t.t, &t.live, st);
    };
    tap(&mut t, Key::Down, &st);
    tap(&mut t, Key::Menu, &st);
    let Screen::Log(l) = t.app.screen() else { panic!() };
    assert!(l.detail && l.cur.sel == 1);
    t.app.render(&mut fb, &t.live, &dev, &st);
    st.0.insert(0, dtmf("33", mhz(145) + 10_000));
    t.app.render(&mut fb, &t.live, &dev, &st);
    let Screen::Log(l) = t.app.screen() else { panic!() };
    assert_eq!(l.cur.sel, 2, "still event 11");
    st.0.insert(0, dtmf("44", mhz(145) + 20_000)); // one between the draw and the key
    tap(&mut t, Key::Hash, &st);
    assert_eq!(t.app.slot(0).freq(), mhz(147) + 12_000, "Go tunes the event shown");
}

/// ACARS-7: a message's page stays on that message when another arrives. It kept its place in the list instead: the page changed to
/// the message before it, at its old scroll place.
#[test]
fn an_open_acars_message_stays_open_as_others_arrive() {
    let s = crate::sample::Sample::new();
    let mut t = T::new();
    t.app.set.backlight = 0;
    let (mut fb, dev) = (FrameBuffer::new(), Device::default());
    t.app.open(Dest::Acars);
    t.app.render(&mut fb, &t.live, &dev, &s);
    t.app.key_down(Key::Menu, t.t, &s);
    t.app.key_up(Key::Menu, t.t + 50, &s);
    t.app.render(&mut fb, &t.live, &dev, &s);
    let sel = |t: &T| match t.app.screen() {
        Screen::Acars(a) if a.detail => a.cur.sel,
        s => panic!("{s:?}"),
    };
    let log = s.acars().unwrap();
    let was = log.get(sel(&t), &mut []).unwrap().0;
    let f = ferrite_core::acars::Fields { mode: b'2', reg: b"C-FISH", ack: ferrite_core::acars::NAK, label: *b"H1", block: b'1', msgno: b"M09A", flight: b"AC0001", text: b"HELLO", more: false };
    let mut b = [0u8; 300];
    let n = ferrite_core::acars::encode(&f, &mut b);
    log.frame(&b[..n], mhz(131), 500).unwrap();
    t.app.render(&mut fb, &t.live, &dev, &s);
    let now = log.get(sel(&t), &mut []).unwrap().0;
    assert_eq!((now.at_s, now.reg().to_vec()), (was.at_s, was.reg().to_vec()), "the same message");
}
