//! The channel editor's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's page in the 16 px text. The grid is two
//! columns of cells 40 px tall, three of its six rows in sight (the focused one's), the note under it; the other
//! slots' lines are left out (they are on home), as on the RM-08.

use crate::screens::chedit::*;
use crate::screens::chedit::FREQ; // (the cell, not the colour the gfx glob also brings)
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
use ferrite_ui::panel::{Panel, W};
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
            w::badge(lcd, 7, TOP.0 + 2, a, true, BG);
        }
        let mut l = Buf::<32>::new();
        chan_label(ch.num, &mut l);
        // the zone box starts after the number as wide as it is ("CH 1234" with 4,000 channels), so it never
        // covers its last digit
        let lw = text4_width(l.as_bytes(), &BODY);
        let zx = 29 + lw + 5;
        w::field(lcd, 7 + w::BADGE, 29 - 7 - w::BADGE, TOP.0, TOP.1, TOP.2, b"", const { &w::st(&BODY, TEXT, BG, Align::Left) });
        w::field(lcd, 29, zx - 29, TOP.0, TOP.1, TOP.2, l.as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Left) });
        // the zone box to the right edge (the status bar says EDIT), its label where the name fits beside it
        let wd = W - 7 - zx;
        let label: &[u8] = if text4_width(zone, &BODY_B) <= wd - 18 - text4_width(b"Zone", &BODY) { b"Zone" } else { b"" };
        field_box(lcd, zx, TOP.0, wd, TOP.1 - TOP.0, label, w::fit_name(zone, &BODY_B, wd - 12), cell == ZONE, false);
    }
    if app.dirty(R_NOTE, Mix::new().h(&ch.name).h(&(cell == NAME)).get()) {
        field_box(lcd, 7, NAME_BOX.0, W - 14, NAME_BOX.1, b"Name", ch.name(), cell == NAME, false);
    }
    // Regions: the grid takes 1-12, so the frequency uses R_SUB.
    // VFO-18.2: on the airband with the 8.33 kHz step, the channel name (VFO-18.3: unless 0 7 3 4 says frequency)
    let rx = app.label_step(ch.cfg.step, ch.rx);
    if app.dirty(R_SUB, Mix::new().h(&rx).h(&(cell == FREQ)).get()) {
        w::freq(lcd, 7, W - 8, FB, rx, &DIG_46, &DIG_28, TEXT, SUB, BG);
        lcd.fill(7, FB + 2, W - 15, 2, if cell == FREQ { BLUE } else { BG });
    }
    for (i, c) in CELLS.into_iter().enumerate() {
        let mut v = Buf::<16>::new();
        let mut grey = false;
        match c {
            Cell::F(f) => {
                f.text(&ch, app.set.home_ch, false, &mut v);
                if let ChField::It(it) = f {
                    grey = this.greyed(app, it, &ch).is_some();
                    if it == crate::slot::Item::Offset && ch.cfg.split && w::start_of(v.as_bytes(), &BODY, GPITCH - 15).len() < v.len() {
                        v.set(b"Split"); // (over 1 GHz, "TX 1303.725": wider than the cell; the slot's editor has it whole)
                    }
                }
            }
            Cell::Number => {
                let _ = uwrite!(v, "{}", Zero(ch.num as u32 + 1, 3));
            }
        }
        // three of the six rows, the focused one's in sight
        let row = i as i32 / GCOLS - grid_top(cell);
        if (0..GROWS).contains(&row) {
            let k = (row * GCOLS + i as i32 % GCOLS) as usize;
            let (x, y) = (GX + (i as i32 % GCOLS) * GPITCH, GY + row * GSTEP);
            app.grid_cell(lcd, k, x, y, GPITCH - 5, GSTEP - 2, c.label().as_bytes(), v.as_bytes(), cell == GRID0 + i as u8, grey);
        }
    }
    // The note: why the focused cell is greyed (EDIT-7), or what the focused field does. One line of 226 px:
    // 32 characters.
    let mut note = Buf::<48>::new();
    let mut col = SUB;
    match (cell, this.at()) {
        (ZONE, _) => note.set(b"Knob: move it to another zone"),
        (NAME, _) => note.set(b"OK: type the name, 16 at most"),
        (FREQ, _) => note.set("Knob: step \u{b7} OK: type it".as_bytes()),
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
    if app.dirty(R_HELP, Mix::new().h(&note).h(&col).get()) {
        // on two lines where it needs them ("Knob: to the next free number")
        const NY: i32 = GY + GROWS * GSTEP + 2;
        lcd.fill(0, NY, W, w::HINT_Y - NY, BG);
        w::wrap(lcd, 7, W - 14, NY, w::HINT_Y - 1, NY + BODY_ASC, BODY_STEP, note.as_bytes(), &BODY, col, BG);
    }
}

/// The top line's rows (top, bottom, baseline: the zone box's), the name box's top and height, the frequency's
/// baseline.
const TOP: (i32, i32, i32) = (w::SBAR_H + 1, w::SBAR_H + 23, w::SBAR_H + 18);
const NAME_BOX: (i32, i32) = (TOP.1 + 2, 24);
const FB: i32 = 114;
/// The grid: its top, row pitch and rows in sight.
const GY: i32 = FB + 6;
const GSTEP: i32 = 42;
const GROWS: i32 = 3;

/// The grid's columns: two, for the 16 px labels and values ("In scans", "Simplex").
pub(crate) const GCOLS: i32 = 2;

/// The columns' pitch: the width shared out from x 7 with 2 px to spare.
const GPITCH: i32 = (W - 9) / GCOLS;

/// The first grid row in sight with `cell` focused: the rows above the grid show from the top.
fn grid_top(cell: u8) -> i32 {
    let rows = (CELLS.len() as i32 + GCOLS - 1) / GCOLS;
    if cell < GRID0 {
        return 0;
    }
    ((cell - GRID0) as i32 / GCOLS).min(rows - GROWS)
}
