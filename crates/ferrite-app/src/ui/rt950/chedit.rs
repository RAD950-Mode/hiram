//! The chedit screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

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
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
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
        let lw = text4_width(l.as_bytes(), &UI_12);
        let zx = 27 + lw + 5;
        w::field(lcd, 21, 6, 24, 41, 38, b"", const { &w::st(&UI_12, TEXT, BG, Align::Left) });
        w::field(lcd, 27, zx - 27, 24, 41, 38, l.as_bytes(), const { &w::st(&UI_12, TEXT, BG, Align::Left) });
        field_box(lcd, zx, 23, 190 - zx, 20, b"Zone", zone, cell == ZONE, false);
        lcd.fill(190, 23, 2, 20, BG);
        w::tag(lcd, 232, 25, b"EDIT", BLUE, BG);
    }
    if app.dirty(R_NOTE, Mix::new().h(&ch.name).h(&(cell == NAME)).get()) {
        // 20 tall, as the zone box: the 46 px digits reach up to row 68 (ferrite#33: the box touched them)
        field_box(lcd, 7, 46, 226, 20, b"Name", ch.name(), cell == NAME, false);
    }
    // Regions: the grid takes 1-12, so the frequency uses R_SUB.
    // VFO-18.2: on the airband with the 8.33 kHz step, the channel name (VFO-18.3: unless 0 7 3 4 says frequency)
    let rx = app.label_step(ch.cfg.step, ch.rx);
    if app.dirty(R_SUB, Mix::new().h(&rx).h(&(cell == FREQ)).get()) {
        w::freq(lcd, 7, 232, 103, rx, &DIG_46, &DIG_28, TEXT, SUB, BG);
        lcd.fill(7, 105, 225, 2, if cell == FREQ { BLUE } else { BG });
    }
    for (i, c) in CELLS.into_iter().enumerate() {
        let mut v = Buf::<16>::new();
        let mut grey = false;
        match c {
            Cell::F(f) => {
                f.text(&ch, app.set.home_ch, false, &mut v);
                if let ChField::It(it) = f {
                    grey = this.greyed(app, it, &ch).is_some();
                    if it == crate::slot::Item::Offset && ch.cfg.split {
                        v.set(b"Split"); // "TX 145.920" is wider than the cell, as in the slot's editor (VFO-26.6)
                    }
                }
            }
            Cell::Number => {
                let _ = uwrite!(v, "{}", Zero(ch.num as u32 + 1, 3));
            }
        }
        let (x, y) = (GX + (i as i32 % 3) * 77, GY + (i as i32 / 3) * 34);
        app.grid_cell(lcd, i, x, y, 72, 29, c.label().as_bytes(), v.as_bytes(), cell == GRID0 + i as u8, grey);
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
        w::field(lcd, 7, 226, 242, 259, 255, note.as_bytes(), &w::st(&UI_12, col, BG, Align::Left));
    }
    if this.num.is_none() {
        other_slots(app, lcd, cx.live);
    }
}

const GY: i32 = 108;

/// The grid's columns: four on a landscape screen (three rows fit under the frequency), three on the RT-950.
/// (The RM-08's 16 px text: three, its four rows two at a time.)
pub(crate) const GCOLS: i32 = 3;
