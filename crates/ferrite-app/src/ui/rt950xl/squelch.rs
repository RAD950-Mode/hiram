//! The squelch screen's drawing in Ferrite XL (`ui-rt950xl`): the RM-08's, in its 16 px text (the screen's own size from
//! `ferrite_ui::panel`), adjusted where the portrait screen needs it.

use crate::screens::squelch::*;
use ferrite_ui::fonts::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use crate::screens::parts;

/// The signal over the floor (SQL-12.2) on a line of its own.
pub(super) const TWO_LINES: bool = true;

/// [`Squelch`]'s drawing.
pub(super) fn render(this: Squelch, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let a = app.active;
    let sq = app.sq_level(a);
    let lv = cx.live.slots[a as usize];
    // On the short screen the level's digit beside its segments, and the rest DY higher.
    const DY: i32 = if w::SHORT { 66 } else { 0 };
    if w::SHORT && app.dirty(1, Mix::new().h(&a).h(&sq).get()) {
        short_level(lcd, a, sq);
    }
    if !w::SHORT && app.dirty(1, Mix::new().h(&a).h(&sq).get()) {
        w::badge(lcd, 8, 30, a, true, BG);
        w::field(lcd, 28, W - 40, 25, 47, 43, b"Squelch, active slot", const { &w::st(&BODY, SUB, BG, Align::Left) });
        ferrite_ui::canvas::banded(lcd, 0, 52, W, 104, BG, |lcd| {
            lcd.text4_rows(W / 2 - 20, 104, &[b'0' + sq], &DIG_46, TEXT, BG, 60, 106);
            // 0-9: the level's segments.
            for i in 0..10 {
                let c = if i < sq { BLUE } else { LINE };
                lcd.fill_r(W / 2 - 100 + i as i32 * 20, 122, 16, 10, 1, c);
            }
            w::field(lcd, 8, 50, 133, 155, 151, b"open", const { &w::st(&BODY, SUB, BG, Align::Left) });
            w::field(lcd, W - 68, 60, 133, 155, 151, b"tight", const { &w::st(&BODY, SUB, BG, Align::Right) });
        });
    }
    // The live signal: what the level lets through (SQL-7).
    let lit = w::meter_level(lv.rssi_raw); // SQL-12.1: the signal under the threshold too
    if app.dirty(2, Mix::new().h(&lit).h(&lv.squelch_open).h(&w::s_text(lv.rssi)).get()) {
        lcd.fill(0, 170 - DY, W, 1, LINE);
        let (t, c): (&[u8], u16) = if lv.squelch_open { (b"Open: you hear it", GREEN) } else { (b"Closed", SUB) };
        w::field(lcd, 8, W - 70, 175 - DY, 197 - DY, 193 - DY, t, &w::st(&BODY_B, c, BG, Align::Left));
        w::field(lcd, W - 60, 52, 175 - DY, 197 - DY, 193 - DY, w::s_text(lv.rssi).as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Right) });
        w::meter(lcd, W / 2 - 100, 204 - DY, None, lit, if lv.squelch_open { GREEN } else { DIM }, BG);
    }
    // SQL-12: the floor and how far the signal is above it
    let fl = this.floor_text(lv.rssi, lv.squelch_open);
    if app.dirty(4, Mix::new().h(&fl).get()) {
        // (the short screen's last two lines spread over the room under the meter)
        const FDY: i32 = if w::SHORT { 58 } else { 0 };
        // the floor, the signal over it on the line under it (both are 35 characters)
        let n = fl.as_bytes().iter().position(|&c| c == b',').unwrap_or(fl.len());
        let (a, b) = fl.as_bytes().split_at(n);
        w::field(lcd, 8, W - 16, 214 - FDY, 236 - FDY, 232 - FDY, a, const { &w::st(&BODY, SUB, BG, Align::Left) });
        w::field(lcd, 8, W - 16, 236 - FDY, 258 - FDY, 254 - FDY, b.strip_prefix(b", ").unwrap_or(b), const { &w::st(&BODY, SUB, BG, Align::Left) });
    }
    if app.dirty(3, 1) {
        let mut b = Buf::<40>::new();
        b.push(b"Per band: MENU 0 9 9 1");
        parts::wrap(lcd, 8, W - 16, if w::SHORT { 196 } else { 284 }, 19, 1, b.as_bytes(), &BODY, DIM, BG);
    }
}

/// The short screen's level: the slot and heading on top, the digit large at the left, the segments beside it with
/// "open" and "tight" under their ends.
#[inline(always)]
fn short_level(lcd: &mut impl Panel, a: u8, sq: u8) {
    const SX: i32 = W - 8 - 196; // the segments' left edge
    w::badge(lcd, 8, 26, a, true, BG);
    w::field(lcd, 28, W - 40, 24, 42, 37, b"Squelch, active slot", const { &w::st(&BODY, SUB, BG, Align::Left) });
    ferrite_ui::canvas::banded(lcd, 0, 46, W, 56, BG, |lcd| {
        lcd.text4_rows(30, 96, &[b'0' + sq], &DIG_46, TEXT, BG, 48, 98);
        for i in 0..10 {
            let c = if i < sq { BLUE } else { LINE };
            lcd.fill_r(SX + i as i32 * 20, 62, 16, 10, 1, c);
        }
        w::field(lcd, SX, 40, 78, 94, 90, b"open", const { &w::st(&BODY, SUB, BG, Align::Left) });
        w::field(lcd, W - 68, 60, 78, 94, 90, b"tight", const { &w::st(&BODY, SUB, BG, Align::Right) });
    });
}
