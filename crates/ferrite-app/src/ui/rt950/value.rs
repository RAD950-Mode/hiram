//! The value editor's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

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
const BOX_H: i32 = 162;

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
        ferrite_ui::canvas::banded(lcd, 0, 41, W, BOX_H + 6, BG, move |b| {
            b.frame_r(6, BOX_Y, W - 12, BOX_H, 3, BLUE);
            let mut h = Buf::<24>::new();
            if let Some(i) = qi {
                let _ = uwrite!(h, "{} ", (i + 1) % 10);
            }
            h.push(item.name().as_bytes());
            let hw = w::field(b, 14, by_radio!(120, rm08 = 150), BOX_Y + 6, BOX_Y + 24, BOX_Y + 19, h.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
            // "default " goes when the whole doesn't fit beside the name ("5 Offset" with "default Simplex ·
            // channel" was 175 px in 148): the value and whose still read as the default there
            let d = def.as_bytes();
            let d = if text4_width(d, &BODY) > W - 36 - hw {
                // (the RM-08 keeps "default": "Simplex" alone read as the value now; whose it is goes)
                by_radio!(d.strip_prefix(b"default ".as_slice()).unwrap_or(d), rm08 = &d[..8 + dt.len()])
            } else {
                d
            };
            w::field(b, 22 + hw, W - 36 - hw, BOX_Y + 6, BOX_Y + 24, BOX_Y + 19, d, const { &w::st(&BODY, SUB, BG, Align::Right) });
        });
        for r in [R_FREQ, R_SUB, R_INFO] {
            app.drawn.hash[r] = 0; // inside the box just cleared
        }
    }
    // The value, large, between the arrows; greyed with why (MENU-14).
    let mut txl = Buf::<24>::new();
    if item == Item::Offset {
        tx_line(app, v, &mut txl);
    }
    if app.dirty(R_FREQ, Mix::new().h(&vt).h(&grey).h(&txl).get()) {
        let (y0, y1) = (BOX_Y + 28, BOX_Y + 70);
        // Squelch's level bars start at BOX_Y + 68: the band stops above them, as they draw only when they change.
        let bot = if item == Item::Squelch { BOX_Y + 68 } else { y1 };
        ferrite_ui::canvas::banded(lcd, 12, y0, W - 24, bot - y0, BG, move |b| {
            let col = if grey.is_some() { DIM } else { TEXT };
            let numeric = vt.as_bytes().iter().all(|c| c.is_ascii_digit());
            let tw = if numeric {
                let tw = text4_width(vt.as_bytes(), &DIG_46);
                b.text4_rows(W / 2 - tw / 2, y1 - 4, vt.as_bytes(), &DIG_46, col, BG, y0, y1);
                tw
            } else {
                w::field(b, W / 2 - 80, 160, y0 + 10, y0 + 30, y0 + 25, vt.as_bytes(), &w::st(&BODY_B, col, BG, Align::Center));
                text4_width(vt.as_bytes(), &BODY_B)
            };
            if !txl.is_empty() {
                w::field(b, W / 2 - 80, 160, y0 + 30 - ferrite_ui::fonts::LARGE as i32, y0 + 42, y0 + 40 + ferrite_ui::fonts::LARGE as i32, txl.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
            }
            let ax = (tw / 2 + 22).min(96);
            b.tri(W / 2 - ax - 10, y0 + 14, 12, 2, SUB);
            b.tri(W / 2 + ax, y0 + 14, 12, 3, SUB);
        });
    }
    if item == Item::Squelch {
        let l = app.sq_level(a) as i32; // Global shows the slot's level it uses
        squelch(app, lcd, cx, l);
    } else if app.dirty(R_SUB, Mix::new().h(&v).h(&n).h(&grey).get()) {
        let y = BOX_Y + 74;
        match grey {
            Some(why) => {
                ferrite_ui::canvas::banded(lcd, 12, y, W - 24, 82, BG, move |b| {
                    w::field(b, 14, W - 28, y + 4, y + 21, y + 17, why.as_bytes(), const { &w::st(&BODY, AMBER, BG, Align::Center) });
                });
            }
            None => picker(lcd, W / 2 - 80, y - by_radio!(0, rm08 = 5), 160, 5, by_radio!(16, rm08 = 18), v, n, &|i, b| text_of(app, item, i, b), BG),
        }
    }
    // The next quick rows, under the box (the mock-up's 2-5).
    let start = qi.map_or(0, |i| i + 1);
    for k in 0..((w::HINT_Y - 210) / 22).clamp(0, 4) as usize {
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
        app.list_row(lcd, k, 210 + 22 * k as i32, 22, &r);
    }
}

/// Squelch: the ten levels, and the signal now against where audio opens (SQL-7: live).
fn squelch(app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>, v: i32) {
    let y = BOX_Y + 68;
    // the levels and the bar keep their size, centred in the box
    const OX: i32 = (W - 240) / 2;
    if app.dirty(R_SUB, Mix::new().h(&v).get()) {
        ferrite_ui::canvas::banded(lcd, 11, y, W - 20, 41, BG, move |b| {
            for i in 0..10 {
                let x = OX + 15 + i * 22;
                b.fill_r(x, y, 14, 5, 1, if i <= v { BLUE } else { LINE });
                w::field(b, x - 4, 22, y + 7, y + 22, y + 19, &[b'0' + i as u8], const { &w::st(&BODY, SUB, BG, Align::Center) });
            }
            w::field(b, 15, 200, y + 23, y + 40, y + 36, b"Signal now", const { &w::st(&BODY, SUB, BG, Align::Left) });
        });
    }
    let rssi = cx.live.slots[app.active as usize].rssi_raw; // SQL-12.1, SQL-12.4: the level as read, open or closed
    // Where audio opens: the levels spread over the bar (the level table has no values yet: SQL-1).
    // (the RM-08: under its level's own number)
    let open = by_radio!(OX + 15 + 10 + v * 19, rm08 = OX + 15 + 6 + v * 22);
    let level = (w::meter_level(rssi) as i32 * 210 / w::METER_SEGS as i32).clamp(0, 210);
    let st = w::s_text(rssi);
    if app.dirty(R_INFO, Mix::new().h(&level).h(&open).h(&st).get()) {
        let by = y + 42;
        ferrite_ui::canvas::banded(lcd, 12, by - 2, W - 24, 14, BG, move |b| {
            b.fill_r(OX + 15, by, 210, 10, 1, LINE);
            if level > 3 {
                b.fill_r(OX + 15, by, level, 10, 1, SUB);
            }
            b.fill(open, by - 2, 2, 14, BLUE);
        });
        let mut t = Buf::<48>::new();
        t.set(b"Noise ");
        t.push(st.as_bytes());
        t.push(" \u{b7} audio opens past the blue line, live".as_bytes());
        crate::screens::forms::para(lcd, 15, by + 13, W - 28, 2, 16, t.as_bytes(), &BODY, SUB, BG);
    }
}
