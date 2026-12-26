//! Transmitting's drawing on the RT-950 Pro (`ui-rt950`, the default UI): the transmit screen, the refused dialog and the emergency prompt; upstream's, moved here whole.

/// How many heads [`not_sent`] tries before it cuts the reason: "What not sent:", "What:", "Not sent:".
pub(super) const NOT_SENT_HEADS: usize = 3;

use crate::screens::transmit::*;
use crate::screens::activity::{mmss, txt};
use crate::screens::parts::{self, wrap};
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{band_name, mode_chip, tone_text};
use crate::App;
use ferrite_core::msg::SLOTS;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Transmit`]'s screen: the keyed slot's card, its mic and timeout bars, the other slots.
#[inline(never)]
pub(super) fn render_transmit(this: Transmit, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let live = cx.live;
    let s = this.slot;
    let hf = s == crate::screens::transmit::HF_SLOT;
    let secs = if app.radio.keyed.is_some() { app.now.wrapping_sub(app.radio.t0) / 1000 } else { 0 };
    let (y, h) = place(s, s);
    let remote = app.remote_keyed();
    if app.dirty(1, 1 + remote as u32) {
        parts::card(lcd, 6, y, 228, h, RED);
        lcd.fill_r(7, y + 1, 226, 20, 2, RED);
        lcd.fill(7, y + 12, 226, 9, RED);
        lcd.text4_rows(15, y + 15, b"TRANSMIT", &UI_12B, WHITE, RED, y + 2, y + 20);
        // LINK-20: keyed over the link, small beside the title.
        if remote {
            let x = 15 + text4_width(b"TRANSMIT", &UI_12B) + 8;
            lcd.text4_rows(x, y + 15, b"Remote", &UI_12, WHITE, RED, y + 2, y + 20);
        }
    }
    let mut t = Buf::<16>::new();
    mmss(secs, &mut t);
    if app.dirty(2, Mix::new().h(&t).get()) {
        w::field(lcd, 160, 66, y + 2, y + 20, y + 15, t.as_bytes(), const { &w::st(&UI_12B, WHITE, RED, Align::Right) });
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
            lcd.fill(15, y + 26, 14, 14, SURFACE);
        } else {
            w::badge(lcd, 15, y + 26, s, true, SURFACE);
        }
        w::field(lcd, 35, 110, y + 24, y + 42, y + 38, w::fit_name(head.as_bytes(), &UI_12, 108), const { &w::st(&UI_12, SUB, SURFACE, Align::Left) });
        w::field(lcd, 145, 80, y + 24, y + 42, y + 38, r.as_bytes(), const { &w::st(&UI_12, SUB, SURFACE, Align::Right) });
    }
    if app.dirty(4, Mix::new().h(&f).get()) {
        w::freq(lcd, 15, 226, y + 77, f, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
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
        let cy = y + 89;
        w::chip_slot(lcd, w::SLOT_MODE, cy, m.as_bytes(), TEXT, LINE, SURFACE);
        w::chip_slot(lcd, w::SLOT_TONE, cy, tone.as_bytes(), RED, RED, SURFACE);
        lcd.fill(w::SLOT_TONE.0 + w::SLOT_TONE.1, cy, 136 - w::SLOT_TONE.0 - w::SLOT_TONE.1, 17, SURFACE);
        lcd.fill(136, cy, 90, 17, SURFACE);
        let pwd = text4_width(pw.as_bytes(), &UI_12) + 10;
        w::chip_slot(lcd, (226 - pwd, pwd), cy, pw.as_bytes(), if pw.len() > 4 { AMBER } else { TEXT }, LINE, SURFACE);
    }
    // Mic level (TX-12): how hard you are modulating; amber near full deviation. No power or drive
    // readout: the radio cannot measure output, and drive only ever reads ~100%.
    // TX-12.4: with a speaker mic plugged in, which mic this key-up uses (the PTT pressed picks it, SND-12.7).
    let mine = live.tx.keyed && live.tx.slot == s;
    let mic = if mine { live.tx.mic } else { 0 };
    let src = if mine { live.tx.mic_src } else { ferrite_core::msg::MIC_SRC_NONE };
    if app.dirty(6, Mix::new().h(&mic).h(&src).get()) {
        w::field(lcd, 15, 40, y + 110, y + 127, y + 123, b"Mic", const { &w::st(&UI_12, SUB, SURFACE, Align::Left) });
        let lit = ((mic as u32 * MIC_SEGS as u32 + 50) / 100) as u8;
        parts::segs(lcd, 56, y + 115, MIC_SEGS, lit, 8, 10, 8, if mic >= 90 { AMBER } else { GREEN }, SURFACE);
        let which: &[u8] = match src {
            ferrite_core::msg::MIC_SRC_SPK => b"Spk mic",
            ferrite_core::msg::MIC_SRC_RADIO => b"Radio mic",
            _ => b"",
        };
        w::field(lcd, 156, 70, y + 110, y + 127, y + 123, which, const { &w::st(&UI_12, TEXT, SURFACE, Align::Right) });
    }
    // Timeout: the bar fills to the limit; amber from the pre-alert (TX-30).
    if app.dirty(7, Mix::new().h(&secs).get()) {
        w::field(lcd, 15, 40, y + 127, y + 144, y + 140, b"TOT", const { &w::st(&UI_12, SUB, SURFACE, Align::Left) });
        let limit = app.set.tx_timeout_s();
        let c = if secs + PREALERT_S >= limit { AMBER } else { SUB };
        parts::bar(lcd, 56, y + 132, 110, 6, secs, limit, c, SURFACE);
        let mut b = Buf::<16>::new();
        b.push(b"of ");
        mmss(limit, &mut b);
        w::field(lcd, 168, 58, y + 127, y + 144, y + 140, b.as_bytes(), const { &w::st(&UI_12, TEXT, SURFACE, Align::Right) });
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
            w::field(lcd, 15, 130, y + 144, y + 161, y + 157, DRY_NOTE, const { &w::st(&UI_12B, AMBER, SURFACE, Align::Left) });
            w::field(lcd, 145, 81, y + 144, y + 161, y + 157, b.as_bytes(), &w::st(&UI_12, c, SURFACE, Align::Right));
        } else {
            let _ = uwrite!(b, "Battery under load {}.{} V", mv / 1000, mv % 1000 / 100);
            w::field(lcd, 15, 211, y + 144, y + 161, y + 157, b.as_bytes(), &w::st(&UI_12, c, SURFACE, Align::Left));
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
    if app.dirty(9, key.get()) {
        for o in (0..SLOTS as u8).filter(|&o| o != s) {
            let (by, bh) = place(s, o);
            ferrite_ui::canvas::banded(lcd, 6, by, 228, bh, BG, |lcd| {
                lcd.frame_r(6, by, 228, bh, 3, LINE);
                let ry = by + 3;
                w::badge(lcd, 12, ry + 2, o, false, BG);
                let t = row(app, o);
                // a long channel name cut on purpose, to the room the state leaves
                w::field(lcd, 32, 152, ry, ry + 17, ry + 13, w::fit_name(t.as_bytes(), &UI_12, 152), const { &w::st(&UI_12, DIM, BG, Align::Left) });
                let watched = app.watch_mask() & 1 << o != 0;
                let st: &[u8] = if watched { b"paused" } else { b"off" };
                w::field(lcd, 184, 44, ry, ry + 17, ry + 13, st, const { &w::st(&UI_12, DIM, BG, Align::Right) });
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
    lcd.fill(0, w::SBAR_H, 240, w::HINT_Y - w::SBAR_H, BG);
    // The dialog sized to its text: title, the reason, what fixes it, the path.
    let n = parts::lines(a.as_bytes(), &UI_12, 204, 4);
    let m = parts::lines(more, &UI_12, 204, 2);
    let fixes = fx.is_some();
    let h = 38 + 17 * n + if m > 0 { 15 * m + 4 } else { 0 } + if fixes { 30 } else { 0 };
    let y = 150 - h / 2;
    parts::dialog(lcd, y, h, b"Can't transmit", RED);
    wrap(lcd, 19, 204, y + 45, 17, n, a.as_bytes(), &UI_12, TEXT, SURFACE);
    let mut ty = y + 45 + 17 * n + 4;
    if m > 0 {
        wrap(lcd, 19, 204, ty, 15, m, more, &UI_12, SUB, SURFACE);
        ty += 15 * m - 8;
    }
    if fixes {
        let wd = parts::path_chip(lcd, 19, ty, path.as_bytes(), SURFACE);
        lcd.text4_rows(19 + wd + 6, ty + 13, name.as_bytes(), &UI_12, TEXT, SURFACE, ty, ty + 18);
    }
}

/// [`Emergency`]'s prompt: PTT again within the time sends it.
pub(super) fn render_emergency(this: Emergency, app: &mut App, lcd: &mut impl Panel) {
    let (y, h) = (80, 120);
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
        wrap(lcd, 19, 204, y + 45, 17, 2, a.as_bytes(), &UI_12, TEXT, SURFACE);
        w::field(lcd, 19, 204, y + 70, y + 92, y + 86, b"PTT again to transmit", const { &w::st(&UI_12B, AMBER, SURFACE, Align::Left) });
    }
    let left = app.radio.t0.wrapping_sub(app.now).min(EMERGENCY_MS);
    let s = left.div_ceil(1000);
    if app.dirty(2, Mix::new().h(&(left / 100)).get()) {
        parts::bar(lcd, 19, y + 100, 170, 6, left / 100, EMERGENCY_MS / 100, AMBER, SURFACE);
        let mut b = Buf::<8>::new();
        let _ = uwrite!(b, "{} s", s);
        w::field(lcd, 192, 30, y + 95, y + 111, y + 107, b.as_bytes(), const { &w::st(&UI_12, SUB, SURFACE, Align::Right) });
    }
}

const TOP: i32 = 25;
const CARD_H: i32 = 164;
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
