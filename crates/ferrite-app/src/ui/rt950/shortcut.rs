//! The shortcut screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::shortcut::*;
use crate::slot::{chan_label, Item};
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};

/// [`Shortcut`]'s drawing.
pub(super) fn render(this: Shortcut, app: &mut App, lcd: &mut impl Panel) {
    if app.dirty(R_TOP, 1) {
        w::field(lcd, 8, 224, 22, 40, 36, b"Hold a digit on home", const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
        lcd.fill(0, 41, 240, 1, LINE);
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
        app.menu_row(lcd, d, 44 + 22 * d as i32, 22, &r); // ten rows: 22 px, the menus' text
    }
    let mut path = Buf::<16>::new();
    path.push(b"Hold ");
    path.push(&[b'0' + this.sel % 10]);
    app.help_box(lcd, 268, 28, b"OK runs it. On home:", path.as_bytes());
}
