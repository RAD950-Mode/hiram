//! Home's tests of the RM-08's landscape rows (`ui-rm08`): run in this UI's build only (crate::tests's `ui` module, build.rs).

use super::*;
use ferrite_ui::gfx::{AMBER, DIM};
const W: i32 = ferrite_ui::panel::W;

/// HOME-11: after SLOT moves the large card, nothing of the old large card is left in the new gaps.
#[test]
fn slot_change_leaves_no_trace() {
    let mut t = T::new();
    let mut fb = FrameBuffer::new();
    t.render(&mut fb);
    t.render(&mut fb);
    t.tap(Key::Slot);
    t.render(&mut fb);
    // landscape: the rows keep their places; the line between A's and B's rows is a line, nothing else
    let y = crate::screens::home::layout_home::land::m_row(1) - 1;
    for x in 10..ferrite_ui::panel::W - 10 {
        assert_eq!(fb.at(x, y), ferrite_ui::gfx::LINE, "stale pixel at {x},{y} between A and B");
    }
}

/// HOME-4 on a landscape screen (the RM-08's mobile face): a row has mode over power at fixed places at its right,
/// and the tone and shift as one text at the second line's right, the shift last. Turning the tone off blanks the
/// tone and leaves the shift, mode and power as they were; simplex blanks the shift too.
#[test]
fn chip_places_never_move() {
    let mut t = T::new();
    let base = crate::slot::SlotCfg { tx_tone: 1000, offset: -60_000, ..DEFAULT_CFG };
    t.app.set_vfo(0, 14_652_000);
    t.app.set_vfo_cfg(0, base);
    let mut fb = FrameBuffer::new();
    t.render(&mut fb);
    let (t, fb) = (&mut t, &mut fb);
    use crate::screens::home::layout_home::land::{m_row, M_BASE, M_DIG_R, M_RIGHT};
    use ferrite_ui::assets::UI_18B;
    use ferrite_ui::gfx::{text4_width, BG};
    let y = m_row(0);
    let grab = |fb: &FrameBuffer, x: i32, wd: i32, y0: i32, y1: i32| (x..x + wd).flat_map(|x| (y0..y1).map(move |y| (x, y))).map(|(x, y)| fb.at(x, y)).collect::<Vec<_>>();
    let mut shift = ferrite_ui::text::Buf::<16>::new();
    crate::slot::shift_chip(&base, &mut shift);
    let sw = text4_width(shift.as_bytes(), &UI_18B);
    let (iy0, iy1) = (y + M_BASE.3 - 15, y + M_BASE.3 + 4);
    let col = |b: i32| (M_DIG_R + 4, M_RIGHT - M_DIG_R - 4, y + b - 15, y + b + 4);
    let (mx, mw, my0, my1) = col(M_BASE.1);
    let (px, pw, py0, py1) = col(M_BASE.2);
    let mode = grab(fb, mx, mw, my0, my1);
    let power = grab(fb, px, pw, py0, py1);
    let shift_px = grab(fb, M_RIGHT - sw, sw, iy0, iy1);
    let tone_x = M_RIGHT - sw - 2 - 7 * 11;
    let tone_area = |fb: &FrameBuffer| grab(fb, tone_x, 7 * 11, iy0, iy1);
    // the row's ground: the selected row's is lighter than the screen's (the RM-08's selection)
    let ground = fb.at(tone_x - 6, iy0 + 2);
    let _ = BG;
    assert!(tone_area(fb).iter().any(|&c| c != ground), "a tone shows");
    assert!(shift_px.iter().any(|&c| c != ground), "the shift shows");
    t.app.set_vfo_cfg(0, crate::slot::SlotCfg { tx_tone: 0, ..base });
    t.render(fb);
    assert!(tone_area(fb).iter().all(|&c| c == ground), "the tone's place is empty");
    assert_eq!(grab(fb, M_RIGHT - sw, sw, iy0, iy1), shift_px, "the shift stays at the right");
    assert_eq!(grab(fb, mx, mw, my0, my1), mode);
    assert_eq!(grab(fb, px, pw, py0, py1), power, "power never moves");
    t.app.set_vfo_cfg(0, crate::slot::SlotCfg { tx_tone: 0, offset: 0, ..base });
    t.render(fb);
    assert!(grab(fb, M_RIGHT - sw, sw, iy0, iy1).iter().all(|&c| c == ground), "nothing left of the shift");
    assert_eq!(grab(fb, px, pw, py0, py1), power);
    for s in ["NFM", "No TX", "STEREO"] {
        assert!(text4_width(s.as_bytes(), &ferrite_ui::assets::UI_16B) <= M_RIGHT - M_DIG_R - 2, "{s} fits");
    }
}

// ---- probes the shared tests ask of whichever UI this is (`ui::home::...`): this UI's own geometry ----

/// Pixels of `c` in the box.
fn px(fb: &FrameBuffer, x: i32, y: i32, w: i32, h: i32, c: u16) -> usize {
    (x..x + w).flat_map(|px| (y..y + h).map(move |py| (px, py))).filter(|&(px, py)| fb.at(px, py) == c).count()
}

/// Home with A receiving (tests.rs's screens_draw): A's row, its tab green with a green frame round the row, its RX
/// pill green, C's strip in the hint bar's place.
pub(crate) fn receiving_drawn(fb: &FrameBuffer) {
    // the RM-08's mobile face: A's row receiving, its tab green (not its blue) with a green frame round the row,
    // its RX pill green, C's strip in the hint bar's place
    use crate::screens::home::layout_home::land::{m_row, M_PILL};
    assert_eq!(fb.at(1, 80), GREEN);
    assert_eq!(fb.at(ferrite_ui::panel::W - 6, 80), GREEN, "the frame's right edge");
    assert_eq!(fb.at(160, m_row(0)), GREEN, "the frame's top");
    let y = m_row(0) + M_PILL.1;
    assert!(count_px(fb, y, y + M_PILL.2, |c| c == GREEN) > 300, "the RX pill green");
}

/// HOME-7 on the mobile face: a reading redraws A's RX pill and its meter's changed segments only; a new frequency A's row only; a still screen draws
/// nothing.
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
    // the RM-08's mobile face: the reading is on A's RX pill and its meter (the segments that changed), each its own
    // box; a new frequency redraws A's row
        use crate::screens::home::layout_home::land::{m_row, M_METER, M_PILL, M_ROW};
        let y = m_row(0);
        let pill = |r: &(i32, i32, i32, i32)| r.1 >= y + M_PILL.1 && r.3 < y + M_PILL.1 + M_PILL.2 && r.0 >= M_PILL.0;
        let meter = |r: &(i32, i32, i32, i32)| r.1 >= y + M_METER.1 && r.3 < y + M_METER.1 + 8 && r.0 >= M_METER.0 && r.2 < M_METER.0 + ferrite_ui::widgets::METER_W;
        assert!(lcd.1.iter().any(pill) && lcd.1.iter().any(meter), "both follow the reading: {:?}", lcd.1);
        assert!(lcd.1.iter().all(|r| pill(r) || meter(r)), "the pill and the meter only: {:?}", lcd.1);
        // -100 to -90 dBm: 3 segments, not the whole meter
        assert!(lcd.2 <= ((ferrite_ui::panel::W - 8 - M_PILL.0) * M_PILL.2 + 3 * 8 * 8) as u64, "{} px", lcd.2);
        lcd.1.clear();
        lcd.2 = 0;
        t.tap(Key::Up);
        t.app.render(&mut lcd, &t.live, &dev, &store());
        assert!(lcd.1.iter().all(|r| r.1 >= y && r.3 <= y + M_ROW), "A's row only: {:?}", lcd.1);
}

/// Where a tone hint shows on home (tests/tonehint.rs): single + scope's header rows; the mobile face's second line,
/// at its right.
pub(crate) fn hint_area(layout: u8) -> (core::ops::Range<i32>, i32) {
    if layout == 1 {
        return (20..46, ferrite_ui::panel::W - 94);
    }
    let y = crate::screens::home::layout_home::land::m_row(0) + crate::screens::home::layout_home::land::M_BASE.3;
    (y - 15..y + 4, ferrite_ui::panel::W / 2)
}

/// HOME-15.2 on the RM-08's mobile face (A off, B active): A's row dim (its frequency, no mode or power, "* turns it
/// back on" at the second line's right), B's row as before; A active, its letter still dim; on again, a normal row.
pub(in crate::tests) fn off_slot_drawn(t: &mut T, fb: &mut FrameBuffer) {
    use crate::screens::home::layout_home::land::{m_row, M_BASE, M_DIG_R, M_ROW};
    use ferrite_ui::gfx::TEXT;
    let y = m_row(0);
    assert!(px(fb, 40, y + 10, M_DIG_R - 40, 50, DIM) > 300, "the frequency dim");
    assert_eq!(px(fb, 40, y + 10, M_DIG_R - 40, 50, TEXT), 0, "nothing bright");
    let hint = (W / 2..W - 8).flat_map(|x| (y + M_BASE.3 - 15..y + M_BASE.3 + 4).map(move |yy| (x, yy))).filter(|&(x, yy)| fb.at(x, yy) != BG).count();
    assert!(hint > 150, "the hint at the right: {hint}");
    assert_eq!(fb.at(1, m_row(1) + 40), AMBER, "B's row as before, selected (B's colour)");
    // A active: its row still dim, the selection bar blue
    t.tap(Key::Slot);
    t.wait(3500);
    t.render(fb);
    assert!(px(fb, 40, y + 10, M_DIG_R - 40, 50, DIM) > 300, "still dim");
    assert_eq!(fb.at(1, y + 40), BLUE);
    // on again: a normal row
    t.tap(Key::Star);
    t.wait(3500);
    t.render(fb);
    assert!(px(fb, 40, y + 10, M_DIG_R - 40, M_ROW - 50, DIM) < 50, "bright again");
}

/// HOME-15.3 on the mobile face (tests/slot_off.rs; active or not): the RX pill green at the top right, Muted in
/// amber at the second line's right; the selection bar blue on the active row only.
pub(in crate::tests) fn muted_rx_drawn(t: &mut T, fb: &mut FrameBuffer) {
    // the mobile face (active or not): the RX pill green at the top right, Muted in amber at the second line's
    // right; the selection bar blue on the active row only
    use crate::screens::home::layout_home::land::{m_row, M_BASE, M_PILL};
    for active in [0, 1] {
        if active == 1 {
            t.tap(Key::Slot);
            t.wait(3500);
            t.render(fb);
        }
        let y = m_row(0);
        assert!(px(fb, M_PILL.0, y + M_PILL.1, W - 8 - M_PILL.0, M_PILL.2, GREEN) > 200, "the RX pill");
        assert_eq!(px(fb, M_PILL.0, y + M_PILL.1, W - 8 - M_PILL.0, M_PILL.2, AMBER), 0);
        assert!(px(fb, W / 2, y + M_BASE.3 - 15, W / 2 - 8, 19, AMBER) > 20, "Muted at the right");
        assert_eq!(fb.at(1, y + 40) == BLUE, active == 0);
    }
}

/// A pixel of A's receiving frame (tests/radio_activity.rs): its right edge just inside the bezel.
pub(crate) fn a_border_px(fb: &FrameBuffer) -> u16 {
    use crate::screens::home::layout_home::land::{M_ROW, M_TOP};
    let y = M_TOP + M_ROW / 2;
    fb.px[(y * ferrite_ui::panel::W + ferrite_ui::panel::W - 6) as usize]
}

/// HOME-19 on the activity layout (screens/home/home_place_tests.rs): whether its cards show a channel's place;
/// (the RM-08's activity cards, under its landscape rows).
pub(crate) const PLACE_ON_ACTIVITY: bool = true;

/// APRS-21 on the compact APRS card (tests/aprs_card.rs): whether "APRS first" fits beside "APRS Mode" and the muted
/// state (Ferrite XL's 16 px header: it doesn't, and the state wins, as APRS-21 says).
pub(crate) const PRIO_BESIDE_MUTED: bool = true;

/// Home's scope strip's rows on the single + scope layout (tests/radio_activity.rs: the bars wait for input).
pub(crate) const STRIP_ROWS: core::ops::Range<i32> = 148..182;

/// The compact APRS card's bottom right, where the beacon's countdown is (tests/aprs_card.rs): x, y below the card's
/// top, width, height.
pub(crate) const COUNTDOWN_AT: (i32, i32, i32, i32) = (140, 51, 86, 15);
