//! The save screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::save::*;
use crate::screens::forms::para;
use crate::screens::Cx;
use crate::chan::{ChannelStore, MAX_CHANNELS};
use crate::slot::{chan_label, offset_text, tone_text};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};

/// [`Save`]'s drawing.
pub(super) fn render(this: Save, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let s = this.ready(app, cx.store);
    let f = s.freq_of(app);
    // landscape: the heading, the frequency and the tip in a column at the left, the rows at the right
    if app.dirty(R_TOP, Mix::new().h(&s.kind).h(&f).get()) {
        ferrite_ui::canvas::banded(lcd, 0, w::SBAR_H + 1, if const { W > H } { LAND_LW } else { W }, if const { W > H } { 101 } else { 93 } - (w::SBAR_H + 1), BG, |lcd| {
            let head: &[u8] = match s.kind {
                Kind::Repeater => b"Add a repeater",
                Kind::Hf => b"Save this HF frequency",
                Kind::Vfo => b"Save this VFO as a channel",
            };
            // (two lines of the RM-08's 16 px column)
            let head: &[u8] = match s.kind {
                Kind::Hf if LARGE => b"Save as a channel",
                Kind::Vfo if LARGE => b"Save as a channel",
                _ => head,
            };
            if const { W > H } {
                w::wrap(lcd, 8, LAND_LW - 12, w::SBAR_H + 1, 64, w::SBAR_H + 17, 19, head, &BODY_B, TEXT, BG); // (the RM-08's: under its 23 px bar)
                w::freq(lcd, 8, LAND_LW - 4, 92, f, &DIG_28, &DIG_17, TEXT, SUB, BG);
                return;
            }
            w::field(lcd, 8, W - 16, 24, 41, 37, head, const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
            w::freq(lcd, 8, W - 8, 84, f, &DIG_46, &DIG_28, TEXT, SUB, BG);
            lcd.fill(0, 92, W, 1, LINE);
        });
        if const { W > H } {
            lcd.fill(LAND_LW, 24, 1, w::HINT_Y - 28, LINE);
        }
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
        if const { W > H } {
            // seven rows fill the column; fewer are taller
            let h = ((w::HINT_Y - 24) / s.rows().len() as i32).min(30);
            app.land_row_at(lcd, i, LAND_LW + 4, W - LAND_LW - 4, 23 + h * i as i32, h, &row);
        } else {
            app.list_row(lcd, i, 96 + 24 * i as i32, 24, &row);
        }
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
        let y = if const { W > H } { 104 } else { 100 + 24 * s.rows().len() as i32 };
        // Add repeater's seven rows leave 28 px: two lines at 14 (at 16 only one, and the notes are two)
        let lh = if LARGE { BODY_STEP } else if s.repeater() { 14 } else { 16 };
        match why {
            Some(t) => para(lcd, 8, y, if const { W > H } { LAND_LW - 14 } else { W - 16 }, if w::SHORT { ((w::HINT_Y - 4 - y) / lh).max(0) } else { (w::HINT_Y - 4 - y) / lh }, lh, t.as_bytes(), &BODY, AMBER, BG),
            None => para(lcd, 8, y, if const { W > H } { LAND_LW - 14 } else { W - 16 }, if w::SHORT { ((w::HINT_Y - 4 - y) / lh).max(0) } else { (w::HINT_Y - 4 - y) / lh }, lh, crate::text::load(tip).as_bytes(), &BODY, SUB, BG),
        };
    }
}

/// Landscape: the left column's width (the heading, frequency and tip); the rows are right of it.
const LAND_LW: i32 = if LARGE { 132 } else { 150 };
