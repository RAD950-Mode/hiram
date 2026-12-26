//! The tones screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::tones::*;
use crate::screens::forms::picker;
use crate::screens::Cx;
use crate::chan::{ChannelStore, END_TONES, TAILS};
use crate::slot::{tone_at, tone_index};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// [`Tones`]'s drawing.
pub(super) fn render(this: Tones, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    // the two pages' rows, pickers and notes are in different places: a page starts from blank (the other's showed
    // around this one's)
    app.new_page(lcd, this.row as u32 / 2 + 1);
    app.editor_head(lcd, cx);
    let (rx, tx) = (get(app, true), get(app, false));
    let page = this.row / 2;
    if page == 1 {
        return this.render_ch(app, lcd, cx);
    }
    for (i, (label, t)) in [("RX tone", rx), ("TX tone", tx)].into_iter().enumerate() {
        let f = this.row as usize == i;
        if app.dirty(R_ROW + i, Mix::new().h(&page).h(&t).h(&f).get()) {
            let y = RY0 + i as i32 * RDY;
            let (bg, border) = if f { (FOCUS, BLUE) } else { (BG, LINE) };
            // 33 px: the 9 px capitals centre (DISP-19)
            ferrite_ui::canvas::banded(lcd, 6, y, W - 12, RH, BG, |lcd| {
                lcd.fill_r(6, y, W - 12, RH, 2, bg);
                let mut b = Buf::<16>::new();
                text(t, &mut b);
                w::field(lcd, 14, VX.0 - 14, y + 2, y + RH - 3, y + RH / 2 + BODY_MID, label.as_bytes(), &w::st(&BODY, if f { BLUE } else { SUB }, bg, Align::Left));
                // the value is 49 px at most ("T 123.4"); the kind takes the rest: "CTCSS custom" is 84 px
                w::field(lcd, VX.0, VX.1, y + 2, y + RH - 3, y + RH / 2 + BODY_MID, b.as_bytes(), &w::st(&BODY_B, TEXT, bg, Align::Left));
                w::field(lcd, W - 14 - VX.2, VX.2, y + 2, y + RH - 3, y + RH / 2 + BODY_MID, kind(t).as_bytes(), &w::st(&BODY, SUB, bg, Align::Right));
                if f {
                    w::knob_mark(lcd, 14 + text4_width(label.as_bytes(), &BODY) + 4, y + RH / 2 - 7, BLUE, bg);
                }
                lcd.frame_r(6, y, W - 12, RH, 2, border);
            });
        }
    }
    let t = if this.row == 0 { rx } else { tx };
    // TONE-2.1: the modes (◀▶) over the values in this one (the knob). Each drawn off screen, in one pass (DISP-25);
    // the value box reaches down to 212, where the second page's taller picker ends.
    let m = mode_of(t);
    // (on the short screen the values at the left, the note beside them)
    if app.dirty(R_INFO, Mix::new().h(&page).h(&m).get()) {
        let names: [&[u8]; 4] = MODE_NAMES.map(|n| n.as_bytes());
        ferrite_ui::canvas::banded(lcd, 8, CY, W - 16, w::CHIP_H, BG, |lcd| w::chips_sel(lcd, 8, CY, W - 16, &names, Some(m as usize), BG));
    }
    if app.dirty(R_SUB, Mix::new().h(&page).h(&t).get()) {
        // (the short screen's starts under the modes' chips, which end 3 px under PY - 6)
        ferrite_ui::canvas::banded(lcd, PX, PY - if w::SHORT { 3 } else { 6 }, 160, if LARGE { 61 } else if w::SHORT { 59 } else { 72 }, BG, |lcd| {
            if m == 0 {
                w::field(lcd, PX, 160, PY, PY + 3 * PH, PY + 34, b"No tone", const { &w::st(&BODY, DIM, BG, Align::Center) });
            } else {
                let (lo, n) = mode_range(m);
                picker(lcd, PX, PY, 160, 3, PH, tone_index(t) - lo, n, &|i, b| text(tone_at(lo + i), b), BG);
            }
        });
    }
    let mut typed = Buf::<32>::new();
    if this.nt > 0 && app.now.wrapping_sub(this.at) <= TYPE_MS {
        let _ = ufmt::uwrite!(typed, "Typed {}", this.typed);
    }
    if app.dirty(R_NOTE, Mix::new().h(&typed).get()) {
        let s: &[u8] = if typed.is_empty() { b"885 is 88.5 Hz; any 60-260 Hz" } else { typed.as_bytes() };
        if w::SHORT {
            side_note(lcd, s, if typed.is_empty() { DIM } else { TEXT });
        } else {
            w::field(lcd, 8, W - 16, 216, 233, 229, s, &w::st(&BODY, if typed.is_empty() { DIM } else { TEXT }, BG, Align::Center));
        }
    }
    // (one line, 28 characters: the box has no second)
    let help = if rows(app) == 4 { txt!("Below: end tone and tail.") } else { txt!("RX and TX are set apart.") };
    app.help_txt(lcd, HELP.0, HELP.1, help, b"MENU 4");
}

/// The layout: the rows' top, step and height; the modes' row; the value picker's left edge and top; the help
/// box's top and height. The short screen's rows are lower and closer, the picker at the left with the note beside
/// it ([`SIDE_X`]), the help box under them.
pub(crate) const RY0: i32 = if w::SHORT { 44 } else { 46 };

pub(crate) const RDY: i32 = if w::SHORT { 31 } else { 36 };

pub(crate) const RH: i32 = if w::SHORT { 28 } else { 33 };

pub(crate) const CY: i32 = if LARGE { 104 } else if w::SHORT { 108 } else { 122 };

pub(crate) const PX: i32 = if w::SHORT { 8 } else { W / 2 - 80 };

const PY: i32 = if LARGE { 130 } else if w::SHORT { 128 } else { 146 };

pub(crate) const HELP: (i32, i32) = if LARGE { (w::HINT_Y - 27, 25) } else if w::SHORT { (w::HINT_Y - 36, 34) } else { (250, 46) };

const SIDE_X: i32 = if LARGE { 176 } else { 180 };

/// The picker's row height (20 for the RM-08's 16 px).
pub(crate) const PH: i32 = if LARGE { 19 } else { 18 }; // (19: the RM-08's three over the help box above its 24 px hint bar)
/// A row's value: its left edge and width; the kind's width at the right ("CTCSS custom", 120 px in 16 px).
pub(crate) const VX: (i32, i32, i32) = if LARGE { (104, 74, 124) } else { (84, 54, 88) };

/// The short screen's note (what typing does, or the Global setting) beside the picker.
#[inline(always)]
pub(crate) fn side_note(lcd: &mut impl Panel, s: &[u8], c: u16) {
    ferrite_ui::canvas::banded(lcd, SIDE_X, PY - 2, W - 8 - SIDE_X, 50 + 10 * LARGE as i32, BG, |lcd| {
        crate::screens::parts::wrap(lcd, SIDE_X, W - 8 - SIDE_X, PY + 12 + 3 * LARGE as i32, 16 + 3 * LARGE as i32, 3, s, &BODY, c, BG);
    });
}

/// The second page (on a channel): its end tone and tail elimination, Global or its own (decision 86).
pub(crate) fn render_ch(this: Tones, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
    for (i, row) in [2u8, 3].into_iter().enumerate() {
        let f = this.row == row;
        let (v, _) = ch_value(app, row);
        let label = if row == 2 { "End tone" } else { "Tail" };
        let name = if row == 2 { END_TONES[v as usize] } else { TAILS[v as usize] };
        if app.dirty(R_ROW + i, Mix::new().h(&1u8).h(&v).h(&f).get()) {
            let y = RY0 + i as i32 * RDY;
            let (bg, border) = if f { (FOCUS, BLUE) } else { (BG, LINE) };
            ferrite_ui::canvas::banded(lcd, 6, y, W - 12, RH, BG, |lcd| {
                lcd.fill_r(6, y, W - 12, RH, 2, bg);
                w::field(lcd, 14, VX.0 - 14, y + 2, y + RH - 3, y + RH / 2 + BODY_MID, label.as_bytes(), &w::st(&BODY, if f { BLUE } else { SUB }, bg, Align::Left));
                w::field(lcd, VX.0 + 8, W - 14 - VX.0, y + 2, y + RH - 3, y + RH / 2 + BODY_MID, name.as_bytes(), &w::st(&BODY_B, TEXT, bg, Align::Left));
                if f {
                    w::knob_mark(lcd, 14 + text4_width(label.as_bytes(), &BODY) + 4, y + RH / 2 - 7, BLUE, bg);
                }
                lcd.frame_r(6, y, W - 12, RH, 2, border);
            });
        }
    }
    let (v, n) = ch_value(app, this.row);
    let end = this.row == 2;
    if app.dirty(R_SUB, Mix::new().h(&1u8).h(&this.row).h(&v).get()) {
        picker(lcd, PX, CY, 160, if w::SHORT { 3 } else { 5 }, PH, v as i32, n as i32, &|i, b| b.set(if end { END_TONES[i as usize] } else { TAILS[i as usize] }.as_bytes()), BG);
    }
    if app.dirty(R_NOTE, Mix::new().h(&1u8).h(&end).get()) {
        // the radio's own setting for this row: End tone 0 8 4, Tail removal 0 8 8 2
        let note: &[u8] = if end { b"Global: the radio's, MENU 0 8 4" } else { b"Global: radio's, MENU 0 8 8 2" };
        if w::SHORT {
            side_note(lcd, note, DIM);
        } else {
            w::field(lcd, 8, W - 16, 216, 233, 229, note, const { &w::st(&BODY, DIM, BG, Align::Center) });
        }
    }
    app.help_txt(lcd, HELP.0, HELP.1, txt!("This channel's end tone and tail removal.", rm08 = "Its end tone and tail.", xl = "This channel's end tone and tail."), b"MENU 4");
}
