//! The probe screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::probe::*;
use crate::screens::activity::HITS;
use crate::screens::scan::ago;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::fonts::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const HEAD: &[u8] = b"Strongest nearby signal";
/// The last hits' regions start here.
const REGION: usize = 6;
/// The S reading grows left for the RM-08's 16 px "+30".
const ST_EXTRA: i32 = if LARGE { 10 } else { 0 };
/// Landscape: the last hits' column, at the right; the tone and the line under it are left of it.
const HITS_X: i32 = W - 150;
const LEFT: i32 = if W > H { HITS_X - 8 } else { W };

/// [`Probe`]'s drawing: whose signal, its frequency and level, its tone, a line under it, the last hits.
pub(super) fn render_probe(this: Probe, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let sh = this.shown(app, cx.live);
    let mut head = Buf::<32>::new();
    if this.count {
        head.set(HEAD);
    } else {
        app.head_text(this.slot, cx.live, cx.store, &mut head);
    }
    if app.dirty(1, Mix::new().h(&head).h(&this.hold).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 22 + w::TOP_DY, W, w::TAG_H, BG, |lcd| {
            let (y, mut x) = (22 + w::TOP_DY, 8);
            if !this.count {
                w::badge(lcd, 8, y + 2, this.slot, true, BG);
                x = 28;
            }
            let r = W - if this.hold { 62 } else { 8 };
            w::field(lcd, x, r - x, y, y + 18, y + 13, w::fit(head.as_bytes(), &BODY, r - x), const { &w::st(&BODY, SUB, BG, Align::Left) });
            if this.hold {
                w::tag(lcd, W - 8, y, b"HOLD", AMBER, BG);
            }
        });
    }
    // DISP-31: and whether it is live (white) or the last reading (grey): it stayed white once stale
    let bright = sh.now || this.hold || this.ask_tx || !this.count;
    if app.dirty(2, Mix::new().h(&sh.f).h(&bright).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 42 + w::TOP_DY, W, 52 - w::TOP_DY, BG, |lcd| {
            if sh.f == 0 {
                w::field(lcd, 8, W - 16, 56, 76, 70, b"Listening...", const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
            } else {
                w::freq(lcd, 8, W - 8, 88, sh.f, &DIG_46, &DIG_28, if bright { TEXT } else { SUB }, SUB, BG);
            }
        });
    }
    // DISP-31: the level's text and colour as well as its bars (the text stayed "+30" over a "+20" reading)
    let (lit, st) = if sh.f == 0 { (0, Buf::new()) } else { (w::meter_level(sh.rssi), w::s_text(sh.rssi)) };
    if app.dirty(3, Mix::new().h(&lit).h(&st).h(&sh.now).get()) {
        w::meter(lcd, 8, 104, None, lit, if sh.now { GREEN } else { DIM }, BG);
        w::field(lcd, W - 32 - ST_EXTRA, 24 + ST_EXTRA, 98, 116 + 2 * LARGE as i32, 112 + 2 * LARGE as i32, st.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Right) });
    }
    // TSRCH-2, TSRCH-18: the tone, or what is going on
    let t = tone_lines(this, app, &sh);
    if app.dirty(4, Mix::new().h(&t.d).h(&t.kind).h(&t.a).h(&t.b).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 121, LEFT, 47, BG, |lcd| {
            if !t.d.is_empty() {
                let kind = t.kind.as_bytes();
                if const { W > H } {
                    // landscape: the kind under a smaller tone, in the left column
                    lcd.text4_rows(8, 144, t.d.as_bytes(), &DIG_28, GREEN, BG, 122, 148);
                    w::field(lcd, 8, LEFT - 16, 148, 168, 148 + BODY_ASC, kind, const { &w::st(&BODY, SUB, BG, Align::Left) });
                } else {
                    lcd.text4_rows(8, 162, t.d.as_bytes(), &DIG_46, GREEN, BG, 122, 166);
                    let x = 8 + text4_width(t.d.as_bytes(), &DIG_46) + 8;
                    w::field(lcd, x, LEFT - 8 - x, 148, 165, 161, kind, const { &w::st(&BODY, SUB, BG, Align::Left) });
                }
                return;
            }
            let a = if t.kind.is_empty() { t.a } else { t.kind.as_bytes() };
            w::wrap(lcd, 8, LEFT - 12, 122, 168, 122 + BODY_ASC, BODY_STEP, a, &BODY_B, AMBER, BG);
            if const { W <= H } {
                w::field(lcd, 8, LEFT - 16, 142, 160, 155, t.b, const { &w::st(&BODY, SUB, BG, Align::Left) });
            }
        });
    }
    let under = under_line(this, app, cx.live);
    if app.dirty(5, Mix::new().h(&under).get()) {
        let c = if this.ask_tx { AMBER } else { SUB };
        if const { W > H } {
            // landscape: left of the last hits, on two lines
            ferrite_ui::canvas::banded(lcd, 0, 168, LEFT, w::HINT_Y - 170, BG, |lcd| {
                w::wrap(lcd, 8, LEFT - 12, 168, w::HINT_Y - 2, 168 + BODY_ASC, BODY_STEP, under.as_bytes(), &BODY, c, BG);
            });
            lcd.fill(0, 120, W, 1, LINE);
        } else {
            w::field(lcd, 8, W - 16, 169, 187, 182, under.as_bytes(), &w::st(&BODY, c, BG, Align::Left));
            lcd.fill(0, 188, W, 1, LINE);
        }
    }
    if lists(this, app) {
        hit_rows(this, app, lcd, if const { W > H } { 124 } else { 192 });
    }
}

/// The last-hits list at y: when, what, level.
fn hit_rows(this: Probe, app: &mut App, lcd: &mut impl Panel, y: i32) {
    // landscape: a column at the right; the RT-950: from x 8
    let hx = if const { W > H } { HITS_X } else { 8 };
    if app.dirty(REGION, 1) {
        w::field(lcd, hx, W - 8 - hx, y, y + 16 + 3 * LARGE as i32, y + 12 + 3 * LARGE as i32, b"Last hits", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
    }
    for i in 0..HITS {
        let hit = app.radio.hits[i];
        let (mut a, mut t, mut sig) = (Buf::<16>::new(), Buf::<32>::new(), Buf::<4>::new());
        if hit.what != 0 {
            ago(hit.age_ms(app.now), &mut a);
            hit_text(this, &hit, &mut t);
            sig = w::s_text(hit.rssi());
        } else if i == 0 {
            t.set(b"None yet");
        }
        // (the RM-08's 16 px rows: on the left column's lines)
        const RH: i32 = if LARGE { 19 } else { 18 };
        let ry = y + RH + RH * i as i32 + LARGE as i32;
        if app.dirty(REGION + 1 + i, Mix::new().h(&a).h(&t).h(&sig).get()) {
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
