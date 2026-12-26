//! The tones screen's drawing in Ferrite XL (`ui-rt950xl`): the RM-08's, in its 16 px text (the screen's own size from
//! `ferrite_ui::panel`), adjusted where the portrait screen needs it.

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
            // two lines: the label and the kind ("CTCSS custom") on the first, the value bold under the label
            ferrite_ui::canvas::banded(lcd, 6, y, W - 12, RH, BG, |lcd| {
                lcd.fill_r(6, y, W - 12, RH, 2, bg);
                let mut b = Buf::<16>::new();
                text(t, &mut b);
                w::field(lcd, 14, W - 28, y + 2, y + 21, y + 18, label.as_bytes(), &w::st(&BODY, if f { BLUE } else { SUB }, bg, Align::Left));
                let kw = text4_width(kind(t).as_bytes(), &BODY);
                w::field(lcd, W - 14 - kw, kw, y + 2, y + 21, y + 18, kind(t).as_bytes(), &w::st(&BODY, SUB, bg, Align::Right));
                w::field(lcd, 14, W - 28, y + 21, y + RH - 2, y + 37, b.as_bytes(), &w::st(&BODY_B, TEXT, bg, Align::Left));
                if f {
                    w::knob_mark(lcd, 14 + text4_width(label.as_bytes(), &BODY) + 4, y + 4, BLUE, bg);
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
        // (from x 4: the four chips are 232 px in the 16 px text, and chips_sel leaves out one that doesn't fit)
        ferrite_ui::canvas::banded(lcd, 4, CY, W - 8, w::CHIP_H, BG, |lcd| w::chips_sel(lcd, 4, CY, W - 8, &names, Some(m as usize), BG));
    }
    if app.dirty(R_SUB, Mix::new().h(&page).h(&t).get()) {
        // (the short screen's starts under the modes' chips, which end 3 px under PY - 6)
        ferrite_ui::canvas::banded(lcd, PX, PY - 3, PW, 3 * PH + 4, BG, |lcd| {
            if m == 0 {
                w::field(lcd, PX, PW, PY, PY + 3 * PH, PY + 31, b"No tone", const { &w::st(&BODY, DIM, BG, Align::Center) });
            } else {
                let (lo, n) = mode_range(m);
                picker(lcd, PX, PY, PW, 3, PH, tone_index(t) - lo, n, &|i, b| text(tone_at(lo + i), b), BG);
            }
        });
    }
    let mut typed = Buf::<32>::new();
    if this.nt > 0 && app.now.wrapping_sub(this.at) <= TYPE_MS {
        let _ = ufmt::uwrite!(typed, "Typed {}", this.typed);
    }
    if app.dirty(R_NOTE, Mix::new().h(&typed).get()) {
        let s: &[u8] = if typed.is_empty() { b"885 is 88.5 Hz; any 60-260 Hz" } else { typed.as_bytes() };
        if SIDE {
            side_note(lcd, s, if typed.is_empty() { DIM } else { TEXT });
        } else {
            w::field(lcd, 8, W - 16, 216, 233, 229, s, &w::st(&BODY, if typed.is_empty() { DIM } else { TEXT }, BG, Align::Center));
        }
    }
    let help = if rows(app) == 4 { txt!("RX and TX apart; further down, end tone and tail.") } else { txt!("RX and TX are set apart: any cross mode is a pair.") };
    app.help_txt(lcd, HELP.0, HELP.1, help, b"MENU 4");
}

/// The layout (Ferrite XL): the rows' top, step and height; the modes' row; the value picker's left edge, top and
/// width; the help box's top and height. As the RM-08's short screen: the picker at the left with the note beside it
/// ([`SIDE_X`]), three lines of it, and the help box under them three.
const SIDE: bool = true;

pub(crate) const RY0: i32 = w::SBAR_H + 21;
// (RY0: under the slot line; each row two 16 px lines)

pub(crate) const RDY: i32 = 44;

pub(crate) const RH: i32 = 42;

pub(crate) const CY: i32 = RY0 + RDY + RH + 3;

pub(crate) const PX: i32 = 8;

const PY: i32 = CY + w::CHIP_H + 6;

const PW: i32 = 96;

pub(crate) const HELP: (i32, i32) = (PY + 3 * PH + 4, w::HINT_Y - 2 - (PY + 3 * PH + 4));

const SIDE_X: i32 = PX + PW + 8;

/// The picker's row height.
pub(crate) const PH: i32 = 19;

/// The note (what typing does, or the Global setting) beside the picker: three lines.
#[inline(always)]
pub(crate) fn side_note(lcd: &mut impl Panel, s: &[u8], c: u16) {
    ferrite_ui::canvas::banded(lcd, SIDE_X, PY - 2, W - 8 - SIDE_X, 3 * BODY_STEP + 4, BG, |lcd| {
        crate::screens::parts::wrap(lcd, SIDE_X, W - 8 - SIDE_X, PY + BODY_ASC - 2, BODY_STEP, 3, s, &BODY, c, BG);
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
                w::field(lcd, 14, W - 28, y + 2, y + 21, y + 18, label.as_bytes(), &w::st(&BODY, if f { BLUE } else { SUB }, bg, Align::Left));
                w::field(lcd, 14, W - 28, y + 21, y + RH - 2, y + 37, name.as_bytes(), &w::st(&BODY_B, TEXT, bg, Align::Left));
                if f {
                    w::knob_mark(lcd, 14 + text4_width(label.as_bytes(), &BODY) + 4, y + 4, BLUE, bg);
                }
                lcd.frame_r(6, y, W - 12, RH, 2, border);
            });
        }
    }
    let (v, n) = ch_value(app, this.row);
    let end = this.row == 2;
    if app.dirty(R_SUB, Mix::new().h(&1u8).h(&this.row).h(&v).get()) {
        // (the page has no modes' chips: the picker as wide as the rows, its note under it)
        picker(lcd, PX + 40, CY, W - 16 - 80, 3, PH, v as i32, n as i32, &|i, b| b.set(if end { END_TONES[i as usize] } else { TAILS[i as usize] }.as_bytes()), BG);
    }
    if app.dirty(R_NOTE, Mix::new().h(&1u8).h(&end).get()) {
        // the radio's own setting for this row: End tone 0 8 4, Tail removal 0 8 8 2
        let note: &[u8] = if end { b"Global: the radio's, MENU 0 8 4" } else { b"Global: radio's, MENU 0 8 8 2" };
        const NY: i32 = CY + 3 * PH + 3;
        ferrite_ui::canvas::banded(lcd, 8, NY, W - 16, 2 * BODY_STEP + 2, BG, |lcd| {
            w::wrap(lcd, 8, W - 16, NY, NY + 2 * BODY_STEP + 2, NY + BODY_ASC, BODY_STEP, note, &BODY, DIM, BG);
        });
    }
    // (under the note: two lines, the path where the second has room)
    const HY: i32 = CY + 3 * PH + 3 + 2 * BODY_STEP + 4;
    app.help_txt(lcd, HY, w::HINT_Y - 2 - HY, txt!("This channel's end tone and tail removal.", rm08 = "Its end tone and tail.", xl = "This channel's end tone and tail."), b"MENU 4");
}
