//! The value editor's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's box in the 16 px text. The heading and the
//! default take a line each (side by side they don't fit the 240 px width), the picker's rows are 20 px, and the
//! next quick rows fill what is left above the hint bar.

use crate::screens::value::*;
use crate::screens::forms::picker;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{Item, QUICK};
use crate::App;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};
use ufmt::uwrite;

const BOX_Y: i32 = 44;
/// The box's height: squelch's levels, bar and three lines of note take more than a picker.
const fn box_h(item: Item) -> i32 {
    if matches!(item, Item::Squelch) { 222 } else { 200 }
}
/// The heading's and the default's baselines inside the box.
const HEAD_BASE: i32 = BOX_Y + 21;
const DEF_BASE: i32 = BOX_Y + 41;
/// The value's rows (top, bottom) and the picker's (or the squelch levels') top.
const VAL: (i32, i32) = (BOX_Y + 46, BOX_Y + 92);
const SUB_Y: i32 = BOX_Y + 94;
/// The picker's rows: five of 20 px.
const PICK_H: i32 = 20;

/// [`Value`]'s drawing.
pub(super) fn render(this: Value, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    app.editor_head(lcd, cx);
    let item = this.item;
    let a = app.active;
    let (v, n) = cur(app, item);
    let qi = QUICK.iter().position(|&q| q == item);
    let mut vt = Buf::<16>::new();
    text_of(app, item, v, &mut vt);
    if item == Item::Mode {
        // VFO-4.1: the mode with its width, so FM and NFM read apart (the heading's default stays the name)
        vt.push(mode_width(vt.as_bytes()).as_bytes());
    }
    let grey = app.greyed(item);
    // The box's frame and heading: number, name, default and whose.
    let mut def = Buf::<32>::new();
    let mut dt = Buf::<16>::new();
    let d = match item {
        Item::Watch | Item::BatterySave => 1,
        _ => item.default_of(),
    };
    text_of(app, item, d, &mut dt);
    def.push(b"default ");
    def.push(dt.as_bytes());
    def.push(" \u{b7} ".as_bytes());
    def.push(match item {
        Item::Watch | Item::BatterySave => b"radio".as_slice(),
        _ if app.slots[a as usize].on_channel() => b"channel",
        _ => b"VFO",
    });
    if app.dirty(R_NOTE, Mix::new().h(&item).h(&def).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 41, W, box_h(item) + 6, BG, |b| {
            b.frame_r(6, BOX_Y, W - 12, box_h(item), 3, BLUE);
            let mut h = Buf::<24>::new();
            if let Some(i) = qi {
                let _ = uwrite!(h, "{} ", (i + 1) % 10);
            }
            h.push(item.name().as_bytes());
            w::field(b, 14, W - 28, HEAD_BASE - 18, HEAD_BASE + 4, HEAD_BASE, h.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
            // the default on its own line; "default " goes where the whole doesn't fit ("default Simplex · channel")
            let d = def.as_bytes();
            let d = if text4_width(d, &BODY) > W - 28 { d.strip_prefix(b"default ".as_slice()).unwrap_or(d) } else { d };
            w::field(b, 14, W - 28, DEF_BASE - 17, DEF_BASE + 4, DEF_BASE, w::fit(d, &BODY, W - 28), const { &w::st(&BODY, SUB, BG, Align::Left) });
        });
        for r in [R_FREQ, R_SUB, R_INFO, R_HELP] {
            app.drawn.hash[r] = 0; // inside the box just cleared
        }
    }
    // The value, large, between the arrows; greyed with why (MENU-14).
    let mut txl = Buf::<24>::new();
    if item == Item::Offset {
        tx_line(app, v, &mut txl);
    }
    if app.dirty(R_FREQ, Mix::new().h(&vt).h(&grey).h(&txl).get()) {
        let (y0, y1) = VAL;
        ferrite_ui::canvas::banded(lcd, 12, y0, W - 24, y1 - y0, BG, |b| {
            let col = if grey.is_some() { DIM } else { TEXT };
            let numeric = vt.as_bytes().iter().all(|c| c.is_ascii_digit());
            // the arrows' middle: the value's, or the value line's above the TX line
            let (tw, mid) = if numeric {
                let tw = text4_width(vt.as_bytes(), &DIG_46);
                b.text4_rows(W / 2 - tw / 2, y1 - 4, vt.as_bytes(), &DIG_46, col, BG, y0, y1);
                (tw, y0 + 22)
            } else {
                let vy = if txl.is_empty() { y0 + 12 } else { y0 + 2 };
                let vt = w::fit(vt.as_bytes(), &BODY_B, W - 80);
                w::field(b, 40, W - 80, vy, vy + 22, vy + 17, vt, &w::st(&BODY_B, col, BG, Align::Center));
                (text4_width(vt, &BODY_B), vy + 11)
            };
            if !txl.is_empty() {
                w::field(b, 40, W - 80, y0 + 24, y0 + 44, y0 + 40, txl.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
            }
            let ax = (tw / 2 + 22).min(W / 2 - 22);
            b.tri(W / 2 - ax - 10, mid - 6, 12, 2, SUB);
            b.tri(W / 2 + ax, mid - 6, 12, 3, SUB);
        });
    }
    if item == Item::Squelch {
        let l = app.sq_level(a) as i32; // Global shows the slot's level it uses
        squelch(app, lcd, cx, l);
    } else if app.dirty(R_SUB, Mix::new().h(&v).h(&n).h(&grey).get()) {
        let y = SUB_Y;
        match grey {
            Some(why) => {
                ferrite_ui::canvas::banded(lcd, 12, y, W - 24, 5 * PICK_H, BG, |b| {
                    w::wrap(b, 14, W - 28, y + 4, y + 5 * PICK_H, y + 4 + BODY_ASC, BODY_STEP, why.as_bytes(), &BODY, AMBER, BG);
                });
            }
            None => picker(lcd, 40, y, W - 80, 5, PICK_H, v, n, &|i, b| text_of(app, item, i, b), BG),
        }
    }
    // The next quick rows, under the box (the mock-up's 2-5), as many as fit.
    let next_y = BOX_Y + box_h(item) + 4;
    let start = qi.map_or(0, |i| i + 1);
    for k in 0..((w::HINT_Y - next_y) / 22).clamp(0, 4) as usize {
        let i = (start + k) % 9;
        let it = QUICK[i];
        let mut val = Buf::<16>::new();
        app.item_text(it, true, &mut val);
        let r = Row {
            num: Some(((i + 1) % 10) as u8),
            name: it.name().as_bytes(),
            value: val.as_bytes(),
            dot: !app.is_default(it),
            selected: false,
            grey: app.greyed(it).is_some(),
        };
        app.list_row(lcd, k, next_y + 22 * k as i32, 22, &r);
    }
}

/// Squelch: the ten levels, and the signal now against where audio opens (SQL-7: live).
fn squelch(app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>, v: i32) {
    let y = SUB_Y;
    // the levels and the bar keep the RT-950's size, centred in the box
    const OX: i32 = (W - 240) / 2;
    if app.dirty(R_SUB, Mix::new().h(&v).get()) {
        ferrite_ui::canvas::banded(lcd, 11, y, W - 20, 46, BG, |b| {
            for i in 0..10 {
                let x = OX + 15 + i * 22;
                b.fill_r(x, y, 14, 5, 1, if i <= v { BLUE } else { LINE });
                w::field(b, x - 4, 22, y + 6, y + 25, y + 22, &[b'0' + i as u8], const { &w::st(&BODY, SUB, BG, Align::Center) });
            }
            w::field(b, 15, W - 30, y + 26, y + 46, y + 42, b"Signal now", const { &w::st(&BODY, SUB, BG, Align::Left) });
        });
    }
    let rssi = cx.live.slots[app.active as usize].rssi_raw; // SQL-12.1, SQL-12.4: the level as read, open or closed
    // Where audio opens: the levels spread over the bar (the level table has no values yet: SQL-1).
    let open = OX + 15 + 10 + v * 19;
    let level = (w::meter_level(rssi) as i32 * 210 / w::METER_SEGS as i32).clamp(0, 210);
    let st = w::s_text(rssi);
    let by = y + 50;
    if app.dirty(R_INFO, Mix::new().h(&level).h(&open).get()) {
        ferrite_ui::canvas::banded(lcd, 12, by - 2, W - 24, 14, BG, |b| {
            b.fill_r(OX + 15, by, 210, 10, 1, LINE);
            if level > 3 {
                b.fill_r(OX + 15, by, level, 10, 1, SUB);
            }
            b.fill(open, by - 2, 2, 14, BLUE);
        });
    }
    // the note only when its words change (DISP-25: its three lines with every bar's step were the live updates' most)
    if app.dirty(R_HELP, Mix::new().h(&st).get()) {
        let mut t = Buf::<48>::new();
        t.set(b"Noise ");
        t.push(st.as_bytes());
        t.push(" \u{b7} audio opens past the blue line, live".as_bytes());
        crate::screens::forms::para(lcd, 15, by + 14, W - 30, 3, BODY_STEP, t.as_bytes(), &BODY, SUB, BG);
    }
}
