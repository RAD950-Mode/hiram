//! The aprs screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::aprs::*;
use crate::data::{Data, Station};
use crate::App;
use ferrite_ui::panel::Panel;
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
        ferrite_ui::canvas::banded(lcd, 0, 20, 156, 102, BG, |lcd| {
            // APRS-3.3: the station's icon before its callsign when the icon set has it
            let key = s.sym.icon_key();
            let (alt, code) = (key >> 16 & 1 != 0, (key >> 8) as u8);
            let cx = if ferrite_ui::aprs_sym::has(alt, code) {
                lcd.sym_icon(8, 29, alt, code, TEXT, BG);
                if let Some(o) = s.sym.overlay() {
                    let w = text4_width(&[o], &UI_12B);
                    lcd.text4(8 + (ferrite_ui::aprs_sym::SIZE - w) / 2, 41, &[o], &UI_12B, TEXT, BG);
                }
                30
            } else {
                8
            };
            lcd.text4(cx, 42, s.call.as_bytes(), &UI_15B, TEXT, BG);
            let mut t = Buf::<24>::new();
            t.push(s.sym.name().as_bytes());
            t.push(" \u{b7} ".as_bytes());
            t.push(if moving { b"moving".as_slice() } else if s.course.is_some() { b"stopped" } else { b"fixed" });
            lcd.text4(8, 61, t.as_bytes(), &UI_12, SUB, BG);
            match where_ {
                Some((m, deg)) => {
                    // the distance big: "4.2" in the digit font, the unit beside it
                    let mut d = Buf::<12>::new();
                    dist_text(m, app.set.units, &mut d);
                    let (num, unit) = d.as_bytes().split_at(d.as_bytes().iter().position(|&c| c == b' ').unwrap_or(d.len()));
                    let x = 8 + lcd.text4(8, 98, num, &DIG_28, TEXT, BG);
                    lcd.text4(x + 4, 98, unit.trim_ascii_start(), &UI_12B, TEXT, BG);
                    let mut b = Buf::<12>::new();
                    let _ = uwrite!(b, "{} {}\u{b0}", compass_name(deg), deg);
                    lcd.text4(8, 117, b.as_bytes(), &UI_12B, TEXT, BG);
                }
                None => {
                    lcd.text4(8, 98, b"-", &DIG_28, SUB, BG);
                    lcd.text4(8, 117, if s.pos.is_none() { b"No position".as_slice() } else { b"No GPS fix here" }, &UI_12, SUB, BG);
                }
            }
            // DISP-31, DISP-25: the line under the heading, in its band (y 121), not on the table's first row (122):
            // there each row redraw erased it, and drawing it again after was flicker
            lcd.fill(0, 121, 156, 1, LINE);
        });
    }
    if app.dirty(R_NOTE, Mix::new().h(&where_.map(|w| w.1)).get()) {
        compass(lcd, 194, 71, 33, where_.map(|w| w.1));
    }
    app.table(lcd, if s.mic_e != 0 { &STATION_MIC } else { &STATION }, live, dev, s, None);
    if app.dirty(R_HELP, 1) {
        lcd.fill(156, 121, 84, 1, LINE); // the line's right part, beside the compass (nothing else paints y 121 there)
    }
}

