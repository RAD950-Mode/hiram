//! Bugs found by reading: satellite mode when an alarm goes off or the list is written again during a pass, the alarm
//! picker's knob, compose's address book, a station's options.

use super::*;
use crate::data::{Data, Draft, Op};
use crate::sample::Sample;
use crate::sat::SAT_SLOT;
use crate::screens::nav::Dest;
use crate::screens::sat::SatScr;
use core::cell::{Cell, RefCell};
use ferrite_core::keys::PTT_A;
use ferrite_core::sat::data::{Live, Prefs, SatData};
use ferrite_core::sat::look::Observer;
use ferrite_core::sat::pass::Pass;
use ferrite_core::sat::{Sat, SatSource};
use ferrite_core::txplan::Refusal;
use ferrite_ui::text::Buf;

const HERE: (i32, i32, i32) = (454_000_000, -757_000_000, 70);

/// The sample satellites in a list that can be written again, as the store's.
struct Held(RefCell<Vec<Sat>>, Cell<u32>);

impl Held {
    fn write(&self, l: &[Sat]) {
        *self.0.borrow_mut() = l.to_vec();
        self.1.set(self.1.get() + 1);
    }
}

struct Src(&'static Held);

impl SatSource for Src {
    fn count(&self) -> u8 {
        self.0 .0.borrow().len() as u8
    }
    fn get(&self, i: u8) -> Option<Sat> {
        self.0 .0.borrow().get(i as usize).copied()
    }
    fn version(&self) -> u32 {
        self.0 .1.get()
    }
    fn prefs(&self, _i: u8) -> Option<Prefs> {
        None
    }
}

/// A high pass of the sample's satellite `sat`.
fn a_pass(sat: u8) -> Pass {
    let mut d = Live::new(crate::sat::SimSats::new(crate::sat::sample()));
    d.tick(Some(crate::sat::SIM_T0), Some(Observer::new(HERE.0, HERE.1, HERE.2)), true, u32::MAX);
    (0..d.passes()).filter_map(|i| d.pass(i)).find(|p| p.sat == sat && p.max_el > 30).expect("a high pass")
}

/// An App on the pass page of `p`, transmit allowed, 2 minutes into it.
fn on_pass(p: Pass) -> (T, &'static Held) {
    let held: &'static Held = std::boxed::Box::leak(std::boxed::Box::new(Held(RefCell::new(crate::sat::sample().to_vec()), Cell::new(1))));
    let mut t = T::new();
    t.audit.off();
    t.app.set.backlight = 0;
    t.app.set.extend_tx = true;
    t.app.radio.tx_built = true;
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(Src(held)))));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + 120)), Some(HERE));
    t.open(Dest::Satellites);
    t.wait(3000);
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    (t, held)
}

/// The uplinks sent to the Radio task that aren't SO-50's (145.850 MHz).
fn other_uplinks(c: &[RadioCmd]) -> Vec<Freq10> {
    let up = |c: &RadioCmd| match c {
        RadioCmd::SatUp(f) | RadioCmd::TxPlan { tx: f, .. } => Some(*f),
        _ => None,
    };
    c.iter().filter_map(up).filter(|f| f.abs_diff(14_585_000) > 1_000).collect()
}

/// SAT-12, SAT-10.1: another satellite's alarm goes off while SO-50's uplink is keyed, and OK is pressed on its
/// toast: the transmission stays on SO-50 (it moved to the other satellite's uplink, still keyed). Once PTT is up OK
/// opens the pass.
#[test]
fn an_alarm_toast_while_keyed_leaves_the_uplink() {
    let p = a_pass(1);
    let (mut t, _) = on_pass(p);
    t.app.sat_set_alarm(Pass { sat: 0, aos: p.aos + 130 + 60, ..a_pass(0) }, 1);
    let s = store();
    t.app.key_down(Key::Ptt(PTT_A), t.t, &s);
    assert_eq!(t.app.radio.keyed, Some(SAT_SLOT));
    t.wait(1000);
    assert!(t.app.toast.is_some_and(|x| x.icon), "the alarm's toast");
    t.cmds();
    t.tap(Key::Menu);
    t.wait(5200);
    assert_eq!(t.app.radio.keyed, Some(SAT_SLOT));
    assert_eq!(other_uplinks(&t.cmds()), [], "still SO-50's uplink");
    assert_eq!(t.app.sat.cur.map(|c| c.sat), Some(1));
    t.app.key_up(Key::Ptt(PTT_A), t.t, &s);
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(t.app.sat.cur.map(|c| c.sat), Some(0), "unkeyed: OK opens the alarm's pass");
}

/// SAT-21, SAT-8: Console writes the satellites again by itself when it connects. With a pass page open (keyed or
/// not) and the satellites in another order, the page and the uplink stay on the satellite picked (they moved to the
/// one now at its place in the list).
#[test]
fn a_list_written_again_keeps_the_pass_satellite() {
    for keyed in [false, true] {
        let (mut t, held) = on_pass(a_pass(1));
        let s = store();
        if keyed {
            t.app.key_down(Key::Ptt(PTT_A), t.t, &s);
        }
        t.cmds();
        let l = crate::sat::sample();
        held.write(&[]); // all deleted, then the records one at a time
        t.wait(100);
        for n in 1..=4 {
            held.write(&[l[3], l[2], l[0], l[1]][..n]);
            t.wait(300);
        }
        t.wait(6000);
        assert_eq!(t.app.sat_cur().map(|c| c.1.id), Some(l[1].id), "keyed {keyed}: SO-50's page");
        assert!(matches!(t.app.screen(), Screen::Sat(s) if s.sat == 3), "keyed {keyed}: its title and choices too");
        if !keyed {
            t.app.key_down(Key::Ptt(PTT_A), t.t, &s);
        }
        assert_eq!(t.app.radio.keyed, Some(SAT_SLOT));
        assert_eq!(other_uplinks(&t.cmds()), [], "keyed {keyed}: SO-50's uplink");
    }
}

/// SAT-2, SAT-13: the satellite of the pass page deleted (Console, `sat del`): the page says the pass is gone and PTT
/// keys nothing (it keyed the uplink of the satellite that moved into its place). The list opens the others as ever.
#[test]
fn a_deleted_satellites_page_keys_nothing() {
    let (mut t, held) = on_pass(a_pass(1));
    let l = crate::sat::sample();
    held.write(&[l[0], l[3], l[2]]);
    t.wait(3000);
    assert!(t.app.sat_cur().is_none(), "its pass is gone");
    t.cmds();
    t.app.key_down(Key::Ptt(PTT_A), t.t, &store());
    assert_eq!(t.app.radio.keyed, None, "nothing to key");
    assert_eq!(other_uplinks(&t.cmds()), []);
    t.app.key_up(Key::Ptt(PTT_A), t.t, &store());
    t.wait(100);
    t.tap(Key::Exit);
    t.wait(3000);
    let mut ids = Vec::new();
    for _ in 0..12 {
        t.tap(Key::Menu);
        t.wait(200);
        ids.push(t.app.sat_cur().expect("a pass from the list").1.id);
        t.tap(Key::Exit);
        t.tap(Key::Down);
    }
    assert!(ids.contains(&l[3].id), "the one now in its place opens: {ids:?}");
}

/// SAT-12: an alarm set, then the satellites written again in another order (Console, at a connect): the toast is
/// still for the satellite picked, at its lead (it named the one now at that place); with the satellite deleted there
/// is no alarm.
#[test]
fn an_alarm_follows_its_satellite() {
    for gone in [false, true] {
        let p = a_pass(1);
        let (mut t, held) = on_pass(p);
        t.hold(Key::Exit);
        t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 900)), Some(HERE));
        t.app.sat_set_alarm(p, 2); // 5 min
        t.wait(200);
        let l = crate::sat::sample();
        held.write(&[]);
        t.wait(200);
        held.write(&[l[3]]);
        t.wait(200);
        held.write(&[l[3], l[2], l[0], l[1]][..if gone { 3 } else { 4 }]);
        t.wait(3000);
        t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 290)), Some(HERE));
        t.wait(500);
        let head = t.app.toast.filter(|x| x.icon).map(|x| x.head);
        if gone {
            assert_eq!(head, None);
            assert_eq!(t.app.sat_mark(), 0, "no mark either");
        } else {
            assert!(head.is_some_and(|h| h.as_bytes().starts_with(b"SO-50 ")), "{head:?}");
        }
    }
}

/// SAT-12, KEY-19: the knob moves the alarm picker's row on the pass page as it does on the list (it did nothing).
#[test]
fn the_knob_picks_the_alarms_lead_on_the_pass_page() {
    let (mut t, _) = on_pass(a_pass(1));
    t.tap(Key::Hash);
    let row = |t: &T| if let Screen::Sat(s) = t.app.screen() { s.picker } else { 0 };
    let was = row(&t);
    assert_ne!(was, 0, "the picker");
    t.knob(1);
    assert_eq!(row(&t), was + 1);
    t.knob(-1);
    assert_eq!(row(&t), was);
}

/// SAT-10: a key-up the Radio task refuses sends nothing, so the next one is still the pass's first: the arming tone
/// (74.4 Hz) goes out (it was skipped for the whole pass, and SO-50 stayed off).
#[test]
fn a_refused_key_up_keeps_the_arming_tone() {
    let (mut t, _) = on_pass(a_pass(1));
    let s = store();
    let arm = |c: &[RadioCmd]| c.iter().any(|c| matches!(c, RadioCmd::SatTone { tone: 744, .. }));
    t.cmds();
    t.app.key_down(Key::Ptt(PTT_A), t.t, &s);
    assert!(arm(&t.cmds()));
    (t.live.tx.slot, t.live.tx.refused, t.live.tx.refusals) = (SAT_SLOT, Some(Refusal::Battery), t.live.tx.refusals + 1);
    t.wait(100);
    assert_eq!(t.app.radio.keyed, None);
    t.live.tx.refused = None;
    t.app.key_up(Key::Ptt(PTT_A), t.t, &s);
    t.wait(100);
    t.tap(Key::Exit);
    t.wait(1100);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.on_pass()), "back on the pass, not {}", t.app.screen().name());
    t.cmds();
    t.app.key_down(Key::Ptt(PTT_A), t.t, &s);
    assert_eq!(t.app.radio.keyed, Some(SAT_SLOT));
    assert!(arm(&t.cmds()), "the arming tone");
}

/// A key pressed and let go over the sample store.
fn tap(app: &mut App, t: &mut u32, live: &LiveAll, k: Key, ms: u32, s: &Sample) {
    app.key_down(k, *t, s);
    for _ in 0..ms / 10 {
        *t += 10;
        app.tick(*t, live, s);
    }
    app.key_up(k, *t, s);
    *t += 50;
    app.tick(*t, live, s);
}

/// TEXT-6, APRS-38: the address book scrolled, then a callsign typed instead: the quick messages start at the first
/// one (they started at the book's row: another message, or past the last one no row picked and OK put in nothing).
#[test]
fn typing_a_callsign_after_the_book_starts_the_quick_messages_at_the_top() {
    for down in [3, 9] {
        let s = Sample::new();
        s.request(Op::Draft(Draft { to: Buf::new(), text: Buf::new() }));
        let (mut app, mut t, live) = (App::new(crate::tests::set(), crate::tests::alert()), 1000, LiveAll::default());
        app.open(Dest::Compose);
        app.tick(t, &live, &s);
        for _ in 0..down {
            tap(&mut app, &mut t, &live, Key::Down, 100, &s);
        }
        tap(&mut app, &mut t, &live, Key::Digit(2), 100, &s);
        tap(&mut app, &mut t, &live, Key::Menu, 100, &s); // on to the message
        assert!(!s.draft().to.is_empty());
        tap(&mut app, &mut t, &live, Key::Menu, 100, &s); // the quick message
        assert_eq!(s.draft().text.as_bytes(), crate::words::quick(0), "{down} rows down the book");
    }
}

/// APRS-41, APRS-3.1: a station heard while another's options are open (hold MENU) doesn't change whose they are:
/// Message goes to the station picked (it went to the one that took its place in the list).
#[test]
fn a_stations_options_stay_with_it() {
    let s = Sample::new();
    let (mut app, mut t, live) = (App::new(crate::tests::set(), crate::tests::alert()), 1000, LiveAll::default());
    app.set.backlight = 0;
    app.set_aprs_mode(true);
    app.tick(t, &live, &s);
    let st = s.station(1).unwrap();
    app.open_screen(Screen::Aprs(crate::screens::aprs::Aprs::station_at(1, st.call.as_bytes())));
    tap(&mut app, &mut t, &live, Key::Menu, 800, &s);
    assert!(matches!(app.screen(), Screen::Options(_)));
    let mut now = 10;
    while s.station(1).unwrap().call == st.call {
        s.aprs_tick(now, true, true);
        now += 1;
    }
    tap(&mut app, &mut t, &live, Key::Digit(1), 100, &s); // Message
    tap(&mut app, &mut t, &live, Key::Menu, 100, &s);
    assert!(matches!(app.screen(), Screen::Compose(_)), "{}", app.screen().name());
    assert_eq!(s.draft().to, Buf::from(st.call.as_bytes()));
}
