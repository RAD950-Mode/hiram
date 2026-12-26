//! The scope screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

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
        lcd.fill(0, 41 + w::TOP_DY, W, BOX_Y - 41 - w::TOP_DY, BG);
    }
    // Header: the scale (SCOPE-15: grey autogain, amber manual gain), the band and centre; the MHz labels under
    // the graph (SCOPE-2).
    let manual = this.lo != 0;
    let sc = scale_text(lo, hi, manual);
    if app.dirty(9, Mix::new().h(&sc.as_bytes()).h(&manual).get()) {
        let st = if manual { const { &w::st(&BODY, AMBER, BG, Align::Left) } } else { const { &w::st(&BODY, SUB, BG, Align::Left) } };
        w::field(lcd, 8, 144, 21 + w::TOP_DY, 39 + w::TOP_DY, 34 + w::TOP_DY, sc.as_bytes(), st);
    }
    if app.dirty(1, Mix::new().h(&centre).h(&n).h(&step).h(&wf).get()) {
        let fq = w::freq3(centre);
        let fw = text4_width(fq.as_bytes(), &BODY_B);
        w::field(lcd, 152, W - 8 - fw - 8 - 152, 21 + w::TOP_DY, 39 + w::TOP_DY, 34 + w::TOP_DY, band_name(centre).as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
        w::field(lcd, W - 8 - fw, fw, 21 + w::TOP_DY, 39 + w::TOP_DY, 34 + w::TOP_DY, fq.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        lcd.fill(W - 16 - fw, 21 + w::TOP_DY, 8, 18, BG); // the gap: a longer frequency reached into it
        lcd.fill(0, 40 + w::TOP_DY, W, 1, LINE);
        let lo = w::freq3(bar_freq(centre, step, n, 0));
        let hi = w::freq3(bar_freq(centre, step, n, n as i32 - 1));
        lcd.fill(0, base, W, 1, LINE);
        // Inside the 8 px side margins (DISP-2).
        w::field(lcd, 8, 96, base + 2, base + 18, base + 14, lo.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
        w::field(lcd, W / 2 - 48, 96, base + 2, base + 18, base + 14, fq.as_bytes(), const { &w::st(&BODY, BLUE, BG, Align::Center) });
        w::field(lcd, W - 104, 96, base + 2, base + 18, base + 14, hi.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
    }
    // Bars, 40 px at a time (SCOPE-7): blank bars grey, the centre line blue, the marker amber, the bar being
    // listened to green, bars over the trigger red (SCOPE-8), the trigger line dashed red.
    let m = (this.marker as usize).min(n - 1);
    let heard = match this.listen {
        0 => None,
        _ => Some(this.at as i32),
    };
    // bars per group, and the group's width (40 px on the RT-950)
    let per = (GW / bw) as usize;
    let lh = line_h(line);
    let lh_px = drawn_h(lh, gh);
    for g in 0..GROUPS {
        let (a, b) = (g * per, ((g + 1) * per).min(n));
        if a >= n {
            // a group past the last bar (fewer bars than groups hold: 120 bars of 2 px): blanked once, so a sweep
            // of more bars before (1: Bars) leaves nothing behind there
            if app.dirty(2 + g, 1) {
                lcd.fill(g as i32 * GW, TOP - 8, GW, gh + 8, BG);
            }
            continue;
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
        let x0 = g as i32 * GW;
        // The group drawn off-screen and sent once (DISP-25): blanking it before the bars flickered on the radio.
        ferrite_ui::canvas::banded(lcd, x0, TOP - 8, GW, gh + 8, BG, |lcd| {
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
                lcd.tri((cx - 3).clamp(x0, x0 + GW - 7), TOP - 8, 7, 1, AMBER);
            }
            if lh > 0 {
                let mut x = x0;
                while x < x0 + GW {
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
    st.push(b" dBm");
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
        const R: i32 = 6 + BOX_W; // the box's right edge
        ferrite_ui::canvas::banded(lcd, 6, y, BOX_W, 44, BG, |lcd| {
            lcd.fill_r(6, y, BOX_W, 44, 3, SURFACE);
            lcd.frame_r(6, y, BOX_W, 44, 3, lab_c);
            lcd.text4_rows(15, y + 20, label, &BODY, lab_c, SURFACE, y + 4, y + 24);
            // the level ("-90 dBm") from R - 88, the frequency ending there
            w::freq(lcd, 78, R - 88, y + 21, f, &DIG_17, &DIG_17, TEXT, SUB, SURFACE);
            w::field(lcd, R - 88, 80, y + 4, y + 24, y + 20, st.as_bytes(), const { &w::st(&BODY_B, TEXT, SURFACE, Align::Right) });
            w::field(lcd, 15, BOX_W - 17, BOX_Y + 22, BOX_Y + 39, BOX_Y + 35, p.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        });
    } else if line {
        w::field(lcd, 15, BOX_W - 17, BOX_Y + 22, BOX_Y + 39, BOX_Y + 35, p.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
    }
    // Bars, step, speed, trigger (SCOPE-2).
    let mut t = Buf::<40>::new();
    let d = app.set.scope_dwell.clamp(1, 100);
    let _ = uwrite!(t, "{} bars \u{b7} ", n);
    khz(step as u32, &mut t);
    let _ = uwrite!(t, " \u{b7} {}.{} ms", d / 10, d % 10);
    if app.set.scope_trig != 0 {
        t.push(" \u{b7} ".as_bytes());
        // "Mon" for Monitor: the whole word doesn't fit beside "60 bars" (SCOPE-2).
        t.push(match app.set.scope_trig % 3 { 1 => "Mon", i => SCOPE_TRIGGERS.at(i as usize) }.as_bytes());
    }
    if app.dirty(13, Mix::new().h(&t).get()) {
        // the RM-08's 16 px: the line fitted on purpose (its end is the trigger)
        if LARGE {
            return info_line_large(lcd, t.as_bytes());
        }
        w::field(lcd, 8, W - 16, INFO_Y, INFO_Y + 17, INFO_Y + 13, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
    }
}

/// The graph's rows: bars stand on BASE. Heights (bars, the trigger line) are always counted on this full
/// graph; with the waterfall on they are drawn on a shorter one standing on BASE_WF (SCOPE-6.1). The graph takes the
/// height the parts under it leave.
pub(crate) const TOP: i32 = 50 + w::TOP_DY; // (under the header, 3 px lower on the RM-08)
/// (On the short screen the waterfall's rows are 2 px and the parts under the graph closer, so it keeps 60 px.)
pub(crate) const BASE: i32 = if w::SHORT { w::HINT_Y - 110 } else { w::HINT_Y - 138 };

/// With the waterfall on: 72 px of graph on the RT-950 (36 dB at full scale), 44 px on the short screen.
pub(crate) const BASE_WF: i32 = BASE - if w::SHORT { 16 } else { 40 };

/// The marker box, the info line: up from the hint bar.
pub(crate) const BOX_Y: i32 = if w::SHORT { w::HINT_Y - 64 } else { w::HINT_Y - 76 };

pub(super) const INFO_Y: i32 = if w::SHORT { w::HINT_Y - 18 } else { w::HINT_Y - 28 };

pub(crate) const WF_ROW: i32 = if w::SHORT { 2 } else { 3 };

const _: () = assert!(w::SHORT || ferrite_ui::fonts::LARGE || (BASE == 162 && BASE_WF == 122 && WF_Y == 144 && WF_ROWS == 26 && BOX_Y == 224 && INFO_Y == 272));

const BOX_W: i32 = W - 12;

/// A group's width: the screen in GROUPS (40 px on the RT-950).
const GW: i32 = W / GROUPS as i32;

/// The info line in the RM-08's 16 px, fitted on purpose.
#[inline(never)]
fn info_line_large(lcd: &mut impl Panel, t: &[u8]) {
    w::field(lcd, 8, W - 16, INFO_Y, INFO_Y + 17, INFO_Y + 13, w::fit(t, &BODY, W - 16), const { &w::st(&BODY, SUB, BG, Align::Left) });
}

/// The scale readout says dBm (SCOPE-15).
#[cfg(test)]
pub(crate) const SCALE_UNIT: bool = true;
