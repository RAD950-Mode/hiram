//! The satellite screen's drawing on the RM-08 (`ui-rm08`): the same pages on the short screen in 16 px text (the timeline beside the frequencies); Ferrite XL's too until it has its own (build.rs, FALLBACK).

use crate::screens::sat::*;
use crate::sat::LEADS;
use crate::App;
use ferrite_core::freq::Freq10;
use ferrite_core::msg::LiveAll;
use ferrite_core::sat::data::State;
use ferrite_core::sat::fmath::{rad, sin_cos};
use ferrite_core::sat::look::{self, Look};
use ferrite_core::sat::pass::Pass;
use ferrite_ui::fonts::*;
use ferrite_ui::font4::Font4;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

pub(super) const ROWS: usize = ((w::HINT_Y - ROW_Y) / ROW_H) as usize;
const ROW_Y: i32 = if LARGE { 60 } else { 58 };
/// The pass list's columns: Rises, Max, Min (and the time to set while up, right-aligned from `C_UP`); the
/// elements' age at the head's right, `EL_W` wide. The RM-08's 10 px characters move them left.
/// The column heads' baseline and the line under them.
const HEADS: (i32, i32) = if LARGE { (55, 58) } else { (51, 56) };
const C_RISE: i32 = if LARGE { W - 168 } else { W - 116 };
const C_MAX: i32 = if LARGE { W - 106 } else { W - 68 };
const C_MIN: i32 = if LARGE { W - 58 } else { W - 32 };
const C_UP: i32 = if LARGE { W - 64 } else { W - 42 };
const EL_W: i32 = if LARGE { 132 } else { 112 };
const ROW_H: i32 = 22;

pub(super) fn opts_page(app: &mut App, lcd: &mut impl Panel, s: SatScr) {
    let mut vals = [Buf::<16>::new(); OPT_ROWS.len()];
    for (i, v) in vals.iter_mut().enumerate() {
        opt_value(app, s.sat, i as u8 + 1, v);
    }
    crate::screens::opts::options_page(app, lcd, &mut OPT_ROWS.iter().zip(vals.iter()).map(|((l, _), v)| (l.as_bytes(), v.as_bytes())), s.opt - 1);
    let mut p = Buf::<24>::new();
    p.set(name_of(app, s.sat).as_bytes());
    p.push(b" MENU");
    // beside the rows, as the other options pages' (under them it covered the last row and the hint bar)
    app.menu_help(lcd, w::SBAR_H, crate::screens::groups::Help::Note(Some(OPT_ROWS[(s.opt - 1) as usize % OPT_ROWS.len()].1)), p.as_bytes(), b"");
}

// ---- drawing parts ----

/// A small bell (the marked pass, SAT-12): 9 x 10.
fn bell(lcd: &mut impl Panel, x: i32, y: i32, c: u16) {
    lcd.fill_r(x + 1, y, 7, 7, 3, c);
    lcd.fill(x + 1, y + 4, 7, 3, c);
    lcd.fill(x, y + 7, 9, 1, c);
    lcd.fill(x + 3, y + 8, 3, 2, c);
}

/// ↑ or ↓ (12 px tall), from a triangle and a stem.
fn arrow(lcd: &mut impl Panel, x: i32, y: i32, up: bool, c: u16) {
    if up {
        lcd.tri(x, y, 11, 0, c);
        lcd.fill(x + 4, y + 6, 3, 7, c);
    } else {
        lcd.fill(x + 4, y, 3, 7, c);
        lcd.tri(x, y + 3, 11, 1, c);
    }
}

/// `n` bars of a meter from x to x + width, `lit` of them in `c`.
fn bars(lcd: &mut impl Panel, x: i32, y: i32, width: i32, h: i32, n: i32, lit: i32, c: u16) {
    let bw = width / n;
    for i in 0..n {
        lcd.fill_r(x + i * bw, y, bw - 3, h, 1, if i < lit { c } else { LINE });
    }
}

/// "m:ss" (or "h:mm:ss") in a digits-only font, its colons drawn as two squares; returns the width.
fn big_time(lcd: &mut impl Panel, x: i32, baseline: i32, secs: u32, f: &'static Font4, c: u16) -> i32 {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let mut t = Buf::<12>::new();
    let mut d = [b':'; 6];
    pad(m, &mut d[..2]);
    pad(s, &mut d[3..5]);
    if h > 0 {
        let _ = uwrite!(t, "{}:", h);
        t.push(&d[..5]);
    } else {
        let _ = uwrite!(t, "{}", m);
        t.push(&d[2..5]);
    }
    let dot = (f.line_h as i32 / 11).max(2);
    let a = f.ascent as i32;
    let mut cx = x;
    for (i, part) in t.as_bytes().split(|&b| b == b':').enumerate() {
        if i > 0 {
            lcd.fill(cx + dot / 2, baseline - a * 2 / 3, dot, dot, c);
            lcd.fill(cx + dot / 2, baseline - a / 5 - dot, dot, dot, c);
            cx += dot * 2;
        }
        cx += lcd.text4(cx, baseline, part, f, c, BG);
    }
    cx - x
}

/// The degree sign after a big number: a small ring.
fn deg_ring(lcd: &mut impl Panel, x: i32, y: i32, r: i32, c: u16) {
    crate::screens::lists::ring(lcd, x + r, y + r, r, (r / 3).max(1), c);
}

// ---- the pass list (B22) ----

pub(super) fn list(app: &mut App, lcd: &mut impl Panel, s: SatScr) {
    let (state, nsats) = (app.sat_data().state(), app.sat_data().sats());
    let now = app.sat_now().unwrap_or(0);
    let n = shown(app, s.filter).count();
    // the head line: what is predicted (SAT-6) and the elements' age (SAT-9: the oldest)
    let mut l = Buf::<32>::new();
    let (done, all) = predict_progress(app);
    if state == State::Busy {
        let _ = uwrite!(l, "Predicting {} of {}...", done.min(all) + 1, all.max(1));
    } else if s.filter != ALL {
        let nm = name_of(app, s.filter);
        let _ = uwrite!(l, "{} \u{b7} {} passes", crate::screens::lists::Txt(nm.as_bytes()), n);
    } else {
        let _ = uwrite!(l, "{} passes in 24 h", n);
    }
    // SAT-9: the oldest elements' age, read from every satellite only when the line is drawn (each a record read
    // from the SPI flash on the radio): its key is the source's version and the hour
    let aged = nsats > 0 && now != 0 && state != State::Busy;
    if app.dirty(1, Mix::new().b(l.as_bytes()).n(app.sat_data().version()).n(if aged { now / 3600 + 1 } else { 0 }).get()) {
        let d = app.sat_data();
        let (age, lvl) = (0..d.sats()).filter_map(|i| d.sat(i)).map(|x| (x.el.age_days(now), x.age_level(now))).max().unwrap_or((0, 0));
        let mut r = Buf::<16>::new();
        if aged {
            let _ = uwrite!(r, "Elements {} d", age);
        }
        let c = [GREEN, AMBER, RED][lvl as usize % 3];
        let rw = w::field(lcd, W - 8 - EL_W, EL_W, 22 + w::TOP_DY, 40 + w::TOP_DY, 34 + w::TOP_DY, r.as_bytes(), &w::st(&BODY, c, BG, Align::Right));
        // one satellite's name beside the elements' age didn't fit ("LILACSAT-2 · 4 passes", 147 px in 134): the
        // count alone then, as each row names it
        if s.filter != ALL && state != State::Busy && text4_width(l.as_bytes(), &BODY) > W - 16 - rw - 6 {
            l.clear();
            let _ = uwrite!(l, "{} passes", n);
        }
        lcd.fill(W - 8 - rw - 6, 22 + w::TOP_DY, 6, 18, BG); // between the two: a longer line's end stayed there
        w::field(lcd, 8, W - 16 - rw - 6, 22 + w::TOP_DY, 40 + w::TOP_DY, 34 + w::TOP_DY, l.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
    }
    let msg: Option<(&[u8], &[u8])> = match state {
        State::NoSats => Some((b"No satellites", b"Load them from Ferrite Console")),
        State::NoClock => Some((b"No clock yet", b"GPS time, or set it at 0 6 6")),
        State::NoPosition => Some((b"No position", b"A GPS fix, or the fixed one (0 6 9)")),
        _ if n == 0 && state == State::Busy => Some((b"Predicting\x2e\x2e\x2e", b"")),
        _ if n == 0 => Some((b"No passes in 24 h", b"")),
        _ => None,
    };
    if let Some((a, b)) = msg {
        if app.dirty(15, Mix::new().b(a).b(b).get()) {
            app.forget(2, 12);
            lcd.fill(0, 40 + w::TOP_DY, W, w::HINT_Y - 40 - w::TOP_DY, BG);
            app.empty(lcd, a, b);
        }
        return;
    }
    if app.dirty(2, 1) {
        lcd.fill(0, 40 + w::TOP_DY, W, ROW_Y - 40 - w::TOP_DY, BG);
        for (t, x) in [(&b"Satellite"[..], 8), (b"Rises", C_RISE), (b"Max", C_MAX), (b"Min", C_MIN)] {
            lcd.text4_rows(x, HEADS.0, t, &BODY, DIM, BG, 40 + w::TOP_DY, HEADS.1);
        }
        lcd.fill(0, HEADS.1, W, 1, LINE);
        app.drawn.hash[15] = 0;
    }
    let row = sel_row(app, s);
    let top = row.saturating_sub(ROWS - 1);
    for k in 0..ROWS {
        let p = nth(app, s, top + k);
        let y = ROW_Y + k as i32 * ROW_H;
        let sel = top + k == row;
        let up = p.is_some_and(|p| p.up(now));
        let marked = p.is_some_and(|p| alarmed(app, &p));
        // the time column: the rise, or UP; the length, or the time to set while up
        let mut t = Buf::<8>::new();
        let mut m = Buf::<8>::new();
        let mut el = Buf::<8>::new();
        if let Some(p) = p {
            if up {
                t.set(b"UP");
                crate::screens::activity::mmss(p.los() - now, &mut m);
            } else {
                hhmm(app, p.aos, &mut t);
                let _ = uwrite!(m, "{}", (p.dur as u32 + 30) / 60);
            }
            let _ = uwrite!(el, "{}\u{b0}", p.max_el);
        }
        let h = Mix::new().n(p.map_or(0, |p| 1 + p.sat as u32 * 256 + p.max_el as u32)).b(t.as_bytes()).b(m.as_bytes()).n(sel as u32 | (marked as u32) << 1 | (up as u32) << 2 | (app.sat.alarm_lead as u32) << 3).get();
        if !app.dirty(3 + k, h) {
            continue;
        }
        // the name only for a row drawn (a record read from the SPI flash on the radio)
        let nm = p.map_or(Buf::new(), |p| name_of(app, p.sat));
        let low = p.is_some_and(|p| p.max_el < 10);
        let bg = if sel { FOCUS } else if up { ferrite_ui::theme::PASS_FILL } else { BG }; // a theme token, so daylight, night red and Colour map it (a raw dark green stayed dark in daylight)
        let fg = if low { DIM } else { TEXT };
        // the rows stop short of the scroll cue's column (DISP-24), which draws itself
        let rw = w::CUE_X - 2;
        ferrite_ui::canvas::banded(lcd, 0, y, rw, ROW_H, BG, |lcd| {
            lcd.fill(0, y, rw, ROW_H - 1, bg);
            lcd.fill(0, y + ROW_H - 1, rw, 1, rgb565(0x1B, 0x1F, 0x25));
            if p.is_none() {
                return;
            }
            if sel || up {
                lcd.fill(0, y, 3, ROW_H - 1, if up { GREEN } else { BLUE });
            }
            let b = y + 15;
            w::field(lcd, 8, C_RISE - 36, y, y + ROW_H - 1, b, nm.as_bytes(), &w::st(&BODY_B, fg, bg, Align::Left));
            if marked {
                bell(lcd, C_RISE - 24, y + 5, AMBER);
                let mut lt = Buf::<4>::new();
                let _ = uwrite!(lt, "{}", app.sat.alarm_lead);
                line(lcd, C_RISE - 14, b, lt.as_bytes(), &BODY, AMBER, bg);
            }
            line(lcd, C_RISE, b, t.as_bytes(), &BODY_B, if up { GREEN } else { fg }, bg);
            line(lcd, C_MAX, b, el.as_bytes(), &BODY_B, fg, bg);
            // while up, the time to set ("10:30") is wider than the length's column: right-aligned from the Max
            // column's end (its "90°" ends by 193)
            let (mx, al) = if up { (C_UP, Align::Right) } else { (C_MIN, Align::Left) };
            w::field(lcd, mx, rw - mx, y, y + ROW_H - 1, b, m.as_bytes(), &w::st(&BODY_B, fg, bg, al));
        });
    }
    app.scroll_cue(lcd, (2, ROWS), ROW_Y, ROWS as i32 * ROW_H, n > ROWS, top as u32, ROWS as u32, n as u32);
}

/// A line in its own rows: the 16 px text's whole box reaches into the line, the big digits or the frame over it.
#[inline(always)]
fn line(lcd: &mut impl Panel, x: i32, base: i32, s: &[u8], f: &'static Font4, c: u16, bg: u16) -> i32 {
    lcd.text4_rows(x, base, s, f, c, bg, base - INK_UP, base + INK_DOWN)
}

// ---- the alarm picker (SAT-12) ----

pub(super) fn picker(app: &mut App, lcd: &mut impl Panel, sel: u8) {
    if !app.dirty(14, Mix::new().n(sel as u32).get()) {
        return;
    }
    let (x, y, wd) = ((W - PICK_W) / 2, (H - 150) / 2 - 1, PICK_W);
    let _box = w::over_screen(); // over the list or the pass
    ferrite_ui::canvas::banded(lcd, x, y, wd, 150, BG, |lcd| {
        lcd.fill_r(x, y, wd, 150, 6, SURFACE);
        lcd.frame_r(x, y, wd, 150, 6, LINE);
        lcd.text4_rows(x + 12, y + 20, b"Alarm before it rises", &BODY_B, TEXT, SURFACE, y + 4, y + 24);
        for (i, &m) in LEADS.iter().enumerate() {
            let ry = y + 28 + i as i32 * 23;
            let on = i as u8 == sel;
            let bg = if on { FOCUS } else { SURFACE };
            lcd.fill(x + 6, ry, wd - 12, 21, bg);
            if on {
                lcd.fill(x + 6, ry, 3, 21, BLUE);
            }
            let mut t = Buf::<12>::new();
            if m == 0 {
                t.set(b"Off");
            } else {
                let _ = uwrite!(t, "{} min", m);
            }
            line(lcd, x + 16, ry + 15, t.as_bytes(), &BODY_B, if on { TEXT } else { SUB }, bg);
        }
    });
}

/// The alarm picker's width: "Alarm before it rises" in the bold role with 12 px each side.
const PICK_W: i32 = if LARGE { 240 } else { 160 };

// ---- the pass page (B23) ----

/// The polar plot's centre and horizon radius; the keyed layout's smaller one.
const PLOT: (i32, i32, i32) = (67, 86, 54);
const PLOT_TX: (i32, i32, i32) = (50, 70, 40);

fn xy(l: &Look, (cx, cy, r): (i32, i32, i32)) -> (i32, i32) {
    let d = r as f32 * (90.0 - l.el.clamp(0.0, 90.0)) / 90.0;
    let (s, c) = sin_cos(rad(l.az));
    (cx + (d * s) as i32, cy - (d * c) as i32)
}

/// The sky plot (SAT-7): rings at 0, 30 and 60°, north up, the predicted track dashed, the part flown solid,
/// the satellite now; before the rise its rise point and direction.
#[inline(never)]
fn plot(app: &mut App, lcd: &mut impl Panel, p: &Pass, now: u32, g: (i32, i32, i32), r_dot: i32) {
    let (cx, cy, r) = g;
    let up = p.up(now);
    let h = Mix::new().n(p.aos).n(p.sat as u32).n(g.2 as u32).n(if up { now } else { 0 }).get();
    if !app.dirty(1, h) {
        return;
    }
    let d = app.sat_data();
    ferrite_ui::canvas::banded(lcd, cx - r - 2, cy - r - 2, 2 * r + 5, 2 * r + 5, BG, |lcd| {
        let _plot = w::overlap_ok(); // the track and the N over the plot's rings
        crate::screens::lists::ring(lcd, cx, cy, r, 1, LINE);
        crate::screens::lists::ring(lcd, cx, cy, r * 2 / 3, 1, rgb565(0x1F, 0x24, 0x2B));
        crate::screens::lists::ring(lcd, cx, cy, r / 3, 1, rgb565(0x1F, 0x24, 0x2B));
        lcd.fill(cx - r, cy, 2 * r + 1, 1, rgb565(0x1F, 0x24, 0x2B));
        lcd.fill(cx, cy - r, 1, 2 * r + 1, rgb565(0x1F, 0x24, 0x2B));
        line(lcd, cx - 3, cy - r + 13, b"N", &BODY, SUB, BG);
        const N: u32 = 24;
        let mut prev: Option<(i32, i32, u32)> = None;
        for k in 0..=N {
            let t = p.aos + p.dur as u32 * k / N;
            let Some(l) = d.look(p.sat, t) else { continue };
            let (x, y) = xy(&l, g);
            if let Some((px, py, pt)) = prev {
                if pt < now && up {
                    lcd.line(px, py, x, y, GREEN);
                    lcd.line(px + 1, py, x + 1, y, GREEN);
                } else if k % 2 == 1 {
                    lcd.line(px, py, x, y, SUB);
                }
            }
            prev = Some((x, y, t));
        }
        if up {
            if let Some(l) = d.look(p.sat, now) {
                let (x, y) = xy(&l, g);
                lcd.fill_r(x - r_dot, y - r_dot, 2 * r_dot + 1, 2 * r_dot + 1, r_dot, GREEN);
            }
        } else if let Some(l) = d.look(p.sat, p.aos) {
            let (x, y) = xy(&l, g);
            lcd.fill_r(x - r_dot, y - r_dot, 2 * r_dot + 1, 2 * r_dot + 1, r_dot, AMBER);
        }
    });
}

#[inline(never)]
pub(super) fn keyed(app: &mut App, lcd: &mut impl Panel, live: &LiveAll) {
    let Some((p, sat, t, pr)) = app.sat_cur() else {
        return pass_gone(app, lcd);
    };
    let now = app.sat_now().unwrap_or(0);
    let l = app.sat_data().look(p.sat, now).unwrap_or_default();
    let up = p.up(now);
    let at = if up || now > p.los() { l } else { app.sat_data().look(p.sat, p.aos).unwrap_or_default() };
    let (down, upl) = crate::sat::corrected(&t, &at, &pr);
    keyed_page(app, lcd, &p, &sat, &t, &pr, now, &l, (down, upl), live);
}

#[inline(never)]
pub(super) fn pass_page(app: &mut App, lcd: &mut impl Panel, _s: SatScr, live: &LiveAll) {
    let Some((p, sat, t, pr)) = app.sat_cur() else {
        return pass_gone(app, lcd);
    };
    let now = app.sat_now().unwrap_or(0);
    let l = app.sat_data().look(p.sat, now).unwrap_or_default();
    let up = p.up(now);
    // SAT-8: the frequencies as corrected now, or at the rise before it
    let at = if up || now > p.los() { l } else { app.sat_data().look(p.sat, p.aos).unwrap_or_default() };
    let (down, upl) = crate::sat::corrected(&t, &at, &pr);
    plot(app, lcd, &p, now, PLOT, 5);
    // the right column: the countdown and where it is
    let mut lines: [Buf<24>; 4] = [Buf::new(), Buf::new(), Buf::new(), Buf::new()];
    let mut tm = Buf::<8>::new();
    hhmm(app, p.aos + p.tmax as u32, &mut tm);
    let (head, secs, c): (&[u8], u32, u16) = if up {
        let _ = uwrite!(lines[0], "Az {}\u{b0}", (l.az + 0.5) as u32 % 360);
        let _ = uwrite!(lines[1], "El {}\u{b0}", l.el.max(0.0) as u32);
        let top = p.aos + p.tmax as u32;
        if now < top {
            let _ = uwrite!(lines[2], "Max {}\u{b0} in ", p.max_el);
            mmss_after(&mut lines[2], top - now);
        } else {
            let _ = uwrite!(lines[2], "Max {}\u{b0} passed", p.max_el);
        }
        (b"Sets in", p.los() - now, GREEN)
    } else if now < p.aos {
        let _ = uwrite!(lines[0], "Max {}\u{b0} {}", p.max_el, crate::screens::lists::Txt(tm.as_bytes()));
        let _ = uwrite!(lines[1], "{} min pass", (p.dur as u32 + 30) / 60);
        let _ = uwrite!(lines[2], "rises {}", look::point8(p.aos_az as f32 * 2.0));
        if p.max_el < 10 {
            lines[3].set(b"Low: hard to hear");
        }
        (b"Rises in", p.aos - now, AMBER)
    } else {
        lines[0].set(b"Pass over");
        (b"Set", 0, SUB)
    };
    if !app.sat.by_gps {
        lines[3].set(b"time \xc2\xb11 min"); // SAT-5
    }
    if app.dirty(2, Mix::new().b(head).n(secs).b(lines[0].as_bytes()).b(lines[1].as_bytes()).b(lines[2].as_bytes()).b(lines[3].as_bytes()).get()) {
        if LARGE {
            pass_column_large(lcd, head, secs, c, &lines, up);
        } else {
            ferrite_ui::canvas::banded(lcd, W - 112, 24, 112, 122, BG, |lcd| {
                line(lcd, W - 108, 38, head, &BODY, SUB, BG);
                if secs > 0 {
                    big_time(lcd, W - 108, 70, secs, &DIG_26, c);
                }
                for (i, b) in lines.iter().enumerate() {
                    let col = if i == 3 { AMBER } else if up && i < 2 { TEXT } else { SUB };
                    line(lcd, W - 108, 92 + i as i32 * 17, b.as_bytes(), &BODY, col, BG);
                }
            });
        }
    }
    lcd_rule(app, lcd, 146);
    // ↓ the downlink (large) and its shift; the meter while up; ↑ the uplink, its shift and tone
    let mut f = Buf::<12>::new();
    mhz(down, up, &mut f);
    let mut sh = Buf::<12>::new();
    khz(down as i32 - t.down as i32 - pr.trim as i32, &mut sh);
    if app.dirty(3, Mix::new().b(f.as_bytes()).b(sh.as_bytes()).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 149, if w::SHORT { TL_X - 4 } else { W }, if LARGE { 32 } else { 34 }, BG, |lcd| {
            arrow(lcd, 8, 162, false, GREEN);
            let wd = lcd.text4(26, 178, f.as_bytes(), &DIG_26, FREQ, BG);
            if w::SHORT {
                // short of the timeline's column: the shift where it fits
                let sh = if text4_width(sh.as_bytes(), &BODY) <= TL_X - 10 - 32 - wd { sh.as_bytes() } else { b"" };
                line(lcd, 32 + wd, 176, sh, &BODY, SUB, BG);
                return;
            }
            line(lcd, 32 + wd, 176, sh.as_bytes(), &BODY, SUB, BG);
        });
    }
    let (su, open) = s_level(live);
    if app.dirty(4, Mix::new().n(up as u32 | (open as u32) << 1).n(su as u32).get()) {
        // (the RM-08's meter and uplink lines 2 px higher: over its 24 px hint bar)
        const DY: i32 = if LARGE { 2 } else { 0 };
        ferrite_ui::canvas::banded(lcd, 0, 183 - DY, if w::SHORT { TL_X - 4 } else { W }, 10, BG, |lcd| {
            if up {
                // (on the short screen it ends before the timeline's column, TL_X)
                bars(lcd, 26, 184 - DY, if w::SHORT { TL_X - 72 } else { W - 72 }, 7, 7, (su as i32 * 7 + 8) / 9, if open { GREEN } else { DIM });
                // (the RM-08's 16 px reading has no room in the meter's 10 rows: its bars alone)
                if !LARGE {
                    let mut sb = Buf::<4>::new();
                    let _ = uwrite!(sb, "S{}", su);
                    lcd.text4_rows(if w::SHORT { TL_X - 40 } else { W - 40 }, 193, sb.as_bytes(), &BODY_B, TEXT, BG, 183, 193);
                }
            }
        });
    }
    let mut uf = Buf::<12>::new();
    let mut us = Buf::<24>::new();
    if t.up != 0 {
        mhz(upl, up, &mut uf);
        let mut k = Buf::<12>::new();
        khz(upl as i32 - t.up as i32, &mut k);
        us.set(k.as_bytes());
        if t.tone != 0 {
            let mut tt = Buf::<12>::new();
            tone(t.tone, &mut tt);
            us.push(b" \xc2\xb7 ");
            us.push(tt.as_bytes());
        }
    }
    if app.dirty(5, Mix::new().b(uf.as_bytes()).b(us.as_bytes()).get()) {
        const DY: i32 = if LARGE { 2 } else { 0 };
        ferrite_ui::canvas::banded(lcd, 0, 194 - DY, if w::SHORT { TL_X - 4 } else { W }, 24, BG, |lcd| {
            if t.up == 0 {
                line(lcd, 26, 211 - DY, b"Receive only", &BODY, SUB, BG);
                return;
            }
            arrow(lcd, 8, 198 - DY, true, BLUE);
            let wd = lcd.text4(26, 213 - DY, uf.as_bytes(), &DIG_17, TEXT, BG);
            if w::SHORT {
                // short of the timeline's column
                line(lcd, 32 + wd, 212 - DY, crate::screens::land::fit_whole(us.as_bytes(), &BODY, TL_X - 40 - wd), &BODY, SUB, BG);
                return;
            }
            line(lcd, 32 + wd, 212 - DY, us.as_bytes(), &BODY, SUB, BG);
        });
    }
    // the transponder, arming tone, trim, duplex and the elements' age (SAT-9, SAT-10, SAT-11)
    let mut info = Buf::<48>::new();
    info.set(crate::sat::tp_label(&sat, &pr).as_bytes()); // SAT-14.1: "SSTV" for one carrying SSTV
    if t.arm != 0 && !up {
        let mut a = Buf::<12>::new();
        tone(t.arm, &mut a);
        let _ = uwrite!(info, " \u{b7} arms with {} first", crate::screens::lists::Txt(a.as_bytes()));
    } else if pr.trim != 0 {
        let mut k = Buf::<12>::new();
        khz(pr.trim as i32, &mut k);
        let _ = uwrite!(info, " \u{b7} trim {}", crate::screens::lists::Txt(k.as_bytes()));
    }
    let age = sat.el.age_days(now);
    let lvl = sat.age_level(now);
    if w::SHORT && !LARGE && app.dirty(6, Mix::new().b(info.as_bytes()).n(pr.hd as u32 | (lvl as u32) << 1 | (pr.power as u32) << 3).n(age).get()) {
        short_info(lcd, crate::sat::tp_label(&sat, &pr), &info, pr.hd, pr.power, age, lvl);
    }
    if w::SHORT {
        return short_timeline(app, lcd, &p, now);
    }
    if app.dirty(6, Mix::new().b(info.as_bytes()).n(pr.hd as u32 | (lvl as u32) << 1 | (pr.power as u32) << 3).n(age).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 219, W, 18, BG, |lcd| {
            let wd = line(lcd, 8, 232, info.as_bytes(), &BODY, SUB, BG);
            let mut x = line(lcd, 14 + wd, 232, if pr.hd { b"* HD" } else { b"* FD" }, &BODY_B, TEXT, BG) + 14 + wd;
            let mut a = Buf::<8>::new();
            let _ = uwrite!(a, "{} d", age);
            // SAT-22.1: hold 2's hint, the uplink power, when it fits before the age (a long mode line leaves it off)
            let pw = POWER[pr.power as usize % 3].as_bytes();
            let need = ferrite_ui::gfx::text4_width(b"2", &BODY_B) + 4 + ferrite_ui::gfx::text4_width(pw, &BODY);
            if x + 10 + need + 8 + ferrite_ui::gfx::text4_width(a.as_bytes(), &BODY) <= W - 8 {
                let k = line(lcd, x + 10, 232, b"2", &BODY_B, TEXT, BG);
                x += 10 + k + 4 + line(lcd, x + 10 + k + 4, 232, pw, &BODY, SUB, BG);
            }
            w::field(lcd, x + 6, W - 14 - x, 219, 237, 232, a.as_bytes(), &w::st(&BODY, [DIM, AMBER, RED][lvl as usize % 3], BG, Align::Right));
        });
    }
    timeline(app, lcd, &p, now, 244);
}

/// The short screen's timeline column, right of the frequencies (the RM-08's 16 px text: 14 characters).
const TL_X: i32 = W - 146;

/// The pass page's right column on the RM-08 (16 px text): the countdown's head and time, then three lines (a
/// warning, "Low: hard to hear" or the clock's accuracy, in the last one's place). The info column between the
/// plot and it (the transponder, duplex, uplink power, the elements' age) is left out: the satellite's options
/// (hold Push) show them.
#[inline(always)]
fn pass_column_large(lcd: &mut impl Panel, head: &[u8], secs: u32, c: u16, lines: &[Buf<24>; 4], up: bool) {
    const X: i32 = W - 176;
    ferrite_ui::canvas::banded(lcd, X - 4, 24, W - X + 4, 122, BG, |lcd| {
        line(lcd, X, 40, head, &BODY, SUB, BG);
        if secs > 0 {
            big_time(lcd, X, 72, secs, &DIG_26, c);
        }
        let warn = !lines[3].is_empty();
        for i in 0..3 {
            let (b, col) = if i == 2 && warn { (&lines[3], AMBER) } else { (&lines[i], if up && i < 2 { TEXT } else { SUB }) };
            line(lcd, X, 95 + i as i32 * BODY_STEP, w::fit(b.as_bytes(), &BODY, W - 6 - X), &BODY, col, BG);
        }
    });
}

/// The short screen's info (SAT-9 to SAT-11), in the room between the plot and the countdown: the transponder,
/// the arming tone or trim, duplex and the uplink power, the elements' age.
#[inline(always)]
fn short_info(lcd: &mut impl Panel, name: &str, info: &Buf<48>, hd: bool, power: u8, age: u32, lvl: u8) {
    const X: i32 = PLOT.0 + PLOT.2 + 8;
    const IW: i32 = W - 108 - 6 - X;
    ferrite_ui::canvas::banded(lcd, X, 24, IW, 120, BG, |lcd| {
        let name = name.as_bytes();
        line(lcd, X, 38, w::fit(name, &BODY, IW), &BODY, SUB, BG);
        // the arming tone or trim, after the name's " · "
        let rest = info.as_bytes().get(name.len() + 4..).unwrap_or(b"");
        let n = crate::screens::parts::wrap(lcd, X, IW, 55, 15, 2, rest, &BODY, SUB, BG);
        let y = 55 + 15 * n;
        let pw: &[u8] = [&b"Low"[..], b"Mid", b"High"][power as usize % 3];
        let x = X + line(lcd, X, y, if hd { b"* HD" } else { b"* FD" }, &BODY_B, TEXT, BG) + 8;
        let k = line(lcd, x, y, b"2", &BODY_B, TEXT, BG);
        line(lcd, x + k + 4, y, pw, &BODY, SUB, BG);
        let mut a = Buf::<12>::new();
        let _ = uwrite!(a, "{} d", age);
        line(lcd, X, y + 17, a.as_bytes(), &BODY, [DIM, AMBER, RED][lvl as usize % 3], BG);
    });
}

/// The short screen's timeline (SAT-16), right of the frequencies: the bar with now, rise and set under its ends,
/// the top's time and elevation, the next pass.
#[inline(always)]
fn short_timeline(app: &mut App, lcd: &mut impl Panel, p: &Pass, now: u32) {
    let frac = if now <= p.aos { 0 } else { ((now - p.aos) * 1000 / (p.dur as u32).max(1)).min(1000) as i32 };
    let up = p.up(now);
    let (mut a, mut m, mut z) = (Buf::<8>::new(), Buf::<8>::new(), Buf::<8>::new());
    hhmm(app, p.aos, &mut a);
    hhmm(app, p.aos + p.tmax as u32, &mut m);
    hhmm(app, p.los(), &mut z);
    let mut mid = Buf::<16>::new();
    let _ = uwrite!(mid, "Top {} {}\u{b0}", crate::screens::lists::Txt(m.as_bytes()), p.max_el);
    let d = app.sat_data();
    let next = (0..d.passes()).filter_map(|i| d.pass(i)).find(|q| q.sat == p.sat && q.aos > p.aos);
    let mut nl = Buf::<24>::new();
    if let Some(q) = next {
        let mut t = Buf::<8>::new();
        hhmm(app, q.aos, &mut t);
        let _ = uwrite!(nl, "{} {}\u{b0}", crate::screens::lists::Txt(t.as_bytes()), q.max_el);
    }
    if !app.dirty(7, Mix::new().n(frac as u32).n(up as u32).b(a.as_bytes()).b(mid.as_bytes()).b(z.as_bytes()).b(nl.as_bytes()).get()) {
        return;
    }
    let c = if up { GREEN } else { AMBER };
    const X: i32 = TL_X;
    const TW: i32 = W - 6 - X;
    ferrite_ui::canvas::banded(lcd, X - 4, 148, W - X + 4, w::HINT_Y - 1 - 148, BG, |lcd| {
        lcd.fill(X - 4, 150, 1, w::HINT_Y - 152, LINE);
        let (x0, wd) = (X + 4, TW - 8);
        let fx = x0 + wd * frac / 1000;
        let mx = x0 + wd * p.tmax as i32 / (p.dur as i32).max(1);
        {
            let _bar = w::overlap_ok(); // the dot passes over the highest point's mark
            lcd.fill_r(x0, 155, wd, 3, 1, LINE);
            lcd.fill_r(x0, 155, fx - x0, 3, 1, c);
            lcd.fill(mx, 150, 2, 13, SUB);
            lcd.fill_r(fx - 6, 150, 13, 13, 6, c);
        }
        // (the three lines 18 apart from 176: the last over the RM-08's 24 px hint bar; 178, 197, 216 before)
        const L: (i32, i32, i32) = if LARGE { (176, 194, 212) } else { (178, 197, 216) };
        // (under the dot, which ends at row 162)
        lcd.text4_rows(X, L.0, a.as_bytes(), &BODY, SUB, BG, 163, L.0 + 4);
        w::field(lcd, X + TW / 2, TW - TW / 2, 164, L.0 + 4, L.0, z.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
        line(lcd, X, L.1, mid.as_bytes(), &BODY, SUB, BG);
        if !nl.is_empty() {
            let wd = line(lcd, X, L.2, b"Next ", &BODY, c, BG);
            line(lcd, X + wd, L.2, w::fit(nl.as_bytes(), &BODY, TW - wd), &BODY, c, BG);
        }
    });
}

#[inline(never)]
fn pass_gone(app: &mut App, lcd: &mut impl Panel) {
    if app.dirty(15, 1) {
        app.empty(lcd, b"Pass gone", by_radio!(b"BACK for the list", rm08 = b"EXIT for the list"));
    }
}

fn lcd_rule(app: &mut App, lcd: &mut impl Panel, y: i32) {
    if app.dirty(11, Mix::new().n(y as u32).get()) {
        lcd.fill(2, y, W - 4, 2, LINE); // inside the keyed page's red frame, which is drawn again each second
    }
}

/// SAT-16: the pass as a timeline: rise, top (time and elevation), set, a marker at now (amber before the
/// rise, green while up); under it the same satellite's next pass.
fn timeline(app: &mut App, lcd: &mut impl Panel, p: &Pass, now: u32, y: i32) {
    let frac = if now <= p.aos { 0 } else { ((now - p.aos) * 1000 / (p.dur as u32).max(1)).min(1000) as i32 };
    let up = p.up(now);
    let mut a = Buf::<8>::new();
    let mut m = Buf::<8>::new();
    let mut z = Buf::<8>::new();
    hhmm(app, p.aos, &mut a);
    hhmm(app, p.aos + p.tmax as u32, &mut m);
    hhmm(app, p.los(), &mut z);
    let mut mid = Buf::<16>::new();
    let _ = uwrite!(mid, "{} {}\u{b0}", crate::screens::lists::Txt(m.as_bytes()), p.max_el);
    let d = app.sat_data();
    let next = (0..d.passes()).filter_map(|i| d.pass(i)).find(|q| q.sat == p.sat && q.aos > p.aos);
    let mut nl = Buf::<40>::new();
    if let Some(q) = next {
        let mut t = Buf::<8>::new();
        hhmm(app, q.aos, &mut t);
        let nm = name_of(app, q.sat);
        let _ = nm;
        let _ = uwrite!(nl, "Next pass {}, {}\u{b0} high", crate::screens::lists::Txt(t.as_bytes()), q.max_el);
    }
    if !app.dirty(7, Mix::new().n(frac as u32).n(up as u32).b(a.as_bytes()).b(mid.as_bytes()).b(z.as_bytes()).b(nl.as_bytes()).get()) {
        return;
    }
    let c = if up { GREEN } else { AMBER };
    // only where it fits above the hint bar (always on the RT-950)
    ferrite_ui::canvas::banded(lcd, 0, y, W, 54, BG, |lcd| {
        let (x0, wd) = (12, W - 24);
        let _bar = w::overlap_ok(); // the marks on the bar
        lcd.fill_r(x0, y + 7, wd, 3, 1, LINE);
        let fx = x0 + wd * frac / 1000;
        lcd.fill_r(x0, y + 7, fx - x0, 3, 1, c);
        let mx = x0 + wd * p.tmax as i32 / (p.dur as i32).max(1);
        lcd.fill(mx, y + 2, 2, 13, SUB);
        lcd.fill_r(fx - 6, y + 2, 13, 13, 6, c);
        line(lcd, 8, y + 30, a.as_bytes(), &BODY, SUB, BG);
        w::field(lcd, W / 2 - 50, 100, y + 18, y + 34, y + 30, mid.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
        w::field(lcd, W - 70, 62, y + 18, y + 34, y + 30, z.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
        line(lcd, 8, y + 48, nl.as_bytes(), &BODY, c, BG);
    });
}

/// Keyed up (B23, SAT-11): the red frame and bar, the uplink large, the downlink live with the "you" meter in
/// full duplex, or muted in half duplex.
#[inline(never)]
fn keyed_page(app: &mut App, lcd: &mut impl Panel, p: &Pass, sat: &ferrite_core::sat::Sat, t: &ferrite_core::sat::Transponder, pr: &ferrite_core::sat::data::Prefs, now: u32, l: &Look, (down, upl): (Freq10, Freq10), live: &LiveAll) {
    let secs = app.now.wrapping_sub(app.radio.t0) / 1000;
    let mut tt = Buf::<8>::new();
    crate::screens::activity::mmss(secs, &mut tt);
    if app.dirty(9, Mix::new().b(tt.as_bytes()).n(pr.power as u32).get()) {
        // the status bar's place: the red bar (the screen draws its own while keyed)
        ferrite_ui::canvas::banded(lcd, 0, 0, W, w::SBAR_H, RED, |lcd| {
            let mut n = Buf::<20>::new();
            n.set(b"TX \xc2\xb7 ");
            n.push(sat.name());
            w::field(lcd, 8, KB.0, 0, 20, 15, if LARGE { w::fit(n.as_bytes(), &BODY_B, KB.0) } else { n.as_bytes() }, const { &w::st(&BODY_B, BLUE_FG, RED, Align::Left) });
            w::field(lcd, KB.1, KB.2, 0, 20, 15, tt.as_bytes(), const { &w::st(&BODY_B, BLUE_FG, RED, Align::Center) });
            w::field(lcd, W - 88, 80, 0, 20, 15, crate::sat::POWER_NAMES[pr.power.min(2) as usize].as_bytes(), const { &w::st(&BODY_B, BLUE_FG, RED, Align::Right) });
        });
        lcd.fill(0, w::SBAR_H, 2, w::HINT_Y - w::SBAR_H, RED);
        lcd.fill(W - 2, w::SBAR_H, 2, w::HINT_Y - w::SBAR_H, RED);
    }
    plot(app, lcd, p, now, PLOT_TX, 4);
    let mut a = Buf::<24>::new();
    let _ = uwrite!(a, "Az {}\u{b0} \u{b7} El {}\u{b0}", (l.az + 0.5) as u32 % 360, l.el.max(0.0) as u32);
    let left = p.los().saturating_sub(now);
    if w::SHORT {
        keyed_box_short(app, lcd, secs, left, &a);
    }
    if !w::SHORT && app.dirty(2, Mix::new().b(a.as_bytes()).n(left).get()) {
        ferrite_ui::canvas::banded(lcd, W - 144, 24, 140, 86, BG, |lcd| {
            line(lcd, W - 140, 38, b"Sets in", &BODY, SUB, BG);
            big_time(lcd, W - 140, 62, left, &DIG_17, GREEN);
            line(lcd, W - 140, 84, a.as_bytes(), &BODY, TEXT, BG);
        });
    }
    lcd_rule(app, lcd, 113);
    let mut f = Buf::<12>::new();
    mhz(upl, true, &mut f);
    let mut sh = Buf::<24>::new();
    let mut k = Buf::<12>::new();
    khz(upl as i32 - t.up as i32, &mut k);
    sh.set(k.as_bytes());
    if t.tone != 0 {
        let mut tn = Buf::<12>::new();
        tone(if app.now.wrapping_sub(app.sat.arm_until) > u32::MAX / 2 { t.arm } else { t.tone }, &mut tn);
        sh.push(b" \xc2\xb7 ");
        sh.push(tn.as_bytes());
    }
    let pw = crate::sat::POWER_BARS[pr.power.min(2) as usize];
    if app.dirty(3, Mix::new().b(f.as_bytes()).b(sh.as_bytes()).n(pw as u32).get()) {
        let bg = ferrite_ui::theme::ALERT_BG; // a theme token: a raw dark red stayed dark under daylight's near-black text (DISP-9)
        ferrite_ui::canvas::banded(lcd, 4, 117, W - 8, 54, BG, |lcd| {
            lcd.fill_r(6, 118, W - 12, 34, 4, bg);
            arrow(lcd, 12, 128, true, RED);
            let wd = lcd.text4(30, 146, f.as_bytes(), &DIG_26, TEXT, bg);
            line(lcd, 36 + wd, 145, sh.as_bytes(), &BODY, ferrite_ui::theme::ALERT_TONE, bg);
            line(lcd, 30, 166, b"power", &BODY, SUB, BG);
            bars(lcd, 86, 158, W - 100, 6, 5, pw, RED);
        });
    }
    let (su, open) = s_level(live);
    let mut df = Buf::<12>::new();
    mhz(down, true, &mut df);
    let mut ds = Buf::<12>::new();
    khz(down as i32 - t.down as i32 - pr.trim as i32, &mut ds);
    if w::SHORT && app.dirty(5, Mix::new().b(df.as_bytes()).b(ds.as_bytes()).n(su as u32 | (open as u32) << 8 | (pr.hd as u32) << 9).get()) {
        return keyed_down_short(lcd, &df, &ds, su, open, pr.hd);
    }
    if w::SHORT {
        return;
    }
    if app.dirty(5, Mix::new().b(df.as_bytes()).b(ds.as_bytes()).n(su as u32 | (open as u32) << 8 | (pr.hd as u32) << 9).get()) {
        // above the Doppler line
        ferrite_ui::canvas::banded(lcd, 4, 172, W - 8, 64, BG, |lcd| {
            arrow(lcd, 12, 178, false, if pr.hd { DIM } else { GREEN });
            let wd = lcd.text4(30, 192, df.as_bytes(), &DIG_17, if pr.hd { DIM } else { TEXT }, BG);
            line(lcd, 36 + wd, 191, ds.as_bytes(), &BODY, SUB, BG);
            if pr.hd {
                line(lcd, 30, 214, b"Muted while you talk (HD)", &BODY, SUB, BG);
                return;
            }
            line(lcd, 30, 212, b"you", &BODY, GREEN, BG);
            bars(lcd, 64, 204, W - 108, 6, 6, (su as i32 * 6 + 8) / 9, GREEN);
            let mut sb = Buf::<4>::new();
            let _ = uwrite!(sb, "S{}", su);
            line(lcd, W - 40, 212, sb.as_bytes(), &BODY_B, TEXT, BG);
            let say: &[u8] = if open { b"Hearing yourself through it" } else { b"Listening for yourself" };
            line(lcd, 30, 230, say, &BODY, GREEN, BG);
        });
    }
    let to = app.settings().tx_timeout_s().saturating_sub(secs);
    let mut b = Buf::<48>::new();
    b.set("Doppler on \u{b7} timeout ".as_bytes());
    mmss_after(&mut b, to);
    if app.dirty(10, Mix::new().b(b.as_bytes()).get()) {
        w::field(lcd, 8, W - 16, w::HINT_Y - 22, w::HINT_Y - 4, w::HINT_Y - 9, b.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
    }
}

/// The keyed page's red bar: the name's width (fitted on the RM-08, beside the 16 px time), the time's place.
const KB: (i32, i32, i32) = if LARGE { (W / 2 - 40, W / 2 - 32, 64) } else { (100, W / 2 - 12, 44) };

/// The keyed page's box on the short screen: the width the plot leaves, the Doppler line in it. (These short-screen
/// parts are functions of their own, so the RT-950's build of [`keyed_page`] stays as it was.)
#[inline(always)]
fn keyed_box_short(app: &mut App, lcd: &mut impl Panel, secs: u32, left: u32, a: &Buf<24>) {
    let to = app.settings().tx_timeout_s().saturating_sub(secs);
    let mut b = Buf::<48>::new();
    // (the RM-08's 16 px: "Timeout 1:53" alone; Doppler is always on while keyed)
    b.set(if LARGE { b"Timeout ".as_slice() } else { "Doppler on \u{b7} timeout ".as_bytes() });
    mmss_after(&mut b, to);
    if app.dirty(2, Mix::new().b(a.as_bytes()).n(left).b(b.as_bytes()).get()) {
        const X: i32 = PLOT_TX.0 + PLOT_TX.2 + 10;
        ferrite_ui::canvas::banded(lcd, X, 24, W - 4 - X, 86, BG, |lcd| {
            line(lcd, X + 4, 38, b"Sets in", &BODY, SUB, BG);
            big_time(lcd, X + 4, 62, left, &DIG_17, GREEN);
            line(lcd, X + 4, 84, a.as_bytes(), &BODY, TEXT, BG);
            line(lcd, X + 4, 104, b.as_bytes(), &BODY, SUB, BG);
        });
    }
}

/// The keyed page's downlink on the short screen: the "you" meter beside the frequency, what it means under them.
#[inline(always)]
fn keyed_down_short(lcd: &mut impl Panel, df: &Buf<12>, ds: &Buf<12>, su: i16, open: bool, hd: bool) {
    ferrite_ui::canvas::banded(lcd, 4, 172, W - 8, w::HINT_Y - 1 - 172, BG, |lcd| {
        arrow(lcd, 12, 178, false, if hd { DIM } else { GREEN });
        let wd = lcd.text4(30, 192, df.as_bytes(), &DIG_17, if hd { DIM } else { TEXT }, BG);
        line(lcd, 36 + wd, 191, ds.as_bytes(), &BODY, SUB, BG);
        if hd {
            line(lcd, 30, 212, b"Muted while you talk (HD)", &BODY, SUB, BG);
            return;
        }
        const MX: i32 = W - 136;
        line(lcd, MX, 191, b"you", &BODY, GREEN, BG);
        bars(lcd, MX + 30, 184, W - 40 - MX - 34, 6, 6, (su as i32 * 6 + 8) / 9, GREEN);
        let mut sb = Buf::<4>::new();
        let _ = uwrite!(sb, "S{}", su);
        line(lcd, W - 34, 191, sb.as_bytes(), &BODY_B, TEXT, BG);
        let say: &[u8] = if open { b"Hearing yourself through it" } else { b"Listening for yourself" };
        line(lcd, 30, 212, say, &BODY, GREEN, BG);
    });
}

// ---- the pointing page (B24, SAT-17 to SAT-19) ----

/// One of the pointing page's two blocks from `y` (azimuth at 24, elevation at 112, each 86 high: "falling" keeps its
/// g): its label, the angle large with its degree ring and `side` after it, and the line under it in green.
#[inline(never)]
fn big_angle(lcd: &mut impl Panel, y: i32, label: &[u8], deg: u32, side: &[u8], under: &[u8]) {
    // (on the short screen the left column: the compass, the sun and the frequency in the right one, from PT_X)
    ferrite_ui::canvas::banded(lcd, 0, y, if w::SHORT { PT_X - 4 } else { W }, 86, BG, |lcd| {
        line(lcd, 16, y + 16, label, &BODY, SUB, BG);
        let mut b = Buf::<4>::new();
        let _ = uwrite!(b, "{}", deg);
        let wd = lcd.text4(14, y + 66, b.as_bytes(), &DIG_46, TEXT, BG);
        deg_ring(lcd, 15 + wd, y + 23, 5, TEXT);
        if !side.is_empty() {
            lcd.text4(34 + wd, y + 64, side, &NAME_22, SUB, BG);
        }
        line(lcd, 16, y + 82, under, &BODY, GREEN, BG);
    });
}

/// The short screen's right column on the pointing page (the RM-08's 16 px: "magnetic 13°W" in its boxes).
const PT_X: i32 = W - 146;

#[inline(never)]
pub(super) fn point(app: &mut App, lcd: &mut impl Panel, _s: SatScr, _live: &LiveAll) {
    let Some((p, _, t, pr)) = app.sat_cur() else {
        return pass_gone(app, lcd);
    };
    let now = app.sat_now().unwrap_or(0);
    // before the rise: where it rises
    let at = if now < p.aos { p.aos } else { now };
    let l = app.sat_data().look(p.sat, at).unwrap_or_default();
    let l1 = app.sat_data().look(p.sat, at + 1).unwrap_or(l);
    let mut daz = l1.az - l.az;
    if daz > 180.0 {
        daz -= 360.0;
    } else if daz < -180.0 {
        daz += 360.0;
    }
    let az = (l.az + 0.5) as u32 % 360;
    let mut mv = Buf::<32>::new();
    let rate = (daz.abs() * 10.0 + 0.5) as u32;
    if now < p.aos {
        mv.set(b"where it rises");
    } else if rate >= 5 && !LARGE {
        // (the RM-08's 16 px: "moving left" alone)
        let _ = uwrite!(mv, "moving {}, {}.{}\u{b0} a second", if daz > 0.0 { "right" } else { "left" }, rate / 10, rate % 10);
    } else {
        let _ = uwrite!(mv, "moving {}", if daz > 0.0 { "right" } else { "left" });
    }
    if app.dirty(1, Mix::new().n(az).b(mv.as_bytes()).get()) {
        big_angle(lcd, 24, if LARGE { b"Azimuth".as_slice() } else { b"Azimuth \xc2\xb7 point to" }, az, look::point16(l.az).as_bytes(), mv.as_bytes());
    }
    let el = l.el.max(0.0) as u32;
    let mut em = Buf::<32>::new();
    let top = p.aos + p.tmax as u32;
    if now < top && LARGE {
        let _ = uwrite!(em, "max {}\u{b0} in ", p.max_el);
        mmss_after(&mut em, top - at);
    } else if now < top {
        let _ = uwrite!(em, "rising \u{b7} max {}\u{b0} in ", p.max_el);
        mmss_after(&mut em, top - at);
    } else {
        em.set(b"falling");
    }
    if app.dirty(2, Mix::new().n(el).b(em.as_bytes()).get()) {
        big_angle(lcd, 112, if LARGE { b"Elevation".as_slice() } else { b"Elevation \xc2\xb7 tilt up" }, el, b"", em.as_bytes());
    }
    // SAT-18: the compass bearing; SAT-19: from the sun while it is over 10°
    let decl = app.sat_data().declination();
    let mut c1 = Buf::<12>::new();
    let mut c2 = Buf::<24>::new();
    match decl {
        Some(dc) => {
            let _ = uwrite!(c1, "{}\u{b0}", look::magnetic(l.az, dc));
            let a = dc.unsigned_abs();
            let _ = uwrite!(c2, "magnetic {}\u{b0}{}", (a + 5) / 10, if dc < 0 { "W" } else { "E" });
        }
        None => {
            let _ = uwrite!(c1, "{}\u{b0}", az);
            c2.set(b"true bearing");
        }
    }
    let sun = app.sat.here.map(|(a, o, h)| look::Observer::new(a, o, h).sun(at));
    let mut s1 = Buf::<12>::new();
    let mut s2 = Buf::<24>::new();
    match sun.filter(|s| s.1 > 10.0) {
        Some(sp) => {
            let (across, upd) = look::from_sun((l.az, l.el), sp);
            let _ = uwrite!(s1, "{}\u{b0} {}", across.unsigned_abs(), if across < 0 { "left" } else { "right" });
            let _ = uwrite!(s2, "{}\u{b0} {} it", upd.unsigned_abs(), if upd < 0 { "below" } else { "above" });
        }
        None => {
            s1.set(b"-");
            s2.set(b"sun too low");
        }
    }
    if w::SHORT && app.dirty(3, Mix::new().b(c1.as_bytes()).b(c2.as_bytes()).b(s1.as_bytes()).b(s2.as_bytes()).get()) {
        point_boxes_short(lcd, [(&c1, &c2), (&s1, &s2)]);
    }
    if !w::SHORT && app.dirty(3, Mix::new().b(c1.as_bytes()).b(c2.as_bytes()).b(s1.as_bytes()).b(s2.as_bytes()).get()) {
        // above the frequency's row
        ferrite_ui::canvas::banded(lcd, 0, 200, W, 62, BG, |lcd| {
            const BW: i32 = (W - 20) / 2;
            for (i, (h, a, b, c)) in [(&b"On a compass"[..], &c1, &c2, TEXT), (b"From the sun", &s1, &s2, AMBER)].into_iter().enumerate() {
                let x = 8 + i as i32 * (BW + 4);
                lcd.frame_r(x, 202, BW, 56, 4, LINE);
                line(lcd, x + 6, 217, h, &BODY, SUB, BG);
                lcd.text4(x + 6, 237, a.as_bytes(), &TITLE, c, BG);
                w::field(lcd, x + 6, BW - 10, 241, 255, 252, b.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            }
        });
    }
    let (down, _) = crate::sat::corrected(&t, &l, &pr);
    let mut f = Buf::<16>::new();
    let mut fm = Buf::<12>::new();
    mhz(down, true, &mut fm);
    f.set(fm.as_bytes());
    let mut r = Buf::<16>::new();
    if p.up(now) {
        r.set(b"sets ");
        mmss_after(&mut r, p.los() - now);
    } else if now < p.aos {
        r.set(b"rises ");
        mmss_after(&mut r, p.aos - now);
    }
    if w::SHORT && app.dirty(4, Mix::new().b(f.as_bytes()).b(r.as_bytes()).get()) {
        return point_freq_short(lcd, &f, &r, if p.up(now) { GREEN } else { AMBER });
    }
    if app.dirty(4, Mix::new().b(f.as_bytes()).b(r.as_bytes()).get()) {
        const Y: i32 = w::HINT_Y - 34;
        ferrite_ui::canvas::banded(lcd, 0, Y, W, 32, BG, |lcd| {
            lcd.fill(0, Y, W, 2, LINE);
            arrow(lcd, 14, Y + 10, false, GREEN);
            lcd.text4(30, Y + 23, f.as_bytes(), &TITLE, TEXT, BG);
            w::field(lcd, W - 112, 100, Y + 6, Y + 30, Y + 23, r.as_bytes(), &w::st(&TITLE, if p.up(now) { GREEN } else { AMBER }, BG, Align::Right));
        });
    }
}

/// The pointing page's compass and sun boxes on the short screen: the right column, one over the other. (These
/// short-screen parts are functions of their own, so the RT-950's build of [`point`] stays as it was.)
#[inline(always)]
fn point_boxes_short(lcd: &mut impl Panel, v: [(&Buf<12>, &Buf<24>); 2]) {
    const BW: i32 = W - 6 - PT_X;
    ferrite_ui::canvas::banded(lcd, PT_X, 24, BW, 124, BG, |lcd| {
        for (i, (h, (a, b), c)) in [(&b"On a compass"[..], v[0], TEXT), (b"From the sun", v[1], AMBER)].into_iter().enumerate() {
            let y = 24 + i as i32 * 62;
            lcd.frame_r(PT_X, y, BW, 59, 4, LINE);
            line(lcd, PT_X + 6, y + 16, h, &BODY, SUB, BG);
            lcd.text4(PT_X + 6, y + 37, a.as_bytes(), &TITLE, c, BG);
            w::field(lcd, PT_X + 6, BW - 10, y + 41, y + 58, y + 54, b.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
        }
    });
}

/// The pointing page's frequency on the short screen: the right column under the boxes, over the time.
#[inline(always)]
fn point_freq_short(lcd: &mut impl Panel, f: &Buf<16>, r: &Buf<16>, c: u16) {
    const Y: i32 = 150;
    ferrite_ui::canvas::banded(lcd, PT_X, Y, W - 6 - PT_X, w::HINT_Y - 2 - Y, BG, |lcd| {
        lcd.fill(PT_X, Y, W - 6 - PT_X, 2, LINE);
        arrow(lcd, PT_X + 4, Y + 12, false, GREEN);
        lcd.text4(PT_X + 20, Y + 25, f.as_bytes(), &TITLE, TEXT, BG);
        lcd.text4(PT_X + 4, Y + 52, r.as_bytes(), &TITLE, c, BG);
    });
}
