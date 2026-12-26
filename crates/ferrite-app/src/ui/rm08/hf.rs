//! The hf screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::hf::*;
use crate::screens::groups::agc_text;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_core::msg::ModeLive;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};
use ufmt::uwrite;

/// [`Hf`]'s drawing.
pub(super) fn render(this: Hf, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let pct = progress(cx.live);
    let loading = this.patch_loading(app, cx.live);
    app.new_page(lcd, Mix::new().h(&this.menu).get());
    let h = app.set.hf;
    if this.menu {
        let vals = option_values(&h);
        for (i, ((name, _), v)) in OPTIONS.iter().zip(&vals).enumerate() {
            let r = Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: i as u8 == this.row, grey: false };
            app.menu_row(lcd, i, 23 + 25 * i as i32, 25, &r); // the menus' text (decision 372)
        }
        let r = Row { num: Some(0), name: b"Full menu", value: b">", dot: false, selected: false, grey: false };
        // (half a row under the options, so the two-line help box ends over the hint bar: it covered the hints)
        app.menu_row(lcd, 6, 23 + 25 * 4 + 12, 25, &r);
        app.help_txt(lcd, 164, w::HINT_Y - 2 - 164, OPTIONS[this.row as usize % OPTIONS.len()].1, b"HF MENU");
        return;
    }
    // HF-15 (decision 349): the "rig" layout.
    let band_i = h.band();
    let band = band_i.map_or("", |b| band_name(b));
    let chip1 = h.chip1();
    let mut agc = Buf::<24>::new();
    agc_text(h.agc, &mut agc);
    // Row 1: the mode as a badge, the filter and AGC as chips, the band at the right.
    if app.dirty(R_HEAD, Mix::new().h(&h.mode).b(h.bw_text().as_bytes()).b(agc.as_bytes()).b(band.as_bytes()).get()) {
        let (y, rows) = if LARGE { (24, w::CHIP_H) } else { (22, 20) }; // the chips are its tallest
        ferrite_ui::canvas::banded(lcd, 0, y, W, rows, BG, |lcd| {
            let name = mode_name(h.mode).as_bytes();
            let c = mode_colour(h.mode);
            if LARGE {
                return head_large(lcd, name, c, band.as_bytes(), h.bw_text().as_bytes(), agc.as_bytes());
            }
            let bw = text4_width(name, &TITLE) + 12;
            lcd.fill_r(10, 23, bw, 18, 3, c);
            lcd.text4(16, 37, name, &TITLE, BG, c);
            let left = W - 10 - w::tag(lcd, W - 10, 25, band.as_bytes(), TEXT, BG);
            w::chips(lcd, 16 + bw, 24, left - 22 - bw, &[h.bw_text().as_bytes(), agc.as_bytes()], BG);
        });
    }
    // The frequency, and its tuning digit underlined (HF-12).
    if app.dirty(R_FREQ, Mix::new().h(&h.freq).get()) {
        // (on the short screen the held keys sit to its right)
        w::freq(lcd, 12, if w::SHORT { KEYS_X - 8 } else { W - 8 }, 92, h.freq, &DIG_46, &DIG_28, TEXT, SUB, BG);
    }
    let (ux, uw) = digit_under(h.freq, h.step());
    if app.dirty(R_LINE, Mix::new().h(&h.freq).h(&h.step()).get()) {
        ferrite_ui::canvas::banded(lcd, 12, 96, W - 20, 3, BG, |lcd| lcd.fill(ux, 96, uw, 3, BLUE)); // one pass: no flicker
    }
    // The step and receiver, and the signal in S units (with the SNR on the SI4732).
    let (rssi, snr) = match cx.live.mode {
        ModeLive::Hf { rssi, snr, .. } => (rssi, snr),
        _ => (-127, 0),
    };
    let su = s_units(rssi, (!chip1).then_some(snr));
    let step = h.step_text();
    let exp = h.ssb_high(); // HF-10.1: SSB past 18 MHz, the experiment
    if app.dirty(R_INFO, Mix::new().b(step.as_bytes()).h(&chip1).h(&exp).b(su.as_bytes()).get()) {
        let mut t = Buf::<32>::new();
        // The field holds about 20 characters: the word "step" gives its room to a long step ("12.5 kHz", which
        // overflowed with chip 1) and to the experiment's mark (HF-10.1)
        let rx = if chip1 { "chip 1" } else if exp { "SI4732 exp" } else { "SI4732" };
        // (the RM-08's 16 px: never the word, the S reading and SNR need the room)
        let _ = if exp || step.len() > 6 || LARGE { uwrite!(t, "{} \u{b7} {}", step, rx) } else { uwrite!(t, "{} step \u{b7} {}", step, rx) };
        // DISP-31: to y 118, above the band strip (from 118, its marker from 119): to 120 each signal change cut the
        // marker's top pixel row
        let (sw, s) = su_room(su.as_bytes(), &BODY_B, text4_width(t.as_bytes(), &BODY), W - 20, SU_W);
        w::field(lcd, 12, W - 20 - sw, 103, 118, STEP_B, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
        w::field(lcd, W - 8 - sw, sw, 103, 118, STEP_B, s, const { &w::st(&BODY_B, TEXT, BG, Align::Right) });
    }
    // SIDE2's mode row for a moment (HF-12), over the band strip and the meter; else those.
    // HF-3, HF-19: the patch's progress in a box of the same place while it streams.
    let picking = app.radio.hf_pick_at != 0 && app.now.wrapping_sub(app.radio.hf_pick_at) < PICK_MS;
    // DISP-25: a centre popup (the lock's) sits over the strip and the meter: they wait, or the meter paints
    // into it (black, Nov 3, 2026); its going redraws them
    let popup = app.toast.is_some_and(|t| t.center);
    let covered = picking || loading;
    let marker = band_i.map_or(0, |b| strip_x(h.freq, BANDS[b].lo(), BANDS[b].hi()));
    // (the patch's box without its progress under a popup: a percent that stood still showed beside it)
    let shown = if loading { 2 + popup as u32 } else { picking as u32 };
    // (it changes only as a key does, under a popup too: the popup is drawn again over it)
    if app.dirty(R_TOP, Mix::new().h(&shown).h(&h.mode).h(&band_i.map_or(99, |b| b as u32)).h(&marker).get()) {
        if loading {
            patch_box(lcd, PATCH_BAR_Y);
        } else if picking {
            mode_row(lcd, &h, app.radio.ssb_patch);
        } else {
            band_strip(lcd, band_i, marker, &BODY);
            // the meter's row beside its segments, where the mode row was
            lcd.fill(0, METER_Y, 12, 8, BG);
            lcd.fill(12 + w::METER_W, METER_Y, W - 12 - w::METER_W, 8, BG);
        }
    }
    let lit = w::meter_level(rssi);
    if loading && !popup && app.dirty(R_SUB, Mix::new().h(&pct).get()) {
        patch_progress(lcd, PATCH_BAR_Y, pct, true); // only the bar and the percent change as it goes
    }
    if popup && !covered && app.dirty(R_SUB, 1) {
        lcd.fill(12, METER_Y, w::METER_W, 8, BG); // half under the popup and not live there: none till it goes
    }
    if !covered && !popup && app.dirty(R_SUB, Mix::new().h(&lit).get()) {
        w::meter(lcd, 12, METER_Y, None, lit, GREEN, BG);
    }
    if !covered && LARGE && app.dirty(R_SCROLL, 1) {
        held_line(lcd); // (the RM-08: the held keys in the scale's place, the meter's segments are its reading)
    }
    if !covered && !LARGE && app.dirty(R_SCROLL, 1) {
        ferrite_ui::canvas::banded(lcd, 0, 166, W, 16, BG, |lcd| {
            // S1, S3, S5, S7, S9 and +20 under their segments (meter_level's scale)
            for (seg, t) in [(1, "1"), (5, "3"), (9, "5"), (13, "7"), (17, "9"), (18, "+20")] {
                lcd.text4(12 + seg * 10, 178, t.as_bytes(), &BODY, DIM, BG);
            }
        });
    }
    if picking {
        app.forget(R_SUB, 1);
    }
    if covered {
        app.forget(R_SCROLL, 1);
    }
    // The last two recent frequencies, or the frequency being typed.
    let ent = this.entry_text(app);
    let mut rec = Buf::<40>::new();
    for (f, m) in recent(&h).filter(|&(f, _)| f != h.freq).take(2) {
        if !rec.is_empty() {
            rec.push(" \u{b7} ".as_bytes());
        }
        rec.push(crate::slot::mhz3(f).as_bytes());
        rec.push(b" ");
        rec.push(mode_name(m).as_bytes());
    }
    if app.dirty(R_NOTE, Mix::new().b(ent.as_bytes()).b(rec.as_bytes()).get()) {
        // (the RM-08's: 1 px higher, over its keys' line)
        const R: (i32, i32, i32) = if LARGE { (181, 16, 194) } else { (184, 16, 196) };
        ferrite_ui::canvas::banded(lcd, 0, R.0, W, R.1, BG, |lcd| {
            if !ent.is_empty() {
                lcd.text4(12, R.2, ent.as_bytes(), &BODY_B, AMBER, BG);
            } else if !rec.is_empty() {
                let x = lcd.text4(12, R.2, b"Recent ", &BODY, DIM, BG);
                lcd.text4(12 + x, R.2, rec.as_bytes(), &BODY, TEXT, BG);
            }
        });
    }
    // Every key, in a grid of eight (HF-15): none hidden. On the short screen the four plain keys in a line
    // under the recent ones and the four held ones beside the frequency.
    if w::SHORT && app.dirty(R_HELP, 1) {
        return short_keys(lcd);
    }
    if app.dirty(R_HELP, 1) {
        // only when it fits whole above the hint bar (always on the RT-950)
        const KW: i32 = (W - 8) / 4;
        ferrite_ui::canvas::banded(lcd, 0, 204, W, 92, BG, |lcd| {
            let mut keys = ferrite_core::strtab::items(KEY_GRID);
            for i in 0..8i32 {
                let (k, what) = (keys.next().unwrap_or(""), keys.next().unwrap_or(""));
                let (x, y) = (5 + (i % 4) * KW, 206 + (i / 4) * 45);
                lcd.fill_r(x, y, KW - 2, 42, 3, LINE);
                lcd.fill_r(x + 1, y + 1, KW - 4, 40, 3, SURFACE);
                lcd.text4(x + 5, y + 15, k.as_bytes(), &BODY, DIM, SURFACE);
                lcd.text4(x + 5, y + 33, what.as_bytes(), &BODY_B, TEXT, SURFACE);
            }
        });
    }
}

/// The short screen's held keys' column, right of the frequency (the RM-08's 16 px text: none, the held keys are a
/// line under the meter, [`held_line`]).
const KEYS_X: i32 = if LARGE { W } else { W - 100 };

/// [`KEY_GRID`] on the short screen: the held four in a column right of the frequency ("hold" over them), the
/// others along the foot, each its key dim and what it does.
#[inline(always)]
fn short_keys(lcd: &mut impl Panel) {
    if LARGE {
        // the plain keys but the digits (they type a frequency, as everywhere)
        return ferrite_ui::canvas::banded(lcd, 0, 198, W, w::HINT_Y - 198, BG, |lcd| {
            let mut x = 12;
            for (k, what) in (0..3).map(grid) {
                x += lcd.text4(x, 211, w::shown_key(k).as_bytes(), &BODY, DIM, BG) + 4;
                x += lcd.text4(x, 211, what.as_bytes(), &BODY_B, TEXT, BG) + 10;
            }
        });
    }
    ferrite_ui::canvas::banded(lcd, KEYS_X, 43, W - 8 - KEYS_X, 52, BG, |lcd| {
        for (i, (k, what)) in (4..8).map(grid).enumerate() {
            let base = 54 + 13 * i as i32;
            let x = KEYS_X + lcd.text4(KEYS_X, base, k.as_bytes(), &BODY, DIM, BG) + 4;
            lcd.text4(x, base, what.as_bytes(), &BODY_B, TEXT, BG);
        }
    });
    ferrite_ui::canvas::banded(lcd, 0, 201, W, 18, BG, |lcd| {
        let mut x = 12;
        for (k, what) in (0..4).map(grid) {
            x += lcd.text4(x, 214, w::shown_key(k).as_bytes(), &BODY, DIM, BG) + 4; // the RM-08's P1 and P2
            x += lcd.text4(x, 214, what.as_bytes(), &BODY_B, TEXT, BG) + 8;
        }
    });
}

/// The step line's S reading, at least (wider for the RM-08's 16 px text); the step and receiver have the rest.
const SU_W: i32 = if LARGE { 104 } else { 80 };

/// [`KEY_GRID`]'s key `i` and what it does.
#[inline(never)]
fn grid(i: usize) -> (&'static str, &'static str) {
    let mut it = ferrite_core::strtab::items(KEY_GRID).skip(2 * i);
    (it.next().unwrap_or(""), it.next().unwrap_or(""))
}

/// HF mode's first row on the RM-08 (16 px): the mode's badge in the bold body text (its 20 px title wouldn't fit
/// the badge's 18 rows), the filter and AGC chips, the band at the right.
#[inline(always)]
fn head_large(lcd: &mut impl Panel, name: &[u8], c: u16, band: &[u8], bw_t: &[u8], agc: &[u8]) {
    let bw = text4_width(name, &BODY_B) + 12;
    // (inside the row, 24-43: from 23 the badge lost its top and the letters touched it)
    lcd.fill_r(10, 25, bw, 18, 3, c);
    lcd.text4_rows(16, 40, name, &BODY_B, BG, c, 25, 43);
    let left = W - 10 - w::tag(lcd, W - 10, 25, band, TEXT, BG);
    w::chips(lcd, 16 + bw, 24, left - 22 - bw, &[bw_t, agc], BG);
}

/// The RM-08's held keys (16 px): one line under the meter, in the meter scale's place ("Hold 3 Seek 4 AGC ...").
#[inline(always)]
fn held_line(lcd: &mut impl Panel) {
    // (162-179, the Recent line 180-196 and the keys 198-215: the three 18 px apart over the hint bar)
    ferrite_ui::canvas::banded(lcd, 0, METER_Y + 8, W, 180 - METER_Y - 8, BG, |lcd| {
        let mut x = 12 + lcd.text4(12, 174, b"Hold", &BODY, DIM, BG) + 6;
        for (k, what) in (4..8).map(grid) {
            let d = &k.as_bytes()[k.len() - 1..];
            x += lcd.text4(x, 174, d, &BODY, DIM, BG) + 4;
            x += lcd.text4(x, 174, what.as_bytes(), &BODY_B, TEXT, BG) + 8;
        }
    });
}

/// The S-meter's top: the strip's scale (its text ends at 152) over it, the held keys' line under it.
const METER_Y: i32 = crate::screens::hf::STRIP_END;
/// The top of the SSB patch box's progress bar (HF-19): clear of the 16 px line under it.
const PATCH_BAR_Y: i32 = 149;
/// The step line's baseline: its descenders ("chip 1") end over the band strip's rows (118).
const STEP_B: i32 = 115;
