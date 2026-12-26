//! The crossband repeater's drawing on the RM-08 (`ui-rm08`): the short screen's start page and the 16 px running page; Ferrite XL's too until it has its own (build.rs, FALLBACK).

use crate::screens::xb::*;
use crate::screens::activity::mmss;
use crate::screens::parts;

use crate::slot::{band_name, tone_text};
use crate::App;
use ferrite_core::msg::{XbCfg, XbLive, XB_COLS};
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// A side's card: letter, band, "Side n"; frequency; tone; a last line. `border` marks focus or direction.
fn side_card(app: &App, lcd: &mut impl Panel, x: i32, y: i32, slot: u8, f: crate::Freq10, border: u16, tag: (&[u8], u16), last: &[u8], fill: u16) {
    let (wd, h) = (CARD_W, 70);
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, |lcd| {
        lcd.fill_r(x, y, wd, h, 3, fill);
        lcd.frame_r(x, y, wd, h, 3, border);
        w::badge(lcd, x + 6, y + 5, slot, true, fill);
        lcd.text4_rows(x + 24, y + 16, band_name(f).as_bytes(), &BODY, SUB, fill, y + 2, y + 20);
        w::field(lcd, x + (CARD_W - 54), 48, y + 2, y + 20, y + 16, tag.0, &w::st(&BODY_B, tag.1, fill, Align::Right));
        let fq = w::freq3(f);
        w::field(lcd, x + 6, wd - 10, y + 20, y + 42, y + 40, fq.as_bytes(), &w::st(&DIG_26, TEXT, fill, Align::Left));
        let mut t = Buf::<16>::new();
        tone_text(app.slot(slot).cfg().tx_tone, &mut t);
        if t.is_empty() {
            t.set(b"no tone");
        }
        w::field(lcd, x + 6, wd - 10, y + 42, y + 55, y + 53, t.as_bytes(), &w::st(&BODY, TEXT, fill, Align::Left));
        w::field(lcd, x + 6, wd - 10, y + 55, y + 68, y + 66, last, &w::st(&BODY, SUB, fill, Align::Left));
    });
}

/// The two side cards' width (104 on the RT-950), the first at x 6, the second at [`CARD2_X`], the arrow between.
const CARD_W: i32 = (W - 32) / 2;
const CARD2_X: i32 = W / 2 + 10;
/// The short screen's Direction row (XB-21): under the grid, the checks under it.
const DIR_Y: i32 = if LARGE { 84 + 82 + 1 } else { 84 + 62 + 1 };

pub(super) fn render_start(s: Crossband, app: &mut App, lcd: &mut impl Panel, batt: u8) {
    let c = app.set.xb;
    // the short screen has no heading (the status bar names the screen) and no button (the hints say # Start): the
    // cards (without their last line), the grid and the checks move up, the checks at 12 px a line, the button
    // under them
    const SDY: i32 = if w::SHORT { 29 } else { 0 };
    if app.dirty(1, Mix::new().h(&c.dir()).get()) {
        if !w::SHORT {
            w::field(lcd, 8, 160, 21, 39, 34, b"Crossband repeater", const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
            w::field(lcd, W - 72, 64, 21, 39, 34, b"Transmit", const { &w::st(&BODY, SUB, BG, Align::Right) });
            lcd.fill(0, 40, W, 1, LINE);
        }
        // XB-21: the direction's arrow, green when one-way
        let ay = if w::SHORT { 81 - SDY } else { 78 };
        ferrite_ui::canvas::banded(lcd, W / 2 - 10, ay - 7, 20, 14, BG, |lcd| match c.dir() {
            1 => parts::arrow(lcd, W / 2 - 8, ay, 16, 3, GREEN),
            2 => parts::arrow(lcd, W / 2 - 8, ay, 16, 2, GREEN),
            _ => parts::arrow2(lcd, W / 2 - 9, ay, 18, SUB),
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
            if w::SHORT {
                side_card_short(app, lcd, 6 + side as i32 * (CARD2_X - 6), 24, slot, border, (label.as_bytes(), tc), fill);
                continue;
            }
            side_card(app, lcd, 6 + side as i32 * (CARD2_X - 6), 43, slot, f, border, (label.as_bytes(), tc), last.as_bytes(), fill);
        }
    }
    // The settings grid: 3 x 2 cells, label over value.
    for (i, label) in GRID.iter().enumerate() {
        let mut v = Buf::<16>::new();
        grid_value(&c, i, &mut v);
        let (col, row) = (i as i32 % 3, i as i32 / 3);
        let cw = (W - 9) / 3;
        let x = 6 + col * cw;
        let (gy, gp, gh) = if LARGE { (84, 41, 40) } else if w::SHORT { (84, 31, 29) } else { (116, 28, 26) };
        app.grid_cell(lcd, 4 + i, x, gy + row * gp, cw - 3, gh, label.as_bytes(), v.as_bytes(), s.cell as usize == 2 + i, false);
    }
    // Direction row (cell 8): Both ways or one-way (XB-21). The short screen's under its grid.
    let dir_foc = s.cell == 8;
    let dv = dir_value(&c);
    if app.dirty(11, Mix::new().h(&dir_foc).b(dv).get()) {
        let (border, fill, lc) = if dir_foc { (BLUE, FOCUS, BLUE) } else { (LINE, SURFACE, SUB) };
        let (dy, dh) = if LARGE { (DIR_Y, 22) } else if w::SHORT { (DIR_Y, 18) } else { (172, 20) };
        ferrite_ui::canvas::banded(lcd, 6, dy, W - 12, dh, BG, |lcd| {
            lcd.fill_r(6, dy, W - 12, dh, 2, fill);
            lcd.frame_r(6, dy, W - 12, dh, 2, border);
            const LW: i32 = if LARGE { 100 } else { 68 };
            let base = dy + if LARGE { 16 } else { 14 };
            w::field(lcd, 12, LW, dy + 2, dy + dh - 2, base, b"Direction", &w::st(&BODY, lc, fill, Align::Left));
            w::field(lcd, 12 + LW, W - 24 - LW, dy + 2, dy + dh - 2, base, dv, &w::st(&BODY_B, TEXT, fill, Align::Right));
        });
    }
    // XB-2's pre-flight checks, then the button.
    let mut out = [(Check::Ok, Buf::new()); 4];
    let fail = checks(app, batt, &mut out);
    // grid_cell uses R_ROW + i: the settings occupy regions 5-10, direction uses 11.
    if w::SHORT && app.dirty(12, Mix::new().h(&out).get()) {
        return short_checks(lcd, &out, fail.is_some());
    }
    if app.dirty(12, Mix::new().h(&out).get()) {
        // above the button
        ferrite_ui::canvas::banded(lcd, 6, 195, W - 12, 68, BG, |lcd| {
            lcd.fill_r(6, 195, W - 12, 68, 3, SURFACE);
            for (i, (k, t)) in out.iter().enumerate() {
                let y = 197 + 16 * i as i32;
                match k {
                    Check::Ok => parts::tick(lcd, 13, y + 5, GREEN),
                    Check::Warn => {
                        lcd.text4_rows(15, y + 13, b"!", &BODY_B, AMBER, SURFACE, y, y + 17);
                    }
                    Check::Fail => {
                        lcd.text4_rows(14, y + 13, b"x", &BODY_B, RED, SURFACE, y, y + 17);
                    }
                }
                let col = if *k == Check::Fail { RED } else { TEXT };
                w::field(lcd, 26, W - 34, y, y + 16, y + 13, t.as_bytes(), &w::st(&BODY, col, SURFACE, Align::Left));
            }
        });
        let (bg, fg, t): (u16, u16, &[u8]) = if fail.is_some() { (LINE, SUB, b"Can't start yet") } else { (GREEN, BLUE_FG, b"# Start") };
        const Y: i32 = w::HINT_Y - 34;
        ferrite_ui::canvas::banded(lcd, 6, Y, W - 12, 24, BG, |lcd| {
            lcd.fill_r(6, Y, W - 12, 24, 2, bg);
            w::field(lcd, 16, W - 32, Y + 2, Y + 22, Y + 17, t, &w::st(&BODY_B, fg, bg, Align::Center));
        });
    }
}

/// A side's card on the short screen's start page: [`side_card`] without its last line (the tag says the side,
/// the hints the knob).
#[inline(always)]
fn side_card_short(app: &App, lcd: &mut impl Panel, x: i32, y: i32, slot: u8, border: u16, tag: (&[u8], u16), fill: u16) {
    if LARGE {
        return side_card_large(app, lcd, x, y, slot, app.slot(slot).freq(), border, tag, b"", fill);
    }
    let (wd, h) = (CARD_W, 57);
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, |lcd| {
        lcd.fill_r(x, y, wd, h, 3, fill);
        lcd.frame_r(x, y, wd, h, 3, border);
        let f = app.slot(slot).freq();
        w::badge(lcd, x + 6, y + 7, slot, true, fill);
        lcd.text4_rows(x + 24, y + 18, band_name(f).as_bytes(), &BODY, SUB, fill, y + 4, y + 22);
        w::field(lcd, x + (CARD_W - 54), 48, y + 4, y + 22, y + 18, tag.0, &w::st(&BODY_B, tag.1, fill, Align::Right));
        let fq = w::freq3(f);
        w::field(lcd, x + 6, wd - 10, y + 21, y + 42, y + 40, fq.as_bytes(), &w::st(&DIG_26, TEXT, fill, Align::Left));
        let mut t = Buf::<16>::new();
        tone_text(app.slot(slot).cfg().tx_tone, &mut t);
        if t.is_empty() {
            t.set(b"no tone");
        }
        w::field(lcd, x + 6, wd - 10, y + 42, y + 55, y + 53, t.as_bytes(), &w::st(&BODY, TEXT, fill, Align::Left));
    });
}

/// XB-2's checks on the short screen: under the grid, 12 px a line; the button under them.
#[inline(always)]
fn short_checks(lcd: &mut impl Panel, out: &[(Check, Buf<40>); 4], fail: bool) {
    if LARGE {
        return checks_large(lcd, out);
    }
    // under the Direction row (XB-21): three of the four lines
    const Y: i32 = DIR_Y + 20;
    const BH: i32 = 40;
    ferrite_ui::canvas::banded(lcd, 6, Y, W - 12, BH, BG, |lcd| {
        lcd.fill_r(6, Y, W - 12, BH, 3, SURFACE);
        for (i, (k, t)) in out.iter().enumerate().take(3) {
            let base = Y + 12 + 12 * i as i32;
            match k {
                Check::Ok => parts::tick(lcd, 13, base - 8, GREEN),
                Check::Warn => {
                    lcd.text4(15, base, b"!", &BODY_B, AMBER, SURFACE);
                }
                Check::Fail => {
                    lcd.text4(14, base, b"x", &BODY_B, RED, SURFACE);
                }
            }
            lcd.text4(26, base, t.as_bytes(), &BODY, if *k == Check::Fail { RED } else { TEXT }, SURFACE);
        }
    });
    let (bg, fg, t): (u16, u16, &[u8]) = if fail { (LINE, SUB, b"Can't start yet") } else { (GREEN, BLUE_FG, b"# Start") };
    const BY: i32 = Y + BH + 2;
    ferrite_ui::canvas::banded(lcd, 6, BY, W - 12, w::HINT_Y - 1 - BY, BG, |lcd| {
        lcd.fill_r(6, BY, W - 12, w::HINT_Y - 1 - BY, 2, bg);
        w::field(lcd, 16, W - 32, BY + 1, w::HINT_Y - 2, BY + 14, t, &w::st(&BODY_B, fg, bg, Align::Center));
    });
}

/// A side's card in the RM-08's 16 px text, 58 px (74 with a last line): letter, band and its tag; the frequency;
/// the tone; the last line.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn side_card_large(app: &App, lcd: &mut impl Panel, x: i32, y: i32, slot: u8, f: crate::Freq10, border: u16, tag: (&[u8], u16), last: &[u8], fill: u16) {
    let (wd, h) = (CARD_W, if last.is_empty() { 58 } else { 74 });
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, |lcd| {
        lcd.fill_r(x, y, wd, h, 3, fill);
        lcd.frame_r(x, y, wd, h, 3, border);
        w::badge(lcd, x + 5, y + 1, slot, true, fill);
        let tw = text4_width(tag.0, &BODY_B); // the tag's own width: the band's name is beside it
        lcd.text4_rows(x + 27, y + 15, card_band(f, wd - 39 - tw, &BODY).as_bytes(), &BODY, SUB, fill, y + 1, y + 19);
        w::field(lcd, x + wd - 6 - tw, tw, y + 1, y + 19, y + 15, tag.0, &w::st(&BODY_B, tag.1, fill, Align::Right));
        let fq = w::freq3(f);
        w::field(lcd, x + 6, wd - 10, y + 20, y + 41, y + 40, fq.as_bytes(), &w::st(&DIG_26, TEXT, fill, Align::Left));
        let mut t = Buf::<16>::new();
        tone_text(app.slot(slot).cfg().tx_tone, &mut t);
        if t.is_empty() {
            t.set(b"no tone");
        }
        w::field(lcd, x + 6, wd - 10, y + 41, y + 57, y + 54, t.as_bytes(), &w::st(&BODY, TEXT, fill, Align::Left));
        if !last.is_empty() {
            w::field(lcd, x + 6, wd - 10, y + 57, y + 73, y + 69, w::fit(last, &BODY, wd - 10), &w::st(&BODY, SUB, fill, Align::Left));
        }
    });
}

/// XB-2's checks on the RM-08 (16 px): under the Direction row (XB-21) to the hint bar, one line, what isn't OK
/// first (a fail, then a warning; of the passed, the transmit line first: it says where the repeater keys); the
/// hint bar's # Start is the button.
#[inline(always)]
fn checks_large(lcd: &mut impl Panel, out: &[(Check, Buf<40>); 4]) {
    const Y: i32 = DIR_Y + 24;
    const BH: i32 = w::HINT_Y - 2 - Y;
    const LINES: usize = 1;
    // the checks in order of severity (a fail, a warning, then the passed), each kind in its own order
    let mut order = [0usize; 4];
    let mut n = 0;
    for kind in [Check::Fail, Check::Warn, Check::Ok] {
        for i in [1, 0, 2, 3] {
            let c = &out[i];
            if c.0 == kind {
                order[n] = i;
                n += 1;
            }
        }
    }
    ferrite_ui::canvas::banded(lcd, 6, Y, W - 12, BH, BG, |lcd| {
        lcd.fill_r(6, Y, W - 12, BH, 3, SURFACE);
        for (n, &i) in order.iter().take(LINES).enumerate() {
            let (k, t) = &out[i];
            let base = Y + 18 + 21 * n as i32;
            match k {
                Check::Ok => parts::tick(lcd, 13, base - 9, GREEN),
                Check::Warn => {
                    lcd.text4(15, base, b"!", &BODY_B, AMBER, SURFACE);
                }
                Check::Fail => {
                    lcd.text4(14, base, b"x", &BODY_B, RED, SURFACE);
                }
            }
            lcd.text4(28, base, w::fit(t.as_bytes(), &BODY, W - 40), &BODY, if *k == Check::Fail { RED } else { TEXT }, SURFACE);
        }
    });
}

/// The running page on the RM-08 (16 px): the state line, the two sides (IN with its meter, OUT with its power, or
/// what opens each while ready), the timeout or the last pass, and the four facts (XB-17) as lines across the
/// screen. The last 30 minutes' strip (XB-16) is left out for room.
#[inline(always)]
fn running_large(app: &mut App, lcd: &mut impl Panel, x: &XbLive, slots: &[ferrite_core::msg::SlotLive; crate::SLOTS]) {
    let c = app.set.xb;
    let passing = matches!(x.state, 1 | 2);
    let (inp, outp) = if x.state == 2 { (c.side2, c.side1) } else { (c.side1, c.side2) };
    let mut t = Buf::<16>::new();
    if passing {
        mmss(x.pass_s as u32, &mut t);
    } else {
        let m = x.run_s / 60;
        let _ = uwrite!(t, "{}h {}m", m / 60, m % 60);
    }
    if app.dirty(1, Mix::new().h(&x.state).h(&t).get()) {
        let (border, fill) = if passing { (GREEN, ferrite_ui::theme::PASS_FILL) } else { (LINE, SURFACE) };
        ferrite_ui::canvas::banded(lcd, 6, 22 + w::TOP_DY, W - 12, 24, BG, |lcd| {
            lcd.fill_r(6, 22 + w::TOP_DY, W - 12, 24, 2, fill);
            lcd.frame_r(6, 22 + w::TOP_DY, W - 12, 24, 2, border);
            parts::dot(lcd, 14, 30 + w::TOP_DY, 7, if passing { RED } else { GREEN }, fill);
            if passing {
                let wd = lcd.text4_rows(26, 40 + w::TOP_DY, b"PASSING ", &BODY_B, GREEN, fill, 24 + w::TOP_DY, 45 + w::TOP_DY);
                dir_label(lcd, 26 + wd, 40 + w::TOP_DY, inp, outp, GREEN, fill);
            } else {
                let wd = lcd.text4_rows(26, 40 + w::TOP_DY, b"READY ", &BODY_B, TEXT, fill, 24 + w::TOP_DY, 45 + w::TOP_DY);
                let state: &[u8] = match x.state {
                    3 => b"hang",
                    4 => b"timed out",
                    _ if c.one_way() => b"listening",
                    _ => b"listening both",
                };
                lcd.text4_rows(26 + wd, 40 + w::TOP_DY, state, &BODY, SUB, fill, 24 + w::TOP_DY, 45 + w::TOP_DY);
            }
            w::field(lcd, W - 86, 74, 24 + w::TOP_DY, 45 + w::TOP_DY, 40 + w::TOP_DY, t.as_bytes(), &w::st(&BODY, TEXT, fill, Align::Right));
        });
    }
    let lit_in = (w::meter_level(x.rssi) as u32 * 8 / 20) as u8;
    for side in 0..2u8 {
        let slot = if side == 0 { c.side1 } else { c.side2 };
        let is_in = passing && slot == inp;
        let is_out = passing && slot == outp;
        // XB-21: the one-way receiving side while ready: green RX and its S-meter; the OUT card at its TX frequency
        let rx_slot = &slots[slot as usize % crate::SLOTS];
        let is_rx = !passing && c.rx_only_side() == Some(side) && rx_slot.squelch_open;
        let lit_rx = (w::meter_level(rx_slot.rssi) as u32 * 8 / 20) as u8;
        let freq = if is_out && c.one_way() { crate::screens::transmit::tx_freq(app, slot) } else { app.slot(slot).freq() };
        let lit = if is_in { lit_in } else if is_rx { lit_rx } else { 0 };
        let reduced = is_out && x.reduced;
        if !app.dirty(2 + side as usize, Mix::new().h(&x.state).h(&slot).h(&freq).h(&lit).h(&is_rx).h(&reduced).get()) {
            continue;
        }
        let px = 6 + side as i32 * (CARD2_X - 6);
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
        if is_out {
            if x.reduced {
                last.set(b" "); // its place: "Power reduced" in amber below
            } else {
                last.set(b"TX ");
                let mut l = Buf::<16>::new();
                grid_value(&c, 0, &mut l);
                last.push(l.as_bytes());
            }
        } else if is_in || is_rx {
            last.set(b"S");
        } else {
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
        side_card_large(app, lcd, px, 49, slot, freq, border, tag, last.as_bytes(), SURFACE);
        if is_in || is_rx {
            parts::segs(lcd, px + 20, 49 + 60, 8, lit, 6, 8, 6, GREEN, SURFACE);
        } else if is_out && x.reduced {
            w::field(lcd, px + 6, CARD_W - 10, 49 + 57, 49 + 73, 49 + 69, b"Power reduced", const { &w::st(&BODY, AMBER, SURFACE, Align::Left) });
        }
    }
    if app.dirty(4, Mix::new().h(&passing).h(&(x.state == 2)).h(&c.dir()).get()) {
        ferrite_ui::canvas::banded(lcd, W / 2 - 10, 75, 20, 14, BG, |lcd| {
            if passing {
                parts::arrow(lcd, W / 2 - 8, 82, 16, if x.state == 1 { 3 } else { 2 }, GREEN);
            } else {
                match c.dir() {
                    1 => parts::arrow(lcd, W / 2 - 8, 82, 16, 3, SUB),
                    2 => parts::arrow(lcd, W / 2 - 8, 82, 16, 2, SUB),
                    _ => parts::arrow2(lcd, W / 2 - 9, 82, 18, SUB),
                }
            }
        });
    }
    let mut line = Buf::<40>::new();
    if passing {
        mmss(x.pass_s as u32, &mut line);
        line.push(b" / ");
        mmss(c.timeout_10s as u32 * 10, &mut line);
    } else if x.last_dir != 0 {
        let mut a = Buf::<16>::new();
        crate::screens::scan::ago(x.idle_s as u32 * 1000, &mut a);
        if a.as_bytes() != b"now" {
            a.push(b" ago");
        }
        let _ = uwrite!(line, ", {}, ", crate::screens::activity::txt(a.as_bytes()));
        mmss(x.pass_s as u32, &mut line);
    } else {
        line.set(b"No passes yet");
    }
    const LY: (i32, i32, i32) = (125, 143, 139); // clear of the cards
    if app.dirty(5, Mix::new().h(&line).get()) {
        ferrite_ui::canvas::banded(lcd, 0, LY.0, W, LY.1 - LY.0, BG, |lcd| {
            if passing {
                w::field(lcd, 8, 80, LY.0, LY.1, LY.2, b"Timeout", const { &w::st(&BODY, SUB, BG, Align::Left) });
                parts::bar(lcd, 90, LY.2 - 7, W - 216, 6, x.pass_s as u32, c.timeout_10s as u32 * 10, SUB, BG);
                w::field(lcd, W - 120, 112, LY.0, LY.1, LY.2, line.as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Right) });
            } else if x.last_dir != 0 {
                let wd = lcd.text4_rows(8, LY.2, b"Last ", &BODY, SUB, BG, LY.0, LY.1);
                let (a, b) = if x.last_dir == 2 { (c.side2, c.side1) } else { (c.side1, c.side2) };
                let dw = dir_label(lcd, 8 + wd, LY.2, a, b, SUB, BG);
                lcd.text4_rows(8 + wd + dw, LY.2, w::fit(line.as_bytes(), &BODY, W - 16 - wd - dw), &BODY, SUB, BG, LY.0, LY.1);
            } else {
                lcd.text4_rows(8, LY.2, line.as_bytes(), &BODY, SUB, BG, LY.0, LY.1);
            }
        });
    }
    // the four facts (XB-17), each always in its place: two columns of two lines
    let v = cells(&c, x);
    for (i, (l, val)) in CELLS.iter().zip(v.iter().map(|b| b.as_bytes())).enumerate() {
        if app.dirty(R_ROW + 7 + i, Mix::new().h(l).h(&val).get()) {
            let y = 143 + 18 * i as i32; // (the last row ends at 215, above the hint bar)
            let lw = text4_width(l, &BODY) + 10;
            w::field(lcd, 8, lw, y, y + 18, y + 14, l, const { &w::st(&BODY, SUB, BG, Align::Left) });
            w::field(lcd, 8 + lw, W - 16 - lw, y, y + 18, y + 14, val, const { &w::st(&BODY, TEXT, BG, Align::Right) });
        }
    }
}

pub(super) fn render_running(app: &mut App, lcd: &mut impl Panel, x: &XbLive, slots: &[ferrite_core::msg::SlotLive; crate::SLOTS]) {
    if LARGE {
        return running_large(app, lcd, x, slots);
    }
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
        ferrite_ui::canvas::banded(lcd, 6, 25, W - 12, 22, BG, |lcd| {
            lcd.fill_r(6, 25, W - 12, 22, 2, fill);
            lcd.frame_r(6, 25, W - 12, 22, 2, border);
            parts::dot(lcd, 14, 32, 7, if passing { RED } else { GREEN }, fill);
            if passing {
                let wd = lcd.text4_rows(26, 41, b"PASSING ", &BODY_B, GREEN, fill, 27, 46);
                dir_label(lcd, 26 + wd, 41, inp, outp, GREEN, fill);
            } else {
                let wd = lcd.text4_rows(26, 41, b"READY ", &BODY_B, TEXT, fill, 27, 46);
                let state: &[u8] = match x.state {
                    3 => b"hang",
                    4 => b"timed out",
                    _ if c.one_way() => b"listening",
                    _ => b"listening both",
                };
                lcd.text4_rows(26 + wd, 41, state, &BODY, SUB, fill, 27, 46);
            }
            w::field(lcd, W - 60, 48, 27, 45, 41, t.as_bytes(), &w::st(&BODY, TEXT, fill, Align::Right));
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
        let px = 6 + side as i32 * (CARD2_X - 6);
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
            lcd.text4_rows(px + 6, base, b"S", &BODY, SUB, SURFACE, ly, ly + 12);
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
            lcd.text4_rows(px + 6, base, p.as_bytes(), &BODY, col, SURFACE, ly, ly + 12);
        }
    }
    if app.dirty(4, Mix::new().h(&passing).h(&(x.state == 2)).h(&c.dir()).get()) {
        ferrite_ui::canvas::banded(lcd, W / 2 - 10, 75, 20, 14, BG, |lcd| {
            if passing {
                parts::arrow(lcd, W / 2 - 8, 82, 16, if x.state == 1 { 3 } else { 2 }, GREEN);
            } else {
                match c.dir() {
                    1 => parts::arrow(lcd, W / 2 - 8, 82, 16, 3, SUB),
                    2 => parts::arrow(lcd, W / 2 - 8, 82, 16, 2, SUB),
                    _ => parts::arrow2(lcd, W / 2 - 9, 82, 18, SUB),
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
        ferrite_ui::canvas::banded(lcd, 0, 127, W, 17, BG, |lcd| {
            if passing {
                w::field(lcd, 8, 50, 127, 144, 140, b"Timeout", const { &w::st(&BODY, SUB, BG, Align::Left) });
                parts::bar(lcd, 60, 132, W - 152, 6, x.pass_s as u32, c.timeout_10s as u32 * 10, SUB, BG);
                w::field(lcd, W - 90, 82, 127, 144, 140, line.as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Right) });
            } else if x.last_dir != 0 {
                let wd = lcd.text4_rows(8, 140, b"Last ", &BODY, SUB, BG, 127, 144);
                let (a, b) = if x.last_dir == 2 { (c.side2, c.side1) } else { (c.side1, c.side2) };
                let dw = dir_label(lcd, 8 + wd, 140, a, b, SUB, BG);
                lcd.text4_rows(8 + wd + dw, 140, line.as_bytes(), &BODY, SUB, BG, 127, 144);
            } else {
                lcd.text4_rows(8, 140, line.as_bytes(), &BODY, SUB, BG, 127, 144);
            }
        });
    }
    strip(app, lcd, 6, x, c.side1, c.side2, passing);
    // Four cells, each always in its place (XB-17): passes, duty, next ID, last pass ("now" while passing).
    let cells = CELLS.iter().zip(v.iter().map(|b| b.as_bytes()));
    for (i, (l, val)) in cells.enumerate() {
        if w::SHORT {
            // on the short screen four label + value lines beside the strip
            if app.dirty(R_ROW + 7 + i, Mix::new().h(l).h(&val).get()) {
                let y = STRIP.1 + 18 * i as i32;
                let lw = text4_width(l, &BODY) + 6;
                w::field(lcd, STRIP.2 + 10, lw, y, y + 17, y + 13, l, const { &w::st(&BODY, SUB, BG, Align::Left) });
                w::field(lcd, STRIP.2 + 10 + lw, W - 16 - STRIP.2 - lw, y, y + 17, y + 13, val, const { &w::st(&BODY, TEXT, BG, Align::Right) });
                lcd.fill(STRIP.2 + 10, y + 17, W - 6 - STRIP.2 - 10, 1, LINE);
            }
            continue;
        }
        let (col, row) = (i as i32 % 2, i as i32 / 2);
        let (cw, y) = ((W - 8) / 2, 210 + row * 34);
        app.grid_cell(lcd, 7 + i, 6 + col * cw, y, cw - 4, 30, l, val, false, false);
    }
}

/// "A → B" with a drawn arrow; returns its width.
fn dir_label(lcd: &mut impl Panel, x: i32, base: i32, from: u8, to: u8, c: u16, bg: u16) -> i32 {
    let a = [w::LETTERS[from as usize % 3], b' '];
    let mut px = x + lcd.text4_rows(x, base, &a, &BODY_B, c, bg, base - 13, base + 4);
    lcd.fill(px, base - 13, 14, 17, bg);
    parts::arrow(lcd, px, base - 4, 12, 3, c);
    px += 14;
    let b = [b' ', w::LETTERS[to as usize % 3]];
    px += lcd.text4_rows(px, base, &b, &BODY_B, c, bg, base - 13, base + 4);
    px - x
}

/// The strip's height, its top, its right edge: under the last line, the screen's width (RT-950); on the short
/// screen to the hint bar, the cells beside it.
const STRIP: (i32, i32, i32) = if w::SHORT { (w::HINT_Y - 2 - 146, 146, W - 176) } else { (60, 146, W - 6) };

/// The last 30 minutes (XB-16): side 1 → 2 above the line, 2 → 1 below, each in the colour of the slot it was heard
/// on; the current pass red.
fn strip(app: &mut App, lcd: &mut impl Panel, region: usize, x: &XbLive, s1: u8, s2: u8, passing: bool) {
    if !app.dirty(region, Mix::new().h(&x.strip).h(&passing).h(&s1).h(&s2).get()) {
        return;
    }
    let (y, h) = (146, STRIP.0);
    const R: i32 = STRIP.2; // the strip's right edge
    ferrite_ui::canvas::banded(lcd, 6, y, R - 6, h, BG, |lcd| {
        lcd.fill_r(6, y, R - 6, h, 3, SURFACE);
        dir_label(lcd, 12, y + 13, s1, s2, SUB, SURFACE);
        w::field(lcd, R - 84, 78, y + 2, y + 16, y + 13, b"Last 30 min", const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
        dir_label(lcd, 12, y + h - 4, s2, s1, SUB, SURFACE);
        w::field(lcd, R - 84, 78, y + h - 16, y + h - 1, y + h - 4, b"now", const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
        let mid = y + h / 2;
        lcd.fill(12, mid, R - 18, 1, LINE);
        for (i, &v) in x.strip.iter().enumerate() {
            if v == 0 {
                continue;
            }
            let bx = 13 + i as i32 * (R - 18) / XB_COLS as i32;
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
