//! Home's cov tests of the RM-08's rows and drive view (`ui-rm08`): run in this UI's build only (screens::cov's `ui` module, build.rs).

use super::*;
use crate::screens::home::layout_home::drive::{CARD_H, ROW_Y};
use crate::screens::Screen;
use ferrite_core::keys::Key;
use ferrite_ui::gfx::GREEN;
use ferrite_ui::panel::W;
use std::string::String;

/// Pixels of `c` in the drive view's card (under the status bar, above the row).
fn card_px(t: &T, c: u16) -> usize {
    t.px(ferrite_ui::widgets::SBAR_H + 2, ROW_Y - 2, c)
}

/// HOME-20.1: the drive view while moving is the big card, green all over while the active slot receives, the surface
/// again when it goes idle. (cov/drive.rs: when it comes and goes.)
#[test]
fn drive_view_card_shows_receive() {
    let mut t = T::new();
    crate::screens::cov::drive::speed(&mut t, 50);
    t.wait(6000);
    assert!(t.app.drive_view());
    assert_eq!(t.screen(), Screen::Home);
    let a = t.app.active as usize;
    t.live.slots[a].squelch_open = true;
    t.live.slots[a].rssi = -73;
    t.wait(300);
    assert!(card_px(&t, GREEN) > (W * CARD_H / 2) as usize, "the card green all over: {}", card_px(&t, GREEN));
    t.shows("RX");
    t.live.slots[a].squelch_open = false;
    t.wait(300);
    assert_eq!(card_px(&t, GREEN), 0, "idle: the card back to the surface");
}

/// The drive view draws its parts: the active slot's name or frequency, the row's, the strip; nothing under the hint
/// bar but the hint bar (the clip check: nothing cut off); the quick menu over it and gone leaves it as it was.
#[test]
fn drive_view_draws_home() {
    let mut t = T::new();
    t.app.set.set_drive(crate::drive::ALWAYS);
    t.wait(200);
    let texts = t.texts();
    assert!(t.app.drive_view());
    for s in 0..3u8 {
        let f = ferrite_ui::widgets::freq3(t.app.tuned_freq(s));
        let name = t.app.card_name(s, &t.live, &t.s);
        let shown = if name.is_empty() { String::from_utf8_lossy(f.as_bytes()).into_owned() } else { String::from_utf8_lossy(name.as_bytes()).into_owned() };
        assert!(texts.contains(shown.split('.').next().unwrap()), "slot {s}: {shown:?} not drawn:\n{texts}");
    }
    // the row is the other of A and B, the strip C: the row's letter at the row's place
    assert!(t.px(ROW_Y, ROW_Y + 52, ferrite_ui::widgets::slot_colour(crate::screens::home::layout_home::drive::row_slot(t.app.active))) > 0);
    // the quick menu over it and gone (HOME-17): the drive view drawn again where the box was
    let before = t.fb.rgb();
    t.hold(Key::Star);
    assert!(t.app.qmenu.is_some(), "hold * on home: the quick menu, as ever");
    t.tap(Key::Exit);
    t.wait(300);
    assert!(t.app.qmenu.is_none());
    assert!(t.fb.rgb() == before, "home as it was before the box");
}

// ---- probes the shared cov tests ask of whichever UI this is (`ui::home::...`) ----

/// Where the held peak's meter sits (cov/home.rs's peak tests): the single layout's under its settings (the mobile
/// face has no bars: its reading is on the pill). Its left and top.
pub(crate) fn meter_at(_layout: u8, _active: u8) -> (i32, i32) {
    crate::screens::home::layout_home::land::SINGLE_METER
}

/// HOME-4.1 (cov/home.rs's scanning card): whether a compact card scanning shows its last hit (its row).
pub(crate) const LAST_HIT_ON_COMPACT: bool = true;

/// The held peak's meter's segment pitch (cov/home.rs's peak tests): its segments `pitch` px apart.
pub(crate) fn meter_pitch(_layout: u8) -> i32 {
    10
}

/// Whether a VFO's header too long beside the state drops its "VFO · " (cov/fm.rs: a broadcast slot's programme type).
pub(crate) const HEAD_DROPS_VFO: bool = false;
