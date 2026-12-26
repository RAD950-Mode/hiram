//! A VFO's mode per band (VFO-1.1, ferrite#460): ◀▶ and typed entry bring back the mode last used on a band, on
//! that VFO, as they bring back its frequency; a band not left yet comes up in its region default. The step too
//! (VFO-1.2, ferrite#650), kept until power off.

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

fn step(t: &T) -> &'static str {
    crate::slot::STEPS[t.app.slots[0].cfg.step as usize].1
}

/// VFO-1.2 (ferrite#650): 8.33 kHz picked on the airband (MENU 6) survives ◀▶ to 2 m and back, and a frequency
/// typed on 2 m then on the airband; 2 m keeps its own step meanwhile, and a band not left yet has its default.
#[test]
fn vfo_step_comes_back_per_band() {
    let mut t = T::new();
    t.app.set_region(Some(Region::Canada), false);
    t.tap(Key::Left);
    assert_eq!((band(&t), step(&t)), (BAND_AIR, "25 kHz"), "the airband's default");
    t.tap(Key::Menu);
    t.tap(Key::Digit(6));
    for _ in 0..3 {
        t.knob(-1);
    }
    t.tap(Key::Menu);
    t.hold(Key::Exit);
    assert_eq!(step(&t), "8.33 kHz", "picked on MENU 6");
    t.tap(Key::Right);
    assert_eq!((band(&t), step(&t)), (BAND_VHF, "5 kHz"), "2 m: Canada's default");
    t.tap(Key::Left);
    assert_eq!((band(&t), step(&t)), (BAND_AIR, "8.33 kHz"), "back on the airband: the step picked there");
    // a frequency typed on another band, then back on the airband (VFO-11)
    for k in [1u8, 4, 6] {
        t.tap(Key::Digit(k));
    }
    t.tap(Key::Star);
    for k in [5u8, 2, 0] {
        t.tap(Key::Digit(k));
    }
    assert_eq!((band(&t), step(&t)), (BAND_VHF, "5 kHz"));
    for k in [1u8, 1, 8] {
        t.tap(Key::Digit(k));
    }
    t.tap(Key::Star);
    for k in [0u8, 0, 0] {
        t.tap(Key::Digit(k));
    }
    assert_eq!((band(&t), step(&t)), (BAND_AIR, "8.33 kHz"), "typed: the step picked there");
    t.tap(Key::Right);
    t.tap(Key::Right);
    assert_eq!((band(&t), step(&t)), (MARINE, "25 kHz"), "marine, not left yet: its default");
}

/// VFO-1.2: the kept steps aren't saved (no room in the settings record); the band the VFO is on keeps its step,
/// as it always has, and the others come back on their defaults.
#[test]
fn vfo_steps_kept_until_power_off() {
    let mut t = T::new();
    t.app.slots[0].keep_step(BAND_AIR, crate::slot::STEP_833);
    let mut v = V(Vec::new());
    t.app.save_state(&mut v);
    let mut u = T::new();
    u.app.restore_state(&mut SliceSource(&v.0), &store());
    assert_eq!(u.app.slots[0].steps, crate::MODES_UNSET);
}

/// VFO-14, VFO-21, NAV-2: home tunes 18 MHz and up, and never where no chip receives: ◀▶'s HF band is above 18 MHz,
/// also with a place below it kept by an older release; the knob stops at 18 MHz and steps over 630-756 MHz.
#[test]
fn home_never_leaves_what_it_receives() {
    use ferrite_core::freq::{mhz, receivable};
    let mut t = T::new();
    t.app.slots[0].mem[0] = mhz(7) + 10_000;
    for _ in 0..2 * crate::slot::BANDS.len() {
        t.tap(Key::Left);
        assert!(receivable(t.app.slots[0].vfo), "{}", t.app.slots[0].vfo);
    }
    for (from, d, want) in [(mhz(18), -1, mhz(18)), (mhz(630), 1, mhz(756)), (mhz(756), -1, mhz(630)), (mhz(1300), 1, mhz(1300))] {
        t.app.set_vfo(0, from);
        t.knob(d);
        assert_eq!(t.app.slots[0].vfo, want, "{from} {d}");
    }
}
