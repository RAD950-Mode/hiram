//! Transmitting's drawing on the RM-08 (`ui-rm08`): the transmit screen on the short screen (the keyed slot's card, the others as rows under it), the dialogs in 16 px text; Ferrite XL's too until it has its own (build.rs, FALLBACK).

/// How many heads [`not_sent`] tries before it cuts the reason: "What not sent:", "What:", "Not sent:", "Not sent".
pub(super) const NOT_SENT_HEADS: usize = 4;

use crate::screens::transmit::*;
use crate::screens::activity::{mmss, txt};
use crate::screens::parts::{self, wrap};
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{band_name, mode_chip, tone_text};
use crate::App;
use ferrite_core::msg::SLOTS;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Transmit`]'s screen: the keyed slot's card, its mic and timeout bars, the other slots.
pub(super) fn render_transmit(this: Transmit, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let live = cx.live;
    let s = this.slot;
    let hf = s == crate::screens::transmit::HF_SLOT;
    let secs = if app.radio.keyed.is_some() { app.now.wrapping_sub(app.radio.t0) / 1000 } else { 0 };
    // (on the short screen the card on top, the other slots in one row under it: place_short)
    let (y, h) = if w::SHORT { (TOP, CARD_H) } else { place(s, s) };
    let remote = app.remote_keyed();
    if app.dirty(1, 1 + remote as u32) {
        parts::card(lcd, 6, y, W - 12, h, RED);
        lcd.fill_r(7, y + 1, W - 14, 20, 2, RED);
        lcd.fill(7, y + 12, W - 14, 9, RED);
        lcd.text4_rows(15, y + 17, b"TRANSMIT", &BODY_B, WHITE, RED, y + 2, y + 20);
        // LINK-20: keyed over the link, small beside the title.
        if remote {
            let x = 15 + text4_width(b"TRANSMIT", &BODY_B) + 8;
            lcd.text4_rows(x, y + 17, b"Remote", &BODY, WHITE, RED, y + 2, y + 20);
        }
    }
    let mut t = Buf::<16>::new();
    mmss(secs, &mut t);
    if app.dirty(2, Mix::new().h(&t).get()) {
        w::field(lcd, W - 80, 66, y + 2, y + 20, y + 17, t.as_bytes(), const { &w::st(&BODY_B, WHITE, RED, Align::Right) });
    }
    // Slot, VFO/channel and band; what it receives on.
    let f = tx_freq(app, s);
    let rx = if hf { f } else { app.slot(s).cfg().rx_of(app.slot(s).freq()) }; // reverse listens on the TX side
    let mut head = Buf::<32>::new();
    if hf {
        head.set(b"HF mode");
    } else {
        app.head_text(s, live, cx.store, &mut head);
        // On a channel: its name in place of the band, "012 Club repeater" (HOME-4's short number).
        let name = app.chan_name(s, live);
        if !name.is_empty() {
            let sl = app.slot(s);
            head.clear();
            crate::slot::chan_num(sl.ch.map_or(0, |c| c.num), &mut head);
            head.push(b" ");
            head.push(name.as_bytes());
        }
    }
    let mut r = Buf::<16>::new();
    r.push(b"RX ");
    r.push(w::freq3(rx).as_bytes());
    if app.dirty(3, Mix::new().h(&head).h(&r).get()) {
        if hf {
            lcd.fill(15, y + BADGE_DY, w::BADGE + 1, w::BADGE + 1, SURFACE);
        } else {
            w::badge(lcd, 15, y + BADGE_DY, s, true, SURFACE);
        }
        w::field(lcd, 35, W - 130 - RX_EXTRA, y + 24, y + 42, y + 38, w::fit_name(head.as_bytes(), &BODY, W - 132 - RX_EXTRA), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        w::field(lcd, W - 95 - RX_EXTRA, 80 + RX_EXTRA, y + 24, y + 42, y + 38, r.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
    }
    if app.dirty(4, Mix::new().h(&f).get()) {
        w::freq(lcd, 15, W - 14, y + 77, f, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
    }
    // Mode, the tone sent (red), the power level name (TX-12).
    let (mut m, mut tone) = (Buf::<16>::new(), Buf::<16>::new());
    if hf {
        m.set(crate::screens::hf::mode_name(app.set.hf.mode).as_bytes());
    } else {
        let c = app.slot(s).cfg();
        mode_chip(c, &mut m);
        tone_text(c.sent_tone(), &mut tone);
    }
    let pw = power_name(app, s);
    if app.dirty(5, Mix::new().h(&m).h(&tone).h(&pw).get()) {
        // Fixed slots (HOME-4): the tone being sent is the red chip; power is pinned right, wide enough for
        // "No TX".
        let cy = y + CHIPS_Y;
        if !ferrite_ui::fonts::LARGE {
            w::chip_slot(lcd, w::SLOT_MODE, cy, m.as_bytes(), TEXT, LINE, SURFACE); // Large: no room for the mode
        }
        w::chip_slot(lcd, w::SLOT_TONE, cy, tone.as_bytes(), RED, RED, SURFACE);
        lcd.fill(w::SLOT_TONE.0 + w::SLOT_TONE.1, cy, W - 104 - w::SLOT_TONE.0 - w::SLOT_TONE.1, w::CHIP_H, SURFACE);
        lcd.fill(W - 104, cy, 90, w::CHIP_H, SURFACE);
        let pwd = text4_width(pw.as_bytes(), &BODY) + 10;
        w::chip_slot(lcd, (W - 14 - pwd, pwd), cy, pw.as_bytes(), if pw.len() > 4 { AMBER } else { TEXT }, LINE, SURFACE);
    }
    // Mic level (TX-12): how hard you are modulating; amber near full deviation. No power or drive
    // readout: the radio cannot measure output, and drive only ever reads ~100%.
    // TX-12.4: with a speaker mic plugged in, which mic this key-up uses (the PTT pressed picks it, SND-12.7).
    let mine = live.tx.keyed && live.tx.slot == s;
    let mic = if mine { live.tx.mic } else { 0 };
    let src = if mine { live.tx.mic_src } else { ferrite_core::msg::MIC_SRC_NONE };
    if app.dirty(6, Mix::new().h(&mic).h(&src).get()) {
        w::field(lcd, 15, 40, y + MIC_Y0, y + MIC_Y1, y + MIC_B, b"Mic", const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        let lit = ((mic as u32 * MIC_SEGS as u32 + 50) / 100) as u8;
        parts::segs(lcd, 56, y + MIC_SEG, MIC_SEGS, lit, 8, 10, 8, if mic >= 90 { AMBER } else { GREEN }, SURFACE);
        let which: &[u8] = match src {
            ferrite_core::msg::MIC_SRC_SPK => b"Spk mic",
            ferrite_core::msg::MIC_SRC_RADIO => b"Radio mic",
            _ => b"",
        };
        w::field(lcd, W - 84 - RX_EXTRA, 70 + RX_EXTRA, y + MIC_Y0, y + MIC_Y1, y + MIC_B, which, const { &w::st(&BODY, TEXT, SURFACE, Align::Right) });
    }
    // Timeout: the bar fills to the limit; amber from the pre-alert (TX-30).
    if app.dirty(7, Mix::new().h(&secs).get()) {
        w::field(lcd, 15, 40, y + TOT_Y0, y + TOT_Y1, y + TOT_B, b"TOT", const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        let limit = app.set.tx_timeout_s();
        let c = if secs + PREALERT_S >= limit { AMBER } else { SUB };
        parts::bar(lcd, 56, y + TOT_BAR, W - 130 - RX_EXTRA, 6, secs, limit, c, SURFACE);
        let mut b = Buf::<16>::new();
        b.push(b"of ");
        mmss(limit, &mut b);
        w::field(lcd, W - 72 - RX_EXTRA, 58 + RX_EXTRA, y + TOT_Y0, y + TOT_Y1, y + TOT_B, b.as_bytes(), const { &w::st(&BODY, TEXT, SURFACE, Align::Right) });
    }
    let mv = cx.dev.battery_mv as u32;
    // TX-48: with the PA drive held at 0 (Dry TX) the row says so first; the battery
    // isn't under a real load then, so it keeps only its volts.
    let dry = app.dry_tx();
    if app.dirty(8, Mix::new().h(&mv).h(&dry).get()) {
        let mut b = Buf::<32>::new();
        // a fixed supply (the RM-08): amber at or below its amber level
        let c = if if const { ferrite_core::model::FIXED_SUPPLY } { ferrite_core::model::MODEL.supply.tier(mv as u16) > 0 } else { cx.dev.battery_low } { AMBER } else { SUB };
        if dry {
            if ferrite_core::model::supply_above(mv as u16) {
                // the RM-08's PA1 at full scale: above its range, never the marker as a number (it read "65.5 V")
                let dv = ferrite_core::model::decivolts(ferrite_core::model::SUPPLY_TOP_MV);
                let _ = uwrite!(b, ">{}.{} V", dv / 10, dv % 10);
            } else {
                let _ = uwrite!(b, "{}.{} V", mv / 1000, mv % 1000 / 100);
            }
            // (up to the volts: the longer line without Dry TX was left between the two when it changed)
            w::field(lcd, 15, W - 95 - 15, y + SUP_Y0, y + SUP_Y1, y + SUP_B, DRY_NOTE, const { &w::st(&BODY_B, AMBER, SURFACE, Align::Left) });
            w::field(lcd, W - 95, 81, y + SUP_Y0, y + SUP_Y1, y + SUP_B, b.as_bytes(), &w::st(&BODY, c, SURFACE, Align::Right));
        } else {
            if ferrite_core::model::supply_above(mv as u16) {
                // the RM-08's PA1 at full scale: no number (its 16 px line has no room for "under load")
                let dv = ferrite_core::model::decivolts(ferrite_core::model::SUPPLY_TOP_MV);
                if LARGE {
                    let _ = uwrite!(b, "Supply above {}.{} V", dv / 10, dv % 10);
                } else {
                    let _ = uwrite!(b, "Supply under load above {}.{} V", dv / 10, dv % 10);
                }
            } else if const { ferrite_core::model::FIXED_SUPPLY } {
                let _ = uwrite!(b, "Supply under load {}.{} V", mv / 1000, mv % 1000 / 100);
            } else {
                let _ = uwrite!(b, "Battery under load {}.{} V", mv / 1000, mv % 1000 / 100);
            }
            w::field(lcd, 15, W - 29, y + SUP_Y0, y + SUP_Y1, y + SUP_B, b.as_bytes(), &w::st(&BODY, c, SURFACE, Align::Left));
        }
    }
    // The other slots, one row each in their fixed places: watched ones pause while transmitting (TX-34).
    // Each row's text in the key too: a slot can retune while another transmits (broadcast FM's station).
    // C held by APRS mode, KISS, Tracker or Pager shows what holds it, as home does (APRS-15.3, ferrite#431).
    fn row(app: &App, o: u8) -> Buf<40> {
        let mut t = Buf::<40>::new();
        if let Some(h) = app.aprs_holder().filter(|_| o == crate::aprs::APRS_SLOT) {
            t.push(w::freq3(app.c_freq()).as_bytes());
            t.push(" \u{b7} ".as_bytes());
            t.push(h.name().as_bytes());
            return t;
        }
        let sl = app.slot(o);
        t.push(w::freq3(sl.freq()).as_bytes());
        t.push(" \u{b7} ".as_bytes());
        match sl.ch.filter(|_| sl.on_channel()) {
            Some(c) => t.push(c.name()),
            None => t.push(band_name(sl.freq()).as_bytes()),
        }
        t
    }
    let mut key = Mix::new().h(&s).h(&app.watch_mask());
    for o in (0..SLOTS as u8).filter(|&o| o != s) {
        key = key.b(row(app, o).as_bytes());
    }
    if w::SHORT && app.dirty(9, key.get()) {
        return short_rows(app, lcd, s);
    }
    if app.dirty(9, key.get()) {
        for o in (0..SLOTS as u8).filter(|&o| o != s) {
            let (by, bh) = place(s, o);
            ferrite_ui::canvas::banded(lcd, 6, by, W - 12, bh, BG, |lcd| {
                lcd.frame_r(6, by, W - 12, bh, 3, LINE);
                let ry = by + 3;
                w::badge(lcd, 12, ry + 2, o, false, BG);
                let t = row(app, o);
                // a long channel name cut on purpose, to the room the state leaves
                w::field(lcd, 32, W - 88, ry, ry + 17, ry + 13, w::fit(t.as_bytes(), &BODY, W - 88), const { &w::st(&BODY, DIM, BG, Align::Left) });
                let watched = app.watch_mask() & 1 << o != 0;
                let st: &[u8] = if watched { b"paused" } else { b"off" };
                w::field(lcd, W - 56, 44, ry, ry + 17, ry + 13, st, const { &w::st(&BODY, DIM, BG, Align::Right) });
            });
        }
    }
}

/// [`TxRefused`]'s dialog: why PTT was refused and the way to fix it.
pub(super) fn render_refused(this: TxRefused, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (a, more) = refused_text(app, cx, this.why, tx_freq(app, this.slot));
    let more = more.as_bytes();
    // Keyed on its text, not only the refusal: the frequency can move while it's up (broadcast FM's station).
    let fx = fix(app, this.why);
    let (path, name) = fx.map_or(("", ""), |(p, n, _)| (p, n));
    if !app.dirty(1, Mix::new().h(&this).b(a.as_bytes()).b(more).b(path.as_bytes()).b(name.as_bytes()).get()) {
        return;
    }
    lcd.fill(0, w::SBAR_H, W, w::HINT_Y - w::SBAR_H, BG);
    // The dialog sized to its text: title, the reason, what fixes it, the path.
    let n = parts::lines(a.as_bytes(), &BODY, DLG_W, 4);
    let m = parts::lines(more, &BODY, DLG_W, 2);
    let fixes = fx.is_some();
    let h = 38 + DLG_STEP.0 * n + if m > 0 { DLG_STEP.1 * m + 4 } else { 0 } + if fixes { 26 + 8 * LARGE as i32 } else { 0 };
    // (a long one keeps clear of the status bar)
    let y = ((w::SBAR_H + w::HINT_Y) / 2 - 10 - h / 2).max(w::SBAR_H + 1);
    parts::dialog(lcd, y, h, b"Can't transmit", RED);
    wrap(lcd, 19, DLG_W, y + 45, DLG_STEP.0, n, a.as_bytes(), &BODY, TEXT, SURFACE);
    let mut ty = y + 45 + DLG_STEP.0 * n + 4;
    if m > 0 {
        wrap(lcd, 19, DLG_W, ty, DLG_STEP.1, m, more, &BODY, SUB, SURFACE);
        ty += DLG_STEP.1 * m - 8;
    }
    if fixes {
        let wd = parts::path_chip(lcd, 19, ty, path.as_bytes(), SURFACE);
        lcd.text4_rows(19 + wd + 6, ty + parts::PATH_CHIP_B, name.as_bytes(), &BODY, TEXT, SURFACE, ty, ty + 20);
    }
}

/// [`Emergency`]'s prompt: PTT again within the time sends it.
pub(super) fn render_emergency(this: Emergency, app: &mut App, lcd: &mut impl Panel) {
    let (y, h) = (EM_Y, EM_H);
    let f = tx_freq(app, this.slot);
    if app.dirty(1, Mix::new().h(&f).get()) {
        let mut a = Buf::<64>::new();
        if this.aprs {
            // APRS-21.3: data only while C is the APRS slot.
            parts::dialog(lcd, y, h, b"APRS frequency: data only", AMBER);
            let _ = uwrite!(a, "{} MHz carries APRS packets; voice blocks them.", txt(w::freq3(f).as_bytes()));
        } else {
            parts::dialog(lcd, y, h, b"Emergency frequency", AMBER);
            let _ = uwrite!(a, "{} MHz is kept for distress and rescue.", txt(w::freq3(f).as_bytes()));
        }
        wrap(lcd, 19, DLG_W, y + 45, EM_STEP, 2, a.as_bytes(), &BODY, TEXT, SURFACE);
        w::field(lcd, 19, DLG_W, y + EM_P0, y + EM_P1, y + EM_PB, b"PTT again to transmit", const { &w::st(&BODY_B, AMBER, SURFACE, Align::Left) });
    }
    let left = app.radio.t0.wrapping_sub(app.now).min(EMERGENCY_MS);
    let s = left.div_ceil(1000);
    if app.dirty(2, Mix::new().h(&(left / 100)).get()) {
        parts::bar(lcd, 19, y + EM_BAR, 170, 6, left / 100, EMERGENCY_MS / 100, AMBER, SURFACE);
        let mut b = Buf::<8>::new();
        let _ = uwrite!(b, "{} s", s);
        w::field(lcd, 192, EM_SW, y + EM_S0, y + EM_S1, y + EM_SB, b.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
    }
}

const TOP: i32 = 25; // (both radios: under the RM-08's 23 px bar too)
const CARD_H: i32 = 164;
/// The slot's letter, beside its line: the 16 px one's 17 px box ends clear of the digits under it.
const BADGE_DY: i32 = if LARGE { 24 } else { 26 };
/// The chips' top: the 16 px ones (CHIP_H 22) end above the Mic line's rows.
const CHIPS_Y: i32 = if LARGE { 85 } else { 89 };
/// The card's three lines under the chips (Mic, TOT, the supply), below the card's top; the RM-08's 16 px lines 19
/// apart (6 px higher in its card, 6 px shorter since the bars grew for the bezel, Dec 8, 2026).
/// (Each a whole offset: the firmware checks overflow, so `y + a + b` isn't `y + c`.) The Mic line's top, bottom,
/// baseline and its segments' top; TOT's top, bottom, baseline and its bar's top; the supply line's top, bottom,
/// baseline.
const MIC_Y0: i32 = if LARGE { 107 } else { 110 };
const MIC_Y1: i32 = if LARGE { 125 } else { 127 };
const MIC_B: i32 = if LARGE { 121 } else { 123 };
const MIC_SEG: i32 = if LARGE { 112 } else { 115 };
const TOT_Y0: i32 = if LARGE { 125 } else { 127 };
const TOT_Y1: i32 = 144;
const TOT_B: i32 = 140;
const TOT_BAR: i32 = if LARGE { 131 } else { 132 };
const SUP_Y0: i32 = 144;
const SUP_Y1: i32 = if LARGE { 163 } else { 161 };
const SUP_B: i32 = if LARGE { 159 } else { 157 };
/// The right-hand fields (RX, the mic, the timeout) grow left for the 16 px text.
const RX_EXTRA: i32 = if LARGE { 32 } else { 0 };
const ROW_H: i32 = 23;
const GAP: i32 = 6;

/// Where slot `o` sits while slot `s` transmits: A, B, C keep their order (HOME-11) and the keyed slot's card
/// grows in its own place. HF mode's card is not a slot, so it goes on top with A, B, C below.
pub(crate) fn place(s: u8, o: u8) -> (i32, i32) {
    let h = |i: u8| if i == s { CARD_H } else { ROW_H };
    if o == HF_SLOT {
        return (TOP, CARD_H);
    }
    let top = if s == HF_SLOT { TOP + CARD_H + GAP } else { TOP };
    (top + (0..o).map(|i| h(i) + GAP).sum::<i32>(), h(o))
}

/// The short screen's row under the card: the `k`th other slot's x and width (two, or three side by side when the
/// card isn't a slot's: HF mode, a satellite), at y [`SHORT_Y`].
#[inline(always)]
pub(crate) fn place_short(s: u8, k: usize) -> (i32, i32) {
    let n = if (s as usize) < SLOTS { SLOTS as i32 - 1 } else { SLOTS as i32 };
    let bw = (W - 12 - GAP * (n - 1)) / n;
    (6 + k as i32 * (bw + GAP), bw)
}

/// Where the short screen's row of other slots sits.
pub(crate) const SHORT_Y: i32 = TOP + CARD_H + if LARGE { 4 } else { GAP };

/// The short screen's row of the other slots under the card: a channel by its name alone (half the width), a
/// VFO by frequency and band, C held by APRS mode and the like by what holds it. (Its own function, so the RT-950's build of the render stays as it was.)
#[inline(always)]
fn short_rows(app: &App, lcd: &mut impl Panel, s: u8) {
    for (k, o) in (0..SLOTS as u8).filter(|&o| o != s).enumerate() {
        let (bx, bw) = place_short(s, k);
        let sl = app.slot(o);
        let mut t = Buf::<40>::new();
        // C held by APRS mode, KISS, Tracker or Pager: what holds it, by its name alone (APRS-15.3)
        let holder = app.aprs_holder().filter(|_| o == crate::aprs::APRS_SLOT);
        match sl.ch.filter(|_| sl.on_channel()) {
            _ if holder.is_some() => t.push(holder.map_or("", |h| h.name()).as_bytes()),
            Some(c) => t.push(c.name()),
            None => {
                t.push(w::freq3(sl.freq()).as_bytes());
                t.push(" \u{b7} ".as_bytes());
                t.push(band_name(sl.freq()).as_bytes());
            }
        }
        let watched = app.watch_mask() & 1 << o != 0;
        short_row(lcd, bx, bw, o, t.as_bytes(), if watched { b"paused" } else { b"off" });
    }
}

/// One other slot in the short screen's row: its letter, the frequency and name (fitted), paused or off.
#[inline(always)]
fn short_row(lcd: &mut impl Panel, bx: i32, bw: i32, o: u8, t: &[u8], st: &[u8]) {
    const BY: i32 = SHORT_Y;
    ferrite_ui::canvas::banded(lcd, bx, BY, bw, ROW_H, BG, |lcd| {
        lcd.frame_r(bx, BY, bw, ROW_H, 3, LINE);
        // (the RM-08's 16 px: the letter's bigger box, the text's rows the row's)
        const R: (i32, i32, i32, i32, i32) = if LARGE { (1, 21, 17, 24, 3) } else { (3, 20, 16, 22, 5) };
        let ry = BY + R.0;
        w::badge(lcd, bx + 5 - LARGE as i32, BY + R.4, o, false, BG);
        // (the state goes before the frequency is cut: "1240." was no frequency)
        let first = t.split(|&c| c == b' ').next().unwrap_or_default();
        let st = if LARGE && text4_width(first, &BODY) > bw - R.3 - 8 - text4_width(st, &BODY) { b"" } else { st };
        let sw = text4_width(st, &BODY) + 4;
        let tw = bw - R.3 - 4 - sw;
        w::field(lcd, bx + R.3, tw, ry, BY + R.1, BY + R.2, if LARGE { crate::screens::land::fit_whole(t, &BODY, tw) } else { w::fit(t, &BODY, tw) }, const { &w::st(&BODY, DIM, BG, Align::Left) });
        w::field(lcd, bx + bw - 4 - sw, sw, ry, BY + R.1, BY + R.2, st, const { &w::st(&BODY, DIM, BG, Align::Right) });
    });
}

// ---- Refused ----

/// The dialogs' text: its width (the screen's less the card's margins, 204 on the RT-950) and line steps (the
/// reason's, the extra's); the emergency prompt's "PTT again" line (top, bottom, baseline below the card's top).
/// The RM-08's 16 px lines are 19 apart.
const DLG_W: i32 = W - 36;
const DLG_STEP: (i32, i32) = if LARGE { (19, 19) } else { (17, 15) };
// The emergency prompt's card, its lines, the "PTT again" line, the bar and the seconds: the RM-08's 16 px lines
// 19 apart in a taller card. (Plain constants, not a tuple: a tuple constant changed the RT-950's code.)
const EM_Y: i32 = if LARGE { 62 } else { 80 };
const EM_H: i32 = if LARGE { 134 } else { 120 };
const EM_STEP: i32 = if LARGE { 19 } else { 17 };
const EM_P0: i32 = if LARGE { 86 } else { 70 };
const EM_P1: i32 = if LARGE { 106 } else { 92 };
const EM_PB: i32 = if LARGE { 102 } else { 86 };
const EM_BAR: i32 = if LARGE { 116 } else { 100 };
const EM_SW: i32 = if LARGE { 40 } else { 30 };
const EM_S0: i32 = if LARGE { 111 } else { 95 };
const EM_S1: i32 = if LARGE { 129 } else { 111 };
const EM_SB: i32 = if LARGE { 123 } else { 107 };
