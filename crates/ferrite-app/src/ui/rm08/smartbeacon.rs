//! The smartbeacon screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::smartbeacon::*;
use crate::screens::lists::ROWS1_FULL;
use crate::aprs::{SB_N, SB_NAMES};
use crate::App;
use ferrite_ui::fonts::LARGE;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;

/// [`SmartBeacon`]'s drawing.
pub(super) fn render(this: SmartBeacon, app: &mut App, lcd: &mut impl Panel) {
    app.page(lcd, 0u8);
    let c = *app.aprs_cfg();
    let v = c.sb_values();
    app.list_head(lcd, b"Smart beacons", if c.smart() { b"" } else { b"not in use" });
    let mut b = Buf::<40>::new();
    if LARGE {
        // (the RM-08's 26 px rows: six show, scrolled to keep the focus, and no room for the help)
        let top = first_row(this.row as usize, VIS);
        for k in 0..VIS {
            let i = top + k;
            if i == 0 {
                app.row1(lcd, k, b"Preset", SB_NAMES[c.sb_preset as usize % SB_NAMES.len()].as_bytes(), c.sb_preset != 0, this.row == 0, false);
            } else {
                value_text(&v, i - 1, app.set.units, &mut b);
                app.row1(lcd, k, NAMES[i - 1], b.as_bytes(), false, this.row as usize == i, false);
            }
        }
        app.scroll_cue(lcd, (0, VIS), crate::screens::lists::LIST_Y, VIS as i32 * crate::screens::lists::ROW1_H, true, top as u32, VIS as u32, 1 + SB_N as u32);
        return;
    }
    app.row1(lcd, 0, b"Preset", SB_NAMES[c.sb_preset as usize % SB_NAMES.len()].as_bytes(), c.sb_preset != 0, this.row == 0, false);
    for (i, name) in NAMES.iter().enumerate() {
        value_text(&v, i, app.set.units, &mut b);
        app.row1(lcd, 1 + i, name, b.as_bytes(), false, this.row as usize == 1 + i, false);
    }
    let help = if c.smart() {
        txt!("Slow rate under the slow speed, fast rate from the fast speed; a turn beacons sooner.")
    } else {
        txt!("Used when the beacon mode is Smart.")
    };
    app.help_txt(lcd, ferrite_ui::widgets::HINT_Y - 52, 48, help, b"MENU 0 5 6 6");
}

/// The value rows' names, in [`crate::aprs::SB_LIMITS`]' order.
/// The rows a page shows: all of them, or as many as the RM-08's rows let.
const VIS: usize = if LARGE { ROWS1_FULL as usize } else { 1 + SB_N };

/// The first row shown with `row` focused and `vis` rows on the page: the focus kept on it, the last page full.
fn first_row(row: usize, vis: usize) -> usize {
    (row + 1).saturating_sub(vis).min(1 + SB_N - vis)
}
