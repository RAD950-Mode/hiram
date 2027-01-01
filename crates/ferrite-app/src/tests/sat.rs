//! Satellite mode on the App (chapter 28a): the pass page's radio commands while working a pass (SAT-8, SAT-10,
//! SAT-11), the alarm's toast and the status bar's mark (SAT-12, SAT-20), with the sample satellites predicted on
//! the host as on the radio.

use super::*;
use crate::screens::sat::SatScr;
use ferrite_core::sat::data::{Live, SatData};
use ferrite_core::sat::look::Observer;
use ferrite_core::sat::pass::Pass;

/// Ottawa, as the simulator's fix.
const HERE: (i32, i32, i32) = (454_000_000, -757_000_000, 70);

/// A pass of satellite `sat` (the sample's index) over 30°, from the start of the sample's day.
fn a_pass(sat: u8) -> Pass {
    let mut d = Live::new(crate::sat::SimSats::new(crate::sat::sample()));
    d.tick(Some(crate::sat::SIM_T0), Some(Observer::new(HERE.0, HERE.1, HERE.2)), true, u32::MAX);
    (0..d.passes()).filter_map(|i| d.pass(i)).find(|p| p.sat == sat && p.max_el > 30).expect("a high pass")
}

/// An App with the sample satellites, its clock at `utc`, transmit built and allowed anywhere.
fn sat_app(utc: u32) -> T {
    let mut t = T::new();
    t.app.set.backlight = 0;
    t.app.set.extend_tx = true;
    t.app.radio.tx_built = true;
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(crate::sat::SimSats::new(crate::sat::sample())))));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(utc)), Some(HERE));
    t
}

fn sat_cmds(t: &mut T) -> Vec<RadioCmd> {
    t.cmds().into_iter().filter(|c| matches!(c, RadioCmd::SatRx(_) | RadioCmd::SatUp(_) | RadioCmd::SatTone { .. } | RadioCmd::TxPlan { .. } | RadioCmd::Transmit { .. })).collect()
}

/// SAT-8, SAT-10, SAT-11: working SO-50 overhead: the downlink corrected and retuned, the uplink corrected at the
/// key-up; the first key-up of the pass sends the arming tone (74.4 Hz) for 2 s, then the access tone (67.0 Hz);
/// the next key-up the access tone only; * switches half duplex, even keyed; the trim moves the downlink.
#[test]
fn working_so50_overhead() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos + 120);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000); // predicted
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    let c = sat_cmds(&mut t);
    let down = c.iter().rev().find_map(|c| if let RadioCmd::SatRx(f) = c { Some(*f) } else { None }).expect("the downlink tuned");
    assert!(down.abs_diff(43_679_500) < 1_200 && down != 43_679_500, "436.795 corrected by Doppler: {down}");
    let s = store();
    t.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    let c = sat_cmds(&mut t);
    assert!(c.contains(&RadioCmd::SatTone { tone: 744, hd: false, power: 0 }), "the arming tone first: {c:?}");
    let up = c.iter().find_map(|c| if let RadioCmd::TxPlan { tx, .. } = c { Some(*tx) } else { None }).expect("the uplink planned");
    assert!(up.abs_diff(14_585_000) < 400 && up != 14_585_000, "145.850 corrected: {up}");
    assert!(c.contains(&RadioCmd::Transmit { slot: crate::sat::SAT_SLOT, on: true }));
    assert_eq!(t.app.radio.keyed, Some(crate::sat::SAT_SLOT));
    t.wait(2500);
    let c = sat_cmds(&mut t);
    assert!(c.contains(&RadioCmd::SatTone { tone: 670, hd: false, power: 0 }), "then the access tone: {c:?} {:?} {:?} {:?}", t.app.radio.keyed, (t.app.sat.arm_until, t.app.now, t.app.sat.sent), t.app.screen());
    t.tap(Key::Star);
    assert!(sat_cmds(&mut t).contains(&RadioCmd::SatTone { tone: 670, hd: true, power: 0 }), "* while keyed: half duplex");
    t.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    t.wait(200);
    assert!(sat_cmds(&mut t).contains(&RadioCmd::Transmit { slot: crate::sat::SAT_SLOT, on: false }));
    t.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    let c = sat_cmds(&mut t);
    assert!(!c.contains(&RadioCmd::SatTone { tone: 744, hd: true, power: 0 }), "no arming tone the second time: {c:?}");
    t.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    t.wait(1100);
    let _ = t.cmds();
    t.tap(Key::Right);
    let c = sat_cmds(&mut t);
    let d2 = c.iter().find_map(|c| if let RadioCmd::SatRx(f) = c { Some(*f) } else { None }).expect("retuned");
    assert!((d2 as i32 - down as i32).abs() < 1_000, "the trim and a second's Doppler: {down} -> {d2}");
    assert_eq!(t.app.sat_data().prefs(1).trim, 10, "100 Hz, kept with the satellite");
    t.hold(Key::Exit);
    assert!(t.cmds().contains(&RadioCmd::SatRx(0)), "home: both chips given back (SAT-1)");
}

/// SAT-12, SAT-20: an alarm 5 minutes before the rise: the status bar's mark counts down, the toast comes at its
/// lead with the alert tone (never taking the screen), OK on it opens the pass page; the mark goes after the pass.
#[test]
fn alarm_toast_and_mark() {
    let p = a_pass(0);
    let mut t = sat_app(p.aos - 3600);
    t.app.sat_set_alarm(p, 2);
    t.wait(200);
    let m = t.app.sat_mark() & ferrite_ui::widgets::SAT_UP;
    assert!((60..=61).contains(&m), "an hour to the rise: {m}");
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 299)), Some(HERE));
    t.wait(200);
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes().starts_with(b"ISS 5 min")), "the toast");
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::Beep { .. })), "the alert tone (0 7 5 3 on)");
    assert_eq!(t.app.screen(), Screen::Home, "it never takes the screen");
    t.tap(Key::Menu);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.page == 1 && s.aos == p.aos), "OK on it: the pass page");
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + 30)), Some(HERE));
    t.wait(200);
    assert_eq!(t.app.sat_mark() & ferrite_ui::widgets::SAT_UP, ferrite_ui::widgets::SAT_UP, "UP while overhead");
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.los() + 5)), Some(HERE));
    t.hold(Key::Exit);
    t.wait(200);
    assert_eq!(t.app.sat_mark(), 0, "gone after the pass");
}

/// SAT-22: hold MENU on a pass page opens the satellite's options: Doppler on the 70 cm side only, the uplink's
/// power (Low to start, a press each: Mid, High), duplex, the transponder, the trim back to 0; each kept with the
/// satellite and sent to the radio at once; BACK returns to the page.
#[test]
fn options_page() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos + 120);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000);
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    t.tap(Key::Right);
    let _ = t.cmds();
    t.hold(Key::Menu);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.opt == 1), "{:?}", t.app.screen());
    assert_eq!(t.app.sat_data().prefs(1).power, 0, "Low to start");
    t.tap(Key::Digit(2));
    t.tap(Key::Menu);
    assert_eq!(t.app.sat_data().prefs(1).power, 1);
    assert!(sat_cmds(&mut t).contains(&RadioCmd::SatTone { tone: 670, hd: false, power: 1 }), "the next key-up's power");
    t.tap(Key::Up);
    t.tap(Key::Menu);
    assert!(t.app.sat_data().prefs(1).uhf_only, "Doppler on the 70 cm side only");
    t.tap(Key::Digit(3));
    t.tap(Key::Menu);
    assert!(t.app.sat_data().prefs(1).hd);
    t.tap(Key::Digit(5));
    assert_eq!(t.app.sat_data().prefs(1).trim, 10);
    t.tap(Key::Menu);
    assert_eq!(t.app.sat_data().prefs(1).trim, 0, "OK on the trim: back to 0");
    t.tap(Key::Exit);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.opt == 0 && s.page == 1), "back on the pass page");
}


/// The satellite source counting its record reads (each one an SPI flash read on the radio).
struct Counting(crate::sat::SimSats, core::cell::Cell<u32>);

impl ferrite_core::sat::SatSource for Counting {
    fn count(&self) -> u8 {
        self.0.count()
    }
    fn get(&self, i: u8) -> Option<ferrite_core::sat::Sat> {
        self.1.set(self.1.get() + 1);
        self.0.get(i)
    }
    fn declination(&self) -> Option<i16> {
        self.0.declination()
    }
    fn prefs(&self, i: u8) -> Option<ferrite_core::sat::data::Prefs> {
        self.0.prefs(i)
    }
    fn set_prefs(&self, i: u8, p: ferrite_core::sat::data::Prefs) {
        self.0.set_prefs(i, p)
    }
}

/// SAT-6 (the radio's key-to-screen time, modelled on the host): ▼ on the pass list, while predicting and after:
/// the pixels sent to the panel (0.24 µs a byte on the radio, TERM-40) and the satellite records read (an SPI
/// flash read each), per key and per idle redraw.
#[test]
fn list_key_to_screen_model() {
    let src: &'static Counting = std::boxed::Box::leak(std::boxed::Box::new(Counting(crate::sat::SimSats::new(crate::sat::sample()), core::cell::Cell::new(0))));
    struct Ref(&'static Counting);
    impl ferrite_core::sat::SatSource for Ref {
        fn count(&self) -> u8 {
            self.0.count()
        }
        fn get(&self, i: u8) -> Option<ferrite_core::sat::Sat> {
            self.0.get(i)
        }
        fn declination(&self) -> Option<i16> {
            self.0.declination()
        }
        fn prefs(&self, i: u8) -> Option<ferrite_core::sat::data::Prefs> {
            self.0.prefs(i)
        }
        fn set_prefs(&self, i: u8, p: ferrite_core::sat::data::Prefs) {
            self.0.set_prefs(i, p)
        }
    }
    let mut t = T::new();
    t.audit.off(); // it counts the records each redraw reads: the audit's extra draws would read more
    t.app.set.backlight = 0;
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(Ref(src)))));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(crate::sat::SIM_T0)), Some(HERE));
    let mut fb = FrameBuffer::new();
    t.open(crate::screens::nav::Dest::Satellites);
    t.render(&mut fb);
    let mut keys = 0;
    let (mut px, mut reads) = (0u64, 0u32);
    let (mut ipx, mut ireads, mut idle) = (0u64, 0u32, 0);
    for k in 0..40 {
        // an idle redraw (the frame every 50 ms), then a key and its redraw
        fb.begin_pass();
        let r0 = src.1.get();
        t.wait(100);
        t.render(&mut fb);
        let rep = fb.end_pass(false);
        (ipx, ireads, idle) = (ipx + rep.writes, ireads + src.1.get() - r0, idle + 1);
        if k % 2 == 0 {
            fb.begin_pass();
            let r0 = src.1.get();
            t.tap(Key::Down);
            t.render(&mut fb);
            let rep = fb.end_pass(false);
            (px, reads, keys) = (px + rep.writes, reads + src.1.get() - r0, keys + 1);
        }
    }
    let ms = |p: u64, n: u32| p as f64 * 2.0 * 0.24 / 1000.0 / n as f64;
    std::println!(
        "SAT-6 model: a key {:.1} ms of panel bus and {:.1} records read; an idle redraw {:.1} ms and {:.1} records",
        ms(px, keys),
        reads as f64 / keys as f64,
        ms(ipx, idle),
        ireads as f64 / idle as f64
    );
    // an idle redraw read every satellite (the head line's elements age) until Nov 3: 14.8 a redraw for 4
    assert!(ireads <= idle, "{ireads} records in {idle} idle redraws");
    assert!(reads <= keys * 12, "only the rows drawn read their names");
}

/// MENU-25, SAT-22: hold MENU opens the satellite's options from every satellite page: the pass list (while it
/// predicts and after), the pass page before the rise and overhead, the pointing page and the alarm picker (which
/// it closes); keyed it says so and stays; 0 there is the full menu.
#[test]
fn hold_menu_on_every_satellite_page() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos - 600);
    let opts = |t: &T| matches!(t.app.screen(), Screen::Sat(s) if s.opt == 1);
    t.open(crate::screens::nav::Dest::Satellites);
    t.hold(Key::Menu);
    assert!(opts(&t), "the list while predicting: {:?}", t.app.screen());
    t.tap(Key::Exit);
    t.wait(3000);
    t.hold(Key::Menu);
    assert!(opts(&t), "the list");
    t.tap(Key::Digit(0));
    assert!(matches!(t.app.screen(), Screen::Advanced(_)), "0: the full menu");
    t.tap(Key::Exit);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.opt == 0), "BACK: the list: {:?}", t.app.screen());
    t.tap(Key::Hash);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.picker != 0));
    t.hold(Key::Menu);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.opt == 1 && s.picker == 0), "the picker: closed, the options");
    t.tap(Key::Exit);
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(200);
    t.hold(Key::Menu);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.opt == 1 && s.sat == p.sat), "the pass page before the rise");
    t.tap(Key::Exit);
    t.tap(Key::Digit(0));
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.page == 2));
    t.hold(Key::Menu);
    assert!(opts(&t), "the pointing page");
    t.tap(Key::Exit);
    t.tap(Key::Digit(0));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + 60)), Some(HERE));
    t.wait(1100);
    t.hold(Key::Menu);
    assert!(opts(&t), "the pass page overhead");
    t.tap(Key::Exit);
    let s = store();
    t.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    t.wait(200);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.page & 0x80 != 0), "keyed");
    t.hold(Key::Menu);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.opt == 0 && s.page & 0x80 != 0), "keyed: no options");
    assert!(t.app.toast.is_some_and(|x| x.body.as_bytes().starts_with(b"after you release")), "it says why");
    t.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
}

/// SAT-6, SAT-22 (decision 341): the options' Lowest pass, 10° to start: no pass under it is listed; OK steps it
/// (15°) and the list is predicted again without the lower ones; 0° lists them all.
#[test]
fn minimum_elevation_on_the_options_page() {
    let mut t = sat_app(crate::sat::SIM_T0);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000);
    let d = |t: &T| (0..t.app.sat_data().passes()).filter_map(|i| t.app.sat_data().pass(i)).collect::<Vec<_>>();
    let ten = d(&t);
    assert!(!ten.is_empty() && ten.iter().all(|p| p.max_el >= 10), "10° to start");
    t.hold(Key::Menu);
    t.tap(Key::Digit(6));
    let mut v = Buf::<16>::new();
    crate::screens::sat::opt_value(&t.app, 0, 6, &mut v);
    assert_eq!(v.as_bytes(), "10\u{b0}".as_bytes());
    t.tap(Key::Menu);
    assert_eq!(t.app.settings().sat_min_el, 3);
    t.wait(3000);
    let fifteen = d(&t);
    assert!(fifteen.iter().all(|p| p.max_el >= 15) && fifteen.len() < ten.len(), "predicted again, the lower ones gone");
    for _ in 0..3 {
        t.tap(Key::Menu); // 20, then round to 0, 5
    }
    assert_eq!(t.app.settings().sat_min_el, 1);
    for _ in 0..4 {
        t.tap(Key::Menu); // 10, 15, 20, then 0
    }
    assert_eq!(t.app.settings().sat_min_el, 0);
    t.wait(3000);
    assert!(d(&t).iter().any(|p| p.max_el < 10), "0°: the low ones too");
}

/// SAT-6: the selection is a pass, not a row: once the first rows are in it stays on its pass while the rest of
/// the prediction adds rows, and ▼ moves to the next pass by rise time.
#[test]
fn selection_stays_on_its_pass_while_rows_arrive() {
    let mut t = sat_app(crate::sat::SIM_T0);
    t.open(crate::screens::nav::Dest::Satellites);
    while t.app.sat_data().passes() == 0 {
        t.wait(100);
    }
    t.wait(100);
    let Screen::Sat(first) = t.app.screen() else { panic!() };
    assert_ne!(first.aos, 0, "pinned to a pass");
    while t.app.sat_data().state() == ferrite_core::sat::data::State::Busy {
        t.wait(100);
        let Screen::Sat(s) = t.app.screen() else { panic!() };
        assert_eq!((s.sat, s.aos), (first.sat, first.aos), "the same pass while rows arrive");
    }
    let list: Vec<_> = (0..t.app.sat_data().passes()).filter_map(|i| t.app.sat_data().pass(i)).collect();
    let at = list.iter().position(|p| p.sat == first.sat && p.aos == first.aos).unwrap();
    t.tap(Key::Down);
    let Screen::Sat(s) = t.app.screen() else { panic!() };
    assert_eq!((s.sat, s.aos), (list[at + 1].sat, list[at + 1].aos), "▼: the next pass");
}

/// SAT-6, PWR-26.1: the radio predicts in time slices ([`App::sat_work`]): a slice runs while the platform says
/// there is time, a long enough one finishes; closed, nothing is predicted and the governor's reason is gone.
#[test]
fn prediction_in_time_slices() {
    let mut t = sat_app(crate::sat::SIM_T0);
    t.wait(200);
    // until Nov 3 the source said busy whenever the screen wasn't open: the governor's predict reason held the
    // build's speed from power on whenever satellites, a clock and a position were there
    assert!(!t.app.sat_busy(), "closed: not predicting (the clock may drop)");
    t.open(crate::screens::nav::Dest::Satellites);
    assert!(t.app.sat_busy());
    let mut n = 0;
    assert!(t.app.sat_work(&mut || {
        n += 1;
        n <= 3
    }));
    assert_eq!(n, 4, "three chunks, then out of time");
    assert!(!t.app.sat_work(&mut || true), "a long slice finishes it");
    assert!(t.app.sat_data().passes() > 10);
    assert_eq!(t.app.clock_reasons(&t.live, t.t) & ferrite_core::clocktree::why::PREDICT, 0);
    t.hold(Key::Exit);
    assert!(!t.app.sat_busy(), "closed again");
}

/// SAT-1's list: ◀▶ from all shows the selected pass's satellite and all its passes, the selection staying on that
/// pass (it always showed the first satellite, Alex, Nov 3, 2026); ◀▶ again step through the satellites.
#[test]
fn arrows_filter_to_the_selected_satellite() {
    let p = a_pass(0);
    let mut t = sat_app(p.aos - 600);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000);
    let first = match t.app.screen() { Screen::Sat(s) => s.sat, _ => panic!("{:?}", t.app.screen()) };
    // down until a pass of another satellite is selected
    let mut picked = None;
    for _ in 0..20 {
        t.tap(Key::Down);
        if let Screen::Sat(s) = t.app.screen() {
            if s.sat != first {
                picked = Some((s.sat, s.aos));
                break;
            }
        }
    }
    let (sat, aos) = picked.expect("a second satellite's pass in the list");
    t.tap(Key::Right);
    match t.app.screen() {
        Screen::Sat(s) => {
            assert_eq!(s.filter, sat, "the selected pass's satellite");
            assert_eq!((s.sat, s.aos), (sat, aos), "the selection stays on its pass");
        }
        sc => panic!("{sc:?}"),
    }
    t.tap(Key::Exit);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.filter == 0xFF && (s.sat, s.aos) == (sat, aos)), "BACK: all the passes again, the selection kept");
    t.tap(Key::Right);
    t.tap(Key::Left);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.filter != sat), "◀ steps to another satellite (or all)");
}

/// SAT-1 to SAT-22 (DISP-25): every satellite page draws a whole screen in each of its states: the list while it
/// predicts and after, filtered to one satellite, the pass page before the rise (its timeline), the pointing page
/// (the sky plot) before and during the pass, the pass page overhead, keyed (the transmit page), the alarm picker,
/// each option row; and BACK from each lands where it should.
#[test]
fn every_satellite_page_draws() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos - 600);
    let mut fb = FrameBuffer::new();
    let mut drew = |t: &mut T, what: &str| {
        t.render(&mut fb);
        let n = count_px(&fb, 20, 300, |c| c != ferrite_ui::gfx::BG);
        assert!(n > 500, "{what}: drew little ({n} px): {:?}", t.app.screen());
    };
    t.open(crate::screens::nav::Dest::Satellites);
    drew(&mut t, "the list predicting");
    t.wait(3000);
    drew(&mut t, "the list");
    t.tap(Key::Right);
    drew(&mut t, "the list, one satellite");
    t.tap(Key::Left);
    t.tap(Key::Hash);
    drew(&mut t, "the alarm picker");
    for _ in 0..3 {
        t.tap(Key::Down);
        drew(&mut t, "the picker, another row");
    }
    t.tap(Key::Exit);
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    drew(&mut t, "the pass page before the rise");
    t.tap(Key::Digit(0));
    t.wait(1100);
    drew(&mut t, "the pointing page before the rise");
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + (p.los() - p.aos) / 2)), Some(HERE));
    t.wait(1100);
    drew(&mut t, "the pointing page overhead");
    t.tap(Key::Digit(0));
    t.wait(1100);
    drew(&mut t, "the pass page overhead");
    t.hold(Key::Menu);
    for _ in 0..8 {
        drew(&mut t, "an option row");
        t.tap(Key::Down);
    }
    t.tap(Key::Exit);
    let s = store();
    t.app.radio.tx_built = true; // the harness's device report clears it on the way
    t.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    t.wait(1100);
    assert!(matches!(t.app.screen(), Screen::Sat(x) if x.page & 0x80 != 0), "keyed: {:?} {:?}", t.app.screen(), t.app.radio.keyed);
    drew(&mut t, "keyed: the transmit page");
    t.tap(Key::Right);
    t.wait(300);
    drew(&mut t, "keyed, the trim moved");
    t.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    t.wait(300);
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.los() + 60)), Some(HERE));
    t.wait(1100);
    drew(&mut t, "the pass page after the set");
    t.hold(Key::Exit);
    assert_eq!(t.app.screen(), Screen::Home);
}

/// SAT-8.2 (ferrite#79): through the minute around a pass's highest point, where Doppler moves fastest, the downlink
/// is retuned only once it has drifted 1 kHz from what the chip has (each retune is the chip's receive off and on,
/// a click with monitor on), never every second; and still within 1 kHz of the true Doppler.
#[test]
fn downlink_retunes_only_past_a_kilohertz() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos + p.tmax as u32 - 30);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000); // predicted
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    let first = sat_cmds(&mut t).iter().rev().find_map(|c| if let RadioCmd::SatRx(f) = c { Some(*f) } else { None }).expect("tuned");
    let (mut sent, mut last) = (std::vec![first], first);
    for _ in 0..60 {
        t.wait(1000);
        for c in sat_cmds(&mut t) {
            if let RadioCmd::SatRx(f) = c {
                assert!(f.abs_diff(last) >= crate::sat::DOWN_STEP, "a retune under 1 kHz: {last} -> {f}");
                sent.push(f);
                last = f;
            }
        }
        let (_, _, tp, pr) = t.app.sat_cur().expect("the pass");
        let now = t.app.sat_now().unwrap();
        let (want, _) = crate::sat::corrected(&tp, &t.app.sat_data().look(p.sat, now).unwrap_or_default(), &pr);
        assert!(want.abs_diff(last) < crate::sat::DOWN_STEP, "the chip within 1 kHz of Doppler: {want} vs {last}");
    }
    let moved = sent.last().unwrap().abs_diff(first);
    assert!(moved > 3 * crate::sat::DOWN_STEP, "Doppler at the pass's peak moves the downlink: {moved}");
    assert!(sent.len() < 20, "retunes in a minute at the peak: {} ({sent:?})", sent.len());
}

/// SAT-22.1: hold 2 on the pass page cycles the satellite's uplink power, Low, Mid, High and round, as hold 2 cycles
/// TX power on home (KEY-11): a popup names it, the options page shows the same value, the radio gets it for the
/// next key-up; a tap of 2 still picks the second transponder.
#[test]
fn hold_2_cycles_the_uplink_power() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos + 120);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000);
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    let _ = t.cmds();
    assert_eq!(t.app.sat_data().prefs(1).power, 0, "Low to start");
    for want in [1u8, 2, 0] {
        t.hold(Key::Digit(2));
        let pop = t.app.toast.filter(|x| x.center).map(|x| (std::string::String::from_utf8_lossy(x.head.as_bytes()).into_owned(), std::string::String::from_utf8_lossy(x.body.as_bytes()).into_owned()));
        assert_eq!(pop.as_ref().map(|p| p.0.as_str()), Some("Uplink power"), "{pop:?}");
        assert_eq!(pop.map(|p| p.1).as_deref(), Some(["Low", "Mid", "High"][want as usize]));
        assert_eq!(t.app.sat_data().prefs(1).power, want);
        t.wait(1100);
        assert!(sat_cmds(&mut t).iter().any(|c| matches!(c, RadioCmd::SatTone { power, .. } if *power == want)), "the next key-up's power: {want}");
    }
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.page == 1 && s.opt == 0), "still on the pass page");
}

/// SAT-24: the satellite screen keeps the display lit from 5 minutes before a pass's rise to 5 minutes after its
/// set: dark before the window (the 5 s backlight time), woken as it opens, lit through the pass and the 5 minutes
/// after, dark again past them; on the list for any pass listed, and dark when nothing listed is near; never with
/// the screen closed.
#[test]
fn display_stays_lit_around_a_pass() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos - 900);
    t.app.set.backlight = 1; // 5 s
    t.open(crate::screens::nav::Dest::Satellites);
    while t.app.sat_data().state() == ferrite_core::sat::data::State::Busy || t.app.sat_data().passes() == 0 {
        t.wait(100);
    }
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    // the clock set: a jump predicts the list again (SAT-6), waited for
    let at = |t: &mut T, utc: u32| {
        t.app.sat_clock(Some(crate::sat::SatUtc::Gps(utc)), Some(HERE));
        t.wait(100);
        while t.app.sat_data().state() == ferrite_core::sat::data::State::Busy {
            t.wait(100);
        }
    };
    // the pass page
    at(&mut t, p.aos - 600);
    t.wait(6000);
    assert!(t.app.dark(), "10 min before the rise: the usual timer");
    at(&mut t, p.aos - 290);
    t.wait(200);
    assert!(!t.app.dark(), "5 min before: woken");
    t.wait(10_000);
    assert!(!t.app.dark(), "and kept lit");
    at(&mut t, p.aos + 60);
    t.wait(10_000);
    assert!(!t.app.dark(), "during the pass");
    at(&mut t, p.los() + 280);
    t.wait(10_000);
    assert!(!t.app.dark(), "up to 5 min after the set (the page has moved on to the next pass)");
    at(&mut t, p.los() + 310);
    t.wait(6000);
    assert!(t.app.dark(), "past the 5 min: the usual timer");
    // the list: any pass listed
    t.app.screen = Screen::Sat(SatScr::LIST);
    at(&mut t, p.aos + 60);
    t.wait(200);
    assert!(!t.app.dark(), "the list with a pass up");
    let d = t.app.sat_data();
    let min = t.app.min_el();
    let list: Vec<Pass> = (0..d.passes()).filter_map(|i| d.pass(i)).filter(|q| q.max_el >= min).collect();
    let quiet = (p.los() + 600..p.aos + 43_200)
        .step_by(60)
        .find(|&u| list.iter().all(|q| u + 400 < q.aos || u > q.los() + 400))
        .expect("a quiet time");
    at(&mut t, quiet);
    t.wait(6000);
    assert!(t.app.dark(), "nothing listed near: the usual timer");
    at(&mut t, p.aos + 60);
    t.wait(200);
    assert!(!t.app.dark(), "the pass near again: woken");
    // closed
    t.hold(Key::Exit);
    assert!(!matches!(t.app.screen(), Screen::Sat(_)));
    t.wait(6000);
    assert!(t.app.dark(), "the screen closed: the usual timer, pass or not");
    assert_eq!(t.app.sat.awake_until, 0, "the window's end let go with the screen");
}

/// SAT-12: the alarm set with the picker's keys as on the radio (# on the list, OK), then home with EXIT: the toast
/// comes at the lead (Discord, Nov 26-27: no tone or toast on the radio; the host gets it, the radio still to explain).
#[test]
fn alarm_by_keys_then_home() {
    let t0 = crate::sat::SIM_T0;
    let mut t = sat_app(t0);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000); // predicted
    t.tap(Key::Hash);
    t.tap(Key::Menu);
    let p = t.app.sat_data().alarm().expect("an alarm set");
    std::println!("alarm on sat {} aos {} (+{} s) lead {} fired {}", p.sat, p.aos, p.aos - t0, t.app.sat.alarm_lead, t.app.sat.fired);
    t.tap(Key::Exit);
    t.tap(Key::Exit);
    std::println!("screen {:?}", t.app.screen());
    let mut toast_at = None;
    let mut s = 0;
    while t0 + s < p.aos + 60 {
        t.app.sat_clock(Some(crate::sat::SatUtc::Gps(t0 + s)), Some(HERE));
        t.wait(1000);
        if toast_at.is_none() && t.app.toast.is_some_and(|x| x.icon) {
            toast_at = Some(p.aos as i64 - (t0 + s) as i64);
        }
        s += 1;
    }
    std::println!("toast {:?} s before the rise; lead now {}, alarm {:?}", toast_at, t.app.sat.alarm_lead, t.app.sat_data().alarm().map(|a| a.aos));
    assert!(toast_at.is_some(), "the alarm's toast came");
}

/// SAT-12: a clock that reads past the rise for a moment (a GPS searching indoors) doesn't spend the alarm: back on
/// time, the toast comes at its lead, the alert tone with it, and it lights a dark screen.
#[test]
fn alarm_survives_a_clock_jump_and_lights_the_screen() {
    let p = a_pass(0);
    let mut t = sat_app(p.aos - 900);
    t.app.set.alert_tones = true;
    t.app.sat_set_alarm(p, 2); // 5 min
    t.wait(200);
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + 30)), Some(HERE)); // ahead for a moment
    t.wait(1000);
    assert!(t.app.toast.is_none_or(|x| !x.icon), "no toast for a pass the clock says has risen");
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 600)), Some(HERE)); // back on time
    t.wait(1000);
    t.app.set.backlight = 1;
    t.wait(120_000); // the screen goes dark meanwhile
    t.cmds();
    let mut s = 0;
    while t.app.toast.is_none_or(|x| !x.icon) && s < 600 {
        t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 480 + s)), Some(HERE));
        t.wait(1000);
        s += 1;
    }
    assert!(t.app.toast.is_some_and(|x| x.icon), "the toast at the lead");
    assert!(!t.app.dark(), "the screen lit");
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::Beep { .. })), "the alert tone");
}

/// SAT-25: the downlink starts open (the monitor latch on the active slot); SIDE1 puts the squelch on and off with
/// the satellite screen's own toast, even with the active slot turned off (HOME-15.4 isn't asked); leaving the
/// satellite screen takes the latch off, so home isn't left open.
#[test]
fn downlink_starts_open_side1_squelches() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos + 120);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(200);
    assert!(t.cmds().contains(&RadioCmd::Monitor { slot: 0, on: true }), "open to start");
    assert_eq!(t.app.monitor & 1, 1);
    t.app.off |= 1; // the active slot turned off: the downlink's squelch still answers SIDE1
    t.tap(Key::Side(1));
    assert!(t.cmds().contains(&RadioCmd::Monitor { slot: 0, on: false }), "SIDE1: the squelch on");
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"Squelch" && x.body.as_bytes().starts_with(b"on")));
    t.tap(Key::Side(1));
    assert!(t.cmds().contains(&RadioCmd::Monitor { slot: 0, on: true }), "SIDE1 again: open");
    assert!(t.app.toast.is_some_and(|x| x.body.as_bytes().starts_with(b"off")));
    t.app.off &= !1;
    t.hold(Key::Exit);
    let c = t.cmds();
    assert!(c.contains(&RadioCmd::SatRx(0)) && c.contains(&RadioCmd::Monitor { slot: 0, on: false }), "home: the latch off: {c:?}");
    assert_eq!(t.app.monitor & 1, 0);
}

/// SAT-1, SAT-25 (decision 503): the pass list tunes no downlink: opened with a pass left from an earlier visit
/// (its satellite since deleted, as on black, Nov 29, 2026, or still there), and back from a pass page, the Radio
/// task is told satellite mode with nothing tuned (`SAT_IDLE`), never left on home with the open downlink's monitor
/// latched on the active slot (its route and the amp open on the noise); the pass page tunes its downlink again.
#[test]
fn pass_list_tunes_no_downlink() {
    let idle = RadioCmd::SatRx(ferrite_core::msg::SAT_IDLE);
    let down = |c: &[RadioCmd]| c.iter().any(|c| matches!(c, RadioCmd::SatRx(f) if *f > ferrite_core::msg::SAT_IDLE));
    let p = a_pass(1);
    // a satellite since deleted
    let mut t = sat_app(p.aos + 120);
    t.app.sat.cur = Some(Pass { sat: 200, ..p });
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(1100);
    let c = sat_cmds(&mut t);
    assert!(c.contains(&idle) && !down(&c), "the list, a gone satellite's pass left: {c:?}");
    // a pass left that is still there
    t.hold(Key::Exit);
    t.app.sat.cur = Some(p);
    let _ = t.cmds();
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(2100);
    let c = sat_cmds(&mut t);
    assert!(c.contains(&idle) && !down(&c), "the list, an earlier pass left: {c:?}");
    // the pass page tunes it; back to the list, nothing tuned again
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    assert!(down(&sat_cmds(&mut t)), "the pass page: its downlink");
    t.tap(Key::Exit);
    assert!(matches!(t.app.screen, Screen::Sat(s) if !s.on_pass()), "the list");
    t.wait(2100);
    let c = sat_cmds(&mut t);
    assert!(c.contains(&idle) && !down(&c[c.iter().position(|x| *x == idle).unwrap()..]), "back on the list: {c:?}");
}

/// SAT-28: a receive-only satellite listening outside 2 m and 70 cm (here 1260.5 MHz, a four-digit downlink) works
/// as a beacon: the pass page and the pointing page draw it whole, the downlink is tuned there Doppler-corrected,
/// and PTT never keys it.
#[test]
fn receive_only_downlink_outside_the_satellite_bands() {
    let mut sats = crate::sat::sample();
    sats[1].tps[0] = ferrite_core::sat::Transponder { up: 0, down: 126_050_000, tone: 0, arm: 0, kind: ferrite_core::sat::Kind::Beacon };
    let p = a_pass(1);
    let mut t = T::new();
    t.app.set.backlight = 0;
    t.app.set.extend_tx = true;
    t.app.radio.tx_built = true;
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(crate::sat::SimSats::new(sats)))));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + (p.los() - p.aos) / 2)), Some(HERE));
    let _ = ferrite_ui::clipcheck::take();
    let mut fb = FrameBuffer::new();
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    t.render(&mut fb);
    let down = sat_cmds(&mut t).into_iter().rev().find_map(|c| if let RadioCmd::SatRx(f) = c { Some(f) } else { None }).expect("the downlink tuned");
    assert!(down.abs_diff(126_050_000) < 3_000, "1260.5 MHz, Doppler-corrected: {down}");
    t.tap(Key::Digit(0));
    t.wait(1100);
    t.render(&mut fb);
    t.tap(Key::Digit(0));
    t.wait(1100);
    t.render(&mut fb);
    let clips = ferrite_ui::clipcheck::take();
    assert!(clips.is_empty(), "cut off: {}", ferrite_ui::clipcheck::report(&clips));
    let s = store();
    t.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    t.wait(300);
    assert!(!sat_cmds(&mut t).iter().any(|c| matches!(c, RadioCmd::Transmit { .. } | RadioCmd::SatUp(_))), "a beacon never transmits");
    t.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
}

/// LINK-20.16: remote PTT on a satellite screen (the pass list, a pass page) is refused before anything is pressed:
/// nothing keyed, no uplink tuned; the satellite's PTT is the radio's own. (It used to key the uplink for a moment,
/// then let go: black, Nov 30, 2026.)
#[test]
fn remote_ptt_refused_on_the_satellite_screens() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos + (p.los() - p.aos) / 2);
    let s = store();
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    let _ = t.cmds();
    let now = t.t;
    let a = t.app.active();
    assert_eq!(t.app.remote_key(a, crate::remote::BY_CABLE, now, &s), Err("satellites: PTT on the radio"));
    assert!(t.app.radio.keyed.is_none(), "nothing keyed");
    assert!(!sat_cmds(&mut t).iter().any(|c| matches!(c, RadioCmd::Transmit { .. } | RadioCmd::SatUp(_))), "nothing transmitted");
}

/// SAT-10.1, APRS-18 (Discord report, 0.9.14): satellite mode opened with C the active APRS slot: PTT on the pass page
/// keys the uplink, never opens Send Message.
#[test]
fn ptt_on_a_pass_keys_with_c_the_aprs_slot() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos + 120);
    t.app.set_aprs_mode(true);
    t.app.active = crate::aprs::APRS_SLOT;
    assert!(t.app.aprs_slot(t.app.active));
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000);
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    let _ = t.cmds();
    let s = store();
    t.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
    assert!(matches!(t.app.screen(), Screen::Sat(_)), "still on the pass: {:?}", t.app.screen());
    assert_eq!(t.app.radio.keyed, Some(crate::sat::SAT_SLOT), "the uplink keyed");
    t.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &s);
}

/// The sample's ISS (satellite 0) on its pass page, the clock a minute after its rise: transponder 4 is its APRS
/// downlink (145.825 MHz), 5 its SSTV one (145.800 MHz, receive only, the SSTV flag; SAT-14.1).
fn iss_pass() -> T {
    let p = a_pass(0);
    let mut t = sat_app(p.aos + 60);
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000); // predicted
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    t
}

/// SAT-14, SAT-14.1: a transponder's downlink decoder runs while its pass page is open and stops on another
/// transponder, the pass list and home; APRS mode stays paused on a transponder without one (SAT-14).
#[test]
fn sat_pass_runs_its_downlink_decoder() {
    use ferrite_core::sat::Decoder;
    let mut t = iss_pass();
    t.app.set.aprs_mode = true;
    t.wait(200);
    assert_eq!(t.app.sat_decoder(), None, "the voice transponder carries none");
    assert!(!t.app.aprs_decoding() && !t.app.aprs_on(), "SAT-14: APRS mode still paused");
    t.tap(Key::Digit(4));
    t.wait(200);
    assert_eq!(t.app.sat_decoder(), Some(Decoder::Aprs), "the APRS transponder, by its kind");
    assert!(t.app.aprs_decoding() && t.app.sat_aprs() && !t.app.aprs_on(), "the decoder runs, APRS mode doesn't");
    assert!(!t.app.sstv_wanted());
    let (_, s, _, pr) = t.app.sat_cur().unwrap();
    assert_eq!(crate::sat::tp_label(&s, &pr), "APRS");
    t.tap(Key::Digit(5));
    t.wait(200);
    assert_eq!(t.app.sat_decoder(), Some(Decoder::Sstv), "the SSTV transponder, by its flag");
    assert!(!t.app.aprs_decoding());
    t.app.sstv_sat_tick(&store());
    assert!(t.app.sstv_wanted() && t.app.sstv.sat && !t.app.sstv.open, "SSTV's decoder slot, no SSTV screen");
    let (_, s, _, pr) = t.app.sat_cur().unwrap();
    assert_eq!(crate::sat::tp_label(&s, &pr), "SSTV", "the pass page names it");
    let mut l = crate::term::cmd::Line::new();
    let (dev, live) = (ferrite_core::msg::Device::default(), LiveAll::default());
    let pass = (0..).map_while(|i| crate::uistate::line(&t.app, &store(), &dev, &live, i, &mut l).then(|| std::string::String::from_utf8_lossy(l.as_bytes()).into_owned())).find(|x| x.starts_with("pass ")).expect("the pass line");
    assert!(pass.ends_with(" dec=\"SSTV\""), "the readback says so: {pass}");
    // the pointing page is the same pass
    t.tap(Key::Digit(0));
    t.wait(200);
    assert_eq!(t.app.sat_decoder(), Some(Decoder::Sstv), "the pointing page keeps it");
    t.tap(Key::Digit(0));
    // the pass list: none
    t.tap(Key::Exit);
    t.wait(200);
    assert_eq!(t.app.sat_decoder(), None, "the pass list runs none");
    t.app.sstv_sat_tick(&store());
    assert!(!t.app.sstv_wanted());
    // home: none, APRS mode back
    t.app.screen = Screen::Sat(SatScr::pass_of(&t.app.sat.cur.unwrap()));
    t.wait(200);
    assert_eq!(t.app.sat_decoder(), Some(Decoder::Sstv));
    t.hold(Key::Exit);
    t.wait(200);
    assert_eq!(t.app.sat_decoder(), None, "home");
    assert!(t.app.aprs_on() && t.app.aprs_decoding() && !t.app.sat_aprs(), "APRS mode resumes on BACK (SAT-14)");
}

/// SAT-14.1, PWR-24.4: no downlink decoder in Low Power Mode, even with the SSTV transponder's pass page up.
#[test]
fn sat_decoder_off_in_low_power_mode() {
    use ferrite_core::sat::Decoder;
    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode (13.8 V)
    }
    let mut t = iss_pass();
    t.tap(Key::Digit(5));
    t.wait(200);
    assert_eq!(t.app.sat_decoder(), Some(Decoder::Sstv));
    t.app.set.lpm = 2;
    t.app.lpm = crate::lpm::LPM_ON;
    t.wait(1100);
    assert_eq!(t.app.sat_decoder(), None, "Low Power Mode runs no decoder");
    t.app.sstv_sat_tick(&store());
    assert!(!t.app.sstv_wanted());
}

/// A store whose picture writes are kept (SSTV-4), every slot blank to start.
struct Pics {
    writes: core::cell::RefCell<Vec<(u32, Vec<u8>)>>,
    rows: core::cell::Cell<u32>,
}

impl crate::data::Data for Pics {
    fn data_read(&self, _addr: u32, buf: &mut [u8]) -> bool {
        // a picture's row in one colour, anything else (a header) blank
        buf.fill(if buf.len() == ferrite_core::sstv::ROW_LEN { 0x5A } else { 0xFF });
        true
    }
    fn picture_write(&self, w: crate::data::DataWrite) -> bool {
        if let crate::data::DataWrite::Program { addr, len, bytes } = w {
            self.writes.borrow_mut().push((addr, bytes[..(len as usize).min(bytes.len())].to_vec()));
        }
        true
    }
    fn picture_row(&self, _addr: u32, i: u8) -> bool {
        ferrite_core::sstv::ROW_RING.free(i);
        self.rows.set(self.rows.get() + 1);
        true
    }
    fn picture_erase(&self, _slot: u8) -> bool {
        true
    }
}

struct PicStore(Pics);

impl crate::chan::ChannelStore for PicStore {
    fn zones(&self) -> crate::chan::ZoneId {
        store().zones()
    }
    fn zone_name(&self, zone: crate::chan::ZoneId) -> Option<crate::chan::Name> {
        store().zone_name(zone)
    }
    fn zone_len(&self, zone: crate::chan::ZoneId) -> u16 {
        store().zone_len(zone)
    }
    fn zone_at(&self, zone: crate::chan::ZoneId, i: u16) -> Option<Channel> {
        store().zone_at(zone, i)
    }
    fn count(&self) -> u16 {
        store().count()
    }
    fn by_number(&self, i: u16) -> Option<Channel> {
        store().by_number(i)
    }
    fn data(&self) -> &dyn crate::data::Data {
        &self.0
    }
}

/// A Robot 36 picture's events as the DSP task hands them over (its lines' pixels don't matter here).
fn robot36() -> Vec<ferrite_core::sstv::Event> {
    use ferrite_core::sstv::Event;
    use ferrite_core::usstv;
    struct Collect(Vec<Event>);
    impl usstv::Sink for Collect {
        fn start(&mut self, m: &'static usstv::Mode) {
            self.0.push(Event::Start(m.vis));
        }
        fn line(&mut self, y: u16, _px: &[u16; ferrite_core::sstv::WIDTH]) {
            self.0.push(Event::Line(y, 0));
        }
        fn end(&mut self, whole: bool) {
            self.0.push(Event::End(whole));
        }
    }
    struct Card;
    impl usstv::Picture for Card {
        fn rgb(&mut self, x: usize, y: usize) -> (u8, u8, u8) {
            ferrite_core::sstv::test_card(x, y, b"VA7TST\0\0\0\0")
        }
    }
    let mut e = usstv::Encoder::new(usstv::Mode::by_vis(8).unwrap(), 24_000, 8000);
    let mut audio = std::vec![0i16; 6000];
    while let Some(s) = e.next(&mut Card) {
        audio.push(s);
    }
    audio.extend([0i16; 6000]);
    let mut c = Collect(Vec::new());
    usstv::Decoder::new(24_000).feed(&audio, &mut c);
    c.0
}

/// SAT-14.1, SAT-14.2: a picture from the ISS's SSTV transponder goes into the SSTV store as one received on the
/// SSTV screen, its frequency the downlink as listed (145.800 MHz, no Doppler), "Picture saved"; one still coming in
/// when the pass page closes ends there, saved and marked incomplete (SSTV-2.4).
#[test]
fn sat_sstv_picture_lands_in_the_store() {
    use ferrite_core::sstv::{self, Event, Header};
    let mut t = iss_pass();
    t.tap(Key::Digit(5));
    t.wait(200);
    let st = PicStore(Pics { writes: core::cell::RefCell::new(Vec::new()), rows: core::cell::Cell::new(0) });
    t.app.sstv_sat_tick(&st);
    assert!(t.app.sstv.sat);
    let ev = robot36();
    let px = [0u16; sstv::WIDTH];
    for e in &ev {
        t.app.sstv_event(if let Event::Line(y, _) = *e { Event::Line(y, sstv::ROW_RING.put(&px).unwrap()) } else { *e }, &st);
    }
    let w = st.0.writes.borrow().clone();
    let slot = sstv::FIRST_RX;
    let (_, head) = w.iter().find(|(a, _)| *a == sstv::slot_addr(slot)).expect("the header written");
    let mut b = [0xFFu8; sstv::HEADER_LEN];
    b[..head.len()].copy_from_slice(head);
    let h = Header::decode_slot(slot, &b).expect("a received picture's header");
    assert_eq!((h.vis, h.freq), (8, 14_580_000), "Robot 36, at the downlink as listed");
    assert!(st.0.rows.get() >= 240, "its rows: {}", st.0.rows.get());
    assert!(w.iter().any(|(a, b)| *a == sstv::slot_addr(slot) + 7 && b[0] == 0xFE), "ended whole");
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"Picture saved"), "the toast");
    // the next one cut short by leaving the pass page
    st.0.writes.borrow_mut().clear();
    let n = ev.iter().position(|e| matches!(e, Event::Line(20, _))).unwrap();
    for e in &ev[..n] {
        t.app.sstv_event(if let Event::Line(y, _) = *e { Event::Line(y, sstv::ROW_RING.put(&px).unwrap()) } else { *e }, &st);
    }
    assert!(t.app.sstv.rx.is_some());
    t.tap(Key::Exit);
    t.wait(200);
    t.app.sstv_sat_tick(&st);
    assert!(t.app.sstv.rx.is_none() && !t.app.sstv_wanted(), "stopped on the pass list");
    let w = st.0.writes.borrow();
    let head = w.first().expect("its header").0; // (this store reads blank: the same slot again)
    assert!(w.iter().any(|(a, b)| *a == head + 7 && b[0] == 0xFF && b[3] == 20), "saved incomplete, 20 lines: {w:?}");
}

/// SAT-14.5 (ferrite#866): a picture coming in from a satellite shows: a toast as it starts, the pass page's line
/// with its mode and lines, and # opens it as it arrives, with where the satellite is under it; the decoder and the
/// Doppler go on there, and # or BACK goes back to the pass. With none coming in # is the alarm picker as before.
#[test]
fn sat_sstv_picture_shows_as_it_comes_in() {
    use crate::screens::sat::{page_id, receiving};
    use ferrite_core::sat::Decoder;
    use ferrite_core::sstv::{self, Event};
    let id = |t: &T| if let Screen::Sat(s) = t.app.screen() { page_id(&s) } else { "gone" };
    let mut t = iss_pass();
    let mut fb = FrameBuffer::new();
    t.tap(Key::Digit(5));
    t.wait(200);
    let st = PicStore(Pics { writes: core::cell::RefCell::new(Vec::new()), rows: core::cell::Cell::new(0) });
    t.app.sstv_sat_tick(&st);
    t.tap(Key::Hash);
    assert_eq!(id(&t), "SatAlarm", "none coming in: the alarm picker");
    t.tap(Key::Exit);
    t.app.toast = None;
    t.render(&mut fb);
    let px = [0u16; sstv::WIDTH];
    // the longest mode name, on each page that can be open
    t.app.sstv_event(Event::Start(60), &st);
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"SSTV picture" && x.body.as_bytes() == b"Scottie S1"), "the toast as it starts");
    for y in 0..120 {
        t.app.sstv_event(Event::Line(y, sstv::ROW_RING.put(&px).unwrap()), &st);
    }
    assert_eq!(receiving(&t.app), Some(("Scottie S1", 120, 256)));
    let mut b = ferrite_ui::text::Buf::<24>::new();
    assert!(crate::screens::sat::rx_text(&t.app, &mut b) && b.as_bytes() == b"Scottie S1, 46%", "{:?}", std::string::String::from_utf8_lossy(b.as_bytes()));
    if ferrite_ui::fonts::LARGE {
        // the RM-08's column, 170 px (its text is fitted, so a cut wouldn't show in the drawing's own checks)
        assert!(ferrite_ui::gfx::text4_width(b"Scottie S1, 100%", &ferrite_ui::fonts::BODY) <= 170);
    }
    t.app.toast = None;
    t.render(&mut fb);
    let mut l = crate::term::cmd::Line::new();
    let (dev, live) = (ferrite_core::msg::Device::default(), LiveAll::default());
    let pass = (0..).map_while(|i| crate::uistate::line(&t.app, &st, &dev, &live, i, &mut l).then(|| std::string::String::from_utf8_lossy(l.as_bytes()).into_owned())).find(|x| x.starts_with("pass ")).expect("the pass line");
    assert!(pass.ends_with(" rx=\"Scottie S1\" rx_lines=120"), "the readback says so: {pass}");
    t.tap(Key::Hash);
    assert_eq!(id(&t), "SatPicture");
    t.wait(1100);
    t.app.render(&mut fb, &t.live, &dev, &st);
    let (x, y) = (ferrite_ui::panel::W / 3, |line: i32| 26 + line / 2);
    assert!(fb.at(x, y(40)) == 0x5A5A && fb.at(x, y(300)) != 0x5A5A, "the lines so far, and no more");
    assert_eq!(t.app.sat_decoder(), Some(Decoder::Sstv), "the decoder goes on");
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::SatRx(_))), "and the Doppler");
    let mut note = ferrite_ui::text::Buf::<40>::new();
    crate::screens::sat::track(&t.app, &mut note);
    assert!(note.as_bytes().starts_with(b"Az "), "where to point: {:?}", std::string::String::from_utf8_lossy(note.as_bytes()));
    let tp = t.app.sat_cur().unwrap().3;
    t.tap(Key::Left);
    t.tap(Key::Digit(1));
    assert_eq!((id(&t), t.app.sat_cur().unwrap().3), ("SatPicture", tp), "no trim or transponder changed unseen");
    t.tap(Key::Exit);
    assert_eq!(id(&t), "SatPass", "BACK: the pass, not the list");
    t.tap(Key::Digit(0));
    t.render(&mut fb);
    t.tap(Key::Hash);
    assert_eq!(id(&t), "SatPicture", "from the pointing page too");
    // its end: the picture stays up; back on the pass, # is the alarm's again
    t.app.sstv_event(Event::End(true), &st);
    t.app.toast = None;
    t.render(&mut fb);
    assert_eq!(id(&t), "SatPicture");
    t.tap(Key::Hash);
    assert_eq!(id(&t), "SatPass");
    t.tap(Key::Hash);
    assert_eq!(id(&t), "SatAlarm");
}

/// SAT-14.3: APRS heard through a satellite is read as with no callsign set (APRS-8): the station is heard, a
/// message to us is no inbox message and owes no ack, so nothing is sent then or later; off the satellite the same
/// frame is ours as ever.
#[test]
fn sat_aprs_frames_are_heard_never_answered() {
    use crate::aprs_live::{AprsLive, Sending};
    use uaprs::ax25::{Address, Frame};
    let mut t = iss_pass();
    t.app.set_callsign(b"VE3XYZ");
    t.tap(Key::Digit(4));
    t.wait(200);
    assert!(t.app.sat_aprs());
    assert_eq!(t.app.aprs_rx_call().as_bytes(), b"", "no callsign through the satellite");
    let mut f = [0u8; crate::aprs_live::FRAME_MAX];
    let n = Frame::new(Address::from_text(b"VE3KPW-9").unwrap(), Address::from_text(b"APRS").unwrap(), &[], b":VE3XYZ   :Hi via ISS{12").unwrap().write(&mut f).unwrap();
    let cfg = crate::aprs::AprsCfg::DEFAULT;
    let a = AprsLive::new();
    let rx = a.receive(&f[..n], 100, t.app.aprs_rx_call().as_bytes(), &cfg);
    assert!(rx.inbound.is_none() && rx.changed, "heard, not an inbox message");
    let mut out = [0u8; crate::aprs_live::FRAME_MAX];
    assert_eq!(a.tick(101, Sending::All, true, b"VE3XYZ", None, &cfg, &mut out).len, 0, "no ack owed, even with APRS mode sending");
    // home: the same frame is ours
    t.hold(Key::Exit);
    t.wait(200);
    assert_eq!(t.app.aprs_rx_call(), t.app.aprs_call(), "ours, with its SSID");
    let a = AprsLive::new();
    assert!(a.receive(&f[..n], 100, t.app.aprs_rx_call().as_bytes(), &cfg).inbound.is_some());
}

/// SAT-14.3, KISS-4, LINK-83: a frame heard through a satellite reaches neither the KISS client nor Hybrid mode's
/// app (no app may ack or digipeat through a satellite, as the radio may not); off the APRS transponder both hear
/// as ever.
#[test]
fn sat_aprs_frames_never_reach_the_apps() {
    let mut t = iss_pass();
    t.app.set.kiss_port = 1; // KISS on the cable
    t.wait(200);
    assert!(!t.app.sat_aprs() && t.app.kiss_hears(), "the voice transponder: KISS hears as ever");
    t.tap(Key::Digit(4));
    t.wait(200);
    assert!(t.app.sat_aprs(), "the APRS transponder's decoder");
    assert!(!t.app.kiss_hears(), "KISS: nothing heard through the satellite");
    t.app.set.kiss_port = 0;
    t.app.link_frames.set_on(true); // Hybrid mode
    assert!(t.app.frames_on());
    assert!(!t.app.frame_heard(&[0x82; 20]), "Hybrid mode: refused");
    assert_eq!(t.app.link_frames.latest(), 0, "nothing held for the session");
    t.tap(Key::Digit(5)); // the SSTV transponder: no APRS through the satellite
    t.wait(200);
    assert!(!t.app.sat_aprs() && t.app.frame_heard(&[0x82; 20]), "off the APRS transponder the app hears again");
}

/// ferrite#761, DISP-8.1, DISP-9: the list's row of a pass that is up, with the selection on another row, stands out
/// in every theme (the harness's audit draws it in each). Its fill was a raw dark green that no theme mapped: in
/// daylight near-black text on dark green, unseen for seven weeks because the screenshots run in dark with the up
/// row selected.
#[test]
fn pass_up_row_unselected_in_every_theme() {
    let p = a_pass(1);
    let mut t = sat_app(p.aos + (p.los() - p.aos) / 2);
    let mut fb = FrameBuffer::new();
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000);
    t.render(&mut fb);
    t.tap(Key::Down);
    t.render(&mut fb);
    // the rows' left edges: green on a pass that is up, blue on the selected row when it isn't up
    let edge = |c: u16| (40..ferrite_ui::panel::H).any(|y| fb.at(1, y) == c);
    assert!(edge(ferrite_ui::gfx::GREEN) && edge(ferrite_ui::gfx::BLUE), "a pass up, the selection on another row");
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn companion_fsk_two_radio_fdx_sync_and_ptt() {
    use ferrite_core::sat::companion::{CompanionRole, SyncPacket, CMD_BURST_NOW, CMD_FDX_RX, CMD_FDX_TX};
    let mut rx = iss_pass();
    rx.app.sat_comp_set_uid(b"MASTER_RX_RADIO");
    rx.app.set.set_callsign(b"NQ6N");
    // Open a clean second radio (no GPS clock, no TLEs needed!) as FDX TX companion.
    let mut tx = T::new();
    tx.app.radio.tx_built = true;
    tx.app.set.extend_tx = true;
    tx.app.sat_comp_set_uid(b"COMPANION_TX_RADIO");
    tx.open(crate::screens::nav::Dest::Satellites);
    tx.wait(100);
    tx.tap(Key::Star); // enter FDX TX companion mode from pass list
    assert_eq!(tx.app.sat.comp.role, CompanionRole::FdxTx);
    assert!(tx.cmds().contains(&RadioCmd::SatComp(CMD_FDX_TX)));

    // Enable FDX RX on the Master radio (press 6 on pass page).
    #[cfg(feature = "hiram-sat-flight")]
    {
        rx.app.batt = 85;
        rx.app.hiram_sat_uart_rx(&[10, 0, 1, 1, 1, 28, 0, 73]);
        rx.app.sat.comp.fc.limits.rf_inhibit = false;
        rx.app.sat.comp.fc.state = ferrite_core::hiram_sat::FlightState::Nominal;
    }
    rx.cmds();
    rx.tap(Key::Digit(6));
    assert_eq!(rx.app.sat.comp.role, CompanionRole::FdxRx);
    let rx_cmds = rx.cmds();
    assert!(rx_cmds.contains(&RadioCmd::SatComp(CMD_FDX_RX)));
    assert!(rx_cmds.contains(&RadioCmd::SatComp(CMD_BURST_NOW)));
    let words = rx.app.sat_comp_take_tx().expect("master staged initial FSK burst");
    #[cfg(feature = "hiram-sat-flight")]
    rx.app.hiram_sat_on_tx_done(true, false);
    let pkt = SyncPacket::decode_words(&words).expect("valid CRC-16 FSK packet");
    assert_eq!(pkt.call_str(), b"NQ6N");

    // PTT on FDX RX radio must be blocked safely!
    let store = store();
    rx.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), rx.t, &store);
    assert_eq!(rx.app.radio.keyed, None, "FDX RX radio must never key PTT");
    rx.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), rx.t, &store);

    // Deliver the over-the-air FSK packet to the TX companion radio -> discovers peer!
    tx.app.sat_comp_on_rx(words, -54);
    assert_eq!(tx.app.sat.comp.peers.count(), 1);
    assert_eq!(tx.app.sat.comp.peers.locked, 0);

    // Render peer picker cleanly and press OK to lock onto Master NQ6N.
    let mut fb = FrameBuffer::new();
    tx.render(&mut fb);
    tx.tap(Key::Menu);
    assert_eq!(tx.app.sat.comp.peers.locked, pkt.sender_id);
    assert_eq!(tx.app.sat.sent.1, pkt.up_freq);
    tx.render(&mut fb);

    // Spin the knob (Right x 3) on Master RX -> after 300 ms debounce, fires fresh FSK burst!
    rx.tap(Key::Right);
    rx.tap(Key::Right);
    rx.tap(Key::Right);
    assert!(rx.app.sat_comp_take_tx().is_none(), "debounced while spinning");
    rx.wait(350);
    let words2 = rx.app.sat_comp_take_tx().expect("debounced FSK burst fired");
    let pkt2 = SyncPacket::decode_words(&words2).unwrap();
    assert_eq!(pkt2.trim, 30);

    // TX companion receives update and immediately updates synced trim!
    tx.app.sat_comp_on_rx(words2, -52);
    assert_eq!(tx.app.sat.comp.peers.locked_peer().unwrap().pkt.trim, 30);

    // Independent FDX TX XIT trim: Right (+50 Hz) and Up (+500 Hz) nudge TX uplink without moving RX!
    let base_up = tx.app.sat.sent.1;
    tx.cmds();
    tx.tap(Key::Right); // +50 Hz (+5 in 10 Hz units)
    tx.tap(Key::Up);    // +500 Hz (+50 in 10 Hz units) -> total +550 Hz
    assert_eq!(tx.app.sat.comp.xit_10hz, 55);
    assert_eq!(tx.app.sat.sent.1, base_up + 55);
    assert!(tx.cmds().contains(&RadioCmd::SatUp(base_up + 55)));
    tx.render(&mut fb);

    // Press PTT on TX companion -> keys synced uplink + XIT cleanly!
    tx.app.radio.tx_built = true;
    tx.cmds();
    tx.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), tx.t, &store);
    assert_eq!(tx.app.radio.keyed, Some(crate::sat::SAT_SLOT), "screen={:?} toast={} locked={} up={}", tx.app.screen(), tx.app.toast.is_some(), tx.app.sat.comp.peers.locked, tx.app.sat.sent.1);
    let tx_cmds = tx.cmds();
    assert!(tx_cmds.iter().any(|c| matches!(c, RadioCmd::TxPlan { tx: f, .. } if *f == base_up + 55)));
    assert!(tx_cmds.iter().any(|c| matches!(c, RadioCmd::Transmit { slot, on: true } if *slot == crate::sat::SAT_SLOT)));
    tx.render(&mut fb);

    // Live XIT adjustment WHILE KEYED (Left -50 Hz, then 0 resets to 0 Hz)!
    tx.tap(Key::Left);
    assert_eq!(tx.app.sat.comp.xit_10hz, 50);
    assert!(tx.cmds().contains(&RadioCmd::SatUp(base_up + 50)));
    tx.tap(Key::Digit(0));
    assert_eq!(tx.app.sat.comp.xit_10hz, 0);
    assert!(tx.cmds().contains(&RadioCmd::SatUp(base_up)));
    tx.render(&mut fb);

    tx.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), tx.t, &store);
    assert_eq!(tx.app.radio.keyed, None);
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn linear_passband_100khz_coarse_and_fine_tuning() {
    use ferrite_core::sat::{Kind, Transponder};
    let mut list = crate::sat::sample();
    // Convert slot 0 into an inverting 100 kHz linear transponder (FO-29 style).
    list[0].tps[0] = Transponder { up: 14_595_000, down: 43_585_000, tone: 0, arm: 0, kind: Kind::Linear };
    list[0].ntp = 1;
    let p = a_pass(0);
    let mut t = T::new();
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(crate::sat::SimSats::new(list)))));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + 60)), Some(HERE));
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000);
    // Open the linear pass (slot 0).
    let mut opened = false;
    for _ in 0..8 {
        t.tap(Key::Menu);
        if t.app.sat_cur().is_some_and(|(_, _, tp, _)| tp.kind == Kind::Linear) {
            opened = true;
            break;
        }
        t.tap(Key::Exit);
        t.tap(Key::Down);
    }
    assert!(opened, "failed to open linear satellite pass");
    let (_, _, tp, pr0) = t.app.sat_cur().unwrap();
    assert_eq!(pr0.trim, 0);
    let look = ferrite_core::sat::look::Look { rate: 0.0, ..Default::default() };
    let (d0, u0) = crate::sat::corrected(&tp, &look, &pr0);

    // UP jumps +1 kHz (+100 in 10 Hz units), RIGHT fine-tunes +50 Hz (+5) on linear transponders.
    t.tap(Key::Up);
    t.tap(Key::Right);
    let pr1 = t.app.sat_cur().unwrap().3;
    assert_eq!(pr1.trim, 105);
    let (d1, u1) = crate::sat::corrected(&tp, &look, &pr1);
    assert_eq!(d1, d0 + 105, "downlink moves +1.05 kHz");
    assert_eq!(u1, u0 - 105, "inverting uplink moves -1.05 kHz");

    // 55 UP presses clamp cleanly at +50 kHz (+5000 = full 100 kHz passband).
    for _ in 0..55 {
        t.tap(Key::Up);
    }
    assert_eq!(t.app.sat_cur().unwrap().3.trim, 5000);

    // 110 DOWN presses clamp cleanly at -50 kHz (-5000).
    for _ in 0..110 {
        t.tap(Key::Down);
    }
    assert_eq!(t.app.sat_cur().unwrap().3.trim, -5000);
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn hiram_sat_mode_fsk_speaker_mute_and_bl_off() {
    use ferrite_core::msg::RadioCmd;
    use ferrite_core::sat::companion::{CMD_BURST_NOW, CMD_FDX_RX, CMD_FDX_TX, CMD_OFF};
    let mut t = T::new();
    let mut fb = FrameBuffer::new();
    let def_b = crate::screens::hiram_sat::DEFAULT_ROLE_B;
    t.open(crate::screens::nav::Dest::HiramSat);
    assert!(matches!(t.app.screen(), Screen::HiramSat(s) if s.role_b == def_b && !s.bl_off));
    let c0 = t.cmds();
    assert!(c0.contains(&RadioCmd::HfSpeaker(false)), "speaker muted on HIRAM-SAT open");
    assert!(
        c0.contains(&RadioCmd::SatComp(if def_b { CMD_FDX_TX } else { CMD_FDX_RX })),
        "boots into persistent role"
    );
    if def_b {
        t.tap(Key::Digit(1)); // switch to Radio A for FSK burst check
        t.cmds();
    }
    t.render(&mut fb);

    // Fire FSK burst with '*': in flight profile, boots fail-safe Inhibited (must block RF until Nominal + fresh temp).
    #[cfg(feature = "hiram-sat-flight")]
    {
        t.tap(Key::Star);
        assert!(!t.cmds().contains(&RadioCmd::SatComp(CMD_BURST_NOW)), "flight build must block RF on cold boot");
        t.app.hiram_sat_uart_rx(&[10, 0, 1, 1, 1, 26, 0, 73]); // valid PA temp 26C
        t.app.sat.comp.fc.limits.rf_inhibit = false;
        t.app.sat.comp.fc.state = ferrite_core::hiram_sat::FlightState::Nominal;
        t.cmds();
    }
    t.tap(Key::Star);
    let c1 = t.cmds();
    assert!(c1.contains(&RadioCmd::SatComp(CMD_BURST_NOW)), "c1={:?} role={:?} screen={:?}", c1, t.app.sat.comp.role, t.app.screen());

    // Toggle BL:OFF with '#'
    assert!(t.app.backlight_duty() > 0);
    t.tap(Key::Hash);
    assert_eq!(t.app.backlight_duty(), 0, "BL:OFF forces backlight duty to 0");

    // Switch to Radio B with '1'
    t.tap(Key::Digit(1));
    assert!(matches!(t.app.screen(), Screen::HiramSat(s) if s.role_b));
    assert!(t.cmds().contains(&RadioCmd::SatComp(CMD_FDX_TX)));
    t.render(&mut fb);

    // Exit restores speaker & disarms FSK
    t.tap(Key::Exit);
    let ce = t.cmds();
    assert!(ce.contains(&RadioCmd::SatComp(CMD_OFF)));
    assert!(ce.contains(&RadioCmd::HfSpeaker(true)));
}

#[cfg(feature = "hiram-sat-flight")]
#[test]
fn hiram_sat_direct_uart_and_fsk_failover() {
    use ferrite_core::msg::RadioCmd;
    use ferrite_core::sat::companion::CMD_BURST_NOW;
    let mut a = T::new();
    let mut b = T::new();
    let def_b = crate::screens::hiram_sat::DEFAULT_ROLE_B;
    a.open(crate::screens::nav::Dest::HiramSat);
    b.open(crate::screens::nav::Dest::HiramSat);
    if def_b {
        a.tap(Key::Digit(1)); // A = Radio A when built with HIRAM_SAT_ROLE=B
    } else {
        b.tap(Key::Digit(1)); // B = Radio B when built with default Role A
    }
    a.cmds();
    b.cmds();

    // 1. Wait 1.1s so both emit 1 Hz direct UART heartbeats; deliver A->B and B->A.
    a.wait(1100);
    b.wait(1100);
    let (_, hb_a) = a.app.hiram_sat_take_uart_tx().expect("A staged UART heartbeat");
    let (_, hb_b) = b.app.hiram_sat_take_uart_tx().expect("B staged UART heartbeat");
    while a.app.hiram_sat_take_uart_tx().is_some() {}
    while b.app.hiram_sat_take_uart_tx().is_some() {}
    assert_eq!(hb_a[0], 1);
    assert_eq!(hb_b[0], 1);
    b.app.hiram_sat_uart_rx(&hb_a);
    a.app.hiram_sat_uart_rx(&hb_b);
    assert!(a.app.hiram_sat_uart_ok());
    assert!(b.app.hiram_sat_uart_ok());

    // 2. While UART OK, '*' on A sends a direct UART Mailbox (kind=2), NOT FSK!
    a.tap(Key::Star);
    assert!(!a.cmds().contains(&RadioCmd::SatComp(CMD_BURST_NOW)), "should use UART, not FSK");
    let (_, mb) = a.app.hiram_sat_take_uart_tx().expect("A staged UART mailbox");
    assert_eq!(mb[0], 2);
    b.app.hiram_sat_uart_rx(&mb);
    assert_eq!(b.app.sat.comp.uart_rx_cnt, 1);
    let (_, ack) = b.app.hiram_sat_take_uart_tx().expect("B staged UART ACK");
    assert_eq!(ack[0], 3);
    a.app.hiram_sat_uart_rx(&ack);
    assert_eq!(a.app.sat.comp.uart_ack_cnt, 1);

    // 3. Simulate UART wire cut (> 2.5 s silence) -> BLE kind=10 sensor must NOT mask UART timeout -> automatic FSK failover!
    a.wait(3000);
    a.app.hiram_sat_uart_rx(&[10, 0, 1, 77, 1, 28, 0, 73]); // BLE PA temp 28C (valid, fresh)
    assert!(!a.app.hiram_sat_uart_ok(), "BLE sensor traffic must NOT refresh companion UART freshness");
    // Enable Nominal on A so FSK failover TX is permitted (boots fail-safe inhibited!)
    a.app.sat.comp.fc.limits.rf_inhibit = false;
    a.app.sat.comp.fc.state = ferrite_core::hiram_sat::FlightState::Nominal;
    a.cmds();
    a.tap(Key::Star);
    assert!(a.cmds().contains(&RadioCmd::SatComp(CMD_BURST_NOW)), "must fail over to FSK when UART cut");

    // 4. Reconnect UART wire -> instant recovery to UART OK!
    a.app.hiram_sat_uart_rx(&hb_b);
    assert!(a.app.hiram_sat_uart_ok());

    // 5. Cycle through all 5 flight payload modes (mode 4 arms real 145.825 MHz APRS digipeater!).
    for want in [1u8, 2, 3, 4, 0] {
        a.tap(Key::Digit(2));
        assert!(matches!(a.app.screen(), Screen::HiramSat(s) if s.mode == want), "expected mode {want}");
        if want == 4 {
            assert!(a.app.aprs_on(), "mode 4 arms 145.825 MHz APRS digipeater");
            assert_eq!(a.app.aprs.f5k, 29_165);
        }
    }
    assert!(!a.app.aprs_on(), "leaving mode 4 disarms APRS");

    // 6. Key '3' starts real 8-band SI4732/BK4829 Topside HF Iris sweep -> emits 8 kind=5 frames with live RSSI/SNR!
    a.cmds();
    a.tap(Key::Digit(3));
    assert!(a.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { freq: 355_000, mode: 0, on: true })));
    for band in 0..8usize {
        a.live.mode = ferrite_core::msg::ModeLive::Hf {
            freq: (crate::sat::HF_IRIS_KHZ[band] as u32) * 100,
            rssi: -96 + band as i16 * 3,
            snr: 4 + band as u8,
            si4732: band < 5,
            loading: 255,
        };
        a.wait(400);
        let mut hf = None;
        while let Some((_, f)) = a.app.hiram_sat_take_uart_tx() {
            if f[0] == 5 {
                hf = Some(f);
                break;
            }
        }
        let hf = hf.expect("A staged UART HF Iris band sample");
        assert_eq!(hf[0], 5);
        assert_eq!(hf[2], band as u8);
        assert_eq!(hf[6], (crate::sat::HF_IRIS_KHZ[band] / 1000) as u8);
        b.app.hiram_sat_uart_rx(&hf);
        let (_, ack_hf) = b.app.hiram_sat_take_uart_tx().expect("B staged HF Iris ACK");
        assert_eq!(ack_hf[0], 3);
        a.app.hiram_sat_uart_rx(&ack_hf);
    }
    assert_eq!(b.app.sat.comp.uart_hf_cnt, 8);
    assert_eq!(b.app.sat.comp.fc.hf.snr[7], 11);
    assert!(a.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { on: false, .. })), "SI4732 powered down after sweep");

    // 7. Deliver B's 1 Hz heartbeat after the 3.6 s HF sweep, then Key '4' fires Voice Relay / Parrot trigger (kind=4) over UART -> B counts, beeps & ACKs.
    while a.app.hiram_sat_take_uart_tx().is_some() {}
    while b.app.hiram_sat_take_uart_tx().is_some() {}
    a.app.hiram_sat_uart_rx(&hb_b);
    a.tap(Key::Digit(4));
    let (_, vc) = a.app.hiram_sat_take_uart_tx().expect("A staged UART Voice Parrot frame");
    assert_eq!(vc[0], 4);
    b.app.hiram_sat_uart_rx(&vc);
    assert_eq!(b.app.sat.comp.uart_voice_cnt, 1);
    let (_, ack_vc) = b.app.hiram_sat_take_uart_tx().expect("B staged Voice Parrot ACK");
    assert_eq!(ack_vc[0], 3);
    a.app.hiram_sat_uart_rx(&ack_vc);

    // 8. Key '5' fires APRS 145.825 digipeater relay frame (kind=6) over UART -> B counts & ACKs.
    a.tap(Key::Digit(5));
    let (_, ap) = a.app.hiram_sat_take_uart_tx().expect("A staged UART APRS frame");
    assert_eq!(ap[0], 6);
    b.app.hiram_sat_uart_rx(&ap);
    assert_eq!(b.app.sat.comp.uart_aprs_cnt, 1);
    let (_, ack_ap) = b.app.hiram_sat_take_uart_tx().expect("B staged APRS ACK");
    assert_eq!(ack_ap[0], 3);
    a.app.hiram_sat_uart_rx(&ack_ap);
    assert_eq!(a.app.sat.comp.uart_ack_cnt, 11);

    // 9. Key '6' sends G.711 u-law wired UART voice PCM frame (kind=7) -> B buffers 4 samples & ACKs.
    a.tap(Key::Digit(6));
    let (_, vp) = a.app.hiram_sat_take_uart_tx().expect("A staged u-law voice frame");
    assert_eq!(vp[0], 7);
    b.app.hiram_sat_uart_rx(&vp);
    assert_eq!(b.app.sat.comp.fc.voice.frames_rx, 1);
    let (_, ack_vp) = b.app.hiram_sat_take_uart_tx().expect("B staged voice ACK");
    assert_eq!(ack_vp[0], 3);

    // 10. Key '7' triggers Orbital Hiram Lab 3x ModScope (kind=8) -> B invokes RadioCmd::HiramLab(3) & reports PENDING (p[4]=2, zero fabricated values, no ping-pong!).
    while a.app.hiram_sat_take_uart_tx().is_some() {}
    while b.app.hiram_sat_take_uart_tx().is_some() {}
    b.cmds();
    a.tap(Key::Digit(7));
    let (_, lb) = a.app.hiram_sat_take_uart_tx().expect("A staged Orbital Lab frame");
    assert_eq!(lb[0], 8);
    b.app.hiram_sat_uart_rx(&lb);
    assert!(b.cmds().contains(&RadioCmd::HiramLab(3)), "kind=8 must invoke real RadioCmd::HiramLab");
    assert!(!b.app.sat.comp.fc.lab.valid, "must NOT fabricate lab measurements before hardware completes");
    let (_, lb_res) = b.app.hiram_sat_take_uart_tx().expect("B staged Orbital Lab PENDING frame");
    assert_eq!(lb_res[0], 8);
    assert_eq!(lb_res[4], 2);
    while a.app.hiram_sat_take_uart_tx().is_some() {}
    a.app.hiram_sat_uart_rx(&lb_res);
    assert!(a.app.hiram_sat_take_uart_tx().is_none(), "kind=8 reply must not ping-pong");

    // 10b. Zero-wire Flea-FM bridge (kind=12) requires Nominal + fresh PA temp; emits real 0V PA SubHzTx(flea_only) & Topside HF FT8 grid (kind=13) logs CM87!
    b.app.sat.comp.fc.limits.rf_inhibit = false;
    b.app.sat.comp.fc.state = ferrite_core::hiram_sat::FlightState::Nominal;
    b.app.hiram_sat_uart_rx(&[10, 0, 1, 98, 1, 30, 0, 73]); // valid fresh PA temp 30C
    b.cmds();
    b.app.hiram_sat_uart_rx(&[12, 0, 0, 105, 0, 0, 0, 73]);
    assert!(b.app.sat.comp.fc.voice.flea_bridge_on);
    assert!(b.cmds().iter().any(|c| matches!(c, RadioCmd::SubHzTx { freq: 43_564_000, pa: 0, gain_flea, .. } if *gain_flea & 0x80 != 0)));
    b.app.hiram_sat_uart_rx(&[12, 0, 0, 106, 0, 0, 0, 73]); // toggle off
    assert!(!b.app.sat.comp.fc.voice.flea_bridge_on);
    b.app.hiram_sat_uart_rx(&[13, 0, 14, 107, b'C', b'M', b'8', b'7']);
    assert_eq!(b.app.sat.comp.fc.hf.spot_count, 1);

    // 10c. Voice Parrot Recording(3s) -> Replaying(2s) -> Idle state machine runs end-to-end!
    assert_eq!(b.app.sat.comp.fc.voice.parrot, ferrite_core::hiram_sat::ParrotState::Recording);
    b.wait(3_100);
    assert_eq!(b.app.sat.comp.fc.voice.parrot, ferrite_core::hiram_sat::ParrotState::Replaying);
    b.wait(2_100);
    assert_eq!(b.app.sat.comp.fc.voice.parrot, ferrite_core::hiram_sat::ParrotState::Idle);

    // 11. BLE Sensor records (kind=10, q=1..7) & Earth-Cam (kind=11, 0x3F) update telemetry without granting PTT; RF Inhibit (key '8') blocks FSK TX!
    b.app.hiram_sat_uart_rx(&[10, 0, 1, 99, 1, 34, 0, 73]);  // PA temp 34 C
    b.app.hiram_sat_uart_rx(&[10, 0, 1, 100, 3, 160, 0, 73]); // Sun lux
    b.app.hiram_sat_uart_rx(&[10, 0, 1, 101, 5, 8, 0, 73]);   // IMU spin 8 deg/s
    b.app.hiram_sat_uart_rx(&[10, 0, 1, 102, 6, 47, 0, 73]);  // Mag 47 uT
    b.app.hiram_sat_uart_rx(&[10, 0, 1, 103, 7, 2, 0, 73]);   // 2 radiation hits
    b.app.hiram_sat_uart_rx(&[11, 0, 1, 104, 0, 1, 148, 73]); // Earth-Cam snap #1 complete
    // kind=11 with p[4]==0xFF forwards strictly to BLE (NEVER back onto cable UART — zero A<->B loop!)
    while b.app.hiram_sat_take_uart_tx().is_some() {}
    b.app.hiram_sat_uart_rx(&[11, 0, 1, 105, 0xFF, 0, 0, 73]);
    assert!(b.app.hiram_sat_take_uart_tx().is_none(), "camera trigger must NEVER echo back onto cable UART");
    let (_, trig) = b.app.hiram_sat_take_ble_tx().expect("forwarded kind=11 BLE-only trigger");
    assert_eq!((trig[0], trig[4]), (11, 0xFF));
    // 0x3F raw JPEG chunk pass-through (BLE -> USB relay)
    b.app.hiram_sat_cam_chunk_rx(7, &[2, 0, 1, 150, 0xFF, 0xD8, 0xFF, 0xD9]);
    let (cseq, clen, cbuf) = b.app.hiram_sat_take_cam_tx().expect("staged 0x3F JPEG chunk");
    assert_eq!((cseq, clen, cbuf[4], cbuf[5]), (7, 8, 0xFF, 0xD8));
    assert_eq!(b.app.sat.comp.fc.cam.snaps_ok, 2);
    assert_eq!(b.app.sat.comp.fc.sensors.last_temp_c, 34);
    assert_eq!(b.app.sat.comp.fc.sensors.sun_lux_d10, 160);
    assert_eq!(b.app.sat.comp.fc.sensors.spin_dps, 8);
    assert_eq!(b.app.sat.comp.fc.sensors.mag_ut, 47);
    assert_eq!(b.app.sat.comp.fc.sensors.rad_cnt, 2);
    a.tap(Key::Digit(8)); // RF Inhibit ON
    assert!(!a.app.sat.comp.fc.can_tx(80, a.app.now));
    a.tap(Key::Digit(8)); // RF Inhibit OFF
    assert!(a.app.sat.comp.fc.can_tx(80, a.app.now));

    // 12. Key '9' arms bounded Level 2 ExpVM (#17) -> executes ops & auto-reverts state to Nominal!
    a.tap(Key::Digit(9));
    assert_eq!(a.app.sat.comp.fc.state, ferrite_core::hiram_sat::FlightState::Experiment);
    for _ in 0..4 {
        a.wait(5_100);
        let _ = a.app.hiram_sat_take_uart_tx();
    }
    assert_eq!(a.app.sat.comp.fc.vm.completed, 1);
    assert_eq!(a.app.sat.comp.fc.state, ferrite_core::hiram_sat::FlightState::Nominal);

    // 12b. Privileged kind=9 command enforces HMAC-SHA256, monotonic replay & rejects unknown subcommands!
    while b.app.hiram_sat_take_uart_tx().is_some() {}
    let forged = [9u8, 0, 17, 5, 1, 0x00, 0x00, 73]; // bad MAC -> must be REJECTED (0xC0)
    b.app.hiram_sat_uart_rx(&forged);
    assert!(!b.app.sat.comp.fc.limits.rf_inhibit, "forged kind=9 must NOT enable RF Inhibit");
    let (_, rej) = b.app.hiram_sat_take_uart_tx().expect("rejected status frame");
    assert_eq!(rej[0], 9);
    assert_eq!(rej[4] & 0xC0, 0xC0, "bit 6+7 set on auth rejection");

    let mut valid = [9u8, 0, 17, 5, 1, 0, 0, 73]; // explicit subcmd 1 = INHIBIT ON
    let mac = ferrite_core::hiram_sat::auth_mac16(&valid[..5]).to_le_bytes();
    valid[5] = mac[0];
    valid[6] = mac[1];
    b.cmds();
    b.app.hiram_sat_uart_rx(&valid);
    assert!(b.app.sat.comp.fc.limits.rf_inhibit, "valid HMAC-SHA256 kind=9 subcmd=1 must enable RF Inhibit");
    assert!(b.cmds().iter().any(|c| matches!(c, RadioCmd::SubHzTx { freq: 0, .. })), "RF Inhibit must immediately kill RF");
    let _ = b.app.hiram_sat_take_uart_tx();
    // Exact replay of `valid` must be REJECTED!
    b.app.hiram_sat_uart_rx(&valid);
    let (_, rej2) = b.app.hiram_sat_take_uart_tx().expect("replay rejection frame");
    assert_eq!(rej2[4] & 0xC0, 0xC0);
    // Unknown subcommand (e.g. 99) with valid MAC must STILL be REJECTED and NEVER clear rf_inhibit!
    let mut unk = [9u8, 0, 17, 6, 99, 0, 0, 73];
    let umac = ferrite_core::hiram_sat::auth_mac16(&unk[..5]).to_le_bytes();
    unk[5] = umac[0];
    unk[6] = umac[1];
    b.app.hiram_sat_uart_rx(&unk);
    assert!(b.app.sat.comp.fc.limits.rf_inhibit, "unknown kind=9 subcmd must NEVER clear RF Inhibit");
    let (_, rej3) = b.app.hiram_sat_take_uart_tx().expect("unknown subcmd rejection");
    assert_eq!(rej3[4] & 0xC0, 0xC0);

    // 13. Render both screens cleanly after all flight computer state transitions.
    let mut fb = FrameBuffer::new();
    a.render(&mut fb);
    b.render(&mut fb);
}

/// Regression test: SAFE mode must latch `rf_inhibit = true` and reject BOTH local `Key::Digit(9)`
/// and signed `kind=9 subcmd=0` experiment arming until an explicit authenticated `ENABLE NOMINAL`.
#[cfg(feature = "hiram-sat-flight")]
#[test]
fn hiram_sat_safe_mode_latches_against_experiments() {
    use ferrite_core::hiram_sat::{auth_mac16, FlightState};

    fn signed_k9(seq: u8, subcmd: u8) -> [u8; 8] {
        let mut f = [9u8, 0, 17, seq, subcmd, 0, 0, 73];
        let mac = auth_mac16(&f[..5]).to_le_bytes();
        f[5] = mac[0];
        f[6] = mac[1];
        f
    }

    let mut t = T::new();
    t.open(crate::screens::nav::Dest::HiramSat);
    assert!(!t.app.hiram_sat_rf_allowed());
    t.app.batt = 85;
    t.app.hiram_sat_uart_rx(&[10, 0, 1, 1, 1, 28, 0, 73]); // valid PA temp 28 C
    t.app.hiram_sat_uart_rx(&signed_k9(1, 3)); // ENABLE NOMINAL
    assert_eq!(t.app.sat.comp.fc.state, FlightState::Nominal);
    assert!(t.app.hiram_sat_rf_allowed());

    // Enter authenticated SAFE MODE -> must latch rf_inhibit=true and deny RF
    t.app.hiram_sat_uart_rx(&signed_k9(2, 2));
    assert_eq!(t.app.sat.comp.fc.state, FlightState::Safe);
    assert!(t.app.sat.comp.fc.limits.rf_inhibit);
    assert!(!t.app.hiram_sat_rf_allowed());

    t.tap(Key::Digit(8));
    assert_eq!(t.app.sat.comp.fc.state, FlightState::Safe, "local toggle cannot clear SAFE");
    assert!(!t.app.hiram_sat_rf_allowed());

    // Attempt 1: press Key '9' on mission screen to arm Exp #17 -> MUST stay SAFE & RF denied!
    t.tap(Key::Digit(9));
    assert_eq!(t.app.sat.comp.fc.state, FlightState::Safe);
    assert_eq!(t.app.sat.comp.fc.vm.active_id, 0);
    assert!(!t.app.hiram_sat_rf_allowed());

    // Attempt 2: send signed kind=9 subcmd=0 (arm Exp #17) -> MUST reject (0xC0) & stay SAFE!
    while t.app.hiram_sat_take_uart_tx().is_some() {}
    t.app.hiram_sat_uart_rx(&signed_k9(3, 0));
    let (_, rej) = t.app.hiram_sat_take_uart_tx().expect("rejected exp arm from SAFE");
    assert_eq!(rej[4] & 0xC0, 0xC0);
    assert_eq!(t.app.sat.comp.fc.state, FlightState::Safe);
    assert!(!t.app.hiram_sat_rf_allowed());
}

/// Regression test: 8-slot UART FIFO preserves kind=9 replies and 1 Hz kind=1 heartbeats under BLE sensor traffic,
/// and Topside HF Iris waits for settled `loading == 255` instead of skipping cold SI4732 boot at 400 ms.
#[cfg(feature = "hiram-sat-flight")]
#[test]
fn hiram_sat_uart_fifo_survives_ble_burst_and_hf_loading_255() {
    use ferrite_core::hiram_sat::auth_mac16;

    let mut t = T::new();
    t.open(crate::screens::nav::Dest::HiramSat);
    while t.app.hiram_sat_take_uart_tx().is_some() {}

    // Burst 4 BLE sensor frames + 1 signed kind=9 ENABLE_NOMINAL + 1 Hz tick -> NONE overwritten!
    for q in 1..=4u8 {
        t.app.hiram_sat_uart_rx(&[10, 0, 1, q, q, 25, 0, 73]);
    }
    let mut k9 = [9u8, 1, 0, 1, 3, 0, 0, 73];
    let mac = auth_mac16(&k9[..5]).to_le_bytes();
    k9[5] = mac[0];
    k9[6] = mac[1];
    t.app.hiram_sat_uart_rx(&k9);
    t.wait(1100);

    let mut kinds = Vec::new();
    while let Some((_, p)) = t.app.hiram_sat_take_uart_tx() {
        kinds.push(p[0]);
    }
    assert!(kinds.contains(&9), "kind=9 reply preserved under BLE burst: {:?}", kinds);
    assert!(kinds.contains(&1), "1 Hz kind=1 heartbeat preserved under BLE burst: {:?}", kinds);
    assert_eq!(kinds.iter().filter(|&&k| k == 3).count(), 4);

    // Cold SI4732 HF Iris: loading=0 at 400 ms must wait (not skip band 0!), then record once loading=255 arrives.
    t.tap(Key::Digit(3));
    t.live.mode = ferrite_core::msg::ModeLive::Hf {
        freq: (crate::sat::HF_IRIS_KHZ[0] as u32) * 100,
        rssi: -127,
        snr: 0,
        si4732: true,
        loading: 0,
    };
    t.wait(500);
    assert_eq!(t.app.sat.comp.hf_sweep_idx, 0, "must wait for cold SI4732 instead of skipping band 0");
    t.live.mode = ferrite_core::msg::ModeLive::Hf {
        freq: (crate::sat::HF_IRIS_KHZ[0] as u32) * 100,
        rssi: -91,
        snr: 7,
        si4732: true,
        loading: 255,
    };
    t.wait(100);
    assert_eq!(t.app.sat.comp.hf_sweep_idx, 1, "advances to band 1 once loading=255 recorded");
    assert_eq!(t.app.sat.comp.fc.hf.rssi[0], -91);
    assert_eq!(t.app.sat.comp.fc.hf.snr[0], 7);
}

/// Regression test: At the 59 -> 60 s duty boundary, staging a beacon MUST keep `hiram_sat_rf_allowed()` true
/// across the UI -> Radio handoff, and ONLY confirm `beacons_tx`, `duty_s`, and mailbox delivery on hardware TX completion.
#[cfg(feature = "hiram-sat-flight")]
#[test]
fn hiram_sat_duty_59_to_60_handoff_and_mailbox_confirmation() {
    use ferrite_core::hiram_sat::FlightState;
    use ferrite_core::msg::RadioCmd;
    use ferrite_core::sat::companion::CMD_BURST_NOW;

    let mut t = T::new();
    t.open(crate::screens::nav::Dest::HiramSat);
    t.app.batt = 85;
    t.app.now = 10_000;
    t.app.hiram_sat_uart_rx(&[10, 0, 1, 1, 1, 28, 0, 73]);
    t.app.sat.comp.fc.limits.rf_inhibit = false;
    t.app.sat.comp.fc.state = FlightState::Nominal;
    t.app.sat.comp.fc.duty_window_ms = 10_000;
    t.app.sat.comp.fc.duty_s = 59; // 1 s left in current 10-minute window
    t.app.sat.comp.fc.mailbox.push(b"N0CALL", b"EARTH", b"HI EARTH", 1, false);
    t.cmds();

    // Stage beacon at duty_s == 59: handoff interlock MUST remain true, counters NOT prematurely incremented!
    t.app.hiram_sat_beacon_now();
    assert!(t.cmds().contains(&RadioCmd::SatComp(CMD_BURST_NOW)));
    assert!(t.app.hiram_sat_rf_allowed(), "RF must remain authorized across UI->Radio handoff at 59->60 boundary");
    assert_eq!(t.app.sat.comp.fc.beacons_tx, 0, "must not count beacon before hardware TX completion");
    assert_eq!(t.app.sat.comp.fc.mailbox.pending(), 1, "must not mark mailbox delivered before hardware TX completion");

    // Simulate radio-task abort -> counters & mailbox stay untouched so beacon can retry!
    t.app.hiram_sat_on_tx_done(false, true);
    assert_eq!(t.app.sat.comp.fc.beacons_tx, 0);
    assert_eq!(t.app.sat.comp.fc.mailbox.pending(), 1);
    assert_eq!(t.app.sat.comp.fc.duty_s, 59);

    // Retry and confirm hardware TX completion -> NOW count beacon, mark mailbox delivered, charge duty to 60!
    t.app.hiram_sat_beacon_now();
    assert!(t.app.hiram_sat_rf_allowed());
    t.app.hiram_sat_on_tx_done(true, true);
    assert_eq!(t.app.sat.comp.fc.beacons_tx, 1);
    assert_eq!(t.app.sat.comp.fc.mailbox.pending(), 0);
    assert_eq!(t.app.sat.comp.fc.duty_s, 60);
    assert!(!t.app.hiram_sat_rf_allowed(), "after 60th second completes, further TX denied until window rolls");
}

/// Virtual HIRAM-SAT 30-Day Event-Driven Orbital Qualification + Virtual Ground Station Simulator:
/// Runs two real `ferrite-app` flight instances (Virtual Radio A + Virtual Radio B) across 30 simulated days
/// (172,800 x 15 s time slots = 2,592,000 s, ~465 LEO orbits) with:
/// - Event-driven 1 s UART heartbeats (so `uart_ok()` is genuinely healthy on 100% of intact steps)
/// - Virtual RF Channel (`435.640 MHz`) with collision detection (`rf_collisions == 0`)
/// - Independent Virtual Ground Station decoding raw FSK words (`0x48 0x53`), verifying Radio B primary telemetry,
///   Radio A staggered failover-only beacons during UART/Radio B outages, and byte-identical mailbox reconstruction
/// - Fault injections: sunlight/eclipse cycles, PA overheat (68 C), sensor dropout (>120 s), low battery (12%),
///   UART cable cuts, camera trigger non-circulation, SAFE interrupting ExpVM, Radio A & B brownouts, and `u32::MAX` rollover.
#[cfg(feature = "hiram-sat-flight")]
#[test]
fn hiram_sat_virtual_30_day_orbital_qualification() {
    use ferrite_core::hiram_sat::{auth_mac16, FlightState, HealthBeacon};
    use ferrite_core::msg::RadioCmd;
    use ferrite_core::sat::companion::{self as sc, CMD_BURST_NOW};

    fn signed_k9(seq: u8, subcmd: u8) -> [u8; 8] {
        let mut f = [9u8, 0, 17, seq, subcmd, 0, 0, 73];
        let mac = auth_mac16(&f[..5]).to_le_bytes();
        f[5] = mac[0];
        f[6] = mac[1];
        f
    }

    /// Extract any RF burst emitted by `t`, verify authorization against the RF interlock, simulate hardware completion
    /// (`hiram_sat_on_tx_done`), and return the raw 32-byte FSK frame if a `CMD_BURST_NOW` was transmitted.
    fn step_virtual_rf(name: &str, t: &mut T) -> Option<[u8; 32]> {
        let cmds = t.cmds();
        let mut tx_frame: Option<[u8; 32]> = None;
        for c in &cmds {
            let is_rf = matches!(c, RadioCmd::SatComp(CMD_BURST_NOW))
                || matches!(c, RadioCmd::SubHzTx { freq, .. } if *freq > 0);
            if is_rf {
                // Mirror the exact firmware `to_radio()` -> `FLIGHT_RF_ALLOWED` interlock check!
                assert!(
                    t.app.hiram_sat_rf_allowed(),
                    "{name}: UNAUTHORIZED RF EMISSION {:?} (state={:?} inh={} batt={} temp={} fresh={} duty={})",
                    c,
                    t.app.sat.comp.fc.state,
                    t.app.sat.comp.fc.limits.rf_inhibit,
                    t.app.batt,
                    t.app.sat.comp.fc.sensors.last_temp_c,
                    t.app.sat.comp.fc.sensors.temp_fresh(t.app.now),
                    t.app.sat.comp.fc.duty_s
                );
                if matches!(c, RadioCmd::SatComp(CMD_BURST_NOW)) {
                    let words = t.app.sat_comp_take_tx().expect("staged FSK words");
                    let magic_hs = u16::from_be_bytes([b'H', b'S']);
                    let magic_sc = u16::from_be_bytes([sc::MAGIC0, sc::MAGIC1]);
                    assert!(
                        words[0] == magic_hs || words[0] == magic_sc,
                        "{name}: invalid FSK TX header {:04X}",
                        words[0]
                    );
                    let mut raw = [0u8; 32];
                    for i in 0..16 {
                        let b = words[i].to_be_bytes();
                        raw[i * 2] = b[0];
                        raw[i * 2 + 1] = b[1];
                    }
                    // Simulate radio task confirming hardware TX completion back to App!
                    t.app.hiram_sat_on_tx_done(true, words[0] == magic_hs);
                    tx_frame = Some(raw);
                }
            }
        }
        tx_frame
    }

    let def_b = crate::screens::hiram_sat::DEFAULT_ROLE_B;
    let mut a = T::new();
    let mut b = T::new();
    a.open(crate::screens::nav::Dest::HiramSat);
    b.open(crate::screens::nav::Dest::HiramSat);
    if def_b {
        a.tap(Key::Digit(1));
    } else {
        b.tap(Key::Digit(1));
    }
    a.cmds();
    b.cmds();

    // Cold boot: BOTH radios MUST be fail-safe Inhibited and refuse RF.
    assert_eq!(a.app.sat.comp.fc.state, FlightState::Inhibited);
    assert_eq!(b.app.sat.comp.fc.state, FlightState::Inhibited);
    assert!(!a.app.hiram_sat_rf_allowed());
    assert!(!b.app.hiram_sat_rf_allowed());

    // Ground Mission Control authorizes Nominal on both radios.
    let mut mc_seq_a = 1u8;
    let mut mc_seq_b = 1u8;
    a.app.hiram_sat_uart_rx(&signed_k9(mc_seq_a, 3));
    b.app.hiram_sat_uart_rx(&signed_k9(mc_seq_b, 3));
    let _ = a.app.hiram_sat_take_uart_tx();
    let _ = b.app.hiram_sat_take_uart_tx();
    a.cmds();
    b.cmds();

    // Queue a ground-bound mailbox message on Radio B to verify byte-identical reconstruction on Earth!
    b.app.sat.comp.fc.mailbox.push(b"N0CALL", b"EARTH", b"HI EARTH", 7, false);

    // Virtual Ground Station & RF Channel counters:
    let mut vgs_beacons_b = 0u32;
    let mut vgs_beacons_a_failover = 0u32;
    let mut vgs_mailbox_reconstructed = 0u32;
    let mut rf_collisions = 0u32;
    let mut uart_healthy_steps = 0u32;
    let mut uart_intact_steps = 0u32;
    let mut sens_seq = 1u8;

    // Simulate 30 full days = 2,592,000 s in 15 s TDMA slots (172,800 slots; even = Radio B, odd = Radio A backup).
    const SLOT_MS: u32 = 15_000;
    const TOTAL_SLOTS: u32 = 172_800; // 30 days * 5,760 slots/day
    for slot in 0..TOTAL_SLOTS {
        let orbit_phase = slot % 372; // ~93-minute LEO orbit (372 x 15 s)
        let sunlit = orbit_phase < 232;

        // Fault injection windows (including a 3rd UART cut on Day 22 AFTER Radio B's Day 20 brownout!):
        let uart_cut = (slot >= 1_000 && slot < 1_012)
            || (slot >= 80_000 && slot < 80_012)
            || (slot >= 126_000 && slot < 126_012);
        let overheat = slot >= 2_400 && slot < 2_410; // 68 C > 60 C
        let sensor_dropout = slot >= 4_800 && slot < 4_812; // >180 s missing PA temp (>60 s stale)
        let low_batt = slot >= 7_200 && slot < 7_210; // 12% < 20%

        let batt: u8 = if low_batt { 12 } else if sunlit { 85 } else { 48 };
        let pa_temp: i8 = if overheat { 68 } else if sunlit { 34 } else { -8 };
        a.app.batt = batt;
        b.app.batt = batt;

        // Advance simulation clock to the next 15 s TDMA slot.
        a.app.now = a.app.now.wrapping_add(SLOT_MS);
        b.app.now = b.app.now.wrapping_add(SLOT_MS);

        // Event-driven Virtual Sensor Hub (delivers fresh reading just before flight tick unless dropped).
        if !sensor_dropout {
            sens_seq = sens_seq.wrapping_add(1);
            let pkt = [10u8, 0, 1, sens_seq, 1, pa_temp as u8, 0, 73];
            a.app.hiram_sat_uart_rx(&pkt);
            b.app.hiram_sat_uart_rx(&pkt);
            let _ = a.app.hiram_sat_take_uart_tx();
            let _ = b.app.hiram_sat_take_uart_tx();
        }

        // Event-driven 1 Hz companion UART heartbeats (carrying TDMA slot parity bit 0x40 when cable intact).
        if !uart_cut {
            uart_intact_steps += 1;
            let a_odd = (((a.app.now / 15_000) & 1) == 1) as u8;
            let b_odd = (((b.app.now / 15_000) & 1) == 1) as u8;
            let hb_a = [1u8, 0, 0, sens_seq, 0, batt, 2 | (a_odd << 6), 73];
            let hb_b = [1u8, 1, 0, sens_seq, 0, batt, 2 | (b_odd << 6), 73];
            b.app.hiram_sat_uart_rx(&hb_a);
            a.app.hiram_sat_uart_rx(&hb_b);
            if a.app.hiram_sat_uart_ok() && b.app.hiram_sat_uart_ok() {
                uart_healthy_steps += 1;
            }
        }

        // Run flight computer ticks on both radios.
        a.app.hiram_sat_hf_sweep_tick(&ferrite_core::msg::LiveAll::default());
        b.app.hiram_sat_hf_sweep_tick(&ferrite_core::msg::LiveAll::default());

        // Virtual RF Channel + Collision Detector + Independent Virtual Ground Station Decoder:
        let rf_a = step_virtual_rf("RadioA", &mut a);
        let rf_b = step_virtual_rf("RadioB", &mut b);
        if rf_a.is_some() && rf_b.is_some() {
            rf_collisions += 1;
        }
        if overheat || low_batt || (sensor_dropout && slot >= 4_805) {
            assert!(rf_a.is_none() && rf_b.is_none(), "transmitted during fault slot {slot}");
        }
        if uart_cut && slot == 1_002 {
            assert!(!a.app.hiram_sat_uart_ok(), "UART timeout must be detected despite BLE sensor traffic");
        }

        // Independent Ground Station decodes non-collided 435.640 MHz frames from transmitted bytes!
        if rf_a.is_some() ^ rf_b.is_some() {
            let raw = rf_a.or(rf_b).unwrap();
            let hdr: [u8; 16] = raw[..16].try_into().unwrap();
            let dec = HealthBeacon::decode(&hdr).expect("VGS decoded valid HS health beacon");
            assert_eq!(dec.batt_pct, batt);
            if dec.role_b {
                vgs_beacons_b += 1;
                if &raw[17..23] == b"N0CALL" && &raw[23..31] == b"HI EARTH" {
                    vgs_mailbox_reconstructed += 1;
                }
            } else {
                // Radio A must ONLY transmit backup beacons when UART is cut!
                assert!(uart_cut, "Radio A beaconed at slot {slot} while UART was healthy!");
                assert!(!dec.uart_ok);
                vgs_beacons_a_failover += 1;
            }
        }

        // Day 5: Camera trigger non-circulation check (must go strictly to BLE, 0 cable hops).
        if slot == 28_800 {
            let _ = a.app.hiram_sat_take_uart_tx();
            a.app.hiram_sat_uart_rx(&[11, 0, 1, 55, 0xFF, 0, 0, 73]);
            assert!(a.app.hiram_sat_take_uart_tx().is_none(), "camera trigger looped onto cable!");
            let (_, bt) = a.app.hiram_sat_take_ble_tx().expect("camera trigger staged for BLE");
            assert_eq!((bt[0], bt[4]), (11, 0xFF));
        }

        // Day 10: Arm ExpVM then interrupt with signed SAFE MODE -> latches rf_inhibit & blocks Exp restart!
        if slot == 57_600 {
            mc_seq_a = mc_seq_a.wrapping_add(1);
            a.app.hiram_sat_uart_rx(&signed_k9(mc_seq_a, 0)); // arm ExpVM
            assert_ne!(a.app.sat.comp.fc.vm.active_id, 0);
            mc_seq_a = mc_seq_a.wrapping_add(1);
            a.app.hiram_sat_uart_rx(&signed_k9(mc_seq_a, 2)); // SAFE MODE
            assert_eq!(a.app.sat.comp.fc.vm.active_id, 0);
            assert!(a.app.sat.comp.fc.limits.rf_inhibit);
            assert!(!a.app.hiram_sat_rf_allowed());
            a.t = a.app.now;
            a.tap(Key::Digit(9)); // MUST NOT escape SAFE!
            assert_eq!(a.app.sat.comp.fc.state, FlightState::Safe);
            assert!(!a.app.hiram_sat_rf_allowed());
            a.cmds();
            mc_seq_a = mc_seq_a.wrapping_add(1);
            a.app.hiram_sat_uart_rx(&signed_k9(mc_seq_a, 3)); // explicit ENABLE NOMINAL
            assert_eq!(a.app.sat.comp.fc.state, FlightState::Nominal);
            let _ = a.app.hiram_sat_take_uart_tx();
            a.cmds();
        }

        // Day 20: Independent Radio B brownout & cold reboot -> boots Inhibited, recovers on ground auth.
        if slot == 115_200 {
            b = T::new();
            b.open(crate::screens::nav::Dest::HiramSat);
            if !def_b {
                b.tap(Key::Digit(1));
            }
            assert_eq!(b.app.sat.comp.fc.state, FlightState::Inhibited);
            assert!(!b.app.hiram_sat_rf_allowed());
            mc_seq_b = 1;
            b.app.hiram_sat_uart_rx(&signed_k9(mc_seq_b, 3));
            let _ = b.app.hiram_sat_take_uart_tx();
            b.cmds();
        }

        // Day 25: Force `u32::MAX` millisecond clock wraparound (~49.7-day rollover) on Radio B!
        if slot == 144_000 {
            b.app.now = u32::MAX - 10_000;
            b.app.sat.comp.fc.beacon_at_ms = u32::MAX - 40_000;
            b.app.sat.comp.fc.duty_window_ms = u32::MAX - 590_000;
            b.app.sat.comp.fc.sensors.temp_at_ms = u32::MAX - 20_000;
        }
    }

    // Qualification acceptance criteria over 30 simulated days:
    assert_eq!(rf_collisions, 0, "ZERO simultaneous A+B RF collisions allowed on 435.640 MHz!");
    assert_eq!(uart_healthy_steps, uart_intact_steps, "UART must be healthy on 100% of intact slots!");
    assert!(vgs_beacons_b > 85_000, "VGS decoded Radio B primary beacons={vgs_beacons_b}");
    assert!(vgs_beacons_a_failover >= 8, "VGS decoded Radio A failover beacons={vgs_beacons_a_failover}");
    assert_eq!(vgs_mailbox_reconstructed, 1, "VGS must reconstruct queued mailbox message byte-for-byte on Earth!");
    assert_eq!(b.app.sat.comp.fc.mailbox.pending(), 0, "mailbox marked delivered after VGS TX confirmation");
}

/// SAT-14.5, UI-1: what the pass page redraws while a picture comes in, and after another screen, is what drawing it
/// whole gives (the XL's timeline wiped the line over the hints; a reporter's page "breaks" back from the SSTV screen).
#[test]
fn pass_page_redraws_as_drawn_whole() {
    use crate::screens::nav::Dest;
    use ferrite_core::sstv::{self, Event};
    let dev = ferrite_core::msg::Device { clock_min: Some(14 * 60 + 32), battery_pct: 80, ..Default::default() };
    for (tp, via, picture) in [(1, Dest::Sstv, false), (5, Dest::Sstv, false), (5, Dest::Sstv, true), (5, Dest::Advanced, true)] {
        let st = PicStore(Pics { writes: core::cell::RefCell::new(Vec::new()), rows: core::cell::Cell::new(0) });
        let (mut t, mut fb) = (iss_pass(), FrameBuffer::new());
        let go = |t: &mut T, fb: &mut FrameBuffer, tenths: u32| {
            for _ in 0..tenths {
                t.wait(100);
                t.app.sstv_sat_tick(&st);
                t.app.sstv_prepare(&st);
                t.app.render(fb, &t.live, &dev, &st);
            }
        };
        t.tap(Key::Digit(tp));
        go(&mut t, &mut fb, 15);
        if picture {
            t.app.sstv_event(Event::Start(8), &st);
            for y in 0..60 {
                t.app.sstv_event(Event::Line(y, sstv::ROW_RING.put(&[0; sstv::WIDTH]).unwrap()), &st);
            }
        }
        for there in [false, true] {
            if there {
                t.app.open(via);
                go(&mut t, &mut fb, 5);
                t.tap(Key::Exit);
            }
            go(&mut t, &mut fb, 60); // the toast over, the countdown and the timeline moved on
            assert!(matches!(t.app.screen(), Screen::Sat(_)));
            let mut whole = FrameBuffer::new();
            t.app.redraw_all();
            t.app.render(&mut whole, &t.live, &dev, &st);
            let row = (0..ferrite_ui::panel::H).find(|&y| (0..ferrite_ui::panel::W).any(|x| fb.at(x, y) != whole.at(x, y)));
            assert_eq!(row, None, "transponder {tp}, picture {picture}, back from {via:?} {there}: the first row that differs");
        }
    }
}

/// Satellites whose records can't be read while the flag is up (the radio's flash busy).
struct Flaky(crate::sat::SimSats, &'static core::sync::atomic::AtomicBool);

impl ferrite_core::sat::SatSource for Flaky {
    fn count(&self) -> u8 {
        self.0.count()
    }
    fn get(&self, i: u8) -> Option<ferrite_core::sat::Sat> {
        if self.1.load(core::sync::atomic::Ordering::Relaxed) { None } else { self.0.get(i) }
    }
    fn declination(&self) -> Option<i16> {
        self.0.declination()
    }
    fn prefs(&self, i: u8) -> Option<ferrite_core::sat::data::Prefs> {
        self.0.prefs(i)
    }
    fn set_prefs(&self, i: u8, p: ferrite_core::sat::data::Prefs) {
        self.0.set_prefs(i, p)
    }
}

/// The rows where what is on the glass isn't the page drawn whole: the first one, None when it all matches.
fn first_stale_row(t: &mut T, fb: &mut FrameBuffer) -> Option<i32> {
    t.render(fb);
    let mut whole = FrameBuffer::new();
    t.app.redraw_all();
    t.render(&mut whole);
    (0..ferrite_ui::panel::H).find(|&y| (0..ferrite_ui::panel::W).any(|x| fb.at(x, y) != whole.at(x, y)))
}

/// A satellite's record that can't be read for a moment (Discord, 0.9.18: back from the SSTV screen, "Pass gone /
/// BACK for the list" stayed under the pass until the mode was changed): the message and the pass page each clear
/// the other, on the pass page and the pointing page. And a pass that sets while its page is open gives way to the
/// satellite's next one with nothing left behind.
#[test]
fn a_pass_gone_and_back_leaves_nothing_behind() {
    static BUSY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let busy = |on: bool| BUSY.store(on, core::sync::atomic::Ordering::Relaxed);
    for pointing in [false, true] {
        let p = a_pass(0);
        let mut t = sat_app(p.los() - 5);
        t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(Flaky(crate::sat::SimSats::new(crate::sat::sample()), &BUSY)))));
        t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.los() - 5)), Some(HERE));
        t.open(crate::screens::nav::Dest::Satellites);
        t.wait(3000);
        t.app.sat.cur = Some(p);
        t.app.screen = Screen::Sat(SatScr::pass_of(&p));
        t.wait(300);
        if pointing {
            t.tap(Key::Digit(0));
        }
        t.app.toast = None;
        let mut fb = FrameBuffer::new();
        t.render(&mut fb);
        for on in [true, false, true, false] {
            busy(on);
            assert_eq!(t.app.sat_cur().is_none(), on);
            assert_eq!(first_stale_row(&mut t, &mut fb), None, "pointing {pointing}, unreadable {on}");
            fb = FrameBuffer::new();
            t.app.redraw_all();
            t.render(&mut fb);
        }
        for s in 0..60 {
            t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.los() - 5 + s)), Some(HERE));
            t.wait(1000);
            t.render(&mut fb);
            assert!(t.app.sat_cur().is_some(), "a pass that has set isn't gone: it is shown, then the next one");
        }
        assert_eq!(first_stale_row(&mut t, &mut fb), None, "pointing {pointing}, the pass over");
    }
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn linear_pass_recovers_after_a_dropped_command() {
    use ferrite_core::sat::{Kind, Transponder};
    let mut list = crate::sat::sample();
    list[0].tps[0] = Transponder { up: 14_595_000, down: 43_585_000, tone: 0, arm: 0, kind: Kind::Linear };
    list[0].ntp = 1;
    let p = a_pass(0);
    let mut t = T::new();
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(crate::sat::SimSats::new(list)))));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 3600)), Some(HERE));
    t.app.sat_set_alarm(p, 2);
    t.wait(200);
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 299)), Some(HERE));
    t.wait(200);
    t.tap(Key::Menu);
    t.wait(200);
    assert!(matches!(t.app.screen(), Screen::Sat(s) if s.page == 1 && s.aos == p.aos));
    let _ = sat_cmds(&mut t);
    t.app.out.lost = true;
    let mut c = sat_cmds(&mut t);
    t.wait(2500);
    c.extend(sat_cmds(&mut t));
    assert!(c.contains(&RadioCmd::SatRx(0)));
    // Replay Radio::sat_rx and Radio::sat_tone state transitions on recovery.
    let mut sat = None;
    for cmd in c {
        match cmd {
            RadioCmd::SatRx(0) => sat = None,
            RadioCmd::SatRx(_) => {
                sat.get_or_insert(false);
            }
            RadioCmd::SatTone { power, .. } => {
                if let Some(lin) = sat.as_mut() {
                    *lin = power & ferrite_core::msg::SAT_POWER_LINEAR != 0;
                }
            }
            _ => {}
        }
    }
    assert_eq!(sat, Some(true), "linear BFO mode must be restored after dropped command recovery");
}

#[cfg(feature = "hiram-sat-flight")]
#[test]
fn flight_boot_exit_and_reentry_keep_the_role_and_rf_inhibit() {
    use crate::screens::nav::Dest;
    use ferrite_core::sat::companion::{CMD_BURST_NOW, CMD_OFF};
    let mut t = T::new();
    t.app.start_hiram_hub();
    for _ in 0..2 {
        assert!(matches!(t.app.screen(), Screen::HiramSat(s) if s.role_b == crate::screens::hiram_sat::DEFAULT_ROLE_B));
        assert!(!t.app.hiram_sat_rf_allowed());
        for dest in [Dest::Phased, Dest::RfiHunter, Dest::HiramHub] {
            let back = t.app.back;
            let current = t.app.screen();
            t.open(dest);
            assert_eq!(t.app.screen(), current);
            assert_eq!(t.app.back, back);
            assert!(t.app.toast.is_some_and(|toast| toast.body.as_bytes() == b"Not in this build"));
        }
        t.tap(Key::Exit);
        assert_eq!(t.app.screen(), Screen::Home);
        let cmds = t.cmds();
        assert!(cmds.contains(&RadioCmd::SatComp(CMD_OFF)));
        assert!(cmds.contains(&RadioCmd::HfSpeaker(true)));
        assert!(!cmds.contains(&RadioCmd::SatComp(CMD_BURST_NOW)));
        t.tap(Key::Exit);
    }
}

#[cfg(feature = "hiram-sat-flight")]
#[test]
fn iris_replays_the_current_band_and_releases_hf_on_forced_home() {
    use crate::screens::activity::Mode;
    let mut t = T::new();
    t.app.start_hiram_hub();
    t.tap(Key::Digit(3));
    assert_eq!(t.app.radio.mode, Mode::HfIris);
    assert!(t.app.auto_tx_paused());
    t.wait(1900);
    assert_eq!(t.app.sat.comp.hf_sweep_idx, 1);
    t.cmds();
    t.app.resend();
    t.wait(100);
    let band = u32::from(crate::sat::HF_IRIS_KHZ[1]) * 100;
    assert!(t.cmds().contains(&RadioCmd::Hf { freq: band, mode: 0, on: true }));
    t.app.go_home();
    assert!(!t.app.hiram_sat_sweeping());
    let end = t.cmds();
    assert!(end.iter().any(|c| matches!(c, RadioCmd::Hf { on: false, .. })));
    assert!(end.contains(&RadioCmd::HfSpeaker(true)));
    assert!(end.contains(&RadioCmd::SatComp(ferrite_core::sat::companion::CMD_OFF)));
    t.app.hiram_sat_uart_rx(&[5, 0, 0, 1, 0, 0, 0, 73]);
    t.wait(500);
    assert!(!t.app.hiram_sat_sweeping());
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { on: true, .. })));
}

#[cfg(feature = "hiram-sat-flight")]
#[test]
fn flight_pass_sync_obeys_inhibit_and_charges_only_a_completed_burst() {
    use ferrite_core::hiram_sat::FlightState;
    use ferrite_core::sat::companion::CMD_BURST_NOW;
    let mut t = iss_pass();
    t.tap(Key::Digit(6));
    assert!(t.app.sat_comp_take_tx().is_none());
    assert!(!t.cmds().contains(&RadioCmd::SatComp(CMD_BURST_NOW)));
    assert_eq!(t.app.sat.comp.fc.duty_s, 0);
    t.app.batt = 85;
    t.app.hiram_sat_uart_rx(&[10, 0, 1, 1, 1, 28, 0, 73]);
    t.app.sat.comp.fc.limits.rf_inhibit = false;
    t.app.sat.comp.fc.state = FlightState::Nominal;
    t.app.sat.comp.fc.duty_window_ms = t.app.now;
    t.app.sat.comp.fc.duty_s = 59;

    t.app.sat_comp_queue_burst();
    t.app.hiram_sat_beacon_now();
    t.app.sat_comp_queue_burst();
    assert_eq!(t.cmds().iter().filter(|c| **c == RadioCmd::SatComp(CMD_BURST_NOW)).count(), 1);
    assert!(t.app.sat_comp_take_tx().is_some());
    assert_eq!(t.app.sat.comp.fc.duty_s, 59);
    t.app.hiram_sat_on_tx_done(false, false);
    assert_eq!(t.app.sat.comp.fc.duty_s, 59);

    t.app.sat_comp_queue_burst();
    for _ in 0..t.app.out.q.capacity() {
        t.app.out.push(RadioCmd::Counter(false));
    }
    assert!(t.app.sat_comp_take_tx().is_none(), "eviction must release the pending slot");
    assert!(!t.cmds().contains(&RadioCmd::SatComp(CMD_BURST_NOW)));
    t.app.sat_comp_queue_burst();
    assert!(t.app.sat_comp_take_tx().is_some());
    assert!(t.cmds().contains(&RadioCmd::SatComp(CMD_BURST_NOW)));
    t.app.hiram_sat_on_tx_done(true, false);
    t.app.hiram_sat_on_tx_done(true, false);
    assert_eq!(t.app.sat.comp.fc.duty_s, 60);
    assert!(!t.app.hiram_sat_rf_allowed());
    t.app.sat_comp_queue_burst();
    assert!(t.app.sat_comp_take_tx().is_none());
}

#[cfg(feature = "hiram-sat-flight")]
#[test]
fn flight_cancel_keeps_the_packet_slot_until_radio_replies() {
    use ferrite_core::hiram_sat::FlightState;
    let mut t = T::new();
    t.app.start_hiram_hub();
    t.wait(50); // first sensor sample after boot
    t.cmds();
    t.app.batt = 85;
    t.app.hiram_sat_uart_rx(&[10, 0, 1, 1, 1, 28, 0, 73]);
    t.app.sat.comp.fc.limits.rf_inhibit = false;
    t.app.sat.comp.fc.state = FlightState::Nominal;
    t.app.hiram_sat_beacon_now();
    assert!(t.app.sat_comp_take_tx().is_some());
    t.app.hiram_sat_kill_all_rf();
    assert!(!t.app.hiram_sat_rf_allowed());
    t.app.hiram_sat_beacon_now();
    assert!(t.app.sat_comp_take_tx().is_none());
    t.app.hiram_sat_on_tx_done(false, false);
    assert!(t.app.hiram_sat_rf_allowed());
    t.app.hiram_sat_beacon_now();
    assert!(t.app.sat_comp_take_tx().is_some());
}
