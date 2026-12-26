//! The quick screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::quick::*;
use crate::screens::fm;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{band_name, chan_label, mode_chip, Item, QUICK};
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};
use ufmt::uwrite;

/// [`Quick`]'s drawing.
pub(super) fn render(this: Quick, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let row = this.row;
    if bcast(app) {
        return render_fm(app, lcd, cx, row);
    }
    let a = app.active;
    let sl = app.slots[a as usize];
    let mut head = Buf::<32>::new();
    if sl.on_channel() {
        chan_label(sl.ch.map_or(0, |c| c.num), &mut head);
    } else {
        head.push("VFO \u{b7} ".as_bytes());
        head.push(band_name(sl.freq()).as_bytes());
    }
    let mut m = Buf::<16>::new();
    mode_chip(sl.cfg(), &mut m);
    let f = sl.freq();
    if let Some(clear) = app.dirty_shape(R_TOP, Mix::new().h(&a).h(&head).h(&m).h(&f).get(), false) {
        if clear {
            body_relayout(app, lcd);
        }
        // MENU-13: whose settings these are.
        w::badge(lcd, 8, 23, a, true, BG);
        w::field(lcd, 22, 4, 21, 39, 35, b"", const { &w::st(&UI_12, SUB, BG, Align::Left) });
        // a longer head ("VFO · 1.25 m") moves the frequency right: it has room to spare
        let hw = (ferrite_ui::gfx::text4_width(head.as_bytes(), &UI_12) + 7).max(66);
        w::field(lcd, 26, hw, 21, 39, 35, head.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
        let mut fb = [0u8; 16];
        let n = ferrite_core::freq::format(f, &mut fb);
        w::field(lcd, 26 + hw, 174 - hw, 21, 39, 35, &fb[..n], const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
        w::field(lcd, 200, 32, 21, 39, 35, m.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Right) });
        lcd.fill(0, 40, 240, 1, LINE);
    }
    for (i, item) in QUICK.into_iter().enumerate() {
        let v = row_value(app, item);
        let r = Row {
            num: Some(((i + 1) % 10) as u8),
            name: item.name().as_bytes(),
            value: v.as_bytes(),
            dot: !app.is_default(item),
            selected: i as u8 == row,
            grey: app.greyed(item).is_some(),
        };
        app.menu_row(lcd, i, 41 + 22 * i as i32, 22, &r); // ten rows: 22 px, the menus' text (decision 372)
    }
    let item = QUICK[row as usize];
    let why = app.greyed(item);
    let mut p = Buf::<16>::new();
    let _ = uwrite!(p, "MENU {}", (row + 1) % 10);
    use crate::screens::groups::Help;
    let help = match why {
        _ if item == Item::Tones && heard(app) != 0 => Help::Why("OK uses the heard tone."),
        Some(w) => Help::Why(w),
        None => Help::Note(Some(item.help(!sl.on_channel()))),
    };
    app.help_note(lcd, 265, 33, help, p.as_bytes());
}

/// BCR-28: FM's rows for a slot in the broadcast band, in quick settings' own style.
fn render_fm(app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>, row: u8) {
    let a = app.active;
    let f = (app.tuned_freq(a) / 1000) as u16;
    let mut fb = Buf::<16>::new();
    fm::fm_mhz(f, &mut fb);
    fb.push(b" MHz");
    if let Some(clear) = app.dirty_shape(R_TOP, Mix::new().h(&a).h(&fb).get(), true) {
        if clear {
            body_relayout(app, lcd);
        }
        w::badge(lcd, 8, 23, a, true, BG);
        w::field(lcd, 22, 4, 21, 39, 35, b"", const { &w::st(&UI_12, SUB, BG, Align::Left) });
        w::field(lcd, 26, 66, 21, 39, 35, fb.as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
        w::field(lcd, 92, 140, 21, 39, 35, "Broadcast FM".as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Right) });
        lcd.fill(0, 40, 240, 1, LINE);
    }
    for i in 0..=FM_ROWS + 1 {
        let mut v = Buf::<24>::new();
        let (name, dot) = if i < FM_ROWS {
            (fm::OPTIONS[i as usize].0, fm::option_text(app, cx.dev, i, &mut v))
        } else {
            v.set(b">");
            (if i == FM_ROWS { "Saved stations" } else { "More" }, false)
        };
        let num = if i <= FM_ROWS { i + 1 } else { 0 };
        let r = Row { num: Some(num), name: name.as_bytes(), value: v.as_bytes(), dot, selected: i == row, grey: false };
        app.menu_row(lcd, i as usize, 41 + 25 * i as i32, 25, &r);
    }
    let i = row.min(FM_ROWS + 1);
    let help = match i {
        _ if i < FM_ROWS => fm::OPTIONS[i as usize].1,
        _ if i == FM_ROWS => txt!("Your broadcast channels: OK plays one.", rm08 = "Your broadcast channels: Push or MENU plays one."),
        _ => txt!("Every setting, by group."),
    };
    let mut p = Buf::<16>::new();
    let _ = uwrite!(p, "MENU {}", if i <= FM_ROWS { i + 1 } else { 0 });
    app.help_txt(lcd, 265, 33, help, p.as_bytes());
}

/// DISP-31: the slot moved into or out of the broadcast band with the screen open, so the rows' pitch changed (22 px
/// for the ten settings, 25 px for FM's six): blank the rows' area and redraw every row, or the old layout's rows
/// stay where the new one draws none (the monkey's seed 1001: Quick, then an FM station retunes the slot).
fn body_relayout(app: &mut App, lcd: &mut impl Panel) {
    lcd.fill(0, 41, 240, 265 - 41, BG);
    app.forget(R_ROW, QUICK.len());
}
