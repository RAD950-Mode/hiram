//! Smart beacon's page (APRS-24.2, MENU 0 5 6 6): the preset round its four, a value changed makes it Custom from
//! the preset's values, and the menu row's value, knob and reset.

use super::*;
use crate::aprs::{SB_CUSTOM, SB_PRESETS};
use ferrite_ui::text::Buf;

fn open() -> T {
    let mut t = T::ready();
    t.open(Dest::SmartBeacon);
    assert_eq!(t.name(), "Smart beacon");
    t
}

/// APRS-24.2: Walking by default with its values shown; OK and the knob step the preset; a value changed on
/// Driving makes Custom from Driving's values; the preset back to Driving keeps the Custom values for later.
#[test]
fn presets_and_values() {
    let mut t = open();
    t.shows("Walking");
    t.shows("10 km/h");
    t.shows("3 min");
    t.shows("28°");
    // (the RM-08's six rows: Turn slope and Turn time are below them)
    if !ferrite_ui::fonts::LARGE {
        t.shows("255");
    }
    t.tap(Key::Menu);
    assert_eq!(t.app.aprs_cfg().sb_preset, 1, "OK: Cycling");
    t.knob(1);
    assert_eq!(t.app.aprs_cfg().sb_preset, 2, "the knob: Driving");
    t.shows("100 km/h");
    if !ferrite_ui::fonts::LARGE {
        t.shows("410");
    }
    // Fast speed (row 3) down one step: Custom, from Driving's values
    t.tap(Key::Down);
    t.tap(Key::Down);
    t.tap(Key::Down);
    t.knob(-1);
    let c = *t.app.aprs_cfg();
    let mut want = SB_PRESETS[2];
    want[2] = 95;
    assert_eq!((c.sb_preset, c.sb), (SB_CUSTOM, want));
    t.shows("Custom");
    t.shows("95 km/h");
    // the slow speed stays under the fast: the fast speed down to 5 pulls the slow one (8) down with it
    t.knob(-30);
    assert_eq!((t.app.aprs_cfg().sb[0], t.app.aprs_cfg().sb[2]), (4, 5));
    // Driving again, then Custom: the Custom values were kept
    crate::screens::groups::change(&mut t.app, &[5, 6, 6], -1);
    assert_eq!(t.app.aprs_cfg().sb_preset, 2);
    assert_eq!(t.app.aprs_cfg().smart_beacon().fast_speed, 100);
    crate::screens::groups::change(&mut t.app, &[5, 6, 6], 1);
    assert_eq!(t.app.aprs_cfg().smart_beacon().fast_speed, 5);
    t.tap(Key::Exit);
    assert_ne!(t.name(), "Smart beacon");
}

/// APRS-24.2: the menu row shows the preset (the dot when it isn't Walking), and # sets Walking again.
#[test]
fn menu_row() {
    let mut t = T::ready();
    let mut b = Buf::<24>::new();
    crate::screens::groups::change(&mut t.app, &[5, 6, 6], 2);
    assert!(crate::screens::groups::wired(&t.app, &t.dev, &[5, 6, 6], &mut b) == Some(true));
    assert_eq!(b.as_bytes(), b"Driving");
    crate::screens::groups::reset(&mut t.app, &[5, 6, 6]);
    assert_eq!(t.app.aprs_cfg().sb_preset, 0);
}
