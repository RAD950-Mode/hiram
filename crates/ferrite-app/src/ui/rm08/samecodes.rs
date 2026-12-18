//! The samecodes screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::samecodes::*;
use crate::settings::SAME_CODES;
use crate::App;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::{Buf, Zero};
use ufmt::uwrite;

/// [`SameCodes`]'s drawing.
pub(super) fn render(this: SameCodes, app: &mut App, lcd: &mut impl Panel) {
    app.page(lcd, app.set.wx_region());
    if !app.set.wx_region() {
        app.list_head(lcd, b"Location codes", b"");
        app.empty(lcd, b"US and Canada only", b"SAME alerts aren't sent here");
        return;
    }
    let used = app.set.same_codes.iter().filter(|&&c| c != 0).count();
    let mut r = Buf::<16>::new();
    let _ = uwrite!(r, "{} of {}", used, SAME_CODES);
    let left: &[u8] = if app.set.region == 2 { b"CLC codes" } else { b"FIPS codes" };
    app.list_head(lcd, left, r.as_bytes());
    for k in 0..SAME_CODES {
        let mut name = Buf::<8>::new();
        let _ = uwrite!(name, "{}", k + 1);
        let mut v = Buf::<16>::new();
        let sel = k == this.cur as usize;
        if sel && this.edit {
            for j in 0..DIGITS {
                v.push(&[if j < this.n { b'0' + this.digit(j) } else { b'_' }]);
            }
        } else {
            match app.set.same_codes[k] {
                0 => v.set(b"-"),
                c => {
                    let _ = uwrite!(v, "{}", Zero(c, 6));
                }
            }
        }
        if const { W > H } {
            // landscape: eight 22 px rows in the list's column, the help beside them
            // (the RM-08's 16 px list header is taller: 21 px rows, the eight above the hint bar)
            const RH: i32 = if ferrite_ui::fonts::LARGE { 21 } else { 22 };
            app.land_row1(lcd, k, crate::screens::lists::LIST_Y + RH * k as i32, RH, name.as_bytes(), v.as_bytes(), false, sel, false);
        } else {
            app.row1(lcd, k, name.as_bytes(), v.as_bytes(), false, sel, false);
        }
    }
    let help = if used == 0 {
        txt!("None set: every warning shows. Six digits each.")
    } else {
        txt!("A warning shows when one of its areas is here.")
    };
    if const { W > H } {
        return app.land_help(lcd, crate::screens::lists::LIST_Y, crate::screens::groups::Help::Note(Some(help)), b"MENU 0 4 5 2");
    }
    // a short screen: the eight rows leave no room for the box
    use crate::screens::lists::{LIST_Y, ROW1_H};
    if LIST_Y + SAME_CODES as i32 * ROW1_H <= ferrite_ui::widgets::HINT_Y - 38 {
        app.help_txt(lcd, ferrite_ui::widgets::HINT_Y - 38, 34, help, b"MENU 0 4 5 2");
    }
}
