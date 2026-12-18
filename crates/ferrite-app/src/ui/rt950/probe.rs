//! The probe screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::probe::*;
use crate::screens::activity::{mmss, Hit, HITS};
use crate::screens::scan::ago;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::tone_text;
use crate::App;
use ferrite_ui::panel::Panel;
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
        ferrite_ui::canvas::banded(lcd, 0, 100, 240, 60, BG, |lcd| {
            if t != 0 {
                w::field(lcd, 8, 224, 102, 118, 114, b"Found", const { &w::st(&UI_12, SUB, BG, Align::Left) });
                lcd.text4_rows(8, 152, d.as_bytes(), &DIG_46, GREEN, BG, 118, 154);
                let x = 8 + text4_width(d.as_bytes(), &DIG_46) + 8;
                w::field(lcd, x, 232 - x, 138, 155, 151, kind.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            } else {
                w::field(lcd, 8, 224, 120, 140, 134, kind.as_bytes(), const { &w::st(&UI_12B, AMBER, BG, Align::Left) });
                w::field(lcd, 8, 224, 140, 156, 152, b"Listening for CTCSS and DCS", const { &w::st(&UI_12, SUB, BG, Align::Left) });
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
        w::field(lcd, 8, 224, 162, 180, 175, now.as_bytes(), &w::st(&UI_12, c, BG, Align::Left));
        lcd.fill(0, 184, 240, 1, LINE);
    }
    // Last hits only once two different tones were heard: one would repeat the result above.
    if app.radio.hits[1].what != 0 {
        hit_rows(app, lcd, 190, 6, |h, b| {
            let mut t = Buf::<16>::new();
            tone_text(h.what as u16, &mut t);
            b.set(t.as_bytes());
        });
    }
    if app.slot(this.slot).on_channel() && app.dirty(11, 1) {
        w::field(lcd, 8, 224, 266, 284, 279, b"On a channel: OK loads, # saves", const { &w::st(&UI_12, DIM, BG, Align::Left) });
    }
}

/// [`Counter`]'s drawing.
pub(super) fn render_counter(this: Counter, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (f, rssi, live) = this.shown(app, cx.live);
    if app.dirty(1, Mix::new().h(&this.hold).get()) {
        w::field(lcd, 8, 170, 22, 40, 35, b"Strongest nearby signal", const { &w::st(&UI_12, SUB, BG, Align::Left) });
        ferrite_ui::canvas::banded(lcd, 178, 22, 62, 18, BG, |lcd| {
            if this.hold {
                w::tag(lcd, 232, 23, b"HOLD", AMBER, BG);
            }
        });
    }
    // DISP-31: and whether it is live (white) or the last reading (grey): it stayed white once stale
    if app.dirty(2, Mix::new().h(&f).h(&(live || this.hold)).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 42, 240, 52, BG, |lcd| {
            if f == 0 {
                w::field(lcd, 8, 224, 56, 76, 70, b"Listening...", const { &w::st(&UI_12B, AMBER, BG, Align::Left) });
            } else {
                w::freq(lcd, 8, 232, 88, f, &DIG_46, &DIG_28, if live || this.hold { TEXT } else { SUB }, SUB, BG);
            }
        });
    }
    let lit = if f == 0 { 0 } else { w::meter_level(rssi) };
    // DISP-31: the level's text and colour as well as its bars (the text stayed "+30" over a "+20" reading)
    let st = if f == 0 { Buf::new() } else { w::s_text(rssi) };
    if app.dirty(3, Mix::new().h(&lit).h(&st).h(&live).get()) {
        w::meter(lcd, 8, 104, None, lit, if live { GREEN } else { DIM }, BG);
        w::field(lcd, 208, 24, 98, 116, 112, st.as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Right) });
    }
    if app.dirty(4, 1) {
        w::field(lcd, 8, 224, 122, 140, 135, b"Key the other radio close by.", const { &w::st(&UI_12, SUB, BG, Align::Left) });
        w::field(lcd, 8, 224, 140, 158, 153, b"Receive only: never transmits.", const { &w::st(&UI_12, DIM, BG, Align::Left) });
        lcd.fill(0, 164, 240, 1, LINE);
    }
    hit_rows(app, lcd, 170, 5, |h, b| b.set(w::freq3(h.what).as_bytes()));
}

/// The last-hits list at y: when, what (by `what`), level.
fn hit_rows(app: &mut App, lcd: &mut impl Panel, y: i32, region: usize, what: impl Fn(&Hit, &mut Buf<32>)) {
    if app.dirty(region, 1) {
        w::field(lcd, 8, 224, y, y + 16, y + 12, b"Last hits", const { &w::st(&UI_12B, SUB, BG, Align::Left) });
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
        let ry = y + 18 + 18 * i as i32;
        if app.dirty(region + 1 + i, Mix::new().h(&a).h(&t).h(&sig).get()) {
            w::field(lcd, 8, 52, ry, ry + 18, ry + 13, a.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            w::field(lcd, 60, 140, ry, ry + 18, ry + 13, t.as_bytes(), const { &w::st(&UI_12, TEXT, BG, Align::Left) });
            w::field(lcd, 200, 32, ry, ry + 18, ry + 13, sig.as_bytes(), const { &w::st(&UI_12B, GREEN, BG, Align::Right) });
        }
    }
}

