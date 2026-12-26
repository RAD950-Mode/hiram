//! A station's page in Ferrite XL (`ui-rt950xl`): the RT-950's heading and compass in the 16 px roles, the distance
//! and bearing on one line so the table under it starts 23 px higher and keeps its rows.

use crate::screens::aprs::*;
use crate::data::{Data, Station};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;
use crate::screens::table::Table;
use ferrite_core::msg::{Device, LiveAll};
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// C4: one station.
pub(super) fn station(app: &mut App, lcd: &mut impl Panel, s: &Station, data: &dyn Data, live: &LiveAll, dev: &Device) {
    let fix = data.fix();
    let where_ = match (s.pos, fix) {
        (Some(p), Some(f)) => Some(dist_bearing(f.pos, p)),
        _ => None,
    };
    let moving = s.course.is_some_and(|c| c.1 > 0);
    if app.dirty(R_TOP, Mix::new().h(&s.call).h(&s.sym).h(&moving).h(&where_).get()) {
        ferrite_ui::canvas::banded(lcd, 0, w::SBAR_H, HEAD_W, LINE_Y + 1 - w::SBAR_H, BG, |lcd| {
            // APRS-3.3: the station's icon before its callsign when the icon set has it
            let key = s.sym.icon_key();
            let (alt, code) = (key >> 16 & 1 != 0, (key >> 8) as u8);
            let cx = if ferrite_ui::aprs_sym::has(alt, code) {
                lcd.sym_icon(8, 29, alt, code, TEXT, BG);
                if let Some(o) = s.sym.overlay() {
                    let w = text4_width(&[o], &ICON_LABEL);
                    lcd.text4(8 + (ferrite_ui::aprs_sym::SIZE - w) / 2, 41, &[o], &ICON_LABEL, TEXT, BG);
                }
                30
            } else {
                8
            };
            lcd.text4(cx, 45, w::fit(s.call.as_bytes(), &TITLE, HEAD_W - 4 - cx), &TITLE, TEXT, BG);
            let mut t = Buf::<24>::new();
            t.push(s.sym.name().as_bytes());
            t.push(" \u{b7} ".as_bytes());
            t.push(if moving { b"moving".as_slice() } else if s.course.is_some() { b"stopped" } else { b"fixed" });
            lcd.text4(8, 66, w::fit(t.as_bytes(), &BODY, HEAD_W - 12), &BODY, SUB, BG);
            match where_ {
                Some((m, deg)) => {
                    // the distance big: "4.2" in the digit font, the unit beside it
                    let mut d = Buf::<12>::new();
                    dist_text(m, app.set.units, &mut d);
                    let (num, unit) = d.as_bytes().split_at(d.as_bytes().iter().position(|&c| c == b' ').unwrap_or(d.len()));
                    let x = 8 + lcd.text4_rows(8, 96, num, &DIG_28, TEXT, BG, 70, 104);
                    let x = x + 4 + lcd.text4(x + 4, 96, unit.trim_ascii_start(), &BODY_B, TEXT, BG);
                    let mut b = Buf::<12>::new();
                    let _ = uwrite!(b, "{} {}\u{b0}", compass_name(deg), deg);
                    // (the degrees alone where both don't fit)
                    let (t, room) = (b.as_bytes(), HEAD_W - 8 - x - 8);
                    let t = if text4_width(t, &BODY_B) > room { &t[t.iter().position(|&c| c == b' ').map_or(0, |i| i + 1)..] } else { t };
                    // (nor those: the compass beside it shows the way)
                    lcd.text4(x + 8, 96, if text4_width(t, &BODY_B) > room { b"" } else { t }, &BODY_B, TEXT, BG);
                }
                None => {
                    let x = 8 + lcd.text4_rows(8, 96, b"-", &DIG_28, SUB, BG, 70, 104);
                    lcd.text4(x + 8, 96, if s.pos.is_none() { b"No position".as_slice() } else { b"No fix" }, &BODY, SUB, BG);
                }
            }
            // DISP-31, DISP-25: the line under the heading, in its band (y 121), not on the table's first row (122):
            // there each row redraw erased it, and drawing it again after was flicker
            lcd.fill(0, LINE_Y, HEAD_W, 1, LINE);
        });
    }
    if app.dirty(R_NOTE, Mix::new().h(&where_.map(|w| w.1)).get()) {
        compass(lcd, W - 42, 62, 30, where_.map(|w| w.1));
    }
    let b = if s.mic_e != 0 { &STATION_MIC } else { &STATION };
    // The rows whole, each value on two lines where it needs them; the rows that would run into the hint bar are
    // left out (the 16 px rows hold six to eight of them: the comment and message go first), not squeezed onto
    // one line each.
    let t = Table { rows: b.rows, go: b.go, y: LINE_Y as i16 + 1, h: b.h, style: b.style };
    let mut y = t.y as i32;
    let mut v = Buf::<40>::new();
    let mut n = 0;
    for (i, (label, f)) in t.rows.iter().enumerate() {
        v.clear();
        let c = f(&crate::screens::table::Ctx { app, live, dev, x: s }, &mut v);
        if y + w::kv_h(&t.style, v.as_bytes(), 0) > w::HINT_Y - 2 {
            break;
        }
        y = app.kv(lcd, i, y, 0, &t.style, label.as_bytes(), v.as_bytes(), c, false);
        n = i + 1;
    }
    // rows that end higher than last time clear what the old ones left below (DISP-31)
    let was = app.drawn.table_end as i32;
    if was > y {
        lcd.fill(0, y, W, was - y, BG);
    }
    app.drawn.table_end = y as i16;
    app.forget(crate::screens::shared::R_ROW + n, t.rows.len() - n);
    if app.dirty(R_HELP, 1) {
        lcd.fill(HEAD_W, LINE_Y, W - HEAD_W, 1, LINE); // the line's right part, beside the compass
    }
}


/// The heading's width (the compass beside it) and its line, the table under it.
const HEAD_W: i32 = 168;
const LINE_Y: i32 = 101;
