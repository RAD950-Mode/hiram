//! The advanced screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::advanced::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};
use ufmt::uwrite;

/// [`Advanced`]'s drawing.
pub(super) fn render(this: Advanced, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (row, dev) = (this.row, cx.dev);
    let recent = app.recent;
    let sel = (row >= RECENT).then(|| (row - RECENT) as usize);
    if app.dirty(R_TOP, Mix::new().h(&recent).h(&sel).get()) {
        w::field(lcd, 0, 54, 21, 40, 35, b"", const { &w::st(&UI_12, SUB, BG, Align::Left) });
        w::field(lcd, 8, 46, 21, 40, 35, b"Recent", &w::st(&UI_12, if sel.is_some() { BLUE } else { SUB }, BG, Align::Left));
        let names: [&[u8]; 3] = recent.map(|r| r.map_or(b"".as_slice(), |i| i.label().as_bytes()));
        if names[0].is_empty() {
            w::field(lcd, 54, 178, 21, 40, 35, b"nothing yet", const { &w::st(&UI_12, DIM, BG, Align::Left) });
        } else {
            lcd.fill(54, 21, 178, 1, BG);
            w::chips_sel(lcd, 54, 22, 178, &names, sel, BG);
            lcd.fill(54, 39, 178, 1, BG);
        }
    }
    for (i, (name, _)) in GROUPS.iter().enumerate() {
        let v = group_value(app, cx.store.count(), dev, i);
        let r = Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: i as u8 == row, grey: false };
        app.menu_row(lcd, i, 41 + 24 * i as i32, 24, &r);
    }
    let mut p = Buf::<16>::new();
    match recent[sel.unwrap_or(0)].filter(|_| sel.is_some()) {
        Some(item) => {
            let mut t = Buf::<48>::new();
            t.set(b"Changed lately. OK opens ");
            t.push(item.name().as_bytes());
            t.push(b"; arrows pick another.");
            p.set(b"Recent");
            app.help_box(lcd, 260, 36, t.as_bytes(), p.as_bytes());
        }
        None => {
            let _ = uwrite!(p, "MENU 0 {}", row.min(8) + 1);
            app.help_txt(lcd, 260, 36, GROUPS[row.min(8) as usize].1, p.as_bytes());
        }
    }
}

/// For the tests: whether a group's value the row has no room for shows in the help (cov/misc.rs): every group's value has its row.
#[cfg(test)]
pub(crate) const VALUE_IN_HELP: bool = false;
