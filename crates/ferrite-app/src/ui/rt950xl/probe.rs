//! Tone search's and the frequency counter's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's pages in the 16 px

use crate::screens::probe::*;
use crate::screens::activity::HITS;
use crate::screens::scan::ago;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::fonts::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// ("Strongest nearby signal" is 230 px at this size.)
const HEAD: &[u8] = b"Strongest signal";
/// The last hits' regions start here.
const REGION: usize = 6;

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
        ferrite_ui::canvas::banded(lcd, 0, w::SBAR_H, W, 22, BG, |lcd| {
            let (y, mut x) = (w::SBAR_H, 8);
            if !this.count {
                w::badge(lcd, 8, y + 2, this.slot, true, BG);
                x = 28;
            }
            let r = W - if this.hold { 68 } else { 8 };
            w::field(lcd, x, r - x, y, y + 21, y + 16, w::fit_name(head.as_bytes(), &BODY, r - x), const { &w::st(&BODY, SUB, BG, Align::Left) });
            if this.hold {
                w::tag(lcd, W - 8, y, b"HOLD", AMBER, BG);
            }
        });
    }
    // DISP-31: and whether it is live (white) or the last reading (grey): it stayed white once stale
    let bright = sh.now || this.hold || this.ask_tx || !this.count;
    if app.dirty(2, Mix::new().h(&sh.f).h(&bright).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 44, W, 48, BG, |lcd| {
            if sh.f == 0 {
                w::field(lcd, 8, W - 16, 56, 78, 72, b"Listening...", const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
            } else {
                w::freq(lcd, 8, W - 8, 88, sh.f, &DIG_46, &DIG_28, if bright { TEXT } else { SUB }, SUB, BG);
            }
        });
    }
    // DISP-31: the level's text and colour as well as its bars (the text stayed "+30" over a "+20" reading)
    let (lit, st) = if sh.f == 0 { (0, Buf::new()) } else { (w::meter_level(sh.rssi), w::s_text(sh.rssi)) };
    if app.dirty(3, Mix::new().h(&lit).h(&st).h(&sh.now).get()) {
        // 6 px segments (160 px), the reading beside them (DISP-25: the full-width meter ran under its field)
        w::meter_peak_sized(lcd, 8, 100, 6, None, (lit, 0), if sh.now { GREEN } else { DIM }, BG);
        w::field(lcd, W - 8 - 56, 56, 92, 114, 109, st.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Right) });
    }
    // TSRCH-2, TSRCH-18: the tone, or what is going on
    let t = tone_lines(this, app, &sh);
    if app.dirty(4, Mix::new().h(&t.d).h(&t.kind).h(&t.a).h(&t.b).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 116, W, 60, BG, |lcd| {
            if !t.d.is_empty() {
                lcd.text4_rows(8, 158, t.d.as_bytes(), &DIG_46, GREEN, BG, 118, 164);
                let x = 8 + text4_width(t.d.as_bytes(), &DIG_46) + 8;
                w::field(lcd, x, W - 8 - x, 138, 160, 156, t.kind.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
                return;
            }
            let a = if t.kind.is_empty() { t.a } else { t.kind.as_bytes() };
            w::field(lcd, 8, W - 16, 116, 136, 132, a, const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
            w::wrap(lcd, 8, W - 16, 136, 176, 136 + BODY_ASC, BODY_STEP, t.b, &BODY, SUB, BG);
        });
    }
    let under = under_line(this, app, cx.live);
    if app.dirty(5, Mix::new().h(&under).get()) {
        let c = if this.ask_tx { AMBER } else { SUB };
        // (the question on two lines at its sentence: "RX set." over "Set the TX tone too?")
        let n = under.as_bytes();
        // (and the slot's tones at their dot: RX over TX)
        let (l1, l2) = match n.windows(2).position(|p| p == if this.ask_tx { *b". " } else { [0xc2, 0xb7] }) {
            Some(i) if this.ask_tx => (&n[..i + 1], &n[i + 2..]),
            Some(i) => (&n[..i], n[i + 2..].trim_ascii_start()),
            _ => crate::screens::xl::two_lines(n, &BODY, W - 16),
        };
        ferrite_ui::canvas::banded(lcd, 0, 176, W, 40, BG, |lcd| {
            lcd.text4_rows(8, 176 + BODY_ASC, l1, &BODY, c, BG, 176, 196);
            lcd.text4_rows(8, 176 + BODY_ASC + BODY_STEP, w::fit(l2, &BODY, W - 16), &BODY, c, BG, 196, 216);
        });
        lcd.fill(0, 216, W, 1, LINE);
    }
    if lists(this, app) {
        hit_rows(this, app, lcd, 218);
    }
}

/// The last-hits list at y: when, what, level.
fn hit_rows(this: Probe, app: &mut App, lcd: &mut impl Panel, y: i32) {
    if app.dirty(REGION, 1) {
        w::field(lcd, 8, W - 16, y, y + 20, y + 16, b"Last hits", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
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
        let ry = y + 20 + 18 * i as i32;
        if app.dirty(REGION + 1 + i, Mix::new().h(&a).h(&t).h(&sig).get()) {
            w::field(lcd, 8, 62, ry, ry + 18, ry + 15, a.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            w::field(lcd, 70, 110, ry, ry + 18, ry + 15, t.as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Left) });
            w::field(lcd, 180, W - 8 - 180, ry, ry + 18, ry + 15, sig.as_bytes(), const { &w::st(&BODY_B, GREEN, BG, Align::Right) });
        }
    }
}

