//! The crossband repeater's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's pages as they are, in its 12 px text
//! (a follow-up: their 16 px layout), the heading under XL's taller status bar.

use crate::screens::xb::*;
use crate::screens::activity::mmss;
use crate::screens::parts;

use crate::slot::tone_text;
use crate::App;
use ferrite_core::msg::{XbCfg, XbLive, XB_COLS};
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// A side's card: letter, band, "Side n"; frequency; tone; a last line. `border` marks focus or direction.
fn side_card(app: &App, lcd: &mut impl Panel, x: i32, y: i32, slot: u8, f: crate::Freq10, border: u16, tag: (&[u8], u16), last: &[u8], fill: u16) {
    let (wd, h) = (104, 70);
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, |lcd| {
        lcd.fill_r(x, y, wd, h, 3, fill);
        lcd.frame_r(x, y, wd, h, 3, border);
        w::badge(lcd, x + 6, y + 3, slot, true, fill);
        lcd.text4_rows(x + 24, y + 16, card_band(f, wd - 30 - text4_width(tag.0, &UI_12B) - 6, &UI_12).as_bytes(), &UI_12, SUB, fill, y + 2, y + 20);
        let tw = text4_width(tag.0, &UI_12B); // its own width only: the band's name is beside it
        w::field(lcd, x + wd - 6 - tw, tw, y + 2, y + 20, y + 16, tag.0, &w::st(&UI_12B, tag.1, fill, Align::Right));
        let fq = w::freq3(f);
        // (a 1.25 GHz channel's seven digits in smaller ones)
        let big = if text4_width(fq.as_bytes(), &DIG_26) > wd - 10 { &DIG_17 } else { &DIG_26 };
        w::field(lcd, x + 6, wd - 10, y + 20, y + 43, y + 41, fq.as_bytes(), &w::st(big, TEXT, fill, Align::Left));
        let mut t = Buf::<16>::new();
        tone_text(app.slot(slot).cfg().tx_tone, &mut t);
        if t.is_empty() {
            t.set(b"no tone");
        }
        w::field(lcd, x + 6, wd - 10, y + 43, y + 55, y + 53, t.as_bytes(), &w::st(&UI_12, TEXT, fill, Align::Left));
        w::field(lcd, x + 6, wd - 10, y + 55, y + 68, y + 66, last, &w::st(&UI_12, SUB, fill, Align::Left));
    });
}

pub(super) fn render_start(s: Crossband, app: &mut App, lcd: &mut impl Panel, batt: u8) {
    let c = app.set.xb;
    if app.dirty(1, Mix::new().h(&c.dir()).get()) {
        w::field(lcd, 8, 160, 23, 40, 36, b"Crossband repeater", const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
        w::field(lcd, 168, 64, 23, 40, 36, b"Transmit", const { &w::st(&UI_12, SUB, BG, Align::Right) });
        lcd.fill(0, 40, 240, 1, LINE);
        ferrite_ui::canvas::banded(lcd, 110, 71, 20, 14, BG, |lcd| match c.dir() {
            1 => parts::arrow(lcd, 112, 78, 16, 3, GREEN),
            2 => parts::arrow(lcd, 112, 78, 16, 2, GREEN),
            _ => parts::arrow2(lcd, 111, 78, 18, SUB),
        });
    }
    // The two sides; the knob picks the focused side's slot.
    for side in 0..2u8 {
        let slot = if side == 0 { c.side1 } else { c.side2 };
        let foc = s.cell == side;
        let f = app.slot(slot).freq();
        if app.dirty(2 + side as usize, Mix::new().h(&slot).h(&foc).h(&f).h(app.slot(slot).cfg()).get()) {
            let mut label = Buf::<8>::new();
            let _ = uwrite!(label, "Side {}", side + 1);
            let mut last = Buf::<16>::new();
            if foc {
                last.set(b"knob: slot");
            } else {
                let _ = uwrite!(last, "slot {}", w::LETTERS[slot as usize] as char);
            }
            let (border, fill, tc) = if foc { (BLUE, FOCUS, BLUE) } else { (LINE, SURFACE, SUB) };
            side_card(app, lcd, 6 + side as i32 * 124, 43, slot, f, border, (label.as_bytes(), tc), last.as_bytes(), fill);
        }
    }
    // The settings grid: 3 x 2 cells, label over value.
    for (i, label) in GRID.iter().enumerate() {
        let mut v = Buf::<16>::new();
        grid_value(&c, i, &mut v);
        let (col, row) = (i as i32 % 3, i as i32 / 3);
        let x = 6 + col * 77;
        let foc = s.cell as usize == 2 + i;
        if app.dirty(R_ROW + 4 + i, Mix::new().h(&label).h(&v).h(&foc).get()) {
            cell12(lcd, x, 116 + row * 28, 74, 26, label.as_bytes(), v.as_bytes(), foc);
        }
    }
    // Direction row (cell 8): Both ways or one-way.
    let dir_foc = s.cell == 8;
    let dv = dir_value(&c);
    if app.dirty(11, Mix::new().h(&dir_foc).b(dv).get()) {
        let (border, fill, lc) = if dir_foc { (BLUE, FOCUS, BLUE) } else { (LINE, SURFACE, SUB) };
        ferrite_ui::canvas::banded(lcd, 6, 172, 228, 20, BG, |lcd| {
            lcd.fill_r(6, 172, 228, 20, 2, fill);
            lcd.frame_r(6, 172, 228, 20, 2, border);
            w::field(lcd, 12, 68, 174, 190, 186, b"Direction", &w::st(&UI_12, lc, fill, Align::Left));
            w::field(lcd, 80, 148, 174, 190, 186, dv, &w::st(&UI_12B, TEXT, fill, Align::Right));
        });
    }
    // XB-2's pre-flight checks, then the button.
    let mut out = [(Check::Ok, Buf::new()); 4];
    let fail = checks(app, batt, &mut out);
    // grid_cell uses R_ROW + i: the settings occupy regions 5-10, direction uses 11.
    if app.dirty(12, Mix::new().h(&out).get()) {
        ferrite_ui::canvas::banded(lcd, 6, 195, 228, 68, BG, |lcd| {
            lcd.fill_r(6, 195, 228, 68, 3, SURFACE);
            for (i, (k, t)) in out.iter().enumerate() {
                let y = 197 + 16 * i as i32;
                match k {
                    Check::Ok => parts::tick(lcd, 13, y + 5, GREEN),
                    Check::Warn => {
                        lcd.text4_rows(15, y + 13, b"!", &UI_12B, AMBER, SURFACE, y, y + 17);
                    }
                    Check::Fail => {
                        lcd.text4_rows(14, y + 13, b"x", &UI_12B, RED, SURFACE, y, y + 17);
                    }
                }
                let col = if *k == Check::Fail { RED } else { TEXT };
                w::field(lcd, 25, 208, y, y + 16, y + 13, t.as_bytes(), &w::st(&UI_12, col, SURFACE, Align::Left));
            }
        });
        let (bg, fg, t): (u16, u16, &[u8]) = if fail.is_some() { (LINE, SUB, b"Can't start yet") } else { (GREEN, BLUE_FG, b"# Start") };
        ferrite_ui::canvas::banded(lcd, 6, 266, 228, 24, BG, |lcd| {
            lcd.fill_r(6, 266, 228, 24, 2, bg);
            w::field(lcd, 16, 208, 268, 288, 283, t, &w::st(&UI_12B, fg, bg, Align::Center));
        });
    }
}

pub(super) fn render_running(app: &mut App, lcd: &mut impl Panel, x: &XbLive, slots: &[ferrite_core::msg::SlotLive; crate::SLOTS]) {
    let c = app.set.xb;
    let passing = matches!(x.state, 1 | 2);
    let (inp, outp) = if x.state == 2 { (c.side2, c.side1) } else { (c.side1, c.side2) };
    // The state line: READY listening both and the run time, or PASSING A → B and the pass time.
    let mut t = Buf::<16>::new();
    if passing {
        mmss(x.pass_s as u32, &mut t);
    } else {
        let m = x.run_s / 60;
        let _ = uwrite!(t, "{}h {}m", m / 60, m % 60);
    }
    if app.dirty(1, Mix::new().h(&x.state).h(&t).get()) {
        let (border, fill) = if passing { (GREEN, ferrite_ui::theme::PASS_FILL) } else { (LINE, SURFACE) };
        ferrite_ui::canvas::banded(lcd, 6, 25, 228, 22, BG, |lcd| {
            lcd.fill_r(6, 25, 228, 22, 2, fill);
            lcd.frame_r(6, 25, 228, 22, 2, border);
            parts::dot(lcd, 14, 32, 7, if passing { RED } else { GREEN }, fill);
            if passing {
                let wd = lcd.text4_rows(26, 41, b"PASSING ", &UI_12B, GREEN, fill, 27, 46);
                dir_label(lcd, 26 + wd, 41, inp, outp, GREEN, fill);
            } else {
                let wd = lcd.text4_rows(26, 41, b"READY ", &UI_12B, TEXT, fill, 27, 46);
                let state: &[u8] = match x.state {
                    3 => b"hang",
                    4 => b"timed out",
                    _ if c.one_way() => b"listening",
                    _ => b"listening both",
                };
                lcd.text4_rows(26 + wd, 41, state, &UI_12, SUB, fill, 27, 46);
            }
            w::field(lcd, 178, 50, 27, 45, 41, t.as_bytes(), &w::st(&UI_12, TEXT, fill, Align::Right));
        });
    }
    // The sides: IN (S-meter) and OUT (its power level, or "Power reduced") while passing; what opens each
    // while ready (or green RX + S-meter on the one-way downlink side when receiving). No drive meter: it only
    // ever reads full (TX-12).
    let lit_in = (w::meter_level(x.rssi) as u32 * 8 / 20) as u8;
    for side in 0..2u8 {
        let slot = if side == 0 { c.side1 } else { c.side2 };
        let is_in = passing && slot == inp;
        let is_out = passing && slot == outp;
        let rx_slot = &slots[slot as usize % crate::SLOTS];
        let is_rx = !passing && c.rx_only_side() == Some(side) && rx_slot.squelch_open;
        let lit_rx = (w::meter_level(rx_slot.rssi) as u32 * 8 / 20) as u8;
        let freq = if is_out && c.one_way() { crate::screens::transmit::tx_freq(app, slot) } else { app.slot(slot).freq() };
        let lit = if is_in { lit_in } else if is_rx { lit_rx } else { 0 };
        let reduced = is_out && x.reduced;
        if !app.dirty(2 + side as usize, Mix::new().h(&x.state).h(&slot).h(&freq).h(&lit).h(&is_rx).h(&reduced).get()) {
            continue;
        }
        let px = 6 + side as i32 * 124;
        let (border, tag): (u16, (&[u8], u16)) = if is_in {
            (GREEN, (b"IN", GREEN))
        } else if is_out {
            (RED, (b"OUT", RED))
        } else if is_rx {
            (GREEN, (b"RX", GREEN))
        } else {
            (LINE, (b"", SUB))
        };
        let mut last = Buf::<16>::new();
        if !passing && !is_rx {
            // What opens this side: its receive tone (named only when it differs from the TX tone above).
            let cfg = app.slot(slot).cfg();
            if c.flags & XbCfg::TONE_GATE == 0 || cfg.rx_tone == 0 {
                last.set(b"on carrier");
            } else if cfg.rx_tone == cfg.tx_tone {
                last.set(b"on its tone");
            } else {
                let mut tn = Buf::<16>::new();
                tone_text(cfg.rx_tone, &mut tn);
                last.push(b"needs ");
                last.push(tn.as_bytes());
            }
        }
        side_card(app, lcd, px, 53, slot, freq, border, tag, last.as_bytes(), SURFACE);
        let (ly, base) = (53 + 56, 53 + 65);
        if is_in || is_rx {
            lcd.text4_rows(px + 6, base, b"S", &UI_12, SUB, SURFACE, ly, ly + 12);
            parts::segs(lcd, px + 18, ly + 3, 8, lit, 6, 8, 6, GREEN, SURFACE);
        } else if is_out {
            let mut p = Buf::<16>::new();
            let col = if x.reduced {
                p.set(b"Power reduced");
                AMBER
            } else {
                p.set(b"TX ");
                let mut l = Buf::<16>::new();
                grid_value(&c, 0, &mut l);
                p.push(l.as_bytes());
                SUB
            };
            lcd.text4_rows(px + 6, base, p.as_bytes(), &UI_12, col, SURFACE, ly, ly + 12);
        }
    }
    if app.dirty(4, Mix::new().h(&passing).h(&(x.state == 2)).h(&c.dir()).get()) {
        ferrite_ui::canvas::banded(lcd, 110, 75, 20, 14, BG, |lcd| {
            if passing {
                parts::arrow(lcd, 112, 82, 16, if x.state == 1 { 3 } else { 2 }, GREEN);
            } else {
                match c.dir() {
                    1 => parts::arrow(lcd, 112, 82, 16, 3, SUB),
                    2 => parts::arrow(lcd, 112, 82, 16, 2, SUB),
                    _ => parts::arrow2(lcd, 111, 82, 18, SUB),
                }
            }
        });
    }
    // The last pass, or this pass's timeout (XB-9).
    let v = cells(&c, x);
    let mut line = Buf::<40>::new();
    if passing {
        mmss(x.pass_s as u32, &mut line);
        line.push(b" / ");
        mmss(c.timeout_10s as u32 * 10, &mut line);
    } else if x.last_dir != 0 {
        // the "Last pass" cell's "12 s ago"
        let _ = uwrite!(line, ", {}, ", crate::screens::activity::txt(v[3].as_bytes()));
        // (the direction is drawn before it)
        mmss(x.pass_s as u32, &mut line);
    } else {
        line.set(b"No passes yet");
    }
    if app.dirty(5, Mix::new().h(&line).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 127, 240, 17, BG, |lcd| {
            if passing {
                w::field(lcd, 8, 50, 127, 144, 140, b"Timeout", const { &w::st(&UI_12, SUB, BG, Align::Left) });
                parts::bar(lcd, 60, 132, 88, 6, x.pass_s as u32, c.timeout_10s as u32 * 10, SUB, BG);
                w::field(lcd, 150, 82, 127, 144, 140, line.as_bytes(), const { &w::st(&UI_12, TEXT, BG, Align::Right) });
            } else if x.last_dir != 0 {
                let wd = lcd.text4_rows(8, 140, b"Last ", &UI_12, SUB, BG, 127, 144);
                let (a, b) = if x.last_dir == 2 { (c.side2, c.side1) } else { (c.side1, c.side2) };
                let dw = dir_label(lcd, 8 + wd, 140, a, b, SUB, BG);
                lcd.text4_rows(8 + wd + dw, 140, line.as_bytes(), &UI_12, SUB, BG, 127, 144);
            } else {
                lcd.text4_rows(8, 140, line.as_bytes(), &UI_12, SUB, BG, 127, 144);
            }
        });
    }
    strip(app, lcd, 6, x, c.side1, c.side2, passing);
    // Four cells, each always in its place (XB-17): passes, duty, next ID, last pass ("now" while passing).
    let cells = CELLS.iter().zip(v.iter().map(|b| b.as_bytes()));
    for (i, (l, val)) in cells.enumerate() {
        let (col, row) = (i as i32 % 2, i as i32 / 2);
        // (cell12: `grid_cell` draws the 16 px text's two lines, 40 px tall, and these cells are 30)
        if app.dirty(R_ROW + 7 + i, Mix::new().h(l).h(&val).get()) {
            cell12(lcd, 6 + col * 116, 210 + row * 34, 112, 30, l, val, false);
        }
    }
}

/// "A → B" with a drawn arrow; returns its width.
fn dir_label(lcd: &mut impl Panel, x: i32, base: i32, from: u8, to: u8, c: u16, bg: u16) -> i32 {
    let a = [w::LETTERS[from as usize % 3], b' '];
    let mut px = x + lcd.text4_rows(x, base, &a, &UI_12B, c, bg, base - 13, base + 4);
    lcd.fill(px, base - 13, 14, 17, bg);
    parts::arrow(lcd, px, base - 4, 12, 3, c);
    px += 14;
    let b = [b' ', w::LETTERS[to as usize % 3]];
    px += lcd.text4_rows(px, base, &b, &UI_12B, c, bg, base - 13, base + 4);
    px - x
}

/// The last 30 minutes (XB-16): side 1 → 2 above the line, 2 → 1 below, each in the colour of the slot it was heard
/// on; the current pass red.
fn strip(app: &mut App, lcd: &mut impl Panel, region: usize, x: &XbLive, s1: u8, s2: u8, passing: bool) {
    if !app.dirty(region, Mix::new().h(&x.strip).h(&passing).h(&s1).h(&s2).get()) {
        return;
    }
    let (y, h) = (146, 60);
    ferrite_ui::canvas::banded(lcd, 6, y, 228, h, BG, |lcd| {
        lcd.fill_r(6, y, 228, h, 3, SURFACE);
        dir_label(lcd, 12, y + 13, s1, s2, SUB, SURFACE);
        w::field(lcd, 150, 78, y + 2, y + 16, y + 13, b"Last 30 min", const { &w::st(&UI_12, SUB, SURFACE, Align::Right) });
        dir_label(lcd, 12, y + h - 4, s2, s1, SUB, SURFACE);
        w::field(lcd, 150, 78, y + h - 16, y + h - 1, y + h - 4, b"now", const { &w::st(&UI_12, SUB, SURFACE, Align::Right) });
        let mid = y + h / 2;
        lcd.fill(12, mid, 216, 1, LINE);
        for (i, &v) in x.strip.iter().enumerate() {
            if v == 0 {
                continue;
            }
            let bx = 13 + i as i32 * 216 / XB_COLS as i32;
            let bh = (v.unsigned_abs() as i32 * 14 / 30).clamp(3, 14);
            let now = i == XB_COLS - 1 && passing;
            if v > 0 {
                lcd.fill(bx, mid - bh, 3, bh, if now { RED } else { w::slot_colour(s1) });
            } else {
                lcd.fill(bx, mid + 1, 3, bh, if now { RED } else { w::slot_colour(s2) });
            }
        }
    });
}

/// A settings cell in this page's kept 12 px text (`widgets::edit_cell` is the 16 px text's in Ferrite XL, its two
/// lines 40 px tall): label over value, the focused one blue.
fn cell12(lcd: &mut impl Panel, x: i32, y: i32, wd: i32, h: i32, label: &[u8], value: &[u8], focused: bool) {
    let (bg, border, lc) = if focused { (FOCUS, BLUE, BLUE) } else { (BG, LINE, SUB) };
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, |lcd| {
        lcd.fill(x, y, wd, h, bg);
        let lw = lcd.text4_rows(x + 6, y + 12, w::fixed(label, &UI_12, wd - 10), &UI_12, lc, bg, y + 2, y + 14);
        if focused && lw + 14 < wd - 6 {
            w::knob_mark(lcd, x + 6 + lw + 4, y + 3, BLUE, bg);
        }
        lcd.text4_rows(x + 6, y + 24, w::fit(value, &UI_12, wd - 10), &UI_12, TEXT, bg, y + 14, y + h - 1);
        lcd.frame_r(x, y, wd, h, 1, border);
    });
}
