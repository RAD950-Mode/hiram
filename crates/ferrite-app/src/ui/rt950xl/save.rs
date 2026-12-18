//! The save screen's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's page in the 16 px text; a VFO's or HF's
//! heading "Save as a channel" (as on the RM-08: "Save this VFO as a channel" is 260 px), Add repeater's seven rows
//! 22 px so its notes keep two lines.

use crate::screens::save::*;
use crate::screens::forms::para;
use crate::screens::Cx;
use crate::chan::{ChannelStore, MAX_CHANNELS};
use crate::slot::{chan_label, offset_text, tone_text};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};

/// [`Save`]'s drawing.
pub(super) fn render(this: Save, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let s = this.ready(app, cx.store);
    let f = s.freq_of(app);
    if app.dirty(R_TOP, Mix::new().h(&s.kind).h(&f).get()) {
        ferrite_ui::canvas::banded(lcd, 0, w::SBAR_H, W, 94 - w::SBAR_H, BG, |lcd| {
            let head: &[u8] = match s.kind {
                Kind::Repeater => b"Add a repeater",
                Kind::Hf | Kind::Vfo => b"Save as a channel",
            };
            w::field(lcd, 8, W - 16, w::SBAR_H + 1, w::SBAR_H + 23, w::SBAR_H + 18, head, const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
            w::freq(lcd, 8, W - 8, 86, f, &DIG_46, &DIG_28, TEXT, SUB, BG);
            lcd.fill(0, 93, W, 1, LINE);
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
        app.list_row(lcd, i, 95 + rh(&s) * i as i32, rh(&s), &row);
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
        let y = 97 + rh(&s) * s.rows().len() as i32;
        let lines = (w::HINT_Y - 2 - y) / BODY_STEP;
        let fill = |lcd: &mut _, t: &[u8], c| {
            let t = crate::screens::xl::wrap_prefix(t, &BODY, W - 16, lines);
            para(lcd, 8, y, W - 16, lines, BODY_STEP, t, &BODY, c, BG);
        };
        match why {
            Some(t) => fill(lcd, t.as_bytes(), AMBER),
            None => fill(lcd, crate::text::load(tip).as_bytes(), SUB),
        };
    }
}

/// A row's height: 24 px, Add repeater's seven 22 (its notes keep two lines under them).
fn rh(s: &Save) -> i32 {
    if s.repeater() { 22 } else { 24 }
}
