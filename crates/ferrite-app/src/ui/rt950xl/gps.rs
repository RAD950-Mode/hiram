//! The GPS pages' drawing in Ferrite XL (`ui-rt950xl`): the RT-950's position, satellites and go-to pages in the
//! 16 px text, a little tighter to fit above the taller hint bar (the tiles 42 px, the sky plot smaller, the
//! satellites' numbers in the 12 px bold their narrow bars need).

use crate::screens::gps::*;
use crate::data::{Data, Fix};
use crate::App;
use ferrite_core::msg::{Device, GpsState};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// A fix's kind on the status line (GPS-15).
pub(crate) const FIX: [&str; 2] = ["2D", "3D"];

/// Tiles: two columns of three, 112 x 42, from under the position.
const TILE_W: i32 = 112;
const TILE_H: i32 = 42;
const TILE_Y: i32 = 114;
const TILE_DY: i32 = 44;

pub(crate) const NEAR_Y: i32 = TILE_Y + 3 * TILE_DY;

/// A labelled value in a box: the label small, the value in 15 px bold.
fn tile(lcd: &mut impl Panel, k: i32, label: &[u8], value: &[u8], c: u16) {
    let (x, y) = (if k % 2 == 0 { 6 } else { 122 }, TILE_Y + k / 2 * TILE_DY);
    ferrite_ui::canvas::banded(lcd, x, y, TILE_W, TILE_H, BG, |lcd| {
        lcd.text4_rows(x + 8, y + 17, label, &BODY, SUB, BG, y + 1, y + 21);
        lcd.text4_rows(x + 8, y + 37, w::fit(value, &BODY_B, TILE_W - 14), &BODY_B, c, BG, y + 21, y + TILE_H - 1);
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
        let aw = text4_width(age.as_bytes(), &BODY);
        // (without "sats" beside the age: the accuracy's room)
        let mut t = Buf::<40>::new();
        match l.as_bytes().windows(5).position(|p| p == b" sats").filter(|_| aw > 0) {
            Some(n) => {
                t.set(&l.as_bytes()[..n]);
                t.push(&l.as_bytes()[n + 5..]);
            }
            None => t.set(l.as_bytes()),
        }
        head(lcd, w::fit_name(t.as_bytes(), &BODY, if aw > 0 { W - 8 - aw - 16 } else { W - 16 }), b"");
        w::field(lcd, W - 8 - aw, aw, HEAD_Y, HEAD_Y + 24, HEAD_Y + 18, age.as_bytes(), &w::st(&BODY, if stale { AMBER } else { SUB }, BG, Align::Right));
    }
    // Between a fix and none, the page's layout changes: clear it and redraw every part.
    let none: (&[u8], &[u8]) = if gps == GpsState::Off { (b"GPS is off", b"MENU 0 6 1 turns it on") } else { (b"No fix yet", b"Left or right: the satellites") };
    if app.dirty(R_HELP, Mix::new().h(&fix.is_some()).get()) {
        app.drawn.hash[R_ROW..R_ROW + 8].fill(0);
        app.drawn.hash[R_NOTE] = 0;
        // in bands, with the message when the fix went: no blank page between (DISP-25)
        ferrite_ui::canvas::banded(lcd, 0, HEAD_Y + 25, W, w::HINT_Y - HEAD_Y - 25, BG, |lcd| {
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
        ferrite_ui::canvas::banded(lcd, 0, 49, W, 64, BG, |lcd| {
            let (big, small) = position_lines(f, fmt);
            if fmt == 3 {
                lcd.text4(10, 78, big.as_bytes(), &NAME_26, TEXT, BG);
                let mut b = Buf::<48>::new();
                crate::screens::xl::close_coords(small.as_bytes(), W - 18, &mut b);
                lcd.text4_rows(10, 104, w::fit(b.as_bytes(), &BODY, W - 18), &BODY, SUB, BG, 86, 112);
            } else {
                lcd.text4_rows(10, 74, w::fit(big.as_bytes(), &NAME_22, W - 16), &NAME_22, TEXT, BG, 49, 81);
                lcd.text4_rows(10, 104, w::fit(small.as_bytes(), &NAME_22, W - 16), &NAME_22, TEXT, BG, 81, 113);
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
        const NH: i32 = 48;
        ferrite_ui::canvas::banded(lcd, 6, y, W - 12, NH, BG, |lcd| {
            lcd.text4_rows(14, y + 17, b"Nearest waypoint", &BODY, SUB, BG, y + 1, y + 21);
            match near {
                Some(((m, deg), wp)) => {
                    let d = near_text(m, deg, units);
                    // (beside a long name without its point of the compass: the arrow shows the way)
                    let d = d.as_bytes();
                    let long = text4_width(wp.name.as_bytes(), &BODY_B) + text4_width(d, &BODY_B) > W - 64;
                    let d = if long { &d[..d.iter().rposition(|&c| c == b' ').unwrap_or(d.len())] } else { d };
                    let dw = text4_width(d, &BODY_B);
                    // the arrow keeps 6 px from the frame, the distance 8 px from the arrow
                    lcd.text4_rows(14, y + 39, w::fit_name(wp.name.as_bytes(), &BODY_B, W - 64 - dw), &BODY_B, TEXT, BG, y + 21, y + NH - 1);
                    lcd.text4_rows(W - 44 - dw, y + 39, d, &BODY_B, TEXT, BG, y + 21, y + NH - 1);
                    arrow(lcd, W - 25, y + 32, 10, deg as i32, BLUE, BG);
                }
                None => {
                    lcd.text4_rows(14, y + 39, b"None: # marks one", &BODY, DIM, BG, y + 21, y + NH - 1);
                }
            }
            lcd.frame_r(6, y, W - 12, NH, 2, LINE);
        });
    }
}

/// The sky plot's centre and radius (the horizon); rings at 30 and 60 degrees of elevation.
const SKY: (i32, i32, i32) = (W / 2, 112, 60);

/// C17: where the satellites are (a sky plot, north up) and how strong (bars), used ones coloured.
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
    // the accuracy (or "no fix") at the sky plot's top right (drawn with it): beside the count the 16 px heading has
    // no room for it
    app.list_head(lcd, l.as_bytes(), b"");
    if n == 0 {
        app.empty(lcd, b"No satellites in view", b"");
        return;
    }
    // The sky plot.
    let sky = (0..n).filter_map(|i| data.sat(i)).fold(0u32, |h, s| h.wrapping_mul(31).wrapping_add(s.prn as u32 * 7 + s.elev as u32 * 3 + s.azim as u32 + s.used as u32 + ((s.placed as u32) << 16)));
    if app.dirty(R_ROW, Mix::new().h(&sky).h(&r).get()) {
        let (cx, cy, rr) = SKY;
        ferrite_ui::canvas::banded(lcd, 0, cy - rr - 4, W, 2 * rr + 9, BG, |lcd| {
            let _plot = w::overlap_ok(); // the satellites and the letters over the plot's rings
            ring(lcd, cx, cy, rr, 1, LINE);
            ring(lcd, cx, cy, rr * 2 / 3, 1, LINE);
            ring(lcd, cx, cy, rr / 3, 1, LINE);
            lcd.fill(cx - rr, cy, 2 * rr + 1, 1, LINE);
            lcd.fill(cx, cy - rr, 1, 2 * rr + 1, LINE);
            for (t, x, y) in [(b"N", cx - 5, cy - rr + 17), (b"S", cx - 5, cy + rr - 4), (b"E", cx + rr - 13, cy + 6), (b"W", cx - rr + 4, cy + 6)] {
                lcd.text4(x, y, t, &BODY, SUB, BG);
            }
            let rw = text4_width(r.as_bytes(), &BODY);
            lcd.text4(W - 8 - rw, cy - rr + 13, r.as_bytes(), &BODY, SUB, BG);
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
                let pw = text4_width(p.as_bytes(), &ICON_LABEL);
                let lx = if x + 6 + pw > cx + rr - 12 { x - 6 - pw } else { x + 6 };
                lcd.text4(lx, y + 4, p.as_bytes(), &ICON_LABEL, if s.used { TEXT } else { SUB }, BG);
            }
        });
    }
    // The signal bars (dB-Hz; 50 fills them).
    let (top, base) = (180, 226);
    let bw = ((W - 16) / n as i32).min(BAR_MAX);
    for i in 0..n {
        let Some(s) = data.sat(i) else { continue };
        if !app.dirty(R_ROW + 1 + i as usize, Mix::new().h(&s.prn).h(&s.snr).h(&s.used).h(&s.beidou).h(&n).get()) {
            continue;
        }
        let x = 8 + i as i32 * bw;
        // the last one clears to the end: with more in view the bars are narrower and left a strip of the old last one
        let cw = if i + 1 == n { W - 16 - i as i32 * bw } else { bw };
        let h = (s.snr.min(50) as i32 * (base - top) / 50).max(2);
        ferrite_ui::canvas::banded(lcd, x, top, cw, base - top + 21, BG, |lcd| {
            lcd.fill_r(x + 2, base - h, bw - 4, h, 1, match (s.used, s.beidou) {
                (false, _) => DIM,
                (true, false) => BLUE,
                (true, true) => VIOLET,
            });
            let mut p = Buf::<4>::new();
            let _ = uwrite!(p, "{}", s.prn);
            w::field(lcd, x, bw, base + 3, base + 20, base + 16, p.as_bytes(), &w::st(&ICON_LABEL, if s.used { TEXT } else { SUB }, BG, Align::Center));
        });
    }
    if app.dirty(R_NOTE, 1) {
        sat_key(lcd, 250, 250 + BODY_STEP, 250 + BODY_ASC, &BODY);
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
        // (to y 70: the dial's north mark starts under it, DISP-25)
        ferrite_ui::canvas::banded(lcd, 0, w::SBAR_H, W, 70 - w::SBAR_H, BG, |lcd| {
            lcd.text4(8, 44, w::fit_name(wp.name.as_bytes(), &BODY_B, W - 16), &BODY_B, TEXT, BG);
            // the position page's coordinate format (deg-min under a grid square), not the lists' compact one
            let fmt = if app.set.coord_fmt == 3 { 1 } else { app.set.coord_fmt };
            let (mut la, mut lo) = (Buf::<24>::new(), Buf::<24>::new());
            coord(wp.pos.lat, "N", "S", fmt, &mut la);
            coord(wp.pos.lon, "E", "W", fmt, &mut lo);
            let mut b = Buf::<48>::new();
            b.push(la.as_bytes());
            b.push(b"  ");
            b.push(lo.as_bytes());
            let mut t = Buf::<48>::new();
            crate::screens::xl::close_coords(b.as_bytes(), W - 16, &mut t);
            lcd.text4(8, 65, w::fit(t.as_bytes(), &BODY, W - 16), &BODY, SUB, BG);
        });
    }
    if app.dirty(R_NOTE, Mix::new().h(&where_).h(&course).get()) {
        dial(lcd, W / 2, 133, 54, course.map(|c| c.0), where_.map(|w| w.1));
        let mut t = Buf::<40>::new();
        match course {
            Some((_, kmh)) => {
                t.push("Course up \u{b7} ".as_bytes());
                speed_u(kmh, units, &mut t);
            }
            None => t.set(b"North up"),
        }
        w::field(lcd, 8, W - 16, 196, 216, 212, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
    }
    if app.dirty(R_HELP, Mix::new().h(&where_).h(&course).h(&units).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 218, W, w::HINT_Y - 218, BG, |lcd| {
            match where_ {
                Some((m, deg)) => {
                    let mut d = Buf::<16>::new();
                    dist_u(m, units, &mut d);
                    let (num, unit) = d.as_bytes().split_at(d.as_bytes().iter().position(|&c| c == b' ').unwrap_or(d.len()));
                    let wn = text4_width(num, &DIG_46) + 4 + text4_width(unit.trim_ascii_start(), &BODY_B);
                    let x = W / 2 - wn / 2;
                    let x2 = x + lcd.text4(x, 258, num, &DIG_46, TEXT, BG);
                    lcd.text4(x2 + 4, 258, unit.trim_ascii_start(), &BODY_B, TEXT, BG);
                    let mut b = Buf::<40>::new();
                    let _ = uwrite!(b, "{} {}\u{b0}", compass_name(deg), deg);
                    if let Some((_, kmh)) = course {
                        // ETA at the present speed
                        let s = m as u64 * 36 / (kmh as u64 * 10).max(1);
                        let _ = if s < 3600 { uwrite!(b, " \u{b7} ETA {} min", (s / 60).max(1) as u32) } else { uwrite!(b, " \u{b7} ETA {} h {}", (s / 3600) as u32, (s / 60 % 60) as u32) };
                    }
                    w::field(lcd, 8, W - 16, 264, 286, 282, w::fit(b.as_bytes(), &BODY_B, W - 16), const { &w::st(&BODY_B, TEXT, BG, Align::Center) });
                }
                None => {
                    w::field(lcd, 8, W - 16, 232, 254, 250, b"No fix: no distance", const { &w::st(&BODY, SUB, BG, Align::Center) });
                }
            }
        });
    }
}
