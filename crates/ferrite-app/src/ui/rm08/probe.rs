//! The probe screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::probe::*;
use crate::screens::activity::{mmss, Hit, HITS};
use crate::screens::scan::ago;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::tone_text;
use crate::App;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`ToneSearch`]'s drawing.
pub(super) fn render_tone_search(this: ToneSearch, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    slot_card(app, lcd, cx.live, cx.store, this.slot);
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
        // landscape: left of the last hits
        const RW: i32 = if const { W > H } { LEFT_W + 8 } else { W };
        ferrite_ui::canvas::banded(lcd, 0, 100, RW, 60, BG, |lcd| {
            if t != 0 {
                if LARGE {
                    return found_large(lcd, RW, &d, &kind);
                }
                w::field(lcd, 8, RW - 16, 102, 118, 114, b"Found", const { &w::st(&BODY, SUB, BG, Align::Left) });
                lcd.text4_rows(8, 152, d.as_bytes(), &DIG_46, GREEN, BG, 118, 154);
                let x = 8 + text4_width(d.as_bytes(), &DIG_46) + 8;
                w::field(lcd, x, RW - 8 - x, 138, 155, 151, kind.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            } else {
                w::field(lcd, 8, RW - 16, 120, 140, 134, kind.as_bytes(), const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
                // (the RM-08's 16 px: "Listening for tones")
                let l: &[u8] = if LARGE { b"Listening" } else { b"Listening for CTCSS and DCS" };
                w::field(lcd, 8, RW - 16, 140, 156 + 2 * LARGE as i32, 152 + 2 * LARGE as i32, l, const { &w::st(&BODY, SUB, BG, Align::Left) });
            }
        });
    }
    // The slot's tones now; while asking, the question.
    let c = *app.slot(this.slot).cfg();
    let (mut rx, mut tx) = (Buf::<16>::new(), Buf::<16>::new());
    tone_text(c.rx_tone, &mut rx);
    tone_text(c.tx_tone, &mut tx);
    let mut now = Buf::<40>::new();
    if this.ask_tx {
        now.set(b"RX set. Set the TX tone too?"); // 224 px: 32 characters
    } else {
        let _ = uwrite!(now, "Now: RX {} \u{b7} TX {}", or_none(&rx), or_none(&tx));
    }
    if app.dirty(5, Mix::new().h(&now).get()) {
        let c = if this.ask_tx { AMBER } else { SUB };
        // landscape: across the screen under the result and the hits
        const NY: i32 = if const { W > H } { 172 } else { 162 };
        w::field(lcd, 8, W - 16, NY, NY + 18, NY + 13, now.as_bytes(), &w::st(&BODY, c, BG, Align::Left));
        lcd.fill(0, NY + 22, W, 1, LINE);
    }
    // Last hits only once two different tones were heard: one would repeat the result above.
    if app.radio.hits[1].what != 0 {
        hit_rows(app, lcd, if const { W > H } { 100 } else { 190 }, 6, |h, b| {
            let mut t = Buf::<16>::new();
            tone_text(h.what as u16, &mut t);
            b.set(t.as_bytes());
        });
    }
    if app.slot(this.slot).on_channel() && app.dirty(11, 1) {
        // landscape: across the screen under the result and the hits
        const Y: i32 = if const { W > H } { 196 } else { 266 };
        w::field(lcd, 8, W - 16, Y, Y + 18, Y + 13, by_radio!(b"On a channel: OK loads, # saves", rm08 = b"Push or MENU loads, # saves"), const { &w::st(&BODY, DIM, BG, Align::Left) });
    }
}

/// [`Counter`]'s drawing.
pub(super) fn render_counter(this: Counter, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (f, rssi, live) = this.shown(app, cx.live);
    if app.dirty(1, Mix::new().h(&this.hold).get()) {
        w::field(lcd, 8, W - 70, 22 + w::TOP_DY, 40 + w::TOP_DY, 35 + w::TOP_DY, b"Strongest nearby signal", const { &w::st(&BODY, SUB, BG, Align::Left) });
        ferrite_ui::canvas::banded(lcd, W - 62, 22 + w::TOP_DY, 62, 18, BG, |lcd| {
            if this.hold {
                w::tag(lcd, W - 8, 23 + w::TOP_DY, b"HOLD", AMBER, BG);
            }
        });
    }
    // DISP-31: and whether it is live (white) or the last reading (grey): it stayed white once stale
    if app.dirty(2, Mix::new().h(&f).h(&(live || this.hold)).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 42 + w::TOP_DY, W, 52 - w::TOP_DY, BG, |lcd| {
            if f == 0 {
                w::field(lcd, 8, W - 16, 56, 76, 70, b"Listening...", const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
            } else {
                w::freq(lcd, 8, W - 8, 88, f, &DIG_46, &DIG_28, if live || this.hold { TEXT } else { SUB }, SUB, BG);
            }
        });
    }
    let lit = if f == 0 { 0 } else { w::meter_level(rssi) };
    // DISP-31: the level's text and colour as well as its bars (the text stayed "+30" over a "+20" reading)
    let st = if f == 0 { Buf::new() } else { w::s_text(rssi) };
    if app.dirty(3, Mix::new().h(&lit).h(&st).h(&live).get()) {
        w::meter(lcd, 8, 104, None, lit, if live { GREEN } else { DIM }, BG);
        w::field(lcd, W - 32 - ST_EXTRA, 24 + ST_EXTRA, 98, 116 + 2 * LARGE as i32, 112 + 2 * LARGE as i32, st.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Right) });
    }
    if app.dirty(4, 1) {
        let (key, rx): (&[u8], &[u8]) = (b"Key the other radio close by.", b"Receive only: never transmits.");
        if const { W > H } {
            // landscape: the notes wrapped left of the last hits
            lcd.fill(0, 120, W, 1, LINE);
            ferrite_ui::canvas::banded(lcd, 0, 121, COUNT_X - 8, w::HINT_Y - 123, BG, |lcd| {
                if LARGE {
                    // (the RM-08's 16 px: the first note alone; the RM-08 counts, it never transmits here)
                    w::wrap(lcd, 8, COUNT_X - 20, 124, w::HINT_Y - 2, 124 + BODY_ASC, BODY_STEP, key, &BODY, SUB, BG);
                    return;
                }
                let n = w::wrap(lcd, 8, COUNT_X - 20, 124, 190, 138, 15, key, &BODY, SUB, BG);
                w::wrap(lcd, 8, COUNT_X - 20, 128 + 15 * n, w::HINT_Y - 2, 142 + 15 * n, 15, rx, &BODY, DIM, BG);
            });
        } else {
            w::field(lcd, 8, W - 16, 122, 140, 135, key, const { &w::st(&BODY, SUB, BG, Align::Left) });
            w::field(lcd, 8, W - 16, 140, 158, 153, rx, const { &w::st(&BODY, DIM, BG, Align::Left) });
            lcd.fill(0, 164, W, 1, LINE);
        }
    }
    hit_rows(app, lcd, if const { W > H } { 124 } else { 170 }, COUNTER_HITS, |h, b| b.set(w::freq3(h.what).as_bytes()));
}

/// The last-hits list at y: when, what (by `what`), level.
fn hit_rows(app: &mut App, lcd: &mut impl Panel, y: i32, region: usize, what: impl Fn(&Hit, &mut Buf<32>)) {
    // landscape: a column at the right (the counter's wider: its hits are frequencies); the RT-950: from x 8
    let hx = if const { W > H } { if region == COUNTER_HITS { COUNT_X } else { HITS_X } } else { 8 };
    if app.dirty(region, 1) {
        w::field(lcd, hx, W - 8 - hx, y, y + 16 + 3 * LARGE as i32, y + 12 + 3 * LARGE as i32, b"Last hits", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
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
        // (the RM-08's 16 px rows: 20 apart)
        const RH: i32 = if LARGE { 20 } else { 18 };
        let ry = y + RH + RH * i as i32;
        if app.dirty(region + 1 + i, Mix::new().h(&a).h(&t).h(&sig).get()) {
            // landscape: the column has room for what and the level only
            let tx = if const { W > H } { hx } else { 60 };
            if const { W <= H } {
                w::field(lcd, 8, 52, ry, ry + 18, ry + 13, a.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            }
            w::field(lcd, tx, W - 40 - tx, ry, ry + RH, ry + RH - 5, t.as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Left) });
            w::field(lcd, W - 40, 32, ry, ry + RH, ry + RH - 5, sig.as_bytes(), const { &w::st(&BODY_B, GREEN, BG, Align::Right) });
        }
    }
}

/// The counter's S reading grows left for the RM-08's 16 px "+30".
const ST_EXTRA: i32 = if LARGE { 10 } else { 0 };

/// Landscape: the columns for the last hits, at the right; the tone search's result is left of them.
pub(crate) const HITS_X: i32 = if LARGE { W - 110 } else { W - 104 };

/// The counter's hit regions start here (the tone search's at 6).
const COUNTER_HITS: usize = 5;

/// The counter's hits are frequencies: a wider column.
const COUNT_X: i32 = W - 150;

const LEFT_W: i32 = HITS_X - 16;

/// The tone search's result on the RM-08 (16 px): "Found" with the kind beside it, the tone large under them.
#[inline(always)]
fn found_large(lcd: &mut impl Panel, rw: i32, d: &Buf<16>, kind: &Buf<16>) {
    // "Found" where the kind fits beside it, else the kind alone (the green tone under it says it was found)
    let both = 8 + 50 + 10 + text4_width(kind.as_bytes(), &BODY) <= rw - 8;
    let kx = if both { 8 + w::field(lcd, 8, 60, 100, 120, 116, b"Found", const { &w::st(&BODY, SUB, BG, Align::Left) }) + 10 } else { 8 };
    w::field(lcd, kx, rw - 8 - kx, 100, 120, 116, kind.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
    lcd.text4_rows(8, 156, d.as_bytes(), &DIG_46, GREEN, BG, 120, 158);
}
