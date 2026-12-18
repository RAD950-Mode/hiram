//! Tone search's and the frequency counter's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's pages in the 16 px
//! text, their long lines on two (the question, the notes, the counter's heading), tone search's slot card one row
//! shorter (the frequency at 28 px) to make the room.

use crate::screens::probe::*;
use crate::screens::activity::{mmss, Hit, HITS};
use crate::screens::scan::ago;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::tone_text;
use crate::App;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`ToneSearch`]'s drawing.
pub(super) fn render_tone_search(this: ToneSearch, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    xl_slot_card(app, lcd, cx.live, cx.store, this.slot);
    // The result, or "searching" and the time (TSRCH-2).
    let t = this.shown(app, cx.live);
    let secs = app.now.wrapping_sub(app.radio.t0) / 1000;
    let (mut d, mut kind) = (Buf::<16>::new(), Buf::<16>::new());
    if t != 0 {
        tone_parts(t, &mut d, &mut kind);
    } else {
        kind.set(b"Searching ");
        let mut m = Buf::<16>::new();
        mmss(secs, &mut m);
        kind.push(m.as_bytes());
    }
    if app.dirty(4, Mix::new().h(&d).h(&kind).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 78, W, 62, BG, |lcd| {
            if t != 0 {
                w::field(lcd, 8, W - 16, 78, 98, 94, b"Found", const { &w::st(&BODY, SUB, BG, Align::Left) });
                lcd.text4_rows(8, 136, d.as_bytes(), &DIG_46, GREEN, BG, 98, 138);
                let x = 8 + text4_width(d.as_bytes(), &DIG_46) + 8;
                w::field(lcd, x, W - 8 - x, 116, 138, 134, kind.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            } else {
                w::field(lcd, 8, W - 16, 80, 100, 96, kind.as_bytes(), const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
                w::wrap(lcd, 8, W - 16, 100, 140, 100 + BODY_ASC, BODY_STEP, b"Listening for CTCSS and DCS", &BODY, SUB, BG);
            }
        });
    }
    // The slot's tones now; while asking, the question (on two lines where it needs them).
    let c = *app.slot(this.slot).cfg();
    let (mut rx, mut tx) = (Buf::<16>::new(), Buf::<16>::new());
    tone_text(c.rx_tone, &mut rx);
    tone_text(c.tx_tone, &mut tx);
    let mut now = Buf::<40>::new();
    if this.ask_tx {
        now.set(b"RX set. Set the TX tone too?");
    } else {
        let _ = uwrite!(now, "Now: RX {} \u{b7} TX {}", or_none(&rx), or_none(&tx));
    }
    if app.dirty(5, Mix::new().h(&now).get()) {
        let c = if this.ask_tx { AMBER } else { SUB };
        lcd.fill(0, 140, W, 40, BG);
        // (the question on two lines at its sentence: "RX set." over "Set the TX tone too?")
        let n = now.as_bytes();
        let (l1, l2) = match n.windows(2).position(|p| p == b". ") {
            Some(i) if this.ask_tx => (&n[..i + 1], &n[i + 2..]),
            _ => crate::screens::xl::two_lines(n, &BODY, W - 16),
        };
        lcd.text4_rows(8, 140 + BODY_ASC, l1, &BODY, c, BG, 140, 160);
        lcd.text4_rows(8, 140 + BODY_ASC + BODY_STEP, w::fit(l2, &BODY, W - 16), &BODY, c, BG, 160, 180);
        lcd.fill(0, 180, W, 1, LINE);
    }
    let on_ch = app.slot(this.slot).on_channel();
    if on_ch && app.dirty(11, 1) {
        w::wrap(lcd, 8, W - 16, 182, 220, 182 + BODY_ASC, BODY_STEP, b"On a channel: OK loads, # saves", &BODY, DIM, BG);
    }
    // Last hits only once two different tones were heard: one would repeat the result above (under the channel's note).
    if app.radio.hits[1].what != 0 {
        hit_rows(app, lcd, if on_ch { 222 } else { 184 }, 6, |h, b| {
            let mut t = Buf::<16>::new();
            tone_text(h.what as u16, &mut t);
            b.set(t.as_bytes());
        });
    }
}

/// Tone search's slot card: the RT-950's (`screens::probe::slot_card`) with the frequency in the 28 px digits beside
/// nothing, one 16 px row under the header.
fn xl_slot_card(app: &mut App, lcd: &mut impl Panel, live: &ferrite_core::msg::LiveAll, store: &impl ChannelStore, s: u8) {
    let lv = live.slots[s as usize];
    let mut head = Buf::<32>::new();
    app.head_text(s, live, store, &mut head);
    let st = w::s_text(lv.rssi);
    let (y, h) = (w::SBAR_H + 2, 50);
    if app.dirty(1, 1) {
        lcd.fill(6, y, W - 12, h, BG);
        lcd.fill_r(6, y, W - 12, h, 3, SURFACE);
        lcd.frame_r(6, y, W - 12, h, 3, BLUE);
    }
    if app.dirty(2, Mix::new().h(&head).h(&st).h(&lv.squelch_open).get()) {
        w::badge(lcd, 12, y + 3, s, true, SURFACE);
        w::field(lcd, 32, W - 100, y + 1, y + 21, y + 17, w::fit(head.as_bytes(), &BODY, W - 100), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        let c = if lv.squelch_open { GREEN } else { DIM };
        w::field(lcd, W - 66, 52, y + 1, y + 21, y + 17, st.as_bytes(), &w::st(&BODY_B, c, SURFACE, Align::Right));
    }
    let f = app.slot(s).freq();
    if app.dirty(3, Mix::new().h(&f).get()) {
        w::freq(lcd, 15, W - 14, y + 46, f, &DIG_28, &DIG_17, TEXT, SUB, SURFACE);
    }
}

/// [`Counter`]'s drawing.
pub(super) fn render_counter(this: Counter, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (f, rssi, live) = this.shown(app, cx.live);
    if app.dirty(1, Mix::new().h(&this.hold).get()) {
        // (on two lines beside the hold's tag: "Strongest nearby signal" is 230 px)
        w::wrap(lcd, 8, W - 76, w::SBAR_H, 62, w::SBAR_H + 17, BODY_STEP, b"Strongest nearby signal", &BODY, SUB, BG);
        ferrite_ui::canvas::banded(lcd, W - 68, w::SBAR_H, 68, 21, BG, |lcd| {
            if this.hold {
                w::tag(lcd, W - 8, w::SBAR_H, b"HOLD", AMBER, BG);
            }
        });
    }
    // DISP-31: and whether it is live (white) or the last reading (grey): it stayed white once stale
    if app.dirty(2, Mix::new().h(&f).h(&(live || this.hold)).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 62, W, 48, BG, |lcd| {
            if f == 0 {
                w::field(lcd, 8, W - 16, 74, 96, 90, b"Listening...", const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
            } else {
                w::freq(lcd, 8, W - 8, 106, f, &DIG_46, &DIG_28, if live || this.hold { TEXT } else { SUB }, SUB, BG);
            }
        });
    }
    let lit = if f == 0 { 0 } else { w::meter_level(rssi) };
    // DISP-31: the level's text and colour as well as its bars (the text stayed "+30" over a "+20" reading)
    let st = if f == 0 { Buf::new() } else { w::s_text(rssi) };
    if app.dirty(3, Mix::new().h(&lit).h(&st).h(&live).get()) {
        // 6 px segments (160 px), the reading beside them (DISP-25: the full-width meter ran under its field)
        w::meter_peak_sized(lcd, 8, 118, 6, None, (lit, 0), if live { GREEN } else { DIM }, BG);
        w::field(lcd, W - 8 - 56, 56, 110, 132, 127, st.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Right) });
    }
    if app.dirty(4, 1) {
        // two lines each
        let n = w::wrap(lcd, 8, W - 16, 134, 172, 134 + BODY_ASC, BODY_STEP, b"Key the other radio close by.", &BODY, SUB, BG);
        let y = 134 + n * BODY_STEP;
        w::wrap(lcd, 8, W - 16, y, y + 2 * BODY_STEP, y + BODY_ASC, BODY_STEP, b"Receive only: never transmits.", &BODY, DIM, BG);
        lcd.fill(0, 212, W, 1, LINE);
    }
    hit_rows(app, lcd, 214, 5, |h, b| b.set(w::freq3(h.what).as_bytes()));
}

/// The last-hits list at y: when, what (by `what`), level.
fn hit_rows(app: &mut App, lcd: &mut impl Panel, y: i32, region: usize, what: impl Fn(&Hit, &mut Buf<32>)) {
    if app.dirty(region, 1) {
        w::field(lcd, 8, W - 16, y, y + 20, y + 16, b"Last hits", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
    }
    for i in 0..HITS {
        let hit = app.radio.hits[i];
        let (mut a, mut t, mut sig) = (Buf::<16>::new(), Buf::<32>::new(), Buf::<4>::new());
        if hit.what != 0 {
            ago(hit.age_ms(app.now), &mut a);
            what(&hit, &mut t);
            sig = w::s_text(hit.rssi());
        } else if i == 0 {
            t.set(b"None yet");
        }
        let ry = y + 20 + 18 * i as i32;
        if app.dirty(region + 1 + i, Mix::new().h(&a).h(&t).h(&sig).get()) {
            w::field(lcd, 8, 62, ry, ry + 18, ry + 15, a.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            w::field(lcd, 70, 110, ry, ry + 18, ry + 15, t.as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Left) });
            w::field(lcd, 180, W - 8 - 180, ry, ry + 18, ry + 15, sig.as_bytes(), const { &w::st(&BODY_B, GREEN, BG, Align::Right) });
        }
    }
}

