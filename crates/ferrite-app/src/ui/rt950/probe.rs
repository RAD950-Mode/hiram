//! The probe screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): the frequency counter and tone search.

use crate::screens::probe::*;
use crate::screens::activity::HITS;
use crate::screens::scan::ago;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const HEAD: &[u8] = b"Strongest nearby signal";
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
        ferrite_ui::canvas::banded(lcd, 0, 22, 240, 20, BG, |lcd| {
            let mut x = 8;
            if !this.count {
                w::badge(lcd, 8, 25, this.slot, true, BG);
                x = 28;
            }
            w::field(lcd, x, 178 - x, 22, 40, 35, w::fit_name(head.as_bytes(), &UI_12, 178 - x), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            if this.hold {
                w::tag(lcd, 232, 23, b"HOLD", AMBER, BG);
            }
        });
    }
    // DISP-31: and whether it is live (white) or the last reading (grey): it stayed white once stale
    let bright = sh.now || this.hold || this.ask_tx || !this.count;
    if app.dirty(2, Mix::new().h(&sh.f).h(&bright).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 42, 240, 52, BG, |lcd| {
            if sh.f == 0 {
                w::field(lcd, 8, 224, 56, 76, 70, b"Listening...", const { &w::st(&UI_12B, AMBER, BG, Align::Left) });
            } else {
                w::freq(lcd, 8, 232, 88, sh.f, &DIG_46, &DIG_28, if bright { TEXT } else { SUB }, SUB, BG);
            }
        });
    }
    // DISP-31: the level's text and colour as well as its bars (the text stayed "+30" over a "+20" reading)
    let (lit, st) = if sh.f == 0 { (0, Buf::new()) } else { (w::meter_level(sh.rssi), w::s_text(sh.rssi)) };
    if app.dirty(3, Mix::new().h(&lit).h(&st).h(&sh.now).get()) {
        w::meter(lcd, 8, 104, None, lit, if sh.now { GREEN } else { DIM }, BG);
        w::field(lcd, 208, 24, 98, 116, 112, st.as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Right) });
    }
    // TSRCH-2, TSRCH-18: the tone, or what is going on
    let t = tone_lines(this, app, &sh);
    if app.dirty(4, Mix::new().h(&t.d).h(&t.kind).h(&t.a).h(&t.b).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 118, 240, 44, BG, |lcd| {
            if !t.d.is_empty() {
                lcd.text4_rows(8, 158, t.d.as_bytes(), &DIG_46, GREEN, BG, 118, 162);
                let x = 8 + text4_width(t.d.as_bytes(), &DIG_46) + 8;
                w::field(lcd, x, 232 - x, 144, 161, 157, t.kind.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
                return;
            }
            let a = if t.kind.is_empty() { t.a } else { t.kind.as_bytes() };
            w::field(lcd, 8, 224, 122, 140, 135, a, const { &w::st(&UI_12B, AMBER, BG, Align::Left) });
            w::field(lcd, 8, 224, 140, 158, 153, t.b, const { &w::st(&UI_12, SUB, BG, Align::Left) });
        });
    }
    let under = under_line(this, app, cx.live);
    if app.dirty(5, Mix::new().h(&under).get()) {
        let c = if this.ask_tx { AMBER } else { SUB };
        w::field(lcd, 8, 224, 163, 181, 176, under.as_bytes(), &w::st(&UI_12, c, BG, Align::Left));
        lcd.fill(0, 184, 240, 1, LINE);
    }
    if lists(this, app) {
        hit_rows(this, app, lcd, 190);
    }
}

/// The last-hits list at y: when, what, level.
fn hit_rows(this: Probe, app: &mut App, lcd: &mut impl Panel, y: i32) {
    if app.dirty(REGION, 1) {
        w::field(lcd, 8, 224, y, y + 16, y + 12, b"Last hits", const { &w::st(&UI_12B, SUB, BG, Align::Left) });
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
        let ry = y + 18 + 18 * i as i32;
        if app.dirty(REGION + 1 + i, Mix::new().h(&a).h(&t).h(&sig).get()) {
            w::field(lcd, 8, 52, ry, ry + 18, ry + 13, a.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            w::field(lcd, 60, 140, ry, ry + 18, ry + 13, t.as_bytes(), const { &w::st(&UI_12, TEXT, BG, Align::Left) });
            w::field(lcd, 200, 32, ry, ry + 18, ry + 13, sig.as_bytes(), const { &w::st(&UI_12B, GREEN, BG, Align::Right) });
        }
    }
}

