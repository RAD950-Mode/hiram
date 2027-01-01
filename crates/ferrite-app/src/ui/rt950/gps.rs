//! The gps screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::gps::*;
use crate::data::{Data, Fix};
use crate::App;
use ferrite_core::msg::{Device, GpsState};
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// A fix's kind on the status line (GPS-15).
pub(crate) const FIX: [&str; 2] = ["2D fix", "3D fix"];

/// The position page's tiles: their height, the first row's top and the rows' pitch.
const TILE_H: i32 = 41;
const TILE_Y: i32 = 108;
const TILE_DY: i32 = 45;

/// Tiles: two columns of three, 112 x 41.
const TILE_W: i32 = 112;

pub(crate) const NEAR_Y: i32 = 246;

/// A labelled value in a box: the label small, the value in 15 px bold.
fn tile(lcd: &mut impl Panel, k: i32, label: &[u8], value: &[u8], c: u16) {
    let (x, y) = (if k % 2 == 0 { 6 } else { 122 }, TILE_Y + k / 2 * TILE_DY);
    ferrite_ui::canvas::banded(lcd, x, y, TILE_W, TILE_H, BG, |lcd| {
        lcd.text4_rows(x + 8, y + 15, label, &UI_12, SUB, BG, y + 1, y + 18);
        lcd.text4_rows(x + 8, y + 35, w::fit(value, &UI_15B, TILE_W - 14), &UI_15B, c, BG, y + 18, y + TILE_H - 1);
        lcd.frame_r(x, y, TILE_W, TILE_H, 2, LINE);
    });
}

/// C16: the fix at a glance.
pub(crate) fn position(app: &mut App, lcd: &mut impl Panel, data: &dyn Data, fix: Option<Fix>, dev: &Device) {
    let gps = dev.gps;
    let seen = data.sats();
    let (units, fmt) = (app.set.units, app.set.coord_fmt);
    // Status line (GPS-15): fix, satellites, accuracy; the fix's age at the right, amber once stale (GPS-2).
    let (l, age) = status_line(gps, fix, seen);
    let stale = fix.is_some_and(|f| f.age_s > 10);
    if app.dirty(R_TOP, Mix::new().h(&l.as_bytes()).h(&age.as_bytes()).h(&stale).get()) {
        // the age gets just its own width at the right, and the status text is fitted to what is left, so
        // neither clears part of the other ("±5 m" lost its m)
        let aw = text4_width(age.as_bytes(), &UI_12);
        head(lcd, w::fit_name(l.as_bytes(), &UI_12, 232 - aw - 16 - 8), b"");
        w::field(lcd, 232 - aw, aw, HEAD_Y, HEAD_Y + 20, HEAD_Y + 14, age.as_bytes(), &w::st(&UI_12, if stale { AMBER } else { SUB }, BG, Align::Right));
    }
    // Between a fix and none, the page's layout changes: clear it and redraw every part.
    let none: (&[u8], &[u8]) = if gps == GpsState::Off { (b"GPS is off", b"MENU 0 6 1 turns it on") } else { (b"No fix yet", b"Left or right: the satellites") };
    if app.dirty(R_HELP, Mix::new().h(&fix.is_some()).get()) {
        app.drawn.hash[R_ROW..R_ROW + 8].fill(0);
        app.drawn.hash[R_NOTE] = 0;
        // in bands, with the message when the fix went: no blank page between (DISP-25)
        ferrite_ui::canvas::banded(lcd, 0, HEAD_Y + 21, 240, 298 - HEAD_Y - 21, BG, |lcd| {
            if fix.is_none() {
                App::empty_now(lcd, none.0, none.1);
            }
        });
        if fix.is_none() {
            app.dirty(R_NOTE, Mix::new().h(&none).get());
        }
    }
    let Some(f) = fix else {
        app.empty(lcd, none.0, none.1);
        return;
    };
    // The position, large (GPS-15): latitude and longitude in the 0 6 3 format; as a grid square, the square
    // large and the coordinates small under it.
    if app.dirty(R_ROW, Mix::new().h(&f.pos).h(&fmt).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 42, 240, 64, BG, move |lcd| {
            let (big, small) = position_lines(f, fmt);
            if fmt == 3 {
                lcd.text4(10, 72, big.as_bytes(), &NAME_26, TEXT, BG);
                lcd.text4_rows(10, 98, w::fit(small.as_bytes(), &UI_12, 222), &UI_12, SUB, BG, 84, 104);
            } else {
                lcd.text4_rows(10, 67, w::fit(big.as_bytes(), &NAME_22, 224), &NAME_22, TEXT, BG, 42, 74);
                lcd.text4_rows(10, 97, w::fit(small.as_bytes(), &NAME_22, 224), &NAME_22, TEXT, BG, 74, 106);
            }
        });
    }
    // Six tiles (GPS-15, GPS-16, GPS-17).
    let moving = f.speed_kmh >= MOVING_KMH;
    for (k, (label, what)) in TILES.into_iter().enumerate() {
        let v = tile_value(app, f, dev, what);
        if app.dirty(R_ROW + 1 + k, Mix::new().h(&v.as_bytes()).h(&k).get()) {
            tile(lcd, k as i32, label, v.as_bytes(), if what == 3 && !moving { SUB } else { TEXT });
        }
    }
    // The nearest waypoint (GPS-15): name, distance and bearing, a small arrow.
    let near = nearest(app, data, f);
    let key = near.map(|((m, d), wp)| (m, d, wp.name));
    if app.dirty(R_NOTE, Mix::new().h(&key).h(&units).get()) {
        let y = NEAR_Y;
        ferrite_ui::canvas::banded(lcd, 6, y, 228, 47, BG, |lcd| {
            lcd.text4_rows(14, y + 15, b"Nearest waypoint", &UI_12, SUB, BG, y + 1, y + 18);
            match near {
                Some(((m, deg), wp)) => {
                    let d = near_text(m, deg, units);
                    // (beside a long name without its point of the compass: the arrow shows the way)
                    let d = d.as_bytes();
                    let long = text4_width(wp.name.as_bytes(), &UI_15B) + text4_width(d, &UI_12B) > 176;
                    let d = if long { &d[..d.iter().rposition(|&c| c == b' ').unwrap_or(d.len())] } else { d };
                    let dw = text4_width(d, &UI_12B);
                    // the arrow keeps 6 px from the frame, the distance 8 px from the arrow
                    lcd.text4_rows(14, y + 37, w::fit_name(wp.name.as_bytes(), &UI_15B, 176 - dw), &UI_15B, TEXT, BG, y + 19, y + 46);
                    lcd.text4_rows(196 - dw, y + 37, d, &UI_12B, TEXT, BG, y + 19, y + 46);
                    arrow(lcd, 215, y + 30, 10, deg as i32, BLUE, BG);
                }
                None => {
                    lcd.text4_rows(14, y + 37, b"None: # marks one here", &UI_12, DIM, BG, y + 19, y + 46);
                }
            }
            lcd.frame_r(6, y, 228, 47, 2, LINE);
        });
    }
}

/// The sky plot's centre and radius (the horizon); rings at 30 and 60 degrees of elevation.
const SKY: (i32, i32, i32) = (120, 117, 70);

/// C17: where the satellites are (a sky plot, north up) and how strong (bars), used ones coloured.
#[inline(never)]
pub(crate) fn satellites(app: &mut App, lcd: &mut impl Panel, data: &dyn Data, fix: Option<Fix>) {
    let n = data.sats().min(12);
    let mut l = Buf::<32>::new();
    let used = (0..n).filter(|&i| data.sat(i).is_some_and(|s| s.used)).count();
    let _ = uwrite!(l, "{} in view \u{b7} {} used", n, used);
    let mut r = Buf::<16>::new();
    match fix {
        Some(f) => {
            let _ = uwrite!(r, "\u{b1}{} m", ((f.hdop_x10 as u32 * 5 + 5) / 10).max(1));
        }
        None => r.set(b"no fix"),
    }
    app.list_head(lcd, l.as_bytes(), r.as_bytes());
    if n == 0 {
        app.empty(lcd, b"No satellites in view", b"");
        return;
    }
    // The sky plot.
    let sky = (0..n).filter_map(|i| data.sat(i)).fold(0u32, |h, s| h.wrapping_mul(31).wrapping_add(s.prn as u32 * 7 + s.elev as u32 * 3 + s.azim as u32 + s.used as u32 + ((s.placed as u32) << 16)));
    if app.dirty(R_ROW, sky) {
        let (cx, cy, rr) = SKY;
        ferrite_ui::canvas::banded(lcd, 0, cy - rr - 4, 240, 2 * rr + 9, BG, move |lcd| {
            let _plot = w::overlap_ok(); // the satellites and the letters over the plot's rings
            ring(lcd, cx, cy, rr, 1, LINE);
            ring(lcd, cx, cy, rr * 2 / 3, 1, LINE);
            ring(lcd, cx, cy, rr / 3, 1, LINE);
            lcd.fill(cx - rr, cy, 2 * rr + 1, 1, LINE);
            lcd.fill(cx, cy - rr, 1, 2 * rr + 1, LINE);
            for (t, x, y) in [(b"N", cx - 3, cy - rr + 14), (b"S", cx - 3, cy + rr - 4), (b"E", cx + rr - 11, cy + 5), (b"W", cx - rr + 4, cy + 5)] {
                lcd.text4(x, y, t, &UI_12, SUB, BG);
            }
            for i in 0..n {
                let Some(s) = data.sat(i).filter(|s| s.placed) else { continue }; // GPS-18.2: no place, no dot
                let d = rr * (90 - s.elev.min(90) as i32) / 90;
                let a = s.azim as i32 * 10;
                let (x, y) = (cx + d * sin10(a) / 4096, cy - d * cos10(a) / 4096);
                let c = match (s.used, s.beidou) {
                    (false, _) => DIM,
                    (true, false) => BLUE,
                    (true, true) => VIOLET,
                };
                if s.used {
                    lcd.fill_r(x - 4, y - 4, 9, 9, 4, c);
                } else {
                    ring(lcd, x, y, 4, 1, c);
                }
                let mut p = Buf::<4>::new();
                let _ = uwrite!(p, "{}", s.prn);
                // to the right of the dot, unless that would cross the horizon ring (or the E): then to its left
                let pw = text4_width(p.as_bytes(), &UI_12);
                let lx = if x + 6 + pw > cx + rr - 12 { x - 6 - pw } else { x + 6 };
                lcd.text4(lx, y + 4, p.as_bytes(), &UI_12, if s.used { TEXT } else { SUB }, BG);
            }
        });
    }
    // The signal bars (dB-Hz; 50 fills them).
    let (top, base) = (204, 254);
    let bw = (224 / n as i32).min(BAR_MAX);
    for i in 0..n {
        let Some(s) = data.sat(i) else { continue };
        if !app.dirty(R_ROW + 1 + i as usize, Mix::new().h(&s.prn).h(&s.snr).h(&s.used).h(&s.beidou).h(&n).get()) {
            continue;
        }
        let x = 8 + i as i32 * bw;
        // the last one clears to the end: with more in view the bars are narrower and left a strip of the old last one
        let cw = if i + 1 == n { 224 - i as i32 * bw } else { bw };
        let h = (s.snr.min(50) as i32 * (base - top) / 50).max(2);
        ferrite_ui::canvas::banded(lcd, x, top, cw, base - top + 21, BG, move |lcd| {
            lcd.fill_r(x + 2, base - h, bw - 4, h, 1, match (s.used, s.beidou) {
                (false, _) => DIM,
                (true, false) => BLUE,
                (true, true) => VIOLET,
            });
            let mut p = Buf::<4>::new();
            let _ = uwrite!(p, "{}", s.prn);
            w::field(lcd, x, bw, base + 3, base + 20, base + 16, p.as_bytes(), &w::st(&UI_12, if s.used { TEXT } else { SUB }, BG, Align::Center));
        });
    }
    if app.dirty(R_NOTE, 1) {
        sat_key(lcd, 278, 296, 291, &UI_12);
    }
}

/// C15: one waypoint: the dial, its distance big, the bearing and, while moving, the time to get there.
pub(crate) fn go(app: &mut App, lcd: &mut impl Panel, data: &dyn Data, fix: Option<Fix>, i: u16) {
    let Some(wp) = data.waypoint(i) else {
        return app.empty(lcd, b"No such waypoint", b"MENU 0 6 7 lists them");
    };
    let units = app.set.units;
    let where_ = fix.map(|f| dist_bearing(f.pos, wp.pos));
    let course = fix.filter(|f| f.speed_kmh >= MOVING_KMH).map(|f| (f.heading, f.speed_kmh));
    if app.dirty(R_TOP, Mix::new().h(&wp).h(&where_).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 20, 240, 50, BG, |lcd| {
            lcd.text4(8, 42, wp.name.as_bytes(), &UI_12B, TEXT, BG);
            // the position page's coordinate format (deg-min under a grid square), not the lists' compact one
            let fmt = if app.set.coord_fmt == 3 { 1 } else { app.set.coord_fmt };
            let (mut la, mut lo) = (Buf::<24>::new(), Buf::<24>::new());
            coord(wp.pos.lat, "N", "S", fmt, &mut la);
            coord(wp.pos.lon, "E", "W", fmt, &mut lo);
            let mut b = Buf::<48>::new();
            b.push(la.as_bytes());
            b.push(b"  ");
            b.push(lo.as_bytes());
            lcd.text4(8, 60, w::fit(b.as_bytes(), &UI_12, 224), &UI_12, SUB, BG);
        });
    }
    if app.dirty(R_NOTE, Mix::new().h(&where_).h(&course).get()) {
        dial(lcd, 120, 142, 58, course.map(|c| c.0), where_.map(|w| w.1));
        let mut t = Buf::<40>::new();
        match course {
            Some((_, kmh)) => {
                t.push("Course up \u{b7} ".as_bytes());
                speed_u(kmh, units, &mut t);
            }
            None => t.set(b"North up"),
        }
        w::field(lcd, 8, 224, 204, 221, 217, t.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
    }
    if app.dirty(R_HELP, Mix::new().h(&where_).h(&course).h(&units).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 222, 240, 76, BG, |lcd| {
            match where_ {
                Some((m, deg)) => {
                    let mut d = Buf::<16>::new();
                    dist_u(m, units, &mut d);
                    let (num, unit) = d.as_bytes().split_at(d.as_bytes().iter().position(|&c| c == b' ').unwrap_or(d.len()));
                    let wn = text4_width(num, &DIG_46) + 4 + text4_width(unit.trim_ascii_start(), &UI_12B);
                    let x = 120 - wn / 2;
                    let x2 = x + lcd.text4(x, 270, num, &DIG_46, TEXT, BG);
                    lcd.text4(x2 + 4, 270, unit.trim_ascii_start(), &UI_12B, TEXT, BG);
                    let mut b = Buf::<40>::new();
                    let _ = uwrite!(b, "{} {}\u{b0}", compass_name(deg), deg);
                    if let Some((_, kmh)) = course {
                        // ETA at the present speed
                        let s = m as u64 * 36 / (kmh as u64 * 10).max(1);
                        let _ = if s < 3600 { uwrite!(b, " \u{b7} ETA {} min", (s / 60).max(1) as u32) } else { uwrite!(b, " \u{b7} ETA {} h {}", (s / 3600) as u32, (s / 60 % 60) as u32) };
                    }
                    w::field(lcd, 8, 224, 277, 296, 292, b.as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Center) });
                }
                None => {
                    w::field(lcd, 8, 224, 240, 260, 255, b"No GPS fix: no distance", const { &w::st(&UI_12, SUB, BG, Align::Center) });
                }
            }
        });
    }
}
