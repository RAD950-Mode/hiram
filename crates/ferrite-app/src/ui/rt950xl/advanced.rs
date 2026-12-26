//! The More menu's drawing in Ferrite XL (`ui-rt950xl`; MENU 0): the RT-950's Recent row and nine groups in the
//! 16 px roles. A group's value the row has no room for beside its name ("Watch and scan" and "Scanning") shows at
//! the start of the help box while the row is selected, as the RM-08's menus show it beside their help.

use crate::screens::advanced::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};
use ufmt::uwrite;

/// The Recent row (top, bottom, baseline), the groups' first row and their pitch, the help box's top.
const HEAD: (i32, i32, i32) = (w::SBAR_H + 1, w::SBAR_H + 23, w::SBAR_H + 18);
const ROWS_Y: i32 = HEAD.1 + 1;
const ROW_H: i32 = 22;
/// The groups that show (of nine; they scroll), leaving the help box five lines or more.
const SHOWN: usize = ((w::HINT_Y - 2 - crate::screens::xl::HELP_H - 2 - ROWS_Y) / ROW_H) as usize;
const HELP_Y: i32 = ROWS_Y + SHOWN as i32 * ROW_H + 2;
/// Where the Recent row's chips start, right of its label.
const CHIPS_X: i32 = 78;

/// For the tests: a group's value the row has no room for shows in the help box (cov/misc.rs).
#[cfg(test)]
pub(crate) const VALUE_IN_HELP: bool = true;

/// Whether a menu row shows `value` beside `name` (`widgets::list_row`'s 16 px rule).
fn fits(name: &[u8], value: &[u8]) -> bool {
    value.is_empty() || 25 + text4_width(name, &MENU) + 8 + text4_width(value, &MENU) <= W - 8
}

/// [`Advanced`]'s drawing.
pub(super) fn render(this: Advanced, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (row, dev) = (this.row, cx.dev);
    let recent = app.recent;
    let sel = (row >= RECENT).then(|| (row - RECENT) as usize);
    if app.dirty(R_TOP, Mix::new().h(&recent).h(&sel).get()) {
        w::field(lcd, 0, CHIPS_X, HEAD.0, HEAD.1, HEAD.2, b"", const { &w::st(&BODY, SUB, BG, Align::Left) });
        w::field(lcd, 8, CHIPS_X - 8, HEAD.0, HEAD.1, HEAD.2, b"Recent", &w::st(&BODY, if sel.is_some() { BLUE } else { SUB }, BG, Align::Left));
        let mut names: [&[u8]; 3] = recent.map(|r| r.map_or(b"".as_slice(), |i| i.label().as_bytes()));
        // the ones that fit; the picked one always, those before it making room (a third chip could be picked unseen)
        for i in 0..3 {
            let used: i32 = names[..=i].iter().filter(|n| !n.is_empty()).map(|n| text4_width(n, &BODY) + 14).sum();
            if used - 4 > W - 8 - CHIPS_X {
                match sel {
                    Some(s) if s >= i => names[..i].fill(b""),
                    _ => names[i] = b"",
                }
            }
        }
        if recent[0].is_none() {
            w::field(lcd, CHIPS_X, W - 8 - CHIPS_X, HEAD.0, HEAD.1, HEAD.2, b"nothing yet", const { &w::st(&BODY, DIM, BG, Align::Left) });
        } else {
            w::chips_sel(lcd, CHIPS_X, HEAD.0, W - 8 - CHIPS_X, &names, sel, BG);
        }
    }
    let mut gone = Buf::<24>::new();
    let top = crate::screens::xl::menu_top(if row >= RECENT { 0 } else { row as usize }, GROUPS.len(), SHOWN);
    for (k, (i, (name, _))) in GROUPS.iter().enumerate().skip(top).take(SHOWN).enumerate() {
        let v = group_value(app, cx.store.count(), dev, i);
        if i as u8 == row && !fits(name.as_bytes(), v.as_bytes()) {
            gone.set(v.as_bytes());
        }
        // (its last letters ended in the margin: the comma's three characters are its room)
        let name = if i == 3 { "Decoders, alerts" } else { name };
        let r = Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: i as u8 == row, grey: false };
        app.menu_row(lcd, k, ROWS_Y + ROW_H * k as i32, ROW_H, &r);
    }
    // DISP-24: the cue at the right while groups are out of sight
    app.scroll_cue(lcd, (0, SHOWN), ROWS_Y, SHOWN as i32 * ROW_H, GROUPS.len() > SHOWN, top as u32, SHOWN as u32, GROUPS.len() as u32);
    let mut p = Buf::<16>::new();
    let h = w::HINT_Y - 2 - HELP_Y;
    match recent[sel.unwrap_or(0)].filter(|_| sel.is_some()) {
        Some(item) => {
            let mut t = Buf::<48>::new();
            t.set(b"Changed lately. OK opens ");
            t.push(item.name().as_bytes());
            t.push(b"; arrows pick another.");
            p.set(b"Recent");
            app.help_box(lcd, HELP_Y, h, t.as_bytes(), p.as_bytes());
        }
        None => {
            let _ = uwrite!(p, "MENU 0 {}", row.min(8) + 1);
            let help = GROUPS[row.min(8) as usize].1;
            if gone.is_empty() {
                app.help_txt(lcd, HELP_Y, h, help, p.as_bytes());
            } else {
                // the value the row had no room for, first
                let mut t = Buf::<160>::new();
                t.set(gone.as_bytes());
                t.push(" \u{b7} ".as_bytes());
                t.push(crate::text::load(help).as_bytes());
                app.help_box(lcd, HELP_Y, h, t.as_bytes(), p.as_bytes());
            }
        }
    }
}
