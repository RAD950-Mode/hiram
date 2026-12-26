//! The quick screen's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's ten rows in the 16 px roles. The slot line
//! is XL's own (`screens::xl::slot_line`), the rows keep their 22 px (the menus' text, decision 372) and scroll, seven
//! showing, so the help box holds the whole help above the taller hint bar.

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

/// The slot line (top, bottom, baseline), its rule at the bottom, and the first row's top.
const HEAD: (i32, i32, i32) = crate::screens::xl::HEAD;
const RULE: i32 = HEAD.1;
const ROWS_Y: i32 = RULE + 1;
/// The rows that show (of ten; they scroll), and the help box under them: five lines of the 16 px text or more,
/// 2 px clear of the hint bar.
const SHOWN: usize = ((w::HINT_Y - 2 - crate::screens::xl::HELP_H - 2 - ROWS_Y) / 22) as usize;
const HELP: (i32, i32) = (ROWS_Y + SHOWN as i32 * 22 + 2, w::HINT_Y - 2 - (ROWS_Y + SHOWN as i32 * 22 + 2));
/// Where the header's text starts after the slot letter.
const HX: i32 = crate::screens::xl::HEAD_X;
/// FM's rows: under the frequency's line and "Broadcast FM"'s.
const FM_ROWS_Y: i32 = RULE + 22;

/// [`Quick`]'s drawing.
pub(super) fn render(this: Quick, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let row = this.row;
    if bcast(app) {
        // (the ten settings' cue gone first, so FM's rows draw without it)
        app.scroll_cue(lcd, (0, 0), ROWS_Y, SHOWN as i32 * 22, false, 0, SHOWN as u32, QUICK.len() as u32);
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
        // MENU-13: whose settings these are
        crate::screens::xl::slot_line(lcd, a, head.as_bytes(), f, m.as_bytes());
    }
    let top = crate::screens::xl::menu_top(row as usize, QUICK.len(), SHOWN);
    for (k, (i, item)) in QUICK.into_iter().enumerate().skip(top).take(SHOWN).enumerate() {
        let v = row_value(app, item);
        let r = Row {
            num: Some(((i + 1) % 10) as u8),
            name: item.name().as_bytes(),
            value: v.as_bytes(),
            dot: !app.is_default(item),
            selected: i as u8 == row,
            grey: app.greyed(item).is_some(),
        };
        app.menu_row(lcd, k, ROWS_Y + 22 * k as i32, 22, &r); // 22 px, the menus' text (decision 372); they scroll
    }
    // DISP-24: the cue at the right while rows are out of sight
    app.scroll_cue(lcd, (0, SHOWN), ROWS_Y, SHOWN as i32 * 22, QUICK.len() > SHOWN, top as u32, SHOWN as u32, QUICK.len() as u32);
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
    app.help_note(lcd, HELP.0, HELP.1, help, p.as_bytes());
}

/// The header's band: the slot's letter, the rest cleared.
fn top_band(lcd: &mut impl Panel, a: u8) {
    lcd.fill(0, HEAD.0, HX, HEAD.1 - HEAD.0, BG);
    w::badge(lcd, 8, HEAD.0 + (HEAD.1 - HEAD.0 - w::BADGE) / 2, a, true, BG);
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
        // the frequency beside the slot's letter, "Broadcast FM" on the line under it (together they don't fit one)
        lcd.fill(0, RULE, W, 1, BG); // (the settings' rule here goes: FM's is under "Broadcast FM")
        top_band(lcd, a);
        w::field(lcd, HX, W - 8 - HX, HEAD.0, HEAD.1, HEAD.2, fb.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        w::field(lcd, HX, W - 8 - HX, RULE, FM_ROWS_Y - 1, RULE + 17, b"Broadcast FM", const { &w::st(&BODY, SUB, BG, Align::Left) });
        lcd.fill(0, FM_ROWS_Y - 1, W, 1, LINE);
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
        app.menu_row(lcd, i as usize, FM_ROWS_Y + 25 * i as i32, 25, &r);
    }
    let i = row.min(FM_ROWS + 1);
    let help = match i {
        _ if i < FM_ROWS => fm::OPTIONS[i as usize].1,
        _ if i == FM_ROWS => txt!("Your broadcast channels: OK plays one.", rm08 = "Your broadcast channels: Push or MENU plays one."),
        _ => txt!("Every setting, by group."),
    };
    let mut p = Buf::<16>::new();
    let _ = uwrite!(p, "MENU {}", if i <= FM_ROWS { i + 1 } else { 0 });
    // FM's six rows leave room for two lines of help
    const FM_HELP: i32 = FM_ROWS_Y + 25 * (FM_ROWS as i32 + 2) + 6;
    app.help_txt(lcd, FM_HELP, w::HINT_Y - 2 - FM_HELP, help, p.as_bytes());
}

/// DISP-31: the slot moved into or out of the broadcast band with the screen open, so the rows' pitch changed (22 px
/// for the ten settings, 25 px for FM's six): blank the rows' area and redraw every row, or the old layout's rows
/// stay where the new one draws none (the monkey's seed 1001: Quick, then an FM station retunes the slot).
fn body_relayout(app: &mut App, lcd: &mut impl Panel) {
    lcd.fill(0, ROWS_Y, W, w::HINT_Y - ROWS_Y, BG);
    app.forget(R_ROW, QUICK.len());
    app.forget(R_HELP, 1);
}
