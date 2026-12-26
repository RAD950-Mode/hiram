//! The band scope's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's graph, waterfall and marker box in the 16 px
//! text; the marker box's note and the settings' line take two lines where they need them.

use crate::screens::scope::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::settings::SCOPE_TRIGGERS;
use crate::slot::band_name;
use crate::App;
use ferrite_core::msg::{ModeLive, SCOPE_BARS};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Scope`]'s drawing.
pub(super) fn render(this: Scope, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let step = step_of(app);
    let (centre, bars, n, sweeps, open) = match cx.live.mode {
        ModeLive::Scope { centre, bars, n, sweeps, open, .. } => (centre, bars, (n as usize).clamp(1, SCOPE_BARS), sweeps, open),
        _ => (app.radio.centre, [0; SCOPE_BARS], bars_n(app), 0, false),
    };
    let bw = (W / n as i32).max(1);
    let (floor, pk) = floor_peak(&bars[..n]);
    let (lo, hi) = this.scale(floor);
    let line = app.set.scope_line;
    let wf = app.set.scope_wf;
    let base = graph_base(wf);
    let gh = base - TOP;
    // SCOPE-6.1: the waterfall turned on or off with the scope up: everything between the header and the box
    // moves, so that area is blanked once and drawn again. A first drawing has its background already.
    let shown = app.drawn.hash[R_LAYOUT];
    if app.dirty(R_LAYOUT, 1 + wf as u32) && shown != 0 {
        lcd.fill(0, 41, W, BOX_Y - 41, BG);
    }
    // Header: the scale (SCOPE-15: grey autogain, amber manual gain) and the centre; under the graph the band
    // between the end frequencies (SCOPE-2). In 16 px the header can't hold the band too, nor the row under the graph
    // three four-digit frequencies: the centre is the header's, the band takes its place under the graph.
    let manual = this.lo != 0;
    // the scale without its unit (the marker box's level says dBm): "-120/-64"
    let sc = scale_text(lo, hi, manual);
    let sc = if SCALE_UNIT { sc.as_bytes() } else { sc.as_bytes().strip_suffix(b" dBm").unwrap_or(sc.as_bytes()) };
    let fq = w::freq3(centre);
    let fw = text4_width(fq.as_bytes(), &BODY_B);
    if app.dirty(9, Mix::new().h(&sc).h(&manual).h(&fw).get()) {
        let st = if manual { const { &w::st(&BODY, AMBER, BG, Align::Left) } } else { const { &w::st(&BODY, SUB, BG, Align::Left) } };
        w::field(lcd, 8, W - 8 - fw - 8 - 8, w::SBAR_H, 40, 37, sc, st);
    }
    if app.dirty(1, Mix::new().h(&centre).h(&n).h(&step).h(&wf).get()) {
        w::field(lcd, W - 8 - fw, fw, w::SBAR_H, 40, 37, fq.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        lcd.fill(0, 40, W, 1, LINE);
        let lo = w::freq3(bar_freq(centre, step, n, 0));
        let hi = w::freq3(bar_freq(centre, step, n, n as i32 - 1));
        lcd.fill(0, base, W, 1, LINE);
        // Inside the 8 px side margins (DISP-2).
        // the band between the two as they measure: "Airband" beside 136 MHz's labels, a short name by four digits';
        // the three fields together cover 8 to W - 8, so nothing is blanked first (no flicker)
        let (lw, hw) = (text4_width(lo.as_bytes(), &BODY), text4_width(hi.as_bytes(), &BODY));
        w::field(lcd, 8, lw, base + 2, base + 21, base + 17, lo.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
        w::field(lcd, 8 + lw, W - 16 - lw - hw, base + 2, base + 21, base + 17, band_name(centre).as_bytes(), const { &w::st(&BODY, BLUE, BG, Align::Center) });
        w::field(lcd, W - 8 - hw, hw, base + 2, base + 21, base + 17, hi.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
    }
    // Bars, 40 px at a time (SCOPE-7): blank bars grey, the centre line blue, the marker amber, the bar being
    // listened to green, bars over the trigger red (SCOPE-8), the trigger line dashed red.
    let m = (this.marker as usize).min(n - 1);
    let heard = match this.listen {
        0 => None,
        _ => Some(this.at as i32),
    };
    let per = (40 / bw) as usize;
    let lh = line_h(line);
    let lh_px = drawn_h(lh, gh);
    for g in 0..GROUPS {
        let (a, b) = (g * per, ((g + 1) * per).min(n));
        if a >= n {
            break;
        }
        // SCOPE-14: input waiting: the rest of the redraw waits for the next pass (the groups not drawn stay
        // dirty), so the key or knob step is handled first.
        if lcd.input_pending() {
            return;
        }
        let r = &bars[a..b];
        let has_m = (a..b).contains(&m).then_some(m);
        let has_l = heard.filter(|&i| (a as i32..b as i32).contains(&i));
        if !app.dirty(2 + g, Mix::new().h(&r).h(&lo).h(&hi).h(&line).h(&has_m).h(&has_l).h(&n).h(&gh).get()) {
            continue;
        }
        let x0 = g as i32 * 40;
        // The group drawn off-screen and sent once (DISP-25): blanking it before the bars flickered on the radio.
        ferrite_ui::canvas::banded(lcd, x0, TOP - 8, 40, gh + 8, BG, |lcd| {
            let _graph = w::overlap_ok(); // the centre line behind the bars, the squelch line over them
            for (k, &v) in r.iter().enumerate() {
                let i = a + k;
                let bx = x0 + k as i32 * bw;
                if v == 0 {
                    lcd.fill(bx, TOP, bw, gh, SURFACE); // SCOPE-5: the other chip or relay state
                    continue;
                }
                if i == n / 2 {
                    lcd.fill(bx + bw / 2, TOP, 1, gh, BLUE);
                }
                let h = bar_h(v, lo, hi);
                let c = if i == m {
                    AMBER
                } else if has_l == Some(i as i32) {
                    GREEN
                } else if lh > 0 && h >= lh {
                    RED
                } else {
                    rgb565(0x4D, 0x80, 0xC0)
                };
                let d = drawn_h(h, gh);
                lcd.fill(bx, base - d, if bw >= 4 { bw - 1 } else { bw }, d, c);
            }
            if let Some(i) = has_m {
                let cx = x0 + (i - a) as i32 * bw + bw / 2;
                lcd.tri((cx - 3).clamp(x0, x0 + 33), TOP - 8, 7, 1, AMBER);
            }
            if lh > 0 {
                let mut x = x0;
                while x < x0 + 40 {
                    lcd.fill(x, base - lh_px, 3, 1, RED);
                    x += 5;
                }
            }
        });
    }
    // Waterfall (0 3 1 5): one row per sweep, wrapping, in the bars' scale as it is when the sweep comes in
    // (SCOPE-6); the next row's place shows dark. Off, its band is
    // under the taller graph, which the layout change above already blanked.
    if wf && app.dirty(10, Mix::new().h(&sweeps).get()) {
        let row = (sweeps as i32) % WF_ROWS;
        let y = WF_Y + row * WF_ROW;
        for (i, &v) in bars[..n].iter().enumerate() {
            lcd.fill(i as i32 * bw, y, bw, WF_ROW, heat(v, lo, hi));
        }
        let next = WF_Y + ((row + 1) % WF_ROWS) * WF_ROW;
        lcd.fill(0, next, W, WF_ROW, BG);
    } else if !wf {
        app.forget(10, 1); // turned on again, it paints its row at once
    }
    // The marker box: the marker (or what is being listened to) and its level; the strongest under it.
    let (label, lab_c, f, lv) = match this.listen {
        0 => (&b"Marker"[..], AMBER, bar_freq(centre, step, n, m as i32), bars[m]),
        _ => (&b"Listen"[..], GREEN, this.freq(app), heard.filter(|&i| (0..n as i32).contains(&i)).map_or(0, |i| bars[i as usize])),
    };
    // SCOPE-2: the level in dBm (levels are dBm + 160).
    let mut st = Buf::<12>::new();
    if lv == 0 {
        st.push(b"-");
    } else {
        let _ = uwrite!(st, "{}", lv as i16 - 160);
    }
    let mut p = Buf::<40>::new();
    if this.listen != 0 {
        p.push(if open { b"Signal" } else { b"Quiet " });
        p.push(" \u{b7} PTT talks here".as_bytes());
    } else {
        p.push(b"Strongest ");
        match pk {
            Some(i) => p.push(w::freq3(bar_freq(centre, step, n, i as i32)).as_bytes()),
            None => p.push(b"none"),
        }
    }
    let line = app.dirty(12, Mix::new().h(&p).get());
    if app.dirty(11, Mix::new().h(&label).h(&f).h(&st.as_bytes()).get()) {
        // The box whole in bands, with the line under the marker (DISP-25).
        let y = BOX_Y;
        ferrite_ui::canvas::banded(lcd, 6, y, W - 12, BOX_H, BG, |lcd| {
            lcd.fill_r(6, y, W - 12, BOX_H, 3, SURFACE);
            lcd.frame_r(6, y, W - 12, BOX_H, 3, lab_c);
            // The label, the frequency and the level ("-90 dBm") each clear of the next, on 23 cm too ("Marker
            // 1296.000 -123 dBm"): the frequency 4 px past the label, the level against the right edge, its unit
            // in the 12 px text (all in 16 px they are wider than the box).
            let fx = 19 + lcd.text4_rows(15, y + 20, label, &BODY, lab_c, SURFACE, y + 3, y + 25);
            lcd.text4_rows(fx, y + 20, w::freq3(f).as_bytes(), &DIG_17, TEXT, SURFACE, y + 3, y + 25);
            let ux = W - 14 - text4_width(b"dBm", &UI_12);
            lcd.text4_rows(ux - 4 - text4_width(st.as_bytes(), &BODY_B), y + 20, st.as_bytes(), &BODY_B, TEXT, SURFACE, y + 3, y + 25);
            lcd.text4_rows(ux, y + 20, b"dBm", &UI_12, TEXT, SURFACE, y + 3, y + 25);
            w::wrap(lcd, 15, W - 29, BOX_Y + 24, BOX_Y + BOX_H - 2, BOX_Y + 41, BODY_STEP, p.as_bytes(), &BODY, SUB, SURFACE);
        });
    } else if line {
        ferrite_ui::canvas::banded(lcd, 15, BOX_Y + 24, W - 29, BOX_H - 26, SURFACE, |lcd| {
            w::wrap(lcd, 15, W - 29, BOX_Y + 24, BOX_Y + BOX_H - 2, BOX_Y + 41, BODY_STEP, p.as_bytes(), &BODY, SUB, SURFACE);
        });
    }
    // Bars, step, speed, trigger (SCOPE-2).
    let mut t = Buf::<40>::new();
    let d = app.set.scope_dwell.clamp(1, 100);
    let _ = uwrite!(t, "{} bars \u{b7} ", n);
    khz(step as u32, &mut t);
    let first = t.as_bytes().len(); // (all of it is wider than the screen: the sweep's timing on a line of its own)
    let _ = uwrite!(t, "{}.{} ms", d / 10, d % 10);
    if app.set.scope_trig != 0 {
        t.push(" \u{b7} ".as_bytes());
        // "Mon" for Monitor: the whole word doesn't fit beside "60 bars" (SCOPE-2).
        t.push(match app.set.scope_trig % 3 { 1 => "Mon", i => SCOPE_TRIGGERS.at(i as usize) }.as_bytes());
    }
    if app.dirty(13, Mix::new().h(&t).get()) {
        lcd.fill(0, INFO_Y, W, w::HINT_Y - INFO_Y, BG);
        let (a, b) = t.as_bytes().split_at(first);
        for (i, l) in [a, b].into_iter().enumerate() {
            lcd.text4(8, INFO_Y + BODY_ASC + i as i32 * BODY_STEP, l, &BODY, SUB, BG);
        }
    }
}

/// The graph's rows: bars stand on BASE. Heights (bars, the trigger line) are always counted on this full
/// graph; with the waterfall on they are drawn on a shorter one standing on BASE_WF (SCOPE-6.1).
pub(crate) const TOP: i32 = 50;

pub(crate) const BASE_WF: i32 = 122;

pub(crate) const BOX_Y: i32 = 186;
/// The marker box's height: its line, and its note on two lines.
const BOX_H: i32 = 66;

pub(super) const INFO_Y: i32 = BOX_Y + BOX_H + 2;

pub(crate) const WF_ROW: i32 = 3;

/// (The RT-950's graph: 112 px from TOP.)
pub(crate) const BASE: i32 = 162;

/// The scale readout says dBm (SCOPE-15); not in 16 px on this screen, where it doesn't fit.
pub(crate) const SCALE_UNIT: bool = false;
