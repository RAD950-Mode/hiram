//! The entry screen's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's page in the 16 px text. Its rows take a
//! second line where a value doesn't fit beside its label ("Region not set"), and the tip moves up into the note's
//! lines while there is no note.

use crate::screens::entry::*;
use crate::screens::forms::para;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;

/// Whether the hint bar has room for the fourth digit's range (VFO-21: "0-9 1290-1299 MHz").
pub(crate) const RANGE_HINT: bool = false;

/// [`Entry`]'s drawing.
pub(super) fn render(this: Entry, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let a = app.active;
    // What is typed, big, with a block cursor.
    if app.dirty(R_TOP, Mix::new().h(&a).h(&this.to).h(&this.typed()).get()) {
        ferrite_ui::canvas::banded(lcd, 0, w::SBAR_H, W, LINE_Y + 2 - w::SBAR_H, BG, |lcd| {
            w::badge(lcd, 8, w::SBAR_H + 3, a, true, BG);
            // what is typed, on a second line where it needs one ("Channel frequency, MHz")
            let what = this.what();
            w::wrap(lcd, 30, W - 38, w::SBAR_H + 1, w::SBAR_H + 2 + 2 * BODY_STEP, w::SBAR_H + 18, BODY_STEP, what, &BODY, SUB, BG);
            // As home shows a frequency: MHz and three decimals big, the 10 Hz digits small, so the size never
            // changes while typing (a digit lands in the size it will have on the card).
            let t = this.typed();
            let cut = match t.iter().position(|&c| c == b'.') {
                Some(p) if this.freq_mode() => t.len().min(p + 4),
                _ => t.len(),
            };
            let x = {
                let _number = w::overlap_ok(); // one number in two sizes, as w::freq draws it
                let mut x = 8 + lcd.text4_rows(8, DIG_B, &t[..cut], &DIG_46, TEXT, BG, DIG_B - 48, DIG_B + 4);
                if cut < t.len() {
                    x += lcd.text4_rows(x, DIG_B, &t[cut..], &DIG_28, TEXT, BG, DIG_B - 48, DIG_B + 4);
                }
                x
            };
            lcd.fill(x + 3, DIG_B - 4, 16, 4, BLUE);
            lcd.fill(0, LINE_Y, W, 1, LINE);
        });
    }
    let Info { rows, note } = this.info(app, cx.store, cx.dev);
    // the rows from under the line, each on one line or two (its value under its label)
    let mut y = LINE_Y + 2;
    for (i, (label, v, c)) in rows.iter().enumerate() {
        let h = if label.is_empty() { 20 } else { crate::screens::xl::kv_row(lcd, y, 20, label, v.as_bytes(), *c, false) };
        if app.dirty(R_ROW + i, Mix::new().h(label).h(&v.as_bytes()).h(c).h(&y).get()) {
            if label.is_empty() {
                lcd.fill(0, y, W, h, BG);
            } else {
                crate::screens::xl::kv_row(lcd, y, 20, label, v.as_bytes(), *c, true);
            }
        }
        y += h;
    }
    // the note (amber), then the tip; with no note the tip takes its lines
    let tip = this.tip();
    let tip_y = if note.is_empty() { y + 2 } else { y + 2 + 2 * BODY_STEP };
    if app.dirty(R_NOTE, Mix::new().h(&note).h(&y).get()) {
        let lines = if note.is_empty() { 0 } else { 2 };
        lcd.fill(0, y, W, 2, BG);
        para(lcd, 8, y + 2, W - 16, lines, BODY_STEP, crate::screens::xl::wrap_prefix(note, &BODY, W - 16, lines), &BODY, AMBER, BG);
    }
    if app.dirty(R_HELP, Mix::new().h(&tip.0).h(&tip_y).get()) {
        let lines = (w::HINT_Y - 2 - tip_y) / BODY_STEP;
        let t = crate::text::load(tip);
        lcd.fill(0, tip_y, W, w::HINT_Y - tip_y, BG);
        para(lcd, 8, tip_y, W - 16, lines, BODY_STEP, crate::screens::xl::wrap_prefix(t.as_bytes(), &BODY, W - 16, lines), &BODY, SUB, BG);
    }
}

/// The typed digits' baseline and the line under them (the heading's two lines above).
const DIG_B: i32 = 108;
const LINE_Y: i32 = 113;
