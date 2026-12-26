//! The quick screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::quick::*;
use crate::screens::fm;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{band_name, chan_label, mode_chip, Item, QUICK};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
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
        w::badge(lcd, 8, HB.0, a, true, BG);
        w::field(lcd, HB.1 - 4, 4, 21 + w::TOP_DY, 39 + w::TOP_DY, 35 + w::TOP_DY, b"", const { &w::st(&BODY, SUB, BG, Align::Left) });
        // a longer head ("VFO · 1.25 m") moves the frequency right: it has room to spare
        let hw = ferrite_ui::gfx::text4_width(head.as_bytes(), &BODY).max(66) + HB.2;
        w::field(lcd, HB.1, hw, 21 + w::TOP_DY, 39 + w::TOP_DY, 35 + w::TOP_DY, head.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
        let mut fb = [0u8; 16];
        let n = ferrite_core::freq::format(f, &mut fb);
        w::field(lcd, HB.1 + hw, W - 40 - HB.1 - hw, 21 + w::TOP_DY, 39 + w::TOP_DY, 35 + w::TOP_DY, &fb[..n], const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        w::field(lcd, W - 40, 32, 21 + w::TOP_DY, 39 + w::TOP_DY, 35 + w::TOP_DY, m.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
        lcd.fill(0, 40, W, 1, LINE);
    }
    let mut gone = Buf::<24>::new();
    if w::SHORT {
        // the RM-08's menus: five rows under the header, scrolling (no Battery Save row: 0 More in its place)
        use crate::screens::land::{nm, val};
        let skip = |j: usize| if crate::NO_BSAVE && j >= GONE as usize { j + 1 } else { j };
        let n = QUICK.len() - crate::NO_BSAVE as usize;
        let sel = if crate::NO_BSAVE && row > GONE { row as usize - 1 } else { row as usize };
        gone = app.menu_list(lcd, 41, crate::screens::land::M_ROWS - 1, n, sel, |app, j| {
            let i = skip(j);
            let item = QUICK[i];
            (Some(((i + 1) % 10) as u8), nm(item.name().as_bytes()), val(row_value(app, item).as_bytes()), !app.is_default(item), app.greyed(item).is_some())
        });
    }
    for (i, item) in QUICK.into_iter().enumerate() {
        if crate::NO_BSAVE && i == GONE as usize {
            continue; // the RM-08: no Battery Save row; 0 More moves up into its place
        }
        let v = row_value(app, item);
        let r = Row {
            num: Some(((i + 1) % 10) as u8),
            name: item.name().as_bytes(),
            value: v.as_bytes(),
            dot: !app.is_default(item),
            selected: i as u8 == row,
            grey: app.greyed(item).is_some(),
        };
        if w::SHORT {
            // (drawn by menu_list above)
        } else {
            app.menu_row(lcd, i, 41 + 22 * i as i32, 22, &r); // ten rows: 22 px, the menus' text (decision 372)
        }
    }
    let item = QUICK[row as usize];
    let why = app.greyed(item);
    let mut p = Buf::<16>::new();
    let _ = uwrite!(p, "MENU {}", (row + 1) % 10);
    use crate::screens::groups::Help;
    let help = match why {
        _ if item == Item::Tones && heard(app) != 0 => Help::Why("Push uses the heard tone."),
        Some(w) => Help::Why(w),
        None => Help::Note(Some(item.help(!sl.on_channel()))),
    };
    if w::SHORT {
        app.menu_help(lcd, 41, help, p.as_bytes(), gone.as_bytes());
    } else {
        app.help_note(lcd, HELP.0, HELP.1, help, p.as_bytes());
    }
}

/// The header's slot letter: its top, where the text after it starts, the gap before the frequency. On the RM-08
/// the 17 px letter fills the row from the status bar to the rule at 40 with its letter on the text's baseline, and
/// the text starts clear of it (it used to start inside it, cutting its right edge; the user, Dec 10, 2026).
const HB: (i32, i32, i32) = if LARGE { (w::SBAR_H, 30, 8) } else { (23, 26, 0) };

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
        w::badge(lcd, 8, HB.0, a, true, BG);
        w::field(lcd, HB.1 - 4, 4, 21 + w::TOP_DY, 39 + w::TOP_DY, 35 + w::TOP_DY, b"", const { &w::st(&BODY, SUB, BG, Align::Left) });
        // (the RM-08's 16 px: "100.6 MHz" is 90 px)
        const FW: i32 = if LARGE { 96 } else { 66 };
        w::field(lcd, HB.1, FW, 21 + w::TOP_DY, 39 + w::TOP_DY, 35 + w::TOP_DY, fb.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        w::field(lcd, HB.1 + FW, W - 8 - HB.1 - FW, 21 + w::TOP_DY, 39 + w::TOP_DY, 35 + w::TOP_DY, "Broadcast FM".as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
        lcd.fill(0, 40, W, 1, LINE);
    }
    let mut gone = Buf::<24>::new();
    if w::SHORT {
        // the RM-08's menus: five rows under the header, scrolling
        gone = app.menu_list(lcd, 41, crate::screens::land::M_ROWS - 1, FM_ROWS as usize + 2, row as usize, |app, i| {
            let i = i as u8;
            let mut v = Buf::<24>::new();
            let (name, dot) = if i < FM_ROWS {
                (fm::OPTIONS[i as usize].0, fm::option_text(app, cx.dev, i, &mut v))
            } else {
                v.set(b">");
                (if i == FM_ROWS { "Saved stations" } else { "More" }, false)
            };
            (Some(if i <= FM_ROWS { i + 1 } else { 0 }), crate::screens::land::nm(name.as_bytes()), v, dot, false)
        });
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
        if w::SHORT {
            // (drawn by menu_list above)
        } else {
            app.menu_row(lcd, i as usize, 41 + 25 * i as i32, 25, &r);
        }
    }
    let i = row.min(FM_ROWS + 1);
    let help = match i {
        _ if i < FM_ROWS => fm::OPTIONS[i as usize].1,
        _ if i == FM_ROWS => txt!("Your broadcast channels: OK plays one.", rm08 = "Your broadcast channels: Push or MENU plays one."),
        _ => txt!("Every setting, by group."),
    };
    let mut p = Buf::<16>::new();
    let _ = uwrite!(p, "MENU {}", if i <= FM_ROWS { i + 1 } else { 0 });
    if w::SHORT {
        app.menu_help(lcd, 41, crate::screens::groups::Help::Note(Some(help)), p.as_bytes(), gone.as_bytes());
    } else {
        app.help_txt(lcd, HELP.0, HELP.1, help, p.as_bytes());
    }
}

/// DISP-31: the slot moved into or out of the broadcast band with the screen open, so the rows' pitch changed (22 px
/// for the ten settings, 25 px for FM's six): blank the rows' area and redraw every row, or the old layout's rows
/// stay where the new one draws none (the monkey's seed 1001: Quick, then an FM station retunes the slot).
fn body_relayout(app: &mut App, lcd: &mut impl Panel) {
    lcd.fill(0, 41, if w::SHORT { crate::screens::land::M_LIST_W } else { W }, HELP.0 - 41, BG);
    app.forget(R_ROW, QUICK.len());
}

/// The help box under the rows: (y, height); the short screen's rows end there too.
const HELP: (i32, i32) = if w::SHORT { (w::HINT_Y, 0) } else { (265, 33) };
