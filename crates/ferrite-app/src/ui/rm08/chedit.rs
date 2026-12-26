//! The chedit screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::chedit::*;
use crate::screens::chedit::FREQ; // (the cell, not the colour the gfx glob also brings)
use crate::screens::edit::other_slots;
use crate::screens::forms::field_box;
use crate::screens::shared::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::chfield::ChField;
use crate::slot::chan_label;
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::{Buf, Zero};
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`ChEdit`]'s drawing.
pub(super) fn render(this: ChEdit, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let a = app.active;
    let Some(ch) = this.channel(app, cx.store) else { return };
    let cell = this.cell;
    // Top line: letter, number, the zone box, EDIT.
    let zone = cx.store.zone_label(ch.zone, b"None", b"?");
    let zone = zone.as_bytes();
    if app.dirty(R_TOP, Mix::new().h(&a).h(&ch.num).h(&zone).h(&(cell == ZONE)).get()) {
        if this.num.is_none() {
            w::badge(lcd, 7, 26, a, true, BG);
        }
        let mut l = Buf::<32>::new();
        chan_label(ch.num, &mut l);
        // the zone box starts after the number as wide as it is ("CH 1234" with 4,000 channels), so it never
        // covers its last digit
        let lw = text4_width(l.as_bytes(), &BODY);
        let zx = 27 + lw + 5;
        w::field(lcd, 21, 6, 24, 41, 38, b"", const { &w::st(&BODY, TEXT, BG, Align::Left) });
        w::field(lcd, 27, zx - 27, 24, 41, 38, l.as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Left) });
        field_box(lcd, zx, 23 - LARGE as i32 + w::TOP_DY, W - 50 - zx - 12 * LARGE as i32, 20 + 2 * LARGE as i32, b"Zone", zone, cell == ZONE, false);
        lcd.fill(W - 50 - 12 * LARGE as i32, 23 + w::TOP_DY, 4, 20, BG);
        w::tag(lcd, W - 8, 25, b"EDIT", BLUE, BG);
    }
    if app.dirty(R_NOTE, Mix::new().h(&ch.name).h(&(cell == NAME)).get()) {
        // 20 tall, as the zone box: the 46 px digits reach up to row 68 (ferrite#33: the box touched them)
        // (the RM-08's 16 px: the whole width, 24 tall; the other slots are on home)
        field_box(lcd, 7, 46 + w::TOP_DY, if LARGE { W - 14 } else if const { W > H } { SIDE_X - 14 } else { W - 14 }, if LARGE { 22 } else { 20 }, b"Name", ch.name(), cell == NAME, false);
    }
    // Regions: the grid takes 1-12, so the frequency uses R_SUB.
    // VFO-18.2: on the airband with the 8.33 kHz step, the channel name (VFO-18.3: unless 0 7 3 4 says frequency)
    let rx = app.label_step(ch.cfg.step, ch.rx);
    if app.dirty(R_SUB, Mix::new().h(&rx).h(&(cell == FREQ)).get()) {
        const FX: i32 = if LARGE { W - 8 } else if const { W > H } { SIDE_X - 8 } else { W - 8 };
        const FB: i32 = if LARGE { 108 } else { 102 }; // (the RM-08: under its name box, 3 px lower with the taller bar)
        w::freq(lcd, 7, FX, FB, rx, &DIG_46, &DIG_28, TEXT, SUB, BG);
        lcd.fill(7, FB + 2, FX - 7, 2, if cell == FREQ { BLUE } else { BG });
    }
    for (i, c) in CELLS.into_iter().enumerate() {
        let mut v = Buf::<16>::new();
        let mut grey = false;
        match c {
            Cell::F(f) => {
                f.text(&ch, app.set.home_ch, false, &mut v);
                if let ChField::It(it) = f {
                    grey = this.greyed(app, it, &ch).is_some();
                    if LARGE && it == crate::slot::Item::Offset && ch.cfg.split {
                        v.set(b"Split"); // the 16 px "TX 145.920" is wider than the cell, as in the slot's editor
                    }
                }
            }
            Cell::Number => {
                let _ = uwrite!(v, "{}", Zero(ch.num as u32 + 1, 3));
            }
        }
        if LARGE {
            // the RM-08's 16 px cells: two of the three rows, the focused one's in sight
            let row = i as i32 / GCOLS - grid_top(cell);
            if (0..2).contains(&row) {
                let k = (row * GCOLS + i as i32 % GCOLS) as usize;
                let (x, y) = (GX + (i as i32 % GCOLS) * GPITCH, GY + row * 41);
                app.grid_cell(lcd, k, x, y, GPITCH - 5, 40, c.label().as_bytes(), v.as_bytes(), cell == GRID0 + i as u8, grey);
            }
            continue;
        }
        let (x, y) = (GX + (i as i32 % GCOLS) * GPITCH, GY + (i as i32 / GCOLS) * 34);
        app.grid_cell(lcd, i, x, y, GPITCH - 5, 29, c.label().as_bytes(), v.as_bytes(), cell == GRID0 + i as u8, grey);
    }
    // The note: why the focused cell is greyed (EDIT-7), or what the focused field does. One line of 226 px:
    // 32 characters.
    let mut note = Buf::<48>::new();
    let mut col = SUB;
    match (cell, this.at()) {
        (ZONE, _) => note.set(b"Knob: move it to another zone"),
        (NAME, _) => note.set(by_radio!(b"OK: type the name, 16 at most", rm08 = b"Push or MENU: name, 16 at most")),
        (FREQ, _) => note.set(by_radio!("Knob: step \u{b7} OK: type it", rm08 = "Knob: step; Push or MENU: type").as_bytes()),
        (_, Some(Cell::F(ChField::It(it)))) if this.greyed(app, it, &ch).is_some() => {
            note.set(it.label().as_bytes());
            note.push(b": ");
            note.push(this.greyed(app, it, &ch).unwrap_or("").as_bytes());
            col = AMBER;
        }
        (_, Some(Cell::Number)) => note.set(b"Knob: to the next free number"),
        (_, Some(Cell::F(ChField::Home))) => note.set(b"Hold 0 on home tunes it"),
        _ => {}
    }
    if const { W > H } {
        // landscape: the note under the grid's three rows, the other slots beside the name and frequency
        if app.dirty(R_HELP, Mix::new().h(&note).h(&col).get()) {
            w::field(lcd, 7, W - 14, w::HINT_Y - 20, w::HINT_Y - 2, w::HINT_Y - 6, w::fit(note.as_bytes(), &BODY, W - 14), &w::st(&BODY, col, BG, Align::Left));
        }
        if LARGE {
            return;
        }
        return crate::screens::edit::layout_edit::other_slots_in(app, lcd, cx.live, SIDE_X, 48, 2);
    }
    if app.dirty(R_HELP, Mix::new().h(&note).h(&col).get()) {
        w::field(lcd, 7, 226, 242, 259, 255, note.as_bytes(), &w::st(&BODY, col, BG, Align::Left));
    }
    if this.num.is_none() {
        other_slots(app, lcd, cx.live);
    }
}

/// The grid's columns: four on a landscape screen (three rows fit under the frequency), three on the RT-950.
/// (The RM-08's 16 px text: three, its four rows two at a time.)
pub(crate) const GCOLS: i32 = if LARGE { 3 } else if const { W > H } { 4 } else { 3 };

const GY: i32 = if LARGE { 114 } else { 108 };

/// The columns' pitch: the width shared out from x 7 with 2 px to spare (77 on the 240 px screen).
const GPITCH: i32 = (W - 9) / GCOLS;

/// Landscape: the name and frequency at the left, the other slots right of them from here.
const SIDE_X: i32 = W - 100;

/// The RM-08's grid shows two of its rows: the first row shown with `cell` focused (the focused row and the one
/// after it; the last two at the end).
#[inline(always)]
fn grid_top(cell: u8) -> i32 {
    let rows = (CELLS.len() as i32 + GCOLS - 1) / GCOLS;
    if cell < GRID0 {
        return 0;
    }
    ((cell - GRID0) as i32 / GCOLS).min(rows - 2)
}
