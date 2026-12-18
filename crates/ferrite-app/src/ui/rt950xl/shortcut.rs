//! The shortcut map's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's ten rows in the 16 px roles, 20 px apart
//! so the help under them keeps two lines.

use crate::screens::shortcut::*;
use crate::slot::{chan_label, Item};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};

/// [`Shortcut`]'s drawing.
pub(super) fn render(this: Shortcut, app: &mut App, lcd: &mut impl Panel) {
    if app.dirty(R_TOP, 1) {
        w::field(lcd, 8, W - 16, w::SBAR_H, RULE, w::SBAR_H + 17, b"Hold a digit on home", const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        lcd.fill(0, RULE, W, 1, LINE);
    }
    for (d, name) in SHORTCUTS.iter().enumerate() {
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
        let grey = d == 6 && app.greyed(Item::Step).is_some(); // VFO-8: step is VFO only
        let name = if d == 9 { "Copy" } else { name };
        let r = Row { num: Some(d as u8), name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: d == this.sel as usize, grey };
        app.menu_row(lcd, d, RULE + 1 + 20 * d as i32, 20, &r); // ten rows: 20 px, the menus' text
    }
    let mut path = Buf::<16>::new();
    path.push(b"Hold ");
    path.push(&[b'0' + this.sel % 10]);
    const HELP_Y: i32 = RULE + 1 + 10 * 20 + 2;
    app.help_box(lcd, HELP_Y, w::HINT_Y - 1 - HELP_Y, b"OK runs it. On home:", path.as_bytes());
}

/// The heading's rule (the rows start under it).
const RULE: i32 = w::SBAR_H + 21;
