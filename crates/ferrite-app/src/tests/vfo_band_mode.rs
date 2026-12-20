//! A VFO's mode per band (VFO-1.1, ferrite#460): ◀▶ and typed entry bring back the mode last used on a band, on
//! that VFO, as they bring back its frequency; a band not left yet comes up in its region default.

use super::*;
use crate::persist::{Sink, SliceSource};
use crate::slot::{band_near, BAND_AIR, BAND_VHF, NAM};
use ferrite_core::txplan::Region;
use std::vec::Vec;

const FM: u8 = 0;
const NFM: u8 = 1;
const MARINE: usize = 4;

fn band(t: &T) -> usize {
    band_near(t.app.slots[0].vfo)
}

fn mode(t: &T) -> u8 {
    t.app.slots[0].cfg.mode
}

/// VFO-1.1: FM picked on 2 m (the UK's default is NFM) survives ◀▶ away and back; the airband still comes up NAM
/// (VFO-4.2) and a band not left yet in the region's default; the narrow filter follows each mode (VFO-20).
#[test]
fn vfo_mode_comes_back_per_band() {
    let mut t = T::new();
    t.app.set_region(Some(Region::Uk), false);
    assert_eq!((band(&t), mode(&t)), (BAND_VHF, NFM), "the UK's 2 m default");
    t.app.slots[0].cfg.mode = FM;
    t.app.slots[0].cfg.narrow = false;
    t.tap(Key::Left);
    assert_eq!((band(&t), mode(&t)), (BAND_AIR, NAM), "the airband's own default (VFO-4.2)");
    t.tap(Key::Right);
    assert_eq!((band(&t), mode(&t)), (BAND_VHF, FM), "2 m: FM again, not the region's NFM");
    assert!(!t.app.slots[0].cfg.narrow, "the wide filter with it");
    t.tap(Key::Right);
    assert_eq!((band(&t), mode(&t)), (MARINE, NFM), "marine, not left yet: the region default");
    assert!(t.app.slots[0].cfg.narrow);
    t.tap(Key::Left);
    t.tap(Key::Left);
    assert_eq!((band(&t), mode(&t)), (BAND_AIR, NAM), "the airband kept its NAM");
    // Typed entry (VFO-11) from the airband to 2 m brings FM back too
    for d in [1, 4, 5, 5, 0, 0] {
        t.tap(Key::Digit(d)); // a whole frequency: in without OK (VFO-17)
    }
    assert_eq!((band(&t), mode(&t)), (BAND_VHF, FM));
    // The other VFOs keep their own
    assert_eq!(t.app.slots[1].modes, crate::MODES_UNSET);
}

/// VFO-1.1: a region change makes an FM band's remembered FM or NFM follow the new region (SETUP-7), as the band the
/// VFO is on does; an AM pick stays.
#[test]
fn region_change_resets_fm_modes_kept() {
    let mut t = T::new();
    t.app.set_region(Some(Region::Us), false);
    t.app.slots[0].keep_mode(MARINE, FM);
    t.app.slots[0].keep_mode(BAND_AIR, 2);
    t.app.set_region(Some(Region::Uk), false);
    assert_eq!(t.app.slots[0].kept_mode(MARINE), crate::MODE_UNSET);
    assert_eq!(t.app.slots[0].kept_mode(BAND_AIR), 2);
    assert_eq!(t.app.slots[0].kept_mode(BAND_VHF), crate::MODE_UNSET, "the others untouched");
}

struct V(Vec<u8>);
impl Sink for V {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

/// VFO-1.1: the modes per band survive a power cycle; a record from before 0.9.17 (no modes after the slots) still
/// loads its slots, and every band comes up in its region default.
#[test]
fn vfo_band_modes_saved_and_old_record_loads() {
    let mut t = T::new();
    t.app.slots[0].keep_mode(BAND_VHF, FM);
    t.app.slots[2].keep_mode(MARINE, NFM);
    t.app.slots[1].vfo = 44_600_000;
    let mut v = V(Vec::new());
    t.app.save_state(&mut v);
    let mut u = T::new();
    u.app.restore_state(&mut SliceSource(&v.0), &store());
    assert_eq!(u.app.slots[0].modes, t.app.slots[0].modes);
    assert_eq!(u.app.slots[2].kept_mode(MARINE), NFM);
    // Before 0.9.17: the record ended after the slots
    let old = &v.0[..v.0.len() - SLOTS * 4];
    let mut w = T::new();
    w.app.restore_state(&mut SliceSource(old), &store());
    assert_eq!(w.app.slots[1].vfo, 44_600_000, "the slots still load");
    for s in &w.app.slots {
        assert_eq!(s.modes, crate::MODES_UNSET, "no modes: the region defaults");
    }
}
