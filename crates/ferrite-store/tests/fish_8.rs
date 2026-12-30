//! Satellite choices (SAT-2, SAT-8, SAT-22) looked at while others wait to be written, and with the flash busy.

use ferrite_app::data::{Data, NoData, Op};
use ferrite_core::sat::data::Prefs;
use ferrite_core::sat::{Kind, Sat, SatSource, Status, Transponder, TPS};
use ferrite_store::sats::StoreSats;
use ferrite_store::sim::SimFlash;
use ferrite_store::{FlashStore, Nor, NorError};
use std::cell::Cell;
use std::rc::Rc;

/// [`SimFlash`] whose reads fail while the count is in the range (the radio's chip, busy too long).
struct Busy {
    f: SimFlash,
    /// Reads so far, and the ones that fail.
    n: Rc<Cell<u32>>,
    fail: Rc<Cell<(u32, u32)>>,
}

impl Nor for Busy {
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> ferrite_store::Result {
        self.n.set(self.n.get() + 1);
        let (a, b) = self.fail.get();
        if (a..b).contains(&self.n.get()) {
            return Err(NorError);
        }
        self.f.read(addr, buf)
    }
    fn start_program(&mut self, addr: u32, data: &[u8]) -> ferrite_store::Result {
        self.f.start_program(addr, data)
    }
    fn start_erase(&mut self, addr: u32) -> ferrite_store::Result {
        self.f.start_erase(addr)
    }
    fn busy(&mut self) -> ferrite_store::Result<bool> {
        self.f.busy()
    }
    fn pause() {}
    async fn pause_async() {}
}

type Store = FlashStore<Busy, NoData>;

/// A store on simulated flash, with what the chip was told to do.
type Mounted = (Store, Rc<Cell<u32>>, Rc<Cell<(u32, u32)>>);
fn mount(f: SimFlash) -> Mounted {
    let (n, fail) = (Rc::new(Cell::new(0)), Rc::new(Cell::new((0, 0))));
    (FlashStore::mount(Busy { f, n: n.clone(), fail: fail.clone() }, NoData), n, fail)
}

fn sat(id: u32) -> Sat {
    let mut tps = [Transponder::default(); TPS];
    tps[0] = Transponder { up: 14_585_000, down: 43_679_500, tone: 670, arm: 744, kind: Kind::Voice };
    tps[1] = Transponder { up: 14_599_000, down: 43_780_000, tone: 670, arm: 0, kind: Kind::Voice };
    let el = ferrite_core::sat::Elements { epoch: 846_000_000, incl: 645_527_000, ecc: 68_979, n: 1_483_296_838, ..Default::default() };
    Sat { id, name: *b"SAT\0\0\0\0\0\0\0\0\0\0\0\0\0", status: Status::Active, el, tps, ntp: 2, flags: 0 }
}

fn three() -> Mounted {
    let (s, n, fail) = mount(SimFlash::new());
    for k in 0..3u8 {
        assert!(s.sat_stage(&sat(100 + k as u32)) && s.request(Op::PutSat(k)));
        assert!(s.sat_rec(k).is_some());
    }
    (s, n, fail)
}

/// SAT-8, SAT-22: a choice just made is there when another satellite was looked at within the 2 s before it is
/// written. It read as before the change, and the next change started from that: the first was lost.
#[test]
fn a_choice_waiting_to_be_written_is_seen() {
    let (s, ..) = three();
    let src = StoreSats(&s);
    let p = Prefs { trim: 30, tp: 1, ..Default::default() };
    src.set_prefs(0, p);
    assert_eq!(src.prefs(1), None, "another satellite's page");
    assert_eq!(src.prefs(0), Some(p), "and back");
}

/// SAT-22: choices that can't be read for a moment (the flash busy) aren't taken for none: the satellite went back
/// to its first transponder, so another uplink, and stayed there.
#[test]
fn a_busy_flash_is_not_no_choices() {
    let (s, n, fail) = three();
    let p = Prefs { tp: 1, power: 2, ..Default::default() };
    assert!(s.request(Op::SatPrefs(100, p)));
    let src = StoreSats(&s);
    src.prefs(1);
    // (the satellite's record reads, then its choices fail)
    fail.set((n.get() + 2, n.get() + 3));
    assert_eq!(src.prefs(0), None, "not known now");
    assert_eq!(src.prefs(0), Some(p), "read again once the flash answers");
}

/// SAT-2: the full log of choices rewritten while a read fails: every satellite keeps its choices, whichever read.
#[test]
fn a_full_log_rewritten_with_a_failed_read_keeps_every_choice() {
    let p = Prefs { tp: 1, trim: 50, ..Default::default() };
    let (s, ..) = three();
    assert!(s.request(Op::SatPrefs(101, p)) && s.request(Op::SatPrefs(102, p)));
    for i in 0..60 {
        assert!(s.request(Op::SatPrefs(100, Prefs { trim: i, ..Default::default() })));
    }
    let full = s.into_parts().0.f;
    let mut k = 1;
    loop {
        let (s, n, fail) = mount(full.clone());
        let from = n.get() + k;
        fail.set((from, from + 1));
        s.request(Op::SatPrefs(100, Prefs { trim: 400, ..Default::default() }));
        let done = n.get() < from;
        let (s, ..) = mount(s.into_parts().0.f);
        for i in [1, 2] {
            assert_eq!(StoreSats(&s).prefs(i), Some(p), "satellite {i}, read {k} failed");
        }
        if done {
            assert!(k > 60);
            return;
        }
        k += 1;
    }
}
