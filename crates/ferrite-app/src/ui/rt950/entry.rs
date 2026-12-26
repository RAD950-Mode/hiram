//! The entry screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::entry::*;
use crate::screens::forms::para;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::widgets as w;

/// Whether the hint bar has room for the fourth digit's range (VFO-21: "0-9 1290-1299 MHz").
pub(crate) const RANGE_HINT: bool = true;

/// [`Entry`]'s drawing.
pub(super) fn render(this: Entry, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let a = app.active;
    // What is typed, big, with a block cursor.
    if app.dirty(R_TOP, Mix::new().h(&a).h(&this.to).h(&this.typed()).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 21, 240, 92, BG, move |lcd| {
            w::badge(lcd, 8, 26, a, true, BG);
            let what = this.what();
            w::field(lcd, 28, 204, 24, 41, 37, what, const { &w::st(&UI_12, SUB, BG, Align::Left) });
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
            lcd.fill(0, 112, 240, 1, LINE);
        });
    }
    let Info { rows, note } = this.info(app, cx.store, cx.dev);
    for (i, (label, v, c)) in rows.iter().enumerate() {
        app.kv(lcd, i, 116 + 22 * i as i32, 22, &w::KV_STATUS, label, v.as_bytes(), *c, false);
    }
    if app.dirty(R_NOTE, Mix::new().h(&note).get()) {
        para(lcd, 8, 210, 224, 2, 17, note, &UI_12, AMBER, BG);
    }
    let tip = this.tip();
    if app.dirty(R_HELP, Mix::new().h(&tip.0).get()) {
        para(lcd, 8, 250, 224, 3, 15, crate::text::load(tip).as_bytes(), &UI_12, SUB, BG);
    }
}
