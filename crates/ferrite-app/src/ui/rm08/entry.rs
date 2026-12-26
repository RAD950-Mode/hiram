//! The entry screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::entry::*;
use crate::screens::forms::para;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::widgets as w;

/// Whether the hint bar has room for the fourth digit's range (VFO-21: "0-9 1290-1299 MHz").
pub(crate) const RANGE_HINT: bool = true;

/// [`Entry`]'s drawing.
pub(super) fn render(this: Entry, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let a = app.active;
    // What is typed, big, with a block cursor.
    if app.dirty(R_TOP, Mix::new().h(&a).h(&this.to).h(&this.typed()).get()) {
        ferrite_ui::canvas::banded(lcd, 0, w::SBAR_H + 1, W, 113 - (w::SBAR_H + 1), BG, |lcd| { // (under the status bar's rule: 21 on the RT-950)
            w::badge(lcd, 8, 26, a, true, BG);
            let what = this.what();
            w::field(lcd, 28, W - 36, 24, 41, 37, what, const { &w::st(&BODY, SUB, BG, Align::Left) });
            // As home shows a frequency: MHz and three decimals big, the 10 Hz digits small, so the size never
            // changes while typing (a digit lands in the size it will have on the card).
            let t = this.typed();
            let cut = match t.iter().position(|&c| c == b'.') {
                Some(p) if this.freq_mode() => t.len().min(p + 4),
                _ => t.len(),
            };
            let x = {
                let _number = w::overlap_ok(); // one number in two sizes, as w::freq draws it
                let mut x = 8 + lcd.text4_rows(8, 96, &t[..cut], &DIG_46, TEXT, BG, 48, 100);
                if cut < t.len() {
                    x += lcd.text4_rows(x, 96, &t[cut..], &DIG_28, TEXT, BG, 48, 100);
                }
                x
            };
            lcd.fill(x + 3, 92, 16, 4, BLUE);
            lcd.fill(0, 112, W, 1, LINE);
        });
    }
    let Info { rows, note } = this.info(app, cx.store, cx.dev);
    if LARGE {
        // the RM-08's 16 px: the rows across the screen, the note (why not) on the line under them; the tip
        // (how typing goes) is left out: the hints name the keys
        // (21 px rows from 115: four and the note fit over the RM-08's 24 px hint bar)
        for (i, (label, v, c)) in rows.iter().enumerate() {
            let y = 115 + 21 * i as i32;
            if app.dirty(R_ROW + i, Mix::new().h(label).h(&v.as_bytes()).h(c).get()) {
                crate::screens::land::kv_in(lcd, 2, W - 4, y, 21, label, v.as_bytes(), *c, false);
            }
        }
        let y = 115 + 21 * rows.len() as i32;
        if y + 16 <= w::HINT_Y && app.dirty(R_HELP, Mix::new().h(&note).h(&y).get()) {
            w::field(lcd, 8, W - 16, y, w::HINT_Y, y + 13, w::fit(note, &BODY, W - 16), const { &w::st(&BODY, AMBER, BG, Align::Left) });
        }
        return;
    }
    if const { W > H } {
        // landscape: the rows at the left under the number, the note and the tip beside them
        const RX: i32 = 196;
        for (i, (label, v, c)) in rows.iter().enumerate() {
            let y = 116 + 22 * i as i32;
            if app.dirty(R_ROW + i, Mix::new().h(label).h(&v.as_bytes()).h(c).get()) {
                crate::screens::land::kv_in(lcd, 2, RX - 10, y, 22, label, v.as_bytes(), *c, false);
            }
        }
        let tip = this.tip();
        if app.dirty(R_HELP, Mix::new().h(&tip.0).h(&note).get()) {
            ferrite_ui::canvas::banded(lcd, RX, 114, W - RX, w::HINT_Y - 114, BG, |lcd| {
                let n = if note.is_empty() { 0 } else { para(lcd, RX, 118, W - 8 - RX, 3, 15, note, &BODY, AMBER, BG) };
                let y = 118 + 15 * n + if n > 0 { 4 } else { 0 };
                para(lcd, RX, y, W - 8 - RX, (w::HINT_Y - 2 - y) / 15, 15, crate::text::load(tip).as_bytes(), &BODY, SUB, BG);
            });
        }
        return;
    }
    for (i, (label, v, c)) in rows.iter().enumerate() {
        app.kv(lcd, i, 116 + 22 * i as i32, 22, &w::KV_STATUS, label, v.as_bytes(), *c, false);
    }
    if app.dirty(R_NOTE, Mix::new().h(&note).get()) {
        para(lcd, 8, (w::HINT_Y - 34).min(210), W - 16, 2, 17, note, &BODY, AMBER, BG);
    }
    let tip = this.tip();
    if app.dirty(R_HELP, Mix::new().h(&tip.0).get()) {
        para(lcd, 8, 250, W - 16, ((w::HINT_Y - 250) / 15).clamp(0, 3), 15, crate::text::load(tip).as_bytes(), &BODY, SUB, BG);
    }
}
