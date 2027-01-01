//! The satellite list written again (Console, `sat del`) with an alarm set or a pass page open: both name their
//! satellite by its place in the list, which another satellite may have afterwards.

use super::*;
use crate::screens::sat::SatScr;
use ferrite_core::msg::RadioCmd;
use ferrite_core::sat::data::Live;
use ferrite_core::sat::look::Observer;
use ferrite_core::sat::pass::Pass;
use ferrite_core::sat::{Sat, SatSource};
use std::cell::{Cell, RefCell};

const HERE: (i32, i32, i32) = (454_000_000, -757_000_000, 70);

/// A list that can change, as the store's.
struct Listed(RefCell<std::vec::Vec<Sat>>, Cell<u32>);

struct Ref(&'static Listed);

impl SatSource for Ref {
    fn count(&self) -> u8 {
        self.0 .0.borrow().len() as u8
    }
    fn get(&self, i: u8) -> Option<Sat> {
        self.0 .0.borrow().get(i as usize).copied()
    }
    fn version(&self) -> u32 {
        self.0 .1.get()
    }
}

impl Listed {
    fn set(&self, v: &[Sat]) {
        *self.0.borrow_mut() = v.to_vec();
        self.1.set(self.1.get() + 1);
    }
}

/// SO-50 (place 1 of the sample) on a pass over 30 degrees, and the list it is in.
fn so50() -> (T, Pass, &'static Listed) {
    let list: &'static Listed = std::boxed::Box::leak(std::boxed::Box::new(Listed(RefCell::new(crate::sat::sample().to_vec()), Cell::new(1))));
    let mut d = Live::new(Ref(list));
    use ferrite_core::sat::data::SatData;
    d.tick(Some(crate::sat::SIM_T0), Some(Observer::new(HERE.0, HERE.1, HERE.2)), true, u32::MAX);
    let p = (0..d.passes()).filter_map(|i| d.pass(i)).find(|p| p.sat == 1 && p.max_el > 30).expect("a high pass");
    let mut t = T::new();
    t.app.set.backlight = 0;
    t.app.set.region = 1;
    t.app.set.extend_tx = true;
    t.app.radio.tx_built = true;
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(Ref(list)))));
    (t, p, list)
}

/// SAT-12, SAT-21: an alarm set on SO-50 is SO-50's after Console wrote the list again with another satellite
/// before it, and after a list without it for a moment. It named, and opened, the satellite now in its place.
#[test]
fn an_alarm_keeps_its_satellite() {
    let (mut t, p, list) = so50();
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 3600)), Some(HERE));
    t.wait(200);
    t.app.sat_set_alarm(p, 2);
    t.wait(200);
    let s = crate::sat::sample();
    list.set(&[]);
    t.wait(200);
    assert_eq!(t.app.sat_mark(), 0, "the list cleared: no alarm on nothing");
    list.set(&[s[3], s[2], s[0]]);
    t.wait(200);
    assert_eq!(t.app.sat_data().alarm(), None, "not another satellite's");
    list.set(&[s[3], s[2], s[0], s[1]]);
    t.wait(1000);
    assert_eq!(t.app.sat_data().alarm().map(|a| a.sat), Some(3));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos - 299)), Some(HERE));
    t.wait(300);
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes().starts_with(b"SO-50 5 min")), "{:?}", t.app.toast.map(|x| x.head));
}

/// SAT-3, SAT-10, SAT-21: a pass page open while the list is written again stays on its satellite: the downlink
/// tuned and the uplink keyed are SO-50's, never the ones of the satellite now in its place; with SO-50 gone from
/// the list PTT keys nothing.
#[test]
fn an_open_pass_keeps_its_satellite() {
    let (mut t, p, list) = so50();
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(p.aos + 120)), Some(HERE));
    t.open(crate::screens::nav::Dest::Satellites);
    t.wait(3000);
    t.app.sat.cur = Some(p);
    t.app.screen = Screen::Sat(SatScr::pass_of(&p));
    t.wait(1100);
    let _ = t.cmds();
    let st = store();
    let s = crate::sat::sample();
    let ptt = |t: &mut T| {
        t.app.key_down(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &st);
        let c = t.cmds();
        t.app.key_up(Key::Ptt(ferrite_core::keys::PTT_A), t.t, &st);
        t.wait(300);
        t.cmds();
        c.iter().find_map(|c| if let RadioCmd::TxPlan { tx, .. } = c { Some(*tx) } else { None })
    };
    // TEVEL2-4 (145.970 up) in its place, SO-50 last
    list.set(&[s[0], s[3], s[1]]);
    assert_eq!(ptt(&mut t), None, "before the page has seen it");
    t.wait(3000);
    assert!(matches!(t.app.screen(), Screen::Sat(x) if x.sat == 2 && x.on_pass()), "{:?}", t.app.screen());
    let c = t.cmds();
    assert!(c.iter().all(|c| !matches!(c, RadioCmd::SatRx(f) if f.abs_diff(43_679_500) > 1_200)), "only 436.795: {c:?}");
    let up = ptt(&mut t).expect("keyed");
    assert!(up.abs_diff(14_585_000) < 400, "145.850: {up}");
    // gone
    list.set(&[s[0], s[3]]);
    t.wait(3000);
    assert_eq!(ptt(&mut t), None);
    // and back (Console clears the list first)
    list.set(&s);
    t.wait(3000);
    assert!(ptt(&mut t).is_some_and(|f| f.abs_diff(14_585_000) < 400));
}
