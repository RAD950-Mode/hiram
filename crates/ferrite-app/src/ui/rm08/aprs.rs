//! The aprs screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::aprs::*;
use crate::data::{Data, Station};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_core::msg::{Device, LiveAll};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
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
        ferrite_ui::canvas::banded(lcd, 0, 20 + w::TOP_DY, HEAD_W, 102, BG, |lcd| {
            // APRS-3.3: the station's icon before its callsign when the icon set has it
            let key = s.sym.icon_key();
            let (alt, code) = (key >> 16 & 1 != 0, (key >> 8) as u8);
            let cx = if ferrite_ui::aprs_sym::has(alt, code) {
                lcd.sym_icon(8, 29 + w::TOP_DY, alt, code, TEXT, BG);
                if let Some(o) = s.sym.overlay() {
                    let w = text4_width(&[o], &ICON_LABEL);
                    lcd.text4(8 + (ferrite_ui::aprs_sym::SIZE - w) / 2, 41 + w::TOP_DY, &[o], &ICON_LABEL, TEXT, BG);
                }
                30
            } else {
                8
            };
            lcd.text4(cx, 42 + w::TOP_DY, s.call.as_bytes(), &TITLE, TEXT, BG);
            let mut t = Buf::<24>::new();
            t.push(s.sym.name().as_bytes());
            t.push(" \u{b7} ".as_bytes());
            t.push(if moving { b"moving".as_slice() } else if s.course.is_some() { b"stopped" } else { b"fixed" });
            // (the RM-08's narrower heading: the kind and state fitted to it)
            let t = if LARGE { crate::screens::land::fit_whole(t.as_bytes(), &BODY, HEAD_W - 12) } else { t.as_bytes() };
            lcd.text4(8, 61 + w::TOP_DY, t, &BODY, SUB, BG);
            match where_ {
                Some((m, deg)) => {
                    // the distance big: "4.2" in the digit font, the unit beside it
                    let mut d = Buf::<12>::new();
                    dist_text(m, app.set.units, &mut d);
                    let (num, unit) = d.as_bytes().split_at(d.as_bytes().iter().position(|&c| c == b' ').unwrap_or(d.len()));
                    let x = 8 + lcd.text4(8, 98 + w::TOP_DY, num, &DIG_28, TEXT, BG);
                    lcd.text4(x + 4, 98 + w::TOP_DY, unit.trim_ascii_start(), &BODY_B, TEXT, BG);
                    let mut b = Buf::<12>::new();
                    let _ = uwrite!(b, "{} {}\u{b0}", compass_name(deg), deg);
                    // (in its own rows: its background reaches the big digits' last one)
                    lcd.text4_rows(8, HERE_B, b.as_bytes(), &BODY_B, TEXT, BG, HERE_B - 14, HERE_B + 5);
                }
                None => {
                    lcd.text4(8, 98 + w::TOP_DY, b"-", &DIG_28, SUB, BG);
                    lcd.text4(8, HERE_B, if s.pos.is_none() { b"No position".as_slice() } else if LARGE { b"No fix" } else { b"No GPS fix here" }, &BODY, SUB, BG);
                }
            }
            // DISP-31, DISP-25: the line under the heading, in its band (y 121), not on the table's first row (122):
            // there each row redraw erased it, and drawing it again after was flicker
            lcd.fill(0, 121, HEAD_W, 1, LINE);
        });
    }
    if app.dirty(R_NOTE, Mix::new().h(&where_.map(|w| w.1)).get()) {
        compass(lcd, COMPASS.0, COMPASS.1, 33, where_.map(|w| w.1));
    }
    if const { W > ferrite_ui::panel::H } {
        return station_rows_land(app, lcd, s, live, dev);
    }
    app.table(lcd, if s.mic_e != 0 { &STATION_MIC } else { &STATION }, live, dev, s, None);
    if app.dirty(R_HELP, 1) {
        lcd.fill(156, 121, W - 156, 1, LINE); // the line's right part, beside the compass (nothing else paints y 121 there)
    }
}

/// The station's heading column (the call, what and where it is): the screen's width less the compass at its right,
/// or on a landscape screen a column at the left with the compass under the heading and the rows beside it.
/// (The RM-08's 16 px: a narrower heading, so the rows' values have the room.)
pub(super) const HEAD_W: i32 = if LARGE { 124 } else if W > ferrite_ui::panel::H { 118 } else { 156 };

const COMPASS: (i32, i32) = if W > ferrite_ui::panel::H { (HEAD_W / 2, 172) } else { (W - 46, 71) };

/// Landscape: the station's rows in a column right of the heading, each on two lines where its value needs them,
/// a line between the columns.
#[inline(always)]
fn station_rows_land(app: &mut App, lcd: &mut impl Panel, s: &Station, live: &LiveAll, dev: &Device) {
    let rows = if s.mic_e != 0 { STATION_MIC.rows } else { STATION.rows };
    let t = Table { rows, go: &[], y: 22 + w::TOP_DY as i16, h: 22, style: w::KV_DETAIL };
    // (rows with nothing to say left out: the last ones, Heard to Message, were off the page)
    app.table_upto(lcd, &t, live, dev, s, HEAD_W + 2, W - HEAD_W - 4, 42, w::HINT_Y - 1, true);
    if app.dirty(R_HELP, 1) {
        lcd.fill(HEAD_W, 22 + w::TOP_DY, 1, w::HINT_Y - 24 - w::TOP_DY, LINE);
    }
}

/// The bearing's (or "No position"'s) baseline: a descender ends clear of the rule at 121.
const HERE_B: i32 = 114 + w::TOP_DY;
