//! Bugs found by reading (Dec 29, 2026): the crossband repeater on a slot APRS holds or that is off, PTT on the
//! refused screen over a satellite pass, and the GPS satellites' bars as their number changes.

use super::*;
use crate::aprs::APRS_SLOT;
use crate::data::{Data, Fix, Sat};
use crate::sat::SAT_SLOT;
use crate::screens::nav::Dest;
use crate::screens::sat::SatScr;
use crate::screens::xb;
use ferrite_core::keys::PTT_A;
use ferrite_core::sat::data::{Live, SatData};
use ferrite_core::sat::look::Observer;
use ferrite_core::txplan::{Refusal, Region};

/// The start page of a repeater between A (UHF) and C (2 m), its checks all passing.
fn xb_a_and_c() -> T {
    let mut t = T::new();
    t.app.set.backlight = 0;
    t.app.radio.tx_built = true;
    t.app.set_region(Some(Region::Us), false);
    for (s, f) in [(0, 44_600_000), (APRS_SLOT, 14_694_000)] {
        let sl = &mut t.app.slots[s as usize];
        (sl.vfo, sl.vfo_mode, sl.cfg) = (f, true, DEFAULT_CFG);
    }
    t.app.set.xb.flags &= !ferrite_core::msg::XbCfg::ID;
    (t.app.set.xb.side1, t.app.set.xb.side2) = (0, APRS_SLOT);
    t
}

fn start(t: &mut T) -> Option<std::string::String> {
    t.app.open(Dest::Crossband);
    t.cmds();
    t.tap(Key::Hash);
    let on = t.cmds().iter().any(|c| matches!(c, RadioCmd::Crossband(Some(_))));
    assert_eq!(on, xb::running(&t.app));
    (!on).then(|| std::string::String::from_utf8_lossy(t.app.toast.expect("the reason").body.as_bytes()).into_owned())
}

/// XB-2, XB-13, APRS-19: while APRS mode (or KISS, Pager) holds slot C, C is tuned to the APRS frequency, so a
/// repeater with C as a side would put every pass's voice on it while its page shows C's own frequency: # refuses,
/// saying what holds C, in each direction.
#[test]
fn crossband_never_repeats_onto_the_aprs_frequency() {
    assert_eq!(start(&mut xb_a_and_c()), None, "C free: it starts");
    for dir in 0..3 {
        for pager in [false, true] {
            let mut t = xb_a_and_c();
            t.app.set.xb.set_dir(dir);
            t.app.set_aprs_select(if pager { 4 } else { 2 });
            t.wait(100);
            assert!(t.app.aprs_slot(APRS_SLOT));
            let want = if pager { "Slot C held by Pager" } else { "Slot C held by APRS mode" };
            assert_eq!(start(&mut t).as_deref(), Some(want), "direction {dir}: the radio has C on {}", t.app.tuned_freq(APRS_SLOT));
        }
    }
}

/// XB-13: APRS taking C while the repeater runs on it (the link can turn it on) stops the repeater before C is
/// retuned, so no pass goes out on the APRS frequency; one without C carries on.
#[test]
fn aprs_taking_c_stops_a_repeater_on_c() {
    for c in [true, false] {
        let mut t = xb_a_and_c();
        if !c {
            let sl = &mut t.app.slots[1];
            (sl.vfo, sl.vfo_mode, sl.cfg) = (14_652_000, true, DEFAULT_CFG);
            t.app.set.xb.side2 = 1;
        }
        assert_eq!(start(&mut t), None);
        t.app.set_aprs_mode(true);
        let cmds = t.cmds();
        let off = cmds.iter().position(|x| matches!(x, RadioCmd::Crossband(None)));
        let tuned = cmds.iter().position(|x| matches!(x, RadioCmd::TuneSlot { slot: APRS_SLOT, .. })).expect("C retuned");
        assert_eq!(off.is_some_and(|o| o < tuned), c, "{cmds:?}");
        assert_eq!(xb::running(&t.app), !c);
    }
}

/// HOME-15.4: an off slot doesn't transmit: # refuses a repeater with one as a side.
#[test]
fn crossband_refuses_an_off_slot() {
    for side in [0, APRS_SLOT] {
        let mut t = xb_a_and_c();
        crate::screens::home::set_quiet(&mut t.app, side, 2);
        assert_eq!(start(&mut t).as_deref(), Some(if side == 0 { "Slot A is off" } else { "Slot C is off" }));
    }
}

/// A satellite's pass page: the sample's `sat` overhead, its transponder `tp`.
pub(super) fn pass(sat: u8, tp: u8) -> T {
    let here = (454_000_000, -757_000_000, 70);
    let sats = || crate::sat::SimSats::new(crate::sat::sample());
    let mut d = Live::new(sats());
    d.tick(Some(crate::sat::SIM_T0), Some(Observer::new(here.0, here.1, here.2)), true, u32::MAX);
    let p = (0..d.passes()).filter_map(|i| d.pass(i)).find(|p| p.sat == sat && p.max_el > 30).expect("a high pass");
    let mut t = T::new();
    t.app.set.backlight = 0;
    t.app.set.extend_tx = true;
    t.app.radio.tx_built = true;
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(sats()))));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + 60)), Some(here));
    t.app.open(Dest::Satellites);
    t.wait(3000);
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    if tp != 0 {
        t.tap(Key::Digit(tp));
        t.wait(200);
    }
    t.cmds();
    t
}

fn press_ptt(t: &mut T) -> std::vec::Vec<RadioCmd> {
    t.app.key_down(Key::Ptt(PTT_A), t.t, &store());
    t.wait(100);
    t.cmds()
}

fn let_go(t: &mut T) {
    t.app.key_up(Key::Ptt(PTT_A), t.t, &store());
    t.wait(100);
}

/// SAT-10.1, TX-20: PTT again on the refused screen over a pass tries the satellite's uplink again: it used to drop
/// the pass, go home and plan slot B's frequency.
#[test]
fn ptt_again_after_a_satellite_refusal_keys_the_uplink() {
    let mut t = pass(1, 0);
    t.app.radio.batt_cut = true;
    press_ptt(&mut t);
    assert!(matches!(t.app.screen(), Screen::TxRefused(r) if r.why == Refusal::Battery && r.slot == SAT_SLOT));
    let_go(&mut t);
    t.app.radio.batt_cut = false;
    let now = t.t;
    assert_eq!(t.app.remote_key(ferrite_core::link::key::ACTIVE, crate::remote::BY_CABLE, now, &store()), Err("satellites: PTT on the radio"), "LINK-20.16");
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::Transmit { on: true, .. })));
    let c = press_ptt(&mut t);
    let tx = c.iter().find_map(|c| if let RadioCmd::TxPlan { tx, .. } = c { Some(*tx) } else { None }).expect("keyed");
    assert!(tx.abs_diff(14_585_000) < 1_000, "SO-50's uplink, not slot B's {}: {tx}", t.app.slots[1].freq());
    assert!(c.contains(&RadioCmd::Transmit { slot: SAT_SLOT, on: true }), "{c:?}");
    assert!(matches!(t.app.screen(), Screen::Sat(_)), "still on the pass: {}", t.app.screen().name());
    let_go(&mut t);
    assert!(t.cmds().contains(&RadioCmd::Transmit { slot: SAT_SLOT, on: false }));
}

/// SAT-13: PTT on a receive-only transponder (the ISS's SSTV) is refused each time, the pass still open under it.
#[test]
fn ptt_on_a_receive_only_satellite_keeps_the_pass() {
    let mut t = pass(0, 5);
    for n in 0..3 {
        let c = press_ptt(&mut t);
        assert!(!c.iter().any(|c| matches!(c, RadioCmd::TxPlan { .. } | RadioCmd::Transmit { on: true, .. })), "press {n}: {c:?}");
        assert!(matches!(t.app.screen(), Screen::TxRefused(r) if r.slot == SAT_SLOT), "press {n}: {}", t.app.screen().name());
        let_go(&mut t);
    }
    t.tap(Key::Exit);
    assert!(matches!(t.app.screen(), Screen::Sat(_)), "BACK: the pass, not {}", t.app.screen().name());
}

/// TX-20: a refusal over a pass gives the satellite's reason: its uplink out of the band plan, not slot B's
/// frequency, and a receive-only transponder isn't "below 18 MHz". The readback's slot isn't HF's.
#[test]
fn a_satellite_refusal_says_the_satellites_reason() {
    use ferrite_core::freq::mhz;
    let words = |t: &mut T| {
        struct W(std::string::String);
        impl ferrite_ui::panel::Panel for W {
            fn window(&mut self, _: i32, _: i32, _: i32, _: i32) {}
            fn push(&mut self, _: u16, _: u32) {}
            fn push_buf(&mut self, _: &[u16]) {}
            fn text_hint(&mut self, _: i32, _: i32, _: i32, _: i32, s: &[u8]) {
                self.0.push_str(&std::string::String::from_utf8_lossy(s));
                self.0.push(' ');
            }
            fn offscreen(&self) -> bool {
                true
            }
            fn text_only(&self) -> bool {
                true
            }
        }
        let mut p = W(Default::default());
        t.app.render_texts(&mut p, &t.live, &Device::default(), &store());
        p.0
    };
    let mut t = pass(0, 5);
    press_ptt(&mut t);
    let w = words(&mut t);
    assert!(w.contains("receive only") && !w.contains("18 MHz"), "{w}");
    let mut t = pass(1, 0);
    t.app.slots[1].vfo = mhz(300);
    t.app.slots[1].vfo_mode = true;
    crate::screens::transmit::refuse(&mut t.app, SAT_SLOT, Refusal::NotCalibrated);
    let w = words(&mut t);
    assert!(w.contains("145.8") && !w.contains("300.000"), "{w}");
    let (st, dev) = (store(), Device::default());
    let mut l = crate::term::cmd::Line::new();
    for i in 0.. {
        if !crate::uistate::line(&t.app, &st, &dev, &t.live, i, &mut l) {
            break;
        }
        assert!(!std::string::String::from_utf8_lossy(l.as_bytes()).contains("slot=HF"));
    }
}

/// `0` satellites in view.
struct Sky(u8);

impl Data for Sky {
    fn sats(&self) -> u8 {
        self.0
    }
    fn sat(&self, i: u8) -> Option<Sat> {
        Some(Sat { prn: 88 + i, snr: 48, used: true, beidou: false, elev: 40, azim: i as u16 * 30, placed: true })
    }
}

/// GPS-18, DISP-31: the number of satellites in view changing leaves nothing of the wider row of bars at its right.
#[test]
fn the_satellite_bars_leave_nothing_when_their_number_changes() {
    let draw = |ns: &[u8]| {
        let mut t = T::new();
        let mut fb = FrameBuffer::new();
        ferrite_ui::gfx::Gfx::fill(&mut fb, 0, 0, ferrite_ui::panel::W, ferrite_ui::panel::H, BG); // as a page opens
        for &n in ns {
            crate::screens::gps::satellites(&mut t.app, &mut fb, &Sky(n), None::<Fix>);
        }
        fb
    };
    for a in 1..=12u8 {
        for b in [a.max(2) - 1, a.min(11) + 1] {
            let (got, want) = (draw(&[a, b]), draw(&[b]));
            let bad = (0..ferrite_ui::panel::H).flat_map(|y| (0..ferrite_ui::panel::W).map(move |x| (x, y))).find(|&(x, y)| got.at(x, y) != want.at(x, y));
            assert_eq!(bad, None, "{a} then {b}: a pixel of the old bars");
        }
    }
}
