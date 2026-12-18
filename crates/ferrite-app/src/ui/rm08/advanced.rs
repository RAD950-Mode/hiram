//! The advanced screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::advanced::*;
use ferrite_ui::fonts::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};
use ufmt::uwrite;

/// [`Advanced`]'s drawing.
pub(super) fn render(this: Advanced, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (row, dev) = (this.row, cx.dev);
    let recent = app.recent;
    let sel = (row >= RECENT).then(|| (row - RECENT) as usize);
    if app.dirty(R_TOP, Mix::new().h(&recent).h(&sel).get()) {
        if const { W > H } {
            land_recent(lcd, &recent, sel);
        } else {
            w::field(lcd, 0, 54, 21, 40, 35, b"", const { &w::st(&BODY, SUB, BG, Align::Left) });
            w::field(lcd, 8, 46, 21, 40, 35, b"Recent", &w::st(&BODY, if sel.is_some() { BLUE } else { SUB }, BG, Align::Left));
            let names: [&[u8]; 3] = recent.map(|r| r.map_or(b"".as_slice(), |i| i.label().as_bytes()));
            if names[0].is_empty() {
                w::field(lcd, 54, RECENT_W, 21, 40, 35, b"nothing yet", const { &w::st(&BODY, DIM, BG, Align::Left) });
            } else {
                lcd.fill(54, 21, RECENT_W, 1, BG);
                w::chips_sel(lcd, 54, 22, RECENT_W, &names, sel, BG);
                lcd.fill(54, 39, RECENT_W, 1, BG);
            }
        }
    }
    let mut gone = Buf::<24>::new();
    if const { W > H } {
        // landscape (the RM-08's menus): five rows under Recent, scrolling; the help beside them
        use crate::screens::land::{nm, val};
        let count = cx.store.count();
        gone = app.menu_list(lcd, LAND_TOP, crate::screens::land::M_ROWS - 1, GROUPS.len(), if sel.is_some() { usize::MAX } else { row as usize }, |app, i| {
            (Some(i as u8 + 1), nm(GROUPS[i].0.as_bytes()), val(group_value(app, count, dev, i).as_bytes()), false, false)
        });
    } else {
        for (i, (name, _)) in GROUPS.iter().enumerate() {
            let v = group_value(app, cx.store.count(), dev, i);
            let r = Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: i as u8 == row, grey: false };
            app.menu_row(lcd, i, 41 + 24 * i as i32, 24, &r);
        }
    }
    let mut p = Buf::<16>::new();
    match recent[sel.unwrap_or(0)].filter(|_| sel.is_some()) {
        Some(item) => {
            let mut t = Buf::<48>::new();
            t.set(by_radio!(b"Changed lately. OK opens ", rm08 = b"Changed lately. Push or MENU opens "));
            t.push(item.name().as_bytes());
            t.push(b"; arrows pick another.");
            p.set(b"Recent");
            if const { W > H } {
                return app.menu_help_text(lcd, w::SBAR_H, t.as_bytes(), p.as_bytes(), b"");
            }
            app.help_box(lcd, 260, 36, t.as_bytes(), p.as_bytes());
        }
        None => {
            let _ = uwrite!(p, "MENU 0 {}", row.min(8) + 1);
            if const { W > H } {
                return app.menu_help(lcd, w::SBAR_H, crate::screens::groups::Help::Note(Some(GROUPS[row.min(8) as usize].1)), p.as_bytes(), gone.as_bytes());
            }
            app.help_txt(lcd, 260, 36, GROUPS[row.min(8) as usize].1, p.as_bytes());
        }
    }
}

/// The Recent chips' room: the list's column on a landscape screen.
const RECENT_W: i32 = if const { W > H } { crate::screens::land::M_LIST_W - 62 } else { W - 62 };

/// The RM-08's Recent line (16 px, y 20 to [`LAND_TOP`]): "Recent" and the chips in the list's column.
#[inline(always)]
fn land_recent(lcd: &mut impl Panel, recent: &[Option<crate::slot::Item>; 3], sel: Option<usize>) {
    const X: i32 = 76;
    const RW: i32 = crate::screens::land::M_LIST_W - crate::screens::land::M_CUE - X;
    let (y0, y1) = (w::SBAR_H, LAND_TOP);
    let base = y0 + 17;
    lcd.fill(0, y0, 8, y1 - y0, BG);
    w::field(lcd, 8, X - 8, y0, y1, base, b"Recent", &w::st(&BODY, if sel.is_some() { BLUE } else { SUB }, BG, Align::Left));
    let names: [&[u8]; 3] = recent.map(|r| r.map_or(b"".as_slice(), |i| i.label().as_bytes()));
    if names[0].is_empty() {
        w::field(lcd, X, RW, y0, y1, base, b"nothing yet", const { &w::st(&BODY, DIM, BG, Align::Left) });
    } else {
        lcd.fill(X, y0, RW, 1, BG);
        w::chips_sel(lcd, X, y0 + 1, RW, &names, sel, BG);
        lcd.fill(X, y0 + 1 + w::CHIP_H, RW, y1 - y0 - 1 - w::CHIP_H, BG);
    }
}

/// The RM-08's rows start under its Recent line.
const LAND_TOP: i32 = w::SBAR_H + 25;

/// For the tests: whether a group's value the row has no room for shows in the help (cov/misc.rs): the RM-08's menus: beside the help, the selected row's.
#[cfg(test)]
pub(crate) const VALUE_IN_HELP: bool = true;
