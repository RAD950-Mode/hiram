//! Transmitting's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's transmit screen (the keyed slot's card in its
//! place, the others as rows), the refused dialog and the emergency prompt, in the 16 px text. The card is 14 px
//! taller than the RT-950's for its 20 px lines; the other rows 24 px.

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
    let (y, h) = place(s, s);
    let remote = app.remote_keyed();
    if app.dirty(1, 1 + remote as u32) {
        parts::card(lcd, 6, y, W - 12, h, RED);
        lcd.fill_r(7, y + 1, W - 14, BAR_H, 2, RED);
        lcd.fill(7, y + 12, W - 14, BAR_H - 11, RED);
        lcd.text4_rows(15, y + BAR_B, b"TRANSMIT", &BODY_B, WHITE, RED, y + 2, y + BAR_H);
        // LINK-20: keyed over the link, beside the title.
        if remote {
            let x = 15 + text4_width(b"TRANSMIT", &BODY_B) + 8;
            lcd.text4_rows(x, y + BAR_B, b"Remote", &BODY, WHITE, RED, y + 2, y + BAR_H);
        }
    }
    let mut t = Buf::<16>::new();
    mmss(secs, &mut t);
    if app.dirty(2, Mix::new().h(&t).get()) {
        w::field(lcd, W - 74, 60, y + 2, y + BAR_H, y + BAR_B, t.as_bytes(), const { &w::st(&BODY_B, WHITE, RED, Align::Right) });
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
    // "RX 146.520" only where it isn't the frequency the card shows big (an offset, split, reverse): the 16 px head
    // needs the room
    if rx == f {
        r.clear();
    }
    if app.dirty(3, Mix::new().h(&head).h(&r).get()) {
        if hf {
            lcd.fill(15, y + HEAD_Y.0 + 2, w::BADGE, w::BADGE, SURFACE);
        } else {
            w::badge(lcd, 15, y + HEAD_Y.0 + 2, s, true, SURFACE);
        }
        // "RX 146.520" whole at the right, the head in what it leaves
        let rw = text4_width(r.as_bytes(), &BODY);
        let hw = W - 14 - rw - if r.is_empty() { 0 } else { 8 } - 37;
        w::field(lcd, 37, hw + 4, y + HEAD_Y.0, y + HEAD_Y.1, y + HEAD_Y.2, crate::screens::xl::fit_words(head.as_bytes(), &BODY, hw), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        w::field(lcd, W - 14 - rw - 4, rw + 4, y + HEAD_Y.0, y + HEAD_Y.1, y + HEAD_Y.2, r.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
    }
    if app.dirty(4, Mix::new().h(&f).get()) {
        w::freq(lcd, 15, W - 14, y + FREQ_B, f, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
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
        // the mode's chip as wide as "NFM", the tone's as "T 100.0" (the 16 px chips' fixed places)
        let cy = y + CHIP_Y;
        w::chip_slot(lcd, MODE_SLOT, cy, m.as_bytes(), TEXT, LINE, SURFACE);
        w::chip_slot(lcd, TONE_SLOT, cy, tone.as_bytes(), RED, RED, SURFACE);
        let pwd = text4_width(pw.as_bytes(), &BODY) + 10;
        let gap = TONE_SLOT.0 + TONE_SLOT.1;
        lcd.fill(gap, cy, W - 14 - pwd - gap, w::CHIP_H, SURFACE);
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
        let c = if cx.dev.battery_low { AMBER } else { SUB };
        if dry {
            let _ = uwrite!(b, "{}.{} V", mv / 1000, mv % 1000 / 100);
            w::field(lcd, 15, 140, y + SUP_Y0, y + SUP_Y1, y + SUP_B, DRY_NOTE, const { &w::st(&BODY_B, AMBER, SURFACE, Align::Left) });
            w::field(lcd, W - 95, 81, y + SUP_Y0, y + SUP_Y1, y + SUP_B, b.as_bytes(), &w::st(&BODY, c, SURFACE, Align::Right));
        } else {
            // on the line's two rows ("Battery under load 7.7 V" is 240 px of 16 px text in the card's 211)
            let _ = uwrite!(b, "Battery under load {}.{} V", mv / 1000, mv % 1000 / 100);
            w::wrap(lcd, 15, W - 29, y + SUP_Y0, y + SUP_Y1, y + SUP_B, BODY_STEP, b.as_bytes(), &BODY, c, SURFACE);
        }
    }
    // The other slots, one row each in their fixed places: watched ones pause while transmitting (TX-34).
    // Each row's text in the key too: a slot can retune while another transmits (broadcast FM's station).
    // C held by APRS mode, KISS, Tracker or Pager shows what holds it, as home does (APRS-15.3, ferrite#431).
    // (the name or band first, then the frequency: the 16 px row ends at its last whole word that fits)
    fn row(app: &App, o: u8) -> Buf<40> {
        let mut t = Buf::<40>::new();
        if let Some(h) = app.aprs_holder().filter(|_| o == crate::aprs::APRS_SLOT) {
            t.push(h.name().as_bytes());
            t.push(" \u{b7} ".as_bytes());
            t.push(w::freq3(app.c_freq()).as_bytes());
            return t;
        }
        let sl = app.slot(o);
        match sl.ch.filter(|_| sl.on_channel()) {
            Some(c) => t.push(c.name()),
            None => t.push(band_name(sl.freq()).as_bytes()),
        }
        t.push(" \u{b7} ".as_bytes());
        t.push(w::freq3(sl.freq()).as_bytes());
        t
    }
    let mut key = Mix::new().h(&s).h(&app.watch_mask());
    for o in (0..SLOTS as u8).filter(|&o| o != s) {
        key = key.b(row(app, o).as_bytes());
    }
    if app.dirty(9, key.get()) {
        for o in (0..SLOTS as u8).filter(|&o| o != s) {
            let (by, bh) = place(s, o);
            if by + bh > w::HINT_Y - 1 {
                continue; // (under a satellite's card: the rows that fit above the hint bar)
            }
            ferrite_ui::canvas::banded(lcd, 6, by, W - 12, bh, BG, |lcd| {
                lcd.frame_r(6, by, W - 12, bh, 3, LINE);
                w::badge(lcd, 12, by + 2, o, false, BG);
                let t = row(app, o);
                // a long channel name cut on purpose, to the room the state leaves
                w::field(lcd, 34, W - 108, by + 1, by + bh - 1, by + 17, crate::screens::xl::fit_words(t.as_bytes(), &BODY, W - 108), const { &w::st(&BODY, DIM, BG, Align::Left) });
                let watched = app.watch_mask() & 1 << o != 0;
                let st: &[u8] = if watched { b"paused" } else { b"off" };
                w::field(lcd, W - 74, 62, by + 1, by + bh - 1, by + 17, st, const { &w::st(&BODY, DIM, BG, Align::Right) });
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
    // The dialog sized to its text: title, the reason, what fixes it, the path (the fix's name under its path
    // where the two don't fit one line).
    let n = parts::lines(a.as_bytes(), &BODY, DLG_W, 6);
    let m = parts::lines(more, &BODY, DLG_W, 4);
    let fixes = fx.is_some();
    let pw = text4_width(path.as_bytes(), &BODY_B) + 12;
    let below = fixes && pw + 6 + text4_width(name.as_bytes(), &BODY) > DLG_W;
    let h = 38 + DLG_STEP.0 * n + if m > 0 { DLG_STEP.1 * m + 4 } else { 0 } + if fixes { 34 } else { 0 } + if below { 20 } else { 0 };
    let y = (w::SBAR_H + w::HINT_Y) / 2 - 10 - h / 2;
    parts::dialog(lcd, y, h, b"Can't transmit", RED);
    wrap(lcd, DLG_X, DLG_W, y + 45, DLG_STEP.0, n, a.as_bytes(), &BODY, TEXT, SURFACE);
    let mut ty = y + 45 + DLG_STEP.0 * n + 4;
    if m > 0 {
        wrap(lcd, DLG_X, DLG_W, ty, DLG_STEP.1, m, more, &BODY, SUB, SURFACE);
        ty += DLG_STEP.1 * m - 8;
    }
    if fixes {
        let wd = parts::path_chip(lcd, DLG_X, ty, path.as_bytes(), SURFACE);
        let (nx, ny) = if below { (DLG_X, ty + 21) } else { (DLG_X + wd + 6, ty) };
        lcd.text4_rows(nx, ny + parts::PATH_CHIP_B, name.as_bytes(), &BODY, TEXT, SURFACE, ny, ny + 20);
    }
}

/// [`Emergency`]'s prompt: PTT again within the time sends it.
pub(super) fn render_emergency(this: Emergency, app: &mut App, lcd: &mut impl Panel) {
    let (y, h) = (EM_Y, EM_H);
    let f = tx_freq(app, this.slot);
    if app.dirty(1, Mix::new().h(&f).get()) {
        let mut a = Buf::<64>::new();
        if this.aprs {
            // APRS-21.3: data only while C is the APRS slot ("APRS frequency: data only" on the bar's two lines)
            dialog2(lcd, y, h, b"APRS frequency: data only", AMBER);
            let _ = uwrite!(a, "{} MHz carries APRS packets; voice blocks them.", txt(w::freq3(f).as_bytes()));
        } else {
            dialog2(lcd, y, h, b"Emergency frequency", AMBER);
            let _ = uwrite!(a, "{} MHz is kept for distress and rescue.", txt(w::freq3(f).as_bytes()));
        }
        let ty = y + 45 + bar_extra(if this.aprs { b"APRS frequency: data only".as_slice() } else { b"Emergency frequency" });
        wrap(lcd, DLG_X, DLG_W, ty, EM_STEP, 3, a.as_bytes(), &BODY, TEXT, SURFACE);
        let dy = ty - (y + 45);
        w::field(lcd, DLG_X, DLG_W, y + EM_P0 + dy, y + EM_P1 + dy, y + EM_PB + dy, b"PTT again to transmit", const { &w::st(&BODY_B, AMBER, SURFACE, Align::Left) });
    }
    let left = app.radio.t0.wrapping_sub(app.now).min(EMERGENCY_MS);
    let s = left.div_ceil(1000);
    if app.dirty(2, Mix::new().h(&(left / 100)).get()) {
        let dy = bar_extra(if this.aprs { b"APRS frequency: data only".as_slice() } else { b"Emergency frequency" });
        parts::bar(lcd, DLG_X, y + EM_BAR + dy, DLG_W - EM_SW - 8, 6, left / 100, EMERGENCY_MS / 100, AMBER, SURFACE);
        let mut b = Buf::<8>::new();
        let _ = uwrite!(b, "{} s", s);
        w::field(lcd, DLG_X + DLG_W - EM_SW, EM_SW, y + EM_S0 + dy, y + EM_S1 + dy, y + EM_SB + dy, b.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
    }
}

/// A dialog (`screens::parts::dialog`) whose title takes its bar's two lines where it is longer than one.
fn dialog2(lcd: &mut impl Panel, y: i32, h: i32, title: &[u8], c: u16) {
    let extra = bar_extra(title);
    ferrite_ui::canvas::banded(lcd, 10, y, W - 20, h + extra, BG, |lcd| {
        parts::card(lcd, 10, y, W - 20, h + extra, c);
        lcd.fill_r(11, y + 1, W - 22, 24 + extra, 2, c);
        lcd.fill(11, y + 14, W - 22, 11 + extra, c);
        w::wrap(lcd, DLG_X + 4, DLG_W - 4, y + 2, y + 25 + extra, y + 19, BODY_STEP, title, &BODY_B, parts::title_ink(c), c);
    });
}

/// How much taller a dialog's bar is for a title on two lines.
fn bar_extra(title: &[u8]) -> i32 {
    if text4_width(title, &BODY_B) > DLG_W - 4 { BODY_STEP } else { 0 }
}

const TOP: i32 = w::SBAR_H + 3;
const CARD_H: i32 = 188;
/// The title bar's height and baseline; the head's row (top, bottom, baseline); the frequency's baseline; the chips'
/// top; the chips' places (x, width): the mode's ("NFM") and the tone's ("T 100.0").
const BAR_H: i32 = 22;
const BAR_B: i32 = 17;
const HEAD_Y: (i32, i32, i32) = (24, 44, 40);
const FREQ_B: i32 = 82;
const CHIP_Y: i32 = 86;
const MODE_SLOT: (i32, i32) = (15, 42);
const TONE_SLOT: (i32, i32) = (61, 82);
/// The card's lines under the chips (Mic, TOT, the supply on two), below the card's top, 18 px apart: the Mic line's
/// top, bottom, baseline and its segments' top; TOT's top, bottom, baseline and its bar's top; the supply line's top,
/// bottom, baseline.
const MIC_Y0: i32 = 110;
const MIC_Y1: i32 = 128;
const MIC_B: i32 = 125;
const MIC_SEG: i32 = 115;
const TOT_Y0: i32 = 128;
const TOT_Y1: i32 = 146;
const TOT_B: i32 = 143;
const TOT_BAR: i32 = 134;
const SUP_Y0: i32 = 146;
const SUP_Y1: i32 = 184;
const SUP_B: i32 = 161;
/// The right-hand fields (the mic, the timeout) grow left for the 16 px text.
const RX_EXTRA: i32 = 20;
const ROW_H: i32 = 22;
const GAP: i32 = 5;

/// Where slot `o` sits while slot `s` transmits: A, B, C keep their order (HOME-11) and the keyed slot's card
/// grows in its own place. HF mode's card is not a slot, so it goes on top with A, B, C below.
pub(crate) fn place(s: u8, o: u8) -> (i32, i32) {
    let h = |i: u8| if i == s { CARD_H } else { ROW_H };
    // HF mode's slot and a satellite's (no A-C place of their own): the card on top, the slots under it
    if o == HF_SLOT || o == s && s > HF_SLOT {
        return (TOP, CARD_H);
    }
    let top = if s >= HF_SLOT { TOP + CARD_H + GAP } else { TOP };
    (top + (0..o).map(|i| h(i) + GAP).sum::<i32>(), h(o))
}

// ---- Refused ----

/// The dialogs' text: its left edge and width (the dialog's card, 4 px in: "PTT again to transmit" is 210 px) and line
/// steps (the reason's, the extra's).
const DLG_X: i32 = 15;
const DLG_W: i32 = W - 30;
const DLG_STEP: (i32, i32) = (19, 19);
// The emergency prompt's card, its three lines, the "PTT again" line (top, bottom, baseline), the bar and the
// seconds (width, top, bottom, baseline), below the card's top.
const EM_Y: i32 = 62;
const EM_H: i32 = 150;
const EM_STEP: i32 = 19;
const EM_P0: i32 = 104;
const EM_P1: i32 = 124;
const EM_PB: i32 = 120;
const EM_BAR: i32 = 134;
const EM_SW: i32 = 40;
const EM_S0: i32 = 127;
const EM_S1: i32 = 145;
const EM_SB: i32 = 141;
