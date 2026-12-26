//! HF mode's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's "rig" page as it is, in its 12 px text (a follow-up:
//! its 16 px layout), the top row under XL's taller status bar.

use crate::screens::hf::*;
use crate::screens::groups::agc_text;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_core::msg::ModeLive;
use ferrite_ui::panel::Panel;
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
        app.menu_row(lcd, 6, 23 + 25 * 6, 25, &r);
        app.help_txt(lcd, 204, 66, OPTIONS[this.row as usize % OPTIONS.len()].1, b"HF MENU");
        return;
    }
    // HF-15 (decision 349): the "rig" layout.
    let band_i = h.band();
    let band = band_i.map_or("", |b| band_name(b));
    let chip1 = h.chip1();
    let mut agc = Buf::<24>::new();
    agc_text(h.agc, &mut agc);
    if h.agc != 0 {
        // "Fixed 10" doesn't fit between the filter and the band in 16 px, and was left out
        agc.clear();
        let _ = ufmt::uwrite!(agc, "G{}", h.agc.min(crate::settings::AGC_MAX));
    }
    // Row 1: the mode as a badge, the filter and AGC as chips, the band at the right.
    if app.dirty(R_HEAD, Mix::new().h(&h.mode).b(h.bw_text().as_bytes()).b(agc.as_bytes()).b(band.as_bytes()).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 23, 240, 24, BG, |lcd| {
            let name = mode_name(h.mode).as_bytes();
            let c = mode_colour(h.mode);
            let bw = text4_width(name, &UI_15B) + 12;
            lcd.fill_r(10, 25, bw, 20, 3, c);
            lcd.text4(16, 40, name, &UI_15B, BG, c);
            let left = 230 - w::tag(lcd, 230, 25, band.as_bytes(), TEXT, BG);
            w::chips(lcd, 16 + bw, 24, left - 22 - bw, &[h.bw_text().as_bytes(), agc.as_bytes()], BG);
        });
    }
    // The frequency, and its tuning digit underlined (HF-12).
    if app.dirty(R_FREQ, Mix::new().h(&h.freq).get()) {
        w::freq(lcd, 12, 232, 92, h.freq, &DIG_46, &DIG_28, TEXT, SUB, BG);
    }
    let (ux, uw) = digit_under(h.freq, h.step());
    if app.dirty(R_LINE, Mix::new().h(&h.freq).h(&h.step()).get()) {
        ferrite_ui::canvas::banded(lcd, 12, 96, 220, 3, BG, |lcd| lcd.fill(ux, 96, uw, 3, BLUE)); // one pass: no flicker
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
        let _ = if exp || step.len() > 6 { uwrite!(t, "{} \u{b7} {}", step, rx) } else { uwrite!(t, "{} step \u{b7} {}", step, rx) };
        // DISP-31: to y 119, above the band strip (from 118, its marker from 119): to 120 each signal change cut the
        // marker's top pixel row
        let (sw, s) = su_room(su.as_bytes(), &UI_12B, text4_width(t.as_bytes(), &UI_12), 220, 80);
        w::field(lcd, 12, 220 - sw, 104, 119, 116, t.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
        w::field(lcd, 232 - sw, sw, 104, 119, 116, s, const { &w::st(&UI_12B, TEXT, BG, Align::Right) });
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
            patch_box(lcd);
        } else if picking {
            mode_row(lcd, &h, app.radio.ssb_patch);
        } else {
            band_strip(lcd, band_i, marker, &UI_12);
            // the meter's row beside its segments, where the mode row was
            lcd.fill(0, 158, 12, 8, BG);
            lcd.fill(12 + w::METER_W, 158, 228 - w::METER_W, 8, BG);
        }
    }
    let lit = w::meter_level(rssi);
    if loading && !popup && app.dirty(R_SUB, Mix::new().h(&pct).get()) {
        patch_progress(lcd, pct); // only the bar and the percent change as it goes
    }
    if popup && !covered && app.dirty(R_SUB, 1) {
        lcd.fill(12, 158, w::METER_W, 8, BG); // half under the popup and not live there: none till it goes
    }
    if !covered && !popup && app.dirty(R_SUB, Mix::new().h(&lit).get()) {
        w::meter(lcd, 12, 158, None, lit, GREEN, BG);
    }
    if !covered && app.dirty(R_SCROLL, 1) {
        ferrite_ui::canvas::banded(lcd, 0, 166, 240, 16, BG, |lcd| {
            // S1, S3, S5, S7, S9 and +20 under their segments (meter_level's scale)
            for (seg, t) in [(1, "1"), (5, "3"), (9, "5"), (13, "7"), (17, "9"), (18, "+20")] {
                lcd.text4(12 + seg * 10, 178, t.as_bytes(), &UI_12, DIM, BG);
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
        ferrite_ui::canvas::banded(lcd, 0, 184, 240, 16, BG, |lcd| {
            if !ent.is_empty() {
                lcd.text4(12, 196, ent.as_bytes(), &UI_12B, AMBER, BG);
            } else if !rec.is_empty() {
                let x = lcd.text4(12, 196, b"Recent ", &UI_12, DIM, BG);
                lcd.text4(12 + x, 196, rec.as_bytes(), &UI_12, TEXT, BG);
            }
        });
    }
    // Every key, in a grid of eight (HF-15): none hidden.
    if app.dirty(R_HELP, 1) {
        ferrite_ui::canvas::banded(lcd, 0, 204, 240, 92, BG, |lcd| {
            let mut keys = ferrite_core::strtab::items(KEY_GRID);
            for i in 0..8i32 {
                let (k, what) = (keys.next().unwrap_or(""), keys.next().unwrap_or(""));
                let (x, y) = (5 + (i % 4) * 58, 206 + (i / 4) * 45);
                lcd.fill_r(x, y, 56, 42, 3, LINE);
                lcd.fill_r(x + 1, y + 1, 54, 40, 3, SURFACE);
                lcd.text4(x + 5, y + 15, k.as_bytes(), &UI_12, DIM, SURFACE);
                lcd.text4(x + 5, y + 33, what.as_bytes(), &UI_12B, TEXT, SURFACE);
            }
        });
    }
}

/// HF-3's patch box in the 16 px text: "Loading SSB patch" bold, the bar with the percent beside it (beside the
/// title it has no room), the note under them.
fn patch_box(lcd: &mut impl Panel) {
    ferrite_ui::canvas::banded(lcd, 0, 119, W, 63, BG, |lcd| {
        lcd.fill_r(8, 121, W - 16, 59, 4, BLUE);
        lcd.fill_r(9, 122, W - 18, 57, 4, SURFACE);
        lcd.text4_rows(16, 140, b"Loading SSB patch", &ferrite_ui::fonts::BODY_B, TEXT, SURFACE, 123, 146);
        lcd.fill_r(16, 148, W - 32 - 56, 8, 3, LINE);
        lcd.text4_rows(16, 174, b"For USB, LSB and CW", &ferrite_ui::fonts::BODY, SUB, SURFACE, 160, 179); // inside the frame
    });
}

/// [`patch_box`]'s bar and percent at `pct`.
fn patch_progress(lcd: &mut impl Panel, pct: u8) {
    // (with its track: a second load starts at 0 again)
    ferrite_ui::canvas::banded(lcd, 16, 148, W - 32 - 56, 8, SURFACE, |lcd| {
        lcd.fill_r(16, 148, W - 32 - 56, 8, 3, LINE);
        lcd.fill_r(16, 148, ((W - 32 - 56) * pct.min(100) as i32 / 100).max(6), 8, 3, BLUE);
    });
    let mut t = Buf::<8>::new();
    let _ = uwrite!(t, "{} %", pct);
    w::field(lcd, W - 16 - 50, 50, 142, 162, 158, t.as_bytes(), const { &w::st(&ferrite_ui::fonts::BODY, SUB, SURFACE, Align::Right) });
}
