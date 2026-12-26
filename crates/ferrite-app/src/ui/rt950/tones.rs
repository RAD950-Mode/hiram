//! The tones screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::tones::*;
use crate::screens::forms::picker;
use crate::screens::Cx;
use crate::chan::{ChannelStore, END_TONES, TAILS};
use crate::slot::{tone_at, tone_index};
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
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
            let y = 46 + i as i32 * 36;
            let (bg, border) = if f { (FOCUS, BLUE) } else { (BG, LINE) };
            // 33 px: the 9 px capitals centre (DISP-19)
            ferrite_ui::canvas::banded(lcd, 6, y, 228, 33, BG, move |lcd| {
                lcd.fill_r(6, y, 228, 33, 2, bg);
                let mut b = Buf::<16>::new();
                text(t, &mut b);
                w::field(lcd, 14, 70, y + 2, y + 30, y + 21, label.as_bytes(), &w::st(&UI_12, if f { BLUE } else { SUB }, bg, Align::Left));
                // the value is 49 px at most ("T 123.4"); the kind takes the rest: "CTCSS custom" is 84 px
                w::field(lcd, 84, 54, y + 2, y + 30, y + 21, b.as_bytes(), &w::st(&UI_12B, TEXT, bg, Align::Left));
                w::field(lcd, 138, 88, y + 2, y + 30, y + 21, kind(t).as_bytes(), &w::st(&UI_12, SUB, bg, Align::Right));
                if f {
                    w::knob_mark(lcd, 14 + text4_width(label.as_bytes(), &UI_12) + 4, y + 9, BLUE, bg);
                }
                lcd.frame_r(6, y, 228, 33, 2, border);
            });
        }
    }
    let t = if this.row == 0 { rx } else { tx };
    // TONE-2.1: the modes (◀▶) over the values in this one (the knob). Each drawn off screen, in one pass (DISP-25);
    // the value box reaches down to 212, where the second page's taller picker ends.
    let m = mode_of(t);
    if app.dirty(R_INFO, Mix::new().h(&page).h(&m).get()) {
        let names: [&[u8]; 4] = MODE_NAMES.map(|n| n.as_bytes());
        ferrite_ui::canvas::banded(lcd, 8, 122, 224, 17, BG, move |lcd| w::chips_sel(lcd, 8, 122, 224, &names, Some(m as usize), BG));
    }
    if app.dirty(R_SUB, Mix::new().h(&page).h(&t).get()) {
        ferrite_ui::canvas::banded(lcd, 40, 140, 160, 72, BG, move |lcd| {
            if m == 0 {
                w::field(lcd, 40, 160, 146, 200, 177, b"No tone", const { &w::st(&UI_12, DIM, BG, Align::Center) });
            } else {
                let (lo, n) = mode_range(m);
                picker(lcd, 40, 146, 160, 3, 18, tone_index(t) - lo, n, &|i, b| text(tone_at(lo + i), b), BG);
            }
        });
    }
    let mut typed = Buf::<32>::new();
    if this.nt > 0 && app.now.wrapping_sub(this.at) <= TYPE_MS {
        let _ = ufmt::uwrite!(typed, "Typed {}", this.typed);
    }
    if app.dirty(R_NOTE, Mix::new().h(&typed).get()) {
        let s: &[u8] = if typed.is_empty() { b"885 is 88.5 Hz; any 60-260 Hz" } else { typed.as_bytes() };
        w::field(lcd, 8, 224, 216, 233, 229, s, &w::st(&UI_12, if typed.is_empty() { DIM } else { TEXT }, BG, Align::Center));
    }
    let help = if rows(app) == 4 { txt!("RX and TX apart; further down, end tone and tail.") } else { txt!("RX and TX are set apart: any cross mode is a pair.") };
    app.help_txt(lcd, 250, 46, help, b"MENU 4");
}

/// The second page (on a channel): its end tone and tail elimination, Global or its own (decision 86).
pub(crate) fn render_ch(this: Tones, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
    for (i, row) in [2u8, 3].into_iter().enumerate() {
        let f = this.row == row;
        let (v, _) = ch_value(app, row);
        let label = if row == 2 { "End tone" } else { "Tail" };
        let name = if row == 2 { END_TONES[v as usize] } else { TAILS[v as usize] };
        if app.dirty(R_ROW + i, Mix::new().h(&1u8).h(&v).h(&f).get()) {
            let y = 46 + i as i32 * 36;
            let (bg, border) = if f { (FOCUS, BLUE) } else { (BG, LINE) };
            ferrite_ui::canvas::banded(lcd, 6, y, 228, 33, BG, move |lcd| {
                lcd.fill_r(6, y, 228, 33, 2, bg);
                w::field(lcd, 14, 70, y + 2, y + 30, y + 21, label.as_bytes(), &w::st(&UI_12, if f { BLUE } else { SUB }, bg, Align::Left));
                w::field(lcd, 84, 150, y + 2, y + 30, y + 21, name.as_bytes(), &w::st(&UI_12B, TEXT, bg, Align::Left));
                if f {
                    w::knob_mark(lcd, 14 + text4_width(label.as_bytes(), &UI_12) + 4, y + 9, BLUE, bg);
                }
                lcd.frame_r(6, y, 228, 33, 2, border);
            });
        }
    }
    let (v, n) = ch_value(app, this.row);
    let end = this.row == 2;
    if app.dirty(R_SUB, Mix::new().h(&1u8).h(&this.row).h(&v).get()) {
        picker(lcd, 40, 122, 160, 5, 18, v as i32, n as i32, &|i, b| b.set(if end { END_TONES[i as usize] } else { TAILS[i as usize] }.as_bytes()), BG);
    }
    if app.dirty(R_NOTE, Mix::new().h(&1u8).h(&end).get()) {
        // the radio's own setting for this row: End tone 0 8 4, Tail removal 0 8 8 2
        let note: &[u8] = if end { b"Global: the radio's, MENU 0 8 4" } else { b"Global: radio's, MENU 0 8 8 2" };
        w::field(lcd, 8, 224, 216, 233, 229, note, const { &w::st(&UI_12, DIM, BG, Align::Center) });
    }
    app.help_txt(lcd, 250, 46, txt!("This channel's end tone and tail removal.", rm08 = "Its end tone and tail.", xl = "This channel's end tone and tail."), b"MENU 4");
}
