//! Quick settings (MENU-1): on a broadcast slot (FM's rows), on a channel, a heard tone, and the hints.

use super::*;
use ferrite_core::freq::mhz;

fn row(t: &T) -> u8 {
    match t.screen() {
        Screen::Quick(q) => q.row,
        s => panic!("not quick settings: {}", s.name()),
    }
}

/// BCR-28: on a slot in the broadcast band, quick settings are FM's: the frequency and "Broadcast FM" at the
/// top, its four options then More; \u{25c0}\u{25b6}, the knob and OK change one; 0 or OK on More go on.
#[test]
fn broadcast_rows() {
    let mut t = T::ready();
    t.app.set_vfo(0, mhz(100) + 50_000);
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(t.name(), "Quick");
    assert_eq!(t.screen().mockup(), Some("MenuQuick.png"));
    t.shows("100.5 MHz");
    t.shows("Broadcast FM");
    t.shows("Radio monitor");
    if ferrite_ui::panel::W < ferrite_ui::panel::H {
        t.shows("More"); // (the RM-08's menus: five rows at a time, More the sixth)
    }
    t.reads("hints \"^v\" \"Move\" \"OK\" \"Open\" \"BACK\" \"Back\"");
    let step = t.app.set.fm_step;
    t.tap(Key::Right);
    assert_ne!(t.app.set.fm_step, step);
    t.tap(Key::Down);
    t.reads("hints \"^v\" \"Move\" \"Knob\" \"Change\" \"BACK\" \"Back\"");
    t.knob(1);
    t.tap(Key::Menu);
    t.tap(Key::Up);
    t.tap(Key::Up); // wraps to More
    assert_eq!(row(&t), 5);
    t.shows_start("Every setting, by group.");
    t.knob(1); // nothing on More
    t.tap(Key::Digit(2));
    assert_eq!(row(&t), 1);
    t.tap(Key::Slot); // nothing
    t.tap(Key::Exit);
    assert_eq!(t.screen(), Screen::Home);
    t.tap(Key::Menu);
    t.tap(Key::Digit(0));
    assert_eq!(t.name(), Dest::Advanced.name());
}

/// MENU-1: on a channel the head names it; MENU 8 there edits the channel; on a VFO it saves one.
#[test]
fn channel_row() {
    let mut t = T::ready();
    let a = t.app.active;
    t.app.set_channel(a, 0, 0, &t.s);
    t.wait(100);
    t.tap(Key::Menu);
    let num = t.app.slot(a).ch.unwrap().num;
    let mut l = ferrite_ui::text::Buf::<32>::new();
    crate::slot::chan_label(num, &mut l);
    t.shows(&String::from_utf8_lossy(l.as_bytes()));
    t.tap(Key::Digit(8));
    t.tap(Key::Menu);
    assert!(matches!(t.screen(), Screen::ChEdit(_)), "{}", t.name());
    let mut t = T::ready();
    t.tap(Key::Menu);
    t.tap(Key::Digit(8));
    t.tap(Key::Menu);
    assert!(matches!(t.screen(), Screen::Save(_)), "{}", t.name());
}

/// MENU-22, TSRCH-16: after a change the hint bar offers Undo; on Advanced, Open; with a tone heard, the Tones
/// row says it and OK uses it.
#[test]
fn hints_and_heard_tone() {
    let mut t = T::ready();
    t.tap(Key::Menu);
    t.knob(1); // the squelch, one up
    t.reads("hints \"Knob\" \"Change\" \"*\" \"Undo\" \"BACK\" \"Back\"");
    t.tap(Key::Star);
    t.app.undo = None;
    t.tap(Key::Digit(1));
    t.tap(Key::Up); // wraps to the tenth: Advanced
    assert_eq!(row(&t), 9);
    t.reads("hints \"^v\" \"Move\" \"OK\" \"Open\" \"BACK\" \"Back\"");
    let a = t.app.active as usize;
    t.live.slots[a].heard_tone = 885; // the Radio task heard 88.5 on the slot
    t.tap(Key::Digit(4)); // Tones
    assert_eq!(row(&t), 3);
    t.shows("heard 88.5");
    t.reads("hints \"^v\" \"Move\" \"OK\" \"Use heard\" \"BACK\" \"Back\"");
}

/// VFO-4.1: the Mode editor shows each mode with its width (FM 25 kHz, NFM 12.5 kHz, WFM broadcast; AM alone), so
/// FM and NFM read apart; the heading's default stays the name. Each fits the value's 16 bytes.
#[test]
fn mode_editor_shows_widths() {
    use crate::screens::value::mode_width;
    for m in crate::slot::MODES {
        assert!(m.len() + mode_width(m.as_bytes()).len() <= 16, "{m} fits");
    }
    let mut t = T::new();
    t.tap(Key::Menu);
    t.tap(Key::Digit(3)); // Mode highlighted
    t.tap(Key::Menu); // its editor
    assert_eq!(t.name(), "Value editor");
    t.shows("FM \u{b7} 25 kHz");
    t.shows("default NFM \u{b7} VFO"); // the name alone in the heading
    t.knob(1);
    t.shows("NFM \u{b7} 12.5 kHz");
    t.knob(1);
    t.shows("AM");
    t.knob(1);
    t.shows("NAM \u{b7} 8.33 kHz"); // VFO-4.1, VFO-4.2
    t.knob(1);
    t.shows("WFM \u{b7} broadcast");
}

/// MENU-1: the RT-950 Pro's quick settings have 9 Battery Save; the RM-08 (a mobile on 13.8 V, no receiver sleep)
/// has no such row: 1-8 and 0 More keep their numbers, 9 does nothing, ▲▼ step past the gap, nine rows drawn.
#[test]
fn battery_save_row_per_radio() {
    let mut t = T::ready();
    t.tap(Key::Menu);
    t.tap(Key::Digit(8));
    assert_eq!(row(&t), 7, "8 Channel");
    t.tap(Key::Down);
    let rm08 = crate::NO_BSAVE;
    assert_eq!(row(&t), if rm08 { 9 } else { 8 }, "below Channel: More on the RM-08, Battery Save on the RT-950");
    t.tap(Key::Up);
    assert_eq!(row(&t), 7, "back up to Channel");
    t.tap(Key::Digit(9));
    assert_eq!(row(&t), if rm08 { 7 } else { 8 }, "9: nothing on the RM-08");
    let rows = t.readback().iter().filter(|l| l.starts_with("row ")).count();
    assert_eq!(rows, if rm08 { 9 } else { 10 }, "the rows read back");
    if rm08 {
        t.hides("Battery Save");
    } else {
        t.shows("Battery Save");
    }
    t.shows("More");
}

/// The RM-08 has no Battery Save: off from the start, its receivers never told to sleep, 0 7 7 1 greyed with
/// why, and a change (the menu's, the link's) refused; the RT-950 Pro starts on Level 1.
#[test]
fn battery_save_by_radio() {
    let mut t = T::ready();
    let none = ferrite_core::model::MODEL.id == 2;
    assert_eq!(t.app.bsave, if none { 0 } else { 1 });
    assert_eq!(crate::screens::groups::greyed(&t.app, &[7, 7, 1]), none.then_some("RT-950 only"));
    assert_eq!(t.app.greyed(crate::slot::Item::BatterySave), none.then_some("RT-950 only"));
    let _ = t.cmds();
    crate::screens::groups::change(&mut t.app, &[7, 7, 1], 1);
    assert_eq!(t.app.bsave, if none { 0 } else { 2 });
    let sleep = t.cmds().into_iter().any(|c| matches!(c, RadioCmd::BatterySave(l) if l != ferrite_core::rxsleep::Level::Off));
    assert_eq!(sleep, !none, "the receivers told to sleep only where there is Battery Save");
}
