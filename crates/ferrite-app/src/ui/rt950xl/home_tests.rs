//! Home's tests of Ferrite XL's cards (`ui-rt950xl`): run in this UI's build only (crate::tests's `ui` module, build.rs).

use super::*;
use crate::screens::home::slot_rect as card;
use ferrite_ui::gfx::{AMBER, DIM, SUB, SURFACE};

/// HOME-11: the slots stay stacked A, B, C; SLOT only moves which one is large, in its own place. HOME-12: they
/// fill the content area, 5 px clear above the hint bar as below the status bar.
#[test]
fn slots_stay_in_order() {
    use crate::screens::home::layout_home::card;
    for active in 0..3u8 {
        let (ya, _) = card(0, active);
        let (yb, _) = card(1, active);
        let (yc, hc) = card(2, active);
        assert!(ya < yb && yb < yc, "A above B above C");
        assert_eq!(ya, ferrite_ui::widgets::SBAR_H + 5);
        assert!(yc + hc <= ferrite_ui::widgets::HINT_Y - 4, "fits above the hint bar");
        assert_eq!(card(active, active).1, 123);
    }
    // (XL's taller bars: the cards 7 px shorter in all than the RT-950's)
    assert_eq!(card(1, 1), (95 + ferrite_ui::widgets::TOP_DY, 123));
    assert!(card(2, 2).0 + card(2, 2).1 == ferrite_ui::widgets::HINT_Y - 5, "5 px clear above the hint bar, as below the status bar");
}


/// HOME-11: after SLOT moves the large card, nothing of the old large card is left in the new gaps.
#[test]
fn slot_change_leaves_no_trace() {
    let mut t = T::new();
    let mut fb = FrameBuffer::new();
    t.render(&mut fb);
    t.render(&mut fb);
    // A is large (25..149). After SLOT, B is large: A shrinks to 25..92 and the gap 92..98 must be background.
    t.tap(Key::Slot);
    t.render(&mut fb);
    let card = |s, a| crate::screens::home::layout_home::card(s, a);
    let (ya, ha) = card(0, 1);
    let (yb, _) = card(1, 1);
    let gap = ya + ha + 1..yb - 1;
    for y in gap {
        for x in 10..ferrite_ui::panel::W - 10 {
            assert_eq!(fb.at(x, y), BG, "stale pixel at {x},{y} between A and B");
        }
    }
}

/// HOME-4: the big card's chips sit in fixed slots. Turning the tone off empties its slot and leaves every pixel of
/// the mode, shift and power slots as it was; a shorter shift leaves nothing behind.
#[test]
#[ignore = "Ferrite XL to do: its chip slots are the 12 px ones (NFM at 16 px is wider than the mode slot)"]
fn chip_slots_never_move() {
    use ferrite_ui::gfx::SURFACE;
    use ferrite_ui::widgets::{SLOT_MODE, SLOT_POWER, SLOT_SHIFT, SLOT_TONE};
    let mut t = T::new();
    let base = crate::slot::SlotCfg { tx_tone: 1000, offset: -60_000, ..DEFAULT_CFG };
    t.app.set_vfo(0, 14_652_000);
    t.app.set_vfo_cfg(0, base);
    let mut fb = FrameBuffer::new();
    t.render(&mut fb);
    let (y, _) = crate::screens::home::layout_home::card(0, 0);
    let cy = y + crate::screens::home::layout_home::CHIP_Y;
    let grab = |fb: &FrameBuffer, (x, w): (i32, i32)| (x..x + w).flat_map(|x| (cy..cy + 17).map(move |y| (x, y))).map(|(x, y)| fb.at(x, y)).collect::<Vec<_>>();
    let (mode, shift, power) = (grab(&fb, SLOT_MODE), grab(&fb, SLOT_SHIFT), grab(&fb, SLOT_POWER));
    assert!(grab(&fb, SLOT_TONE).iter().any(|&c| c != SURFACE), "a tone shows");
    // Tone off: its slot is blank, the others untouched.
    t.app.set_vfo_cfg(0, crate::slot::SlotCfg { tx_tone: 0, ..base });
    t.render(&mut fb);
    assert!(grab(&fb, SLOT_TONE).iter().all(|&c| c == SURFACE), "the tone slot is empty");
    assert_eq!(grab(&fb, SLOT_MODE), mode);
    assert_eq!(grab(&fb, SLOT_SHIFT), shift);
    assert_eq!(grab(&fb, SLOT_POWER), power, "power never moves");
    // Simplex: the shift slot empties too; power still where it was.
    t.app.set_vfo_cfg(0, crate::slot::SlotCfg { tx_tone: 0, offset: 0, ..base });
    t.render(&mut fb);
    assert!(grab(&fb, SLOT_SHIFT).iter().all(|&c| c == SURFACE));
    assert_eq!(grab(&fb, SLOT_POWER), power);
    // The widest text each slot shows fits it.
    use ferrite_ui::fonts::BODY;
    use ferrite_ui::gfx::text4_width;
    for (s, (_, w)) in [("NFM", SLOT_MODE), ("T 254.1", SLOT_TONE), ("R-12.5M", SLOT_SHIFT), ("R SPLIT", SLOT_SHIFT), ("No TX", SLOT_POWER)] {
        assert!(text4_width(s.as_bytes(), &BODY) <= w - 4, "{s} fits its slot");
    }
    assert!(SLOT_POWER.0 + SLOT_POWER.1 == 226 && SLOT_SHIFT.0 + SLOT_SHIFT.1 < SLOT_POWER.0);
}

// ---- probes the shared tests ask of whichever UI this is (`ui::home::...`): this UI's own geometry ----

/// Pixels of `c` in the box.
fn px(fb: &FrameBuffer, x: i32, y: i32, w: i32, h: i32, c: u16) -> usize {
    (x..x + w).flat_map(|px| (y..y + h).map(move |py| (px, py))).filter(|&(px, py)| fb.at(px, py) == c).count()
}

/// Home with A receiving (tests.rs's screens_draw): a blue-bordered big card, its meter lit green.
pub(crate) fn receiving_drawn(fb: &FrameBuffer) {
    assert_eq!(fb.at(6, 80), BLUE);
    assert!(count_px(fb, 134, 142, |c| c == GREEN) > 100, "meter lit green");
}

/// HOME-7: a meter change redraws the meter, not the frequency; a still screen draws nothing.
#[test]
fn redraws_only_what_changed() {
    struct Count(FrameBuffer, Vec<(i32, i32, i32, i32)>, u64);
    impl Panel for Count {
        fn window(&mut self, a: i32, b: i32, c: i32, d: i32) {
            self.1.push((a, b, c, d));
            self.0.window(a, b, c, d)
        }
        fn push(&mut self, c: u16, n: u32) {
            self.2 += n as u64;
            self.0.push(c, n)
        }
        fn push_buf(&mut self, p: &[u16]) {
            self.2 += p.len() as u64;
            self.0.push_buf(p)
        }
    }
    let mut t = T::new();
    let mut lcd = Count(FrameBuffer::new(), Vec::new(), 0);
    let dev = Device { clock_min: Some(600), ..Default::default() };
    t.live.slots[0] = SlotLive { freq: t.freq(), squelch_open: true, carrier: true, rssi: -100, ..Default::default() };
    t.app.render(&mut lcd, &t.live, &dev, &store());
    lcd.1.clear();
    lcd.2 = 0;
    t.app.render(&mut lcd, &t.live, &dev, &store());
    assert_eq!(lcd.2, 0, "nothing changed, nothing drawn");
    t.live.slots[0].rssi = -90;
    t.app.render(&mut lcd, &t.live, &dev, &store());
    assert!(lcd.2 > 0 && lcd.2 < 1500, "meter only: {} px", lcd.2);
    assert!(lcd.1.iter().all(|r| r.1 >= 110), "nothing above the meter row: {:?}", lcd.1);
    lcd.1.clear();
    lcd.2 = 0;
    t.tap(Key::Up);
    t.app.render(&mut lcd, &t.live, &dev, &store());
    assert!(lcd.1.iter().all(|r| r.1 >= 50 && r.3 <= 115), "frequency only: {:?}", lcd.1);
}

/// Where a tone hint shows on home (tests/tonehint.rs): rows and the left edge, in every layout the state's corner
/// at the top right.
pub(crate) fn hint_area(_layout: u8) -> (core::ops::Range<i32>, i32) {
    (20..80, ferrite_ui::panel::W - 94)
}

/// HOME-15.2 on the cards (tests/slot_off.rs, A off, B active): A's small card powered down (no surface, a dashed
/// dim outline, OFF, the hint, Off in the header), B's as before; A active, the large card dashed blue; on again, a
/// normal card.
pub(in crate::tests) fn off_slot_drawn(t: &mut T, fb: &mut FrameBuffer) {
    let (y, h) = card(0, 1);
    // (the text's blended edges can land on the surface's colour: a few dozen pixels, of some 14,000)
    assert!(px(fb, 8, y + 2, 224, h - 4, SURFACE) < 200, "no surface");
    let top = px(fb, 6, y, 228, 1, DIM);
    assert!(top > 80 && top < 180, "a dashed top edge: {top}");
    let side = px(fb, 6, y + 3, 1, h - 6, DIM) as i32;
    assert!(side > 20 && side < h - 6, "a dashed side: {side}");
    assert!(px(fb, 90, y + 22, 60, 30, DIM) > 60, "OFF");
    let hint = (40..200).flat_map(|x| (y + 47..y + 64).map(move |yy| (x, yy))).filter(|&(x, yy)| fb.at(x, yy) != BG).count();
    assert!(hint > 150, "the hint under it: {hint}");
    assert!(px(fb, 190, y + 5, 36, 17, SUB) > 10, "Off at the header's right");
    assert_eq!(fb.at(6, card(1, 1).0 + 40), BLUE, "B's card as before");
    // A active: the large card, the outline blue
    t.tap(Key::Slot);
    t.tap(Key::Slot);
    t.wait(3500);
    t.render(fb);
    let (y, h) = card(0, 0);
    assert_eq!(h, card(1, 1).1, "the large card's size");
    assert!(px(fb, 8, y + 2, 224, h - 4, SURFACE) < 200);
    let top = px(fb, 6, y, 228, 1, BLUE);
    assert!(top > 80 && top < 180, "dashed blue: {top}");
    assert!(px(fb, 70, y + 40, 100, 40, DIM) > 80, "OFF, larger");
    // on again: a normal card
    t.tap(Key::Star);
    t.wait(3500);
    t.render(fb);
    assert!(px(fb, 8, y + 30, 224, 20, SURFACE) > 1000, "the surface back");
    assert_eq!(fb.at(6, y + 40), BLUE);
}

/// HOME-15.3 on the cards (tests/slot_off.rs): the large card's RX tag with Muted left of it, the small card's bold RX
/// with Muted left of it and a green border.
pub(in crate::tests) fn muted_rx_drawn(t: &mut T, fb: &mut FrameBuffer) {
    // the large card: the tag at the right, Muted left of it, the active card's blue border
    let (y, _) = card(0, 0);
    assert!(px(fb, 196, y + 7, 30, 16, GREEN) > 20, "the RX tag");
    assert_eq!(px(fb, 196, y + 7, 30, 16, AMBER), 0);
    assert!(px(fb, 140, y + 7, 54, 17, AMBER) > 20, "Muted left of it");
    assert_eq!(fb.at(6, y + 40), BLUE);
    // the small card: bold RX, Muted left of it, a green border
    t.tap(Key::Slot);
    t.wait(3500);
    t.render(fb);
    let (y, _) = card(0, 1);
    assert!(px(fb, 206, y + 5, 20, 17, GREEN) > 10, "RX");
    assert_eq!(px(fb, 206, y + 5, 20, 17, AMBER), 0);
    assert!(px(fb, 150, y + 5, 54, 17, AMBER) > 15, "Muted left of it");
    assert_eq!(fb.at(6, y + 30), GREEN, "the receive border");
}

/// A pixel of A's card border (tests/radio_activity.rs; A a small card while C is active).
pub(crate) fn a_border_px(fb: &FrameBuffer) -> u16 {
    let (y, h) = crate::screens::home::slot_rect(0, 2);
    fb.px[((y + h / 2) * ferrite_ui::panel::W + 6) as usize]
}

/// HOME-19 on the activity layout (screens/home/home_place_tests.rs): whether its cards show a channel's place;
/// Ferrite XL's 16 px value line has no room for it beside the tone and the power: HOME-19's "where it fits".
pub(crate) const PLACE_ON_ACTIVITY: bool = false;

/// APRS-21 on the compact APRS card (tests/aprs_card.rs): whether "APRS first" fits beside "APRS Mode" and the muted
/// state (Ferrite XL's 16 px header: it doesn't, and the state wins, as APRS-21 says).
pub(crate) const PRIO_BESIDE_MUTED: bool = false;

/// Home's scope strip's rows on the single + scope layout (tests/radio_activity.rs: the bars wait for input).
pub(crate) const STRIP_ROWS: core::ops::Range<i32> = 211..233;

/// The compact APRS card's bottom right, where the beacon's countdown is (tests/aprs_card.rs): x, y below the card's
/// top, width, height.
pub(crate) const COUNTDOWN_AT: (i32, i32, i32, i32) = (100, 42, 126, 20);
