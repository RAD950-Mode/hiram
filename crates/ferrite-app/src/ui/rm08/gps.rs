//! The gps screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::gps::*;
use crate::data::{Data, Fix};
use crate::App;
use ferrite_core::msg::{Device, GpsState};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// A fix's kind on the status line (GPS-15).
pub(crate) const FIX: [&str; 2] = ["2D fix", "3D fix"];

/// The position page's tiles: their height, the first row's top and the rows' pitch.
const TILE_H: i32 = 41;
const TILE_Y: i32 = 108;
const TILE_DY: i32 = 44;

/// Tiles: two columns of three, 112 x 41 (on the RT-950); on the short screen three columns of two, 100 wide, and
/// the nearest waypoint as one line under them.
const TILE_W: i32 = if w::SHORT { (W - 16) / 3 } else { (W - 16) / 2 };

pub(crate) const NEAR_Y: i32 = if w::SHORT { TILE_Y + 2 * TILE_DY - 1 } else { 246 };

/// A labelled value in a box: the label small, the value in 15 px bold.
fn tile(lcd: &mut impl Panel, k: i32, label: &[u8], value: &[u8], c: u16) {
    let (x, y) = if w::SHORT { (6 + k % 3 * (TILE_W + 2), TILE_Y + k / 3 * TILE_DY) } else { (if k % 2 == 0 { 6 } else { W / 2 + 2 }, TILE_Y + k / 2 * TILE_DY) };
    ferrite_ui::canvas::banded(lcd, x, y, TILE_W, TILE_H, BG, |lcd| {
        lcd.text4_rows(x + 8, y + 15, label, &BODY, SUB, BG, y + 1, y + 18);
        lcd.text4_rows(x + 8, y + 35, w::fit(value, &TITLE, TILE_W - 14), &TITLE, c, BG, y + 18, y + TILE_H - 1);
        lcd.frame_r(x, y, TILE_W, TILE_H, 2, LINE);
    });
}

/// C16: the fix at a glance.
/// The list header's rows and its text's baseline, and where the position starts under it (the RM-08's 16 px header
/// is 25 rows).
const HEAD_ROWS: i32 = if LARGE { 25 } else { 21 };

const HEAD_BASE: i32 = if LARGE { 18 } else { 14 };

const POS_TOP: i32 = if LARGE { 46 } else { 42 };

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
        head(lcd, w::fit(l.as_bytes(), &BODY, W - 8 - aw - 16 - 8), b"");
        w::field(lcd, W - 8 - aw, aw, HEAD_Y, HEAD_Y + HEAD_ROWS - 1, HEAD_Y + HEAD_BASE, age.as_bytes(), &w::st(&BODY, if stale { AMBER } else { SUB }, BG, Align::Right));
    }
    // Between a fix and none, the page's layout changes: clear it and redraw every part.
    let none: (&[u8], &[u8]) = if gps == GpsState::Off { (b"GPS is off", b"MENU 0 6 1 turns it on") } else { (b"No fix yet", by_radio!(b"Left or right: the satellites", rm08 = b"BAND: the satellites")) };
    if app.dirty(R_HELP, Mix::new().h(&fix.is_some()).get()) {
        app.drawn.hash[R_ROW..R_ROW + 8].fill(0);
        app.drawn.hash[R_NOTE] = 0;
        // in bands, with the message when the fix went: no blank page between (DISP-25)
        ferrite_ui::canvas::banded(lcd, 0, HEAD_Y + HEAD_ROWS, W, w::HINT_Y - 2 - HEAD_Y - HEAD_ROWS, BG, |lcd| {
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
        ferrite_ui::canvas::banded(lcd, 0, POS_TOP, W, 106 - POS_TOP, BG, |lcd| {
            let (big, small) = position_lines(f, fmt);
            if fmt == 3 {
                lcd.text4(10, 72, big.as_bytes(), &NAME_26, TEXT, BG);
                lcd.text4_rows(10, 98, w::fit(small.as_bytes(), &BODY, W - 18), &BODY, SUB, BG, 84, 104);
            } else {
                lcd.text4_rows(10, 67, w::fit(big.as_bytes(), &NAME_22, W - 16), &NAME_22, TEXT, BG, POS_TOP, 74);
                lcd.text4_rows(10, 97, w::fit(small.as_bytes(), &NAME_22, W - 16), &NAME_22, TEXT, BG, 74, 106);
            }
        });
    }
    // Six tiles (GPS-15, GPS-16, GPS-17).
    let moving = f.speed_kmh >= MOVING_KMH;
    for (k, (label, what)) in TILES.into_iter().enumerate() {
        let v = tile_value(app, f, dev, what);
        if app.dirty(R_ROW + 1 + k, Mix::new().h(&v.as_bytes()).h(&k).get()) {
            // (the RM-08's 16 px tile: "Local", the UTC tile beside it says which time)
            let label = if LARGE && what == 4 { b"Local".as_slice() } else { label };
            tile(lcd, k as i32, label, v.as_bytes(), if what == 3 && !moving { SUB } else { TEXT });
        }
    }
    // The nearest waypoint (GPS-15): name, distance and bearing, a small arrow.
    let near = nearest(app, data, f);
    let key = near.map(|((m, d), wp)| (m, d, wp.name));
    if app.dirty(R_NOTE, Mix::new().h(&key).h(&units).get()) {
        let y = NEAR_Y;
        if w::SHORT {
            return near_line(lcd, near, units);
        }
        ferrite_ui::canvas::banded(lcd, 6, y, W - 12, 47, BG, |lcd| {
            lcd.text4_rows(14, y + 15, b"Nearest waypoint", &BODY, SUB, BG, y + 1, y + 18);
            match near {
                Some(((m, deg), wp)) => {
                    let d = near_text(m, deg, units);
                    let dw = text4_width(d.as_bytes(), &BODY_B);
                    // the arrow keeps 6 px from the frame, the distance 8 px from the arrow
                    lcd.text4_rows(14, y + 37, w::fit(wp.name.as_bytes(), &TITLE, W - 64 - dw), &TITLE, TEXT, BG, y + 19, y + 46);
                    lcd.text4_rows(W - 44 - dw, y + 37, d.as_bytes(), &BODY_B, TEXT, BG, y + 19, y + 46);
                    arrow(lcd, W - 25, y + 30, 10, deg as i32, BLUE, BG);
                }
                None => {
                    lcd.text4_rows(14, y + 37, b"None: # marks one here", &BODY, DIM, BG, y + 19, y + 46);
                }
            }
            lcd.frame_r(6, y, W - 12, 47, 2, LINE);
        });
    }
}

/// The sky plot's centre and radius (the horizon); rings at 30 and 60 degrees of elevation.
/// On the short screen the plot sits at the left and the bars beside it.
const SKY: (i32, i32, i32) = if w::SHORT { (64, 121, 56) } else { (W / 2, 117, 70) };

/// The signal bars' left edge and width, their top and base (RT-950: under the plot, the screen's width).
const BARS: (i32, i32, i32, i32) = if w::SHORT { (SKY.0 + SKY.2 + 14, W - 8 - (SKY.0 + SKY.2 + 14), 66, 176) } else { (8, W - 16, 204, 254) };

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
    app.list_head(lcd, l.as_bytes(), r.as_bytes());
    if n == 0 {
        app.empty(lcd, b"No satellites in view", b"");
        return;
    }
    // The sky plot.
    let sky = (0..n).filter_map(|i| data.sat(i)).fold(0u32, |h, s| h.wrapping_mul(31).wrapping_add(s.prn as u32 * 7 + s.elev as u32 * 3 + s.azim as u32 + s.used as u32 + ((s.placed as u32) << 16)));
    if app.dirty(R_ROW, sky) {
        let (cx, cy, rr) = SKY;
        ferrite_ui::canvas::banded(lcd, 0, cy - rr - 4, if w::SHORT { BARS.0 - 4 } else { W }, 2 * rr + 9, BG, |lcd| {
            let _plot = w::overlap_ok(); // the satellites and the letters over the plot's rings
            ring(lcd, cx, cy, rr, 1, LINE);
            ring(lcd, cx, cy, rr * 2 / 3, 1, LINE);
            ring(lcd, cx, cy, rr / 3, 1, LINE);
            lcd.fill(cx - rr, cy, 2 * rr + 1, 1, LINE);
            lcd.fill(cx, cy - rr, 1, 2 * rr + 1, LINE);
            for (t, x, y) in [(b"N", cx - 3, cy - rr + 14), (b"S", cx - 3, cy + rr - 4), (b"E", cx + rr - 11, cy + 5), (b"W", cx - rr + 4, cy + 5)] {
                lcd.text4(x, y, t, &BODY, SUB, BG);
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
                let pw = text4_width(p.as_bytes(), &BODY);
                let lx = if x + 6 + pw > cx + rr - 12 { x - 6 - pw } else { x + 6 };
                lcd.text4(lx, y + 4, p.as_bytes(), &BODY, if s.used { TEXT } else { SUB }, BG);
            }
        });
    }
    // The signal bars (dB-Hz; 50 fills them).
    let (top, base) = (BARS.2, BARS.3);
    let bw = (BARS.1 / n as i32).min(BAR_MAX);
    // (the RM-08's staggered numbers reach past their bars: those of another count's go first)
    if LARGE && app.dirty(R_NOTE, Mix::new().h(&n).get()) {
        lcd.fill(BARS.0 - bw / 2, base + 2, W - BARS.0 + bw / 2, 36, BG);
    }
    for i in 0..n {
        let Some(s) = data.sat(i) else { continue };
        if !app.dirty(R_ROW + 1 + i as usize, Mix::new().h(&s.prn).h(&s.snr).h(&s.used).h(&s.beidou).h(&n).get()) {
            continue;
        }
        let x = BARS.0 + i as i32 * bw;
        // the last one clears to the end: with more in view the bars are narrower and left a strip of the old last one
        let cw = if i + 1 == n { BARS.1 - i as i32 * bw } else { bw };
        let h = (s.snr.min(50) as i32 * (base - top) / 50).max(2);
        ferrite_ui::canvas::banded(lcd, x, top, cw, base - top + if LARGE { 1 } else { 21 }, BG, |lcd| {
            lcd.fill_r(x + 2, base - h, bw - 4, h, 1, match (s.used, s.beidou) {
                (false, _) => DIM,
                (true, false) => BLUE,
                (true, true) => VIOLET,
            });
            if LARGE {
                return; // (the RM-08's numbers: staggered under the bars, prn_large)
            }
            let mut p = Buf::<4>::new();
            let _ = uwrite!(p, "{}", s.prn);
            w::field(lcd, x, bw, base + 3, base + 20, base + 16, p.as_bytes(), &w::st(&BODY, if s.used { TEXT } else { SUB }, BG, Align::Center));
        });
        if LARGE {
            prn_large(lcd, x, bw, base, i, s.prn, s.used);
        }
    }
    if !LARGE && app.dirty(R_NOTE, 1) {
        sat_key(lcd, w::HINT_Y - 22, w::HINT_Y - 4, w::HINT_Y - 9, &BODY);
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
        ferrite_ui::canvas::banded(lcd, 0, 20 + w::TOP_DY, W, 50, BG, |lcd| {
            // (each in its own rows: the name's descenders reach the coordinates' first)
            lcd.text4_rows(8, 41 + w::TOP_DY, wp.name.as_bytes(), &BODY_B, TEXT, BG, 24 + w::TOP_DY, 46 + w::TOP_DY);
            // the position page's coordinate format (deg-min under a grid square), not the lists' compact one
            let fmt = if app.set.coord_fmt == 3 { 1 } else { app.set.coord_fmt };
            let (mut la, mut lo) = (Buf::<24>::new(), Buf::<24>::new());
            coord(wp.pos.lat, "N", "S", fmt, &mut la);
            coord(wp.pos.lon, "E", "W", fmt, &mut lo);
            let mut b = Buf::<48>::new();
            b.push(la.as_bytes());
            b.push(b"  ");
            b.push(lo.as_bytes());
            lcd.text4_rows(8, 60 + w::TOP_DY, w::fit(b.as_bytes(), &BODY, W - 16), &BODY, SUB, BG, 46 + w::TOP_DY, 66 + w::TOP_DY);
        });
    }
    if app.dirty(R_NOTE, Mix::new().h(&where_).h(&course).get()) {
        // on the short screen the dial at the left, the distance beside it (GO_X)
        if w::SHORT {
            dial(lcd, 78, 135, 54, course.map(|c| c.0), where_.map(|w| w.1));
        } else {
            dial(lcd, W / 2, 142, 58, course.map(|c| c.0), where_.map(|w| w.1));
        }
        let mut t = Buf::<40>::new();
        match course {
            Some((_, kmh)) => {
                t.push("Course up \u{b7} ".as_bytes());
                speed_u(kmh, units, &mut t);
            }
            None => t.set(b"North up"),
        }
        if w::SHORT {
            go_course_short(lcd, t.as_bytes());
        } else {
            w::field(lcd, 8, W - 16, 204, 221, 217, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
        }
    }
    if app.dirty(R_HELP, Mix::new().h(&where_).h(&course).h(&units).get()) {
        // the distance and bearing: under the dial, or on the short screen beside it (x GO_X on, y GO_DY higher)
        const GO_X: i32 = if w::SHORT { 140 } else { 0 };
        const GO_DY: i32 = if w::SHORT { 112 } else { 0 };
        ferrite_ui::canvas::banded(lcd, GO_X, 222 - GO_DY, W - GO_X, 76 + 20 * LARGE as i32, BG, |lcd| {
            match where_ {
                Some((m, deg)) => {
                    let mut d = Buf::<16>::new();
                    dist_u(m, units, &mut d);
                    let (num, unit) = d.as_bytes().split_at(d.as_bytes().iter().position(|&c| c == b' ').unwrap_or(d.len()));
                    let wn = text4_width(num, &DIG_46) + 4 + text4_width(unit.trim_ascii_start(), &BODY_B);
                    let x = (W + GO_X) / 2 - wn / 2;
                    let x2 = x + lcd.text4(x, 270 - GO_DY, num, &DIG_46, TEXT, BG);
                    lcd.text4(x2 + 4, 270 - GO_DY, unit.trim_ascii_start(), &BODY_B, TEXT, BG);
                    let mut b = Buf::<40>::new();
                    let _ = uwrite!(b, "{} {}\u{b0}", compass_name(deg), deg);
                    if LARGE {
                        return go_where_large(lcd, &b, m, course);
                    }
                    if let Some((_, kmh)) = course {
                        // ETA at the present speed
                        let s = m as u64 * 36 / (kmh as u64 * 10).max(1);
                        let _ = if s < 3600 { uwrite!(b, " \u{b7} ETA {} min", (s / 60).max(1) as u32) } else { uwrite!(b, " \u{b7} ETA {} h {}", (s / 3600) as u32, (s / 60 % 60) as u32) };
                    }
                    w::field(lcd, GO_X + 8, W - 16 - GO_X, 277 - GO_DY, 296 - GO_DY, 292 - GO_DY, b.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Center) });
                }
                None => {
                    // (the RM-08's 16 px: "No GPS fix" beside the dial)
                    let t: &[u8] = if LARGE { b"No GPS fix" } else { b"No GPS fix: no distance" };
                    w::field(lcd, GO_X + 8, W - 16 - GO_X, 240 - GO_DY, 260 - GO_DY, 255 - GO_DY, t, const { &w::st(&BODY, SUB, BG, Align::Center) });
                }
            }
        });
    }
}

/// The short screen's "Course up" or "North up" line, under the dial at the left. (Its own function, so the
/// RT-950's build of [`go`] stays as it was.)
#[inline(always)]
fn go_course_short(lcd: &mut impl Panel, t: &[u8]) {
    // (the RM-08's 16 px: "Course up" alone, the speed's room is the ETA's line beside it)
    let t = if LARGE { t.split(|&c| c == 0xC2).next().unwrap_or(t).trim_ascii_end() } else { t };
    // (the RM-08's: over its 24 px hint bar)
    const Y: (i32, i32, i32) = if LARGE { (197, 216, 212) } else { (199, 216, 212) };
    w::field(lcd, 8, 140, Y.0, Y.1, Y.2, t, const { &w::st(&BODY, SUB, BG, Align::Center) });
}

/// The RM-08's bearing (16 px): "SE 115°" under the distance, the ETA on a line of its own under it.
#[inline(always)]
fn go_where_large(lcd: &mut impl Panel, b: &Buf<40>, m: u32, course: Option<(u16, u16)>) {
    const X: i32 = 140;
    w::field(lcd, X + 8, W - 16 - X, 163, 183, 179, b.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Center) });
    let mut e = Buf::<24>::new();
    if let Some((_, kmh)) = course {
        let s = m as u64 * 36 / (kmh as u64 * 10).max(1);
        let _ = if s < 3600 { uwrite!(e, "ETA {} min", (s / 60).max(1) as u32) } else { uwrite!(e, "ETA {} h {}", (s / 3600) as u32, (s / 60 % 60) as u32) };
    }
    w::field(lcd, X + 8, W - 16 - X, 183, 203, 199, e.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Center) });
}

/// The short screen's nearest waypoint (GPS-15): one framed line under the tiles, label, name, "1.2 km NE" and the
/// arrow.
#[inline(always)]
fn near_line(lcd: &mut impl Panel, near: Option<((u32, u16), crate::data::Waypoint)>, units: u8) {
    const Y: i32 = NEAR_Y;
    const NH: i32 = w::HINT_Y - 2 - Y;
    ferrite_ui::canvas::banded(lcd, 6, Y, W - 12, NH, BG, |lcd| {
        let base = Y + NH / 2 + 5;
        let lw = lcd.text4_rows(14, base, b"Nearest", &BODY, SUB, BG, Y + 1, Y + NH - 1);
        let x = 14 + lw + 10;
        match near {
            Some(((m, deg), wp)) => {
                let d = near_text(m, deg, units);
                let dw = text4_width(d.as_bytes(), &BODY_B);
                let nf = if LARGE { &BODY_B } else { &TITLE }; // (the 20 px title is taller than the frame's inside)
                lcd.text4_rows(x, base, w::fit(wp.name.as_bytes(), nf, W - 44 - dw - 8 - x), nf, TEXT, BG, Y + 1, Y + NH - 1);
                lcd.text4_rows(W - 36 - dw, base, d.as_bytes(), &BODY_B, TEXT, BG, Y + 1, Y + NH - 1);
                arrow(lcd, W - 21, Y + NH / 2, 7, deg as i32, BLUE, BG);
            }
            None => {
                lcd.text4_rows(x, base, b"None: # marks one here", &BODY, DIM, BG, Y + 1, Y + NH - 1);
            }
        }
        lcd.frame_r(6, Y, W - 12, NH, 2, LINE);
    });
}

/// A bar's number on the RM-08 (16 px, two digits are wider than a bar): the even bars' on a first line, the odd
/// bars' on a second under it, each centred on its bar with its neighbours' room. The key line ([`sat_key`])
/// gives them its rows.
#[inline(always)]
fn prn_large(lcd: &mut impl Panel, x: i32, bw: i32, base: i32, i: u8, prn: u8, used: bool) {
    let mut p = Buf::<4>::new();
    let _ = uwrite!(p, "{}", prn);
    let y = base + 2 + (i % 2) as i32 * 18;
    w::field(lcd, x - bw / 2 + 1, 2 * bw - 2, y, y + 18, y + 15, p.as_bytes(), &w::st(&BODY, if used { TEXT } else { SUB }, BG, Align::Center));
}
