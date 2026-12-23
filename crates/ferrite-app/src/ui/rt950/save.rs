//! The save screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::save::*;
use crate::screens::forms::para;
use crate::screens::Cx;
use crate::chan::{ChannelStore, MAX_CHANNELS};
use crate::slot::{chan_label, offset_text, tone_text};
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};

/// [`Save`]'s drawing.
pub(super) fn render(this: Save, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let s = this.ready(app, cx.store);
    let f = s.freq_of(app);
    if app.dirty(R_TOP, Mix::new().h(&s.kind).h(&f).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 21, 240, 72, BG, move |lcd| {
            let head: &[u8] = match s.kind {
                Kind::Repeater => b"Add a repeater",
                Kind::Hf => b"Save this HF frequency",
                Kind::Vfo => b"Save this VFO as a channel",
            };
            w::field(lcd, 8, 224, 24, 41, 37, head, const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
            w::freq(lcd, 8, 232, 84, f, &DIG_46, &DIG_28, TEXT, SUB, BG);
            lcd.fill(0, 92, 240, 1, LINE);
        });
    }
    for (i, &r) in s.rows().iter().enumerate() {
        let mut v = Buf::<32>::new();
        match r {
            F::Freq => v.set(w::freq3(s.freq).as_bytes()),
            F::Shift => {
                let mut b = Buf::<16>::new();
                offset_text(s.offset, true, &mut b);
                v.set(if b.is_empty() { b"Simplex" } else { b.as_bytes() });
            }
            F::Tone => {
                let mut b = Buf::<16>::new();
                tone_text(s.tone, &mut b);
                v.set(if b.is_empty() { b"Off" } else { b.as_bytes() });
            }
            F::Name => v.set(if app.text.is_empty() { b"(none)" } else { app.text.as_bytes() }),
            F::Number if s.num < MAX_CHANNELS => chan_label(s.num, &mut v),
            F::Number => v.set(b"none free"),
            F::Zone => v.set(cx.store.zone_label(s.zone, b"None", b"?").as_bytes()),
            F::Save => v.set(b">"),
        }
        let row = Row { num: None, name: r.label().as_bytes(), value: v.as_bytes(), dot: false, selected: i as u8 == s.row, grey: false };
        app.list_row(lcd, i, 96 + 24 * i as i32, 24, &row);
    }
    let why = s.refuse(app);
    let tip = match s.at() {
        F::Name => txt!("OK: type the name. It can stay empty.", rm08 = "Push or MENU: type the name. It can stay empty."),
        F::Freq => txt!("OK: type it. The shift follows the band.", rm08 = "Push or MENU: type it. Shift follows the band."),
        F::Number => txt!("Knob: the next free number."),
        F::Zone => txt!("Knob: another zone, or none."),
        F::Shift | F::Tone => txt!("Knob: change it. #: back to the usual one."),
        F::Save => txt!("OK saves it.", rm08 = "Push or MENU saves it."),
    };
    if app.dirty(R_NOTE, Mix::new().h(&why).h(&tip.0).get()) {
        let y = 100 + 24 * s.rows().len() as i32;
        // Add repeater's seven rows leave 28 px: two lines at 14 (at 16 only one, and the notes are two)
        let lh = if s.repeater() { 14 } else { 16 };
        match why {
            Some(t) => para(lcd, 8, y, 224, (296 - y) / lh, lh, t.as_bytes(), &UI_12, AMBER, BG),
            None => para(lcd, 8, y, 224, (296 - y) / lh, lh, crate::text::load(tip).as_bytes(), &UI_12, SUB, BG),
        };
    }
}
