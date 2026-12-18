//! The shortcut screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::shortcut::*;
use crate::slot::{chan_label, Item};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};

/// [`Shortcut`]'s drawing.
pub(super) fn render(this: Shortcut, app: &mut App, lcd: &mut impl Panel) {
    if const { W <= H } && app.dirty(R_TOP, 1) {
        w::field(lcd, 8, W - 16, 22, 40, 36, b"Hold a digit on home", const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        lcd.fill(0, 41, W, 1, LINE);
    }
    let mut path = Buf::<16>::new();
    path.push(b"Hold ");
    path.push(&[b'0' + this.sel % 10]);
    if const { W > H } {
        // the RM-08: the menus' pattern, five rows across the screen scrolling with the selection, the help on
        // one line under them (no column beside the list: the user, Dec 10, 2026)
        use crate::screens::land::{nm, val, M_ROWS};
        let gone = app.menu_list(lcd, w::SBAR_H, M_ROWS, SHORTCUTS.len(), this.sel as usize, |app, d| {
            let (v, grey) = value(app, d);
            let name = if d == 9 { "Copy" } else { SHORTCUTS[d] };
            (Some(d as u8), nm(name.as_bytes()), val(v.as_bytes()), false, grey)
        });
        app.menu_help_text(lcd, w::SBAR_H, b"Push runs it now", path.as_bytes(), gone.as_bytes());
        return;
    }
    for (d, name) in SHORTCUTS.iter().enumerate() {
        let (v, grey) = value(app, d);
        let name = if d == 9 { "Copy" } else { name };
        let r = Row { num: Some(d as u8), name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: d == this.sel as usize, grey };
        app.menu_row(lcd, d, 44 + 22 * d as i32, 22, &r); // ten rows: 22 px, the menus' text
    }
    app.help_box(lcd, 268, 28, b"OK runs it. On home:", path.as_bytes());
}

/// What shortcut `d` would do now, and whether it is greyed.
fn value(app: &App, d: usize) -> (Buf<16>, bool) {
    let mut v = Buf::<16>::new();
    match d {
        0 => match app.set.home_ch {
            Some(n) => {
                let mut l = Buf::<32>::new();
                chan_label(n, &mut l);
                v.set(l.as_bytes());
            }
            None => v.set(b"none set"),
        },
        2 => app.item_text(Item::Power, true, &mut v),
        3 => app.item_text(Item::Squelch, true, &mut v),
        4 => app.item_text(Item::Watch, true, &mut v),
        5 => app.item_text(Item::Tones, true, &mut v),
        6 => app.item_text(Item::Step, true, &mut v),
        7 if app.slot(app.active()).cfg().split => v.set(b"Split"),
        7 => v.set(match app.slot(app.active()).cfg().offset.signum() {
            1 => b"+",
            -1 => b"-",
            _ => b"Simplex",
        }),
        8 => app.item_text(Item::Offset, true, &mut v),
        // KEY-23; decision 372: the direction in the value, the name short ("Copy VFO/channel" + "to
        // channel" no longer fit at 14 px)
        9 => v.set(if app.slot(app.active()).on_channel() { b"channel to VFO" } else { b"VFO to channel" }),
        _ => {}
    }
    (v, d == 6 && app.greyed(Item::Step).is_some()) // VFO-8: step is VFO only
}
