//! Band scope (manual chapter 21, SCOPE-1 to SCOPE-13; Scope mock-up), after nicFW's: a muted sweep on the
//! active slot's chip, bars above the noise floor, centre on the strongest, listen to the marker or the
//! strongest, and a trigger line that listens or logs. ◀▶ move the marker, the knob moves the centre, 0 4 6 7 8
//! open its entry (empty), OK tunes the active slot to the marker, MENU opens the scope options (MENU 0 3 1).
//! 1 and 3 step Bars and Step; ▲▼ 2 5 set the scale by hand (manual gain, not saved), 9 goes back to autogain;
//! the scale shows top left, grey in autogain, amber by hand (SCOPE-3, SCOPE-8, SCOPE-15).
//!
//! Bars are redrawn 40 px at a time when their levels change (SCOPE-7). The waterfall keeps no history in
//! RAM (SCOPE-6): each sweep paints one row into a band that wraps, the row after it dark. With it on the
//! graph is drawn shorter to make room for 26 rows (SCOPE-6.1). (The ST7789 hardware scroll is the radio's
//! later refinement.)

use super::activity::Mode;
use super::entry::{Entry, EntryFor};
use super::parts;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::settings::{SCOPE_BAR_COUNTS, SCOPE_TRIGGERS};
use crate::slot::{band_name, MODES, STEPS};
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive, RadioCmd, SCOPE_BARS};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The graph's rows: bars stand on BASE. Heights (bars, the trigger line) are always counted on this full
/// graph; with the waterfall on they are drawn on a shorter one standing on BASE_WF (SCOPE-6.1).
const TOP: i32 = 50;
const BASE: i32 = 162;
const H: i32 = BASE - TOP;
const BASE_WF: i32 = 122;
/// Autogain draws bars this many pixels per dB above the floor (SCOPE-8): its scale is 56 dB.
const PX_PER_DB: i32 = 2;
const AUTO_SPAN: u8 = (H / PX_PER_DB) as u8;
/// Manual gain (SCOPE-8): levels are dBm + 160 (0 is a blank point); the scale stays within -150 to +40 dBm, at least
/// 10 dB wide, and moves 5 dB a press. With no sweep in yet it starts from -120 dBm.
const LV_MIN: u8 = 10;
const LV_MAX: u8 = 200;
const GAIN_STEP: u8 = 5;
const MIN_SPAN: u8 = 10;
const START_FLOOR: u8 = 40;
/// The scope's Step list leaves out steps under 5 kHz (SCOPE-9): this index in the tuning step list and up.
pub const STEP_MIN: usize = 6;
/// Bars redraw in six 40 px groups (SCOPE-7).
const GROUPS: usize = 6;
/// The waterfall's band (rows of WF_ROW px from WF_Y, just above the marker box), the marker box, the info line.
const WF_Y: i32 = 144;
const WF_ROW: i32 = 3;
const WF_ROWS: i32 = 26;
const BOX_Y: i32 = 224;
/// Where the marker box's level ("-90 dBm") starts: the frequency ends there.
const BOX_LV: i32 = 160;
const INFO_Y: i32 = 272;
/// Region 8: which layout is on the screen (the waterfall on or off).
const R_LAYOUT: usize = 8;
/// A trigger listen that hears nothing within this gives up and sweeps again (SCOPE-10).
const TRIGGER_WAIT_MS: u32 = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Scope {
    /// Bar index; the centre is n / 2.
    pub marker: u8,
    /// 0 sweeping; 1 the marker, 2 the strongest (SIDE1, SIDE2), 3 the trigger (SCOPE-10).
    pub listen: u8,
    /// The bar being listened to (the centre doesn't move while listening).
    pub at: u8,
    /// The last sweep's strongest bar (255 none), sweeps in a row with it over the trigger line, the last sweep
    /// counted, and whether a trigger listen has heard its squelch open (it ends when it closes) and since when
    /// (app time in 16 ms).
    pub peak: u8,
    pub run: u8,
    pub seen: u8,
    pub heard: bool,
    pub since: u16,
    /// Manual gain's scale, min and max levels (dBm + 160; lo 0 is autogain), and the last sweep's floor (0 before
    /// one), where manual gain starts from (SCOPE-8). Never saved: the scope opens in autogain.
    pub lo: u8,
    pub hi: u8,
    pub floor: u8,
}

/// Bars in a sweep (0 3 1 1, SCOPE-9).
pub fn bars_n(app: &App) -> usize {
    SCOPE_BAR_COUNTS[app.set.scope_bars as usize % SCOPE_BAR_COUNTS.len()] as usize
}

/// The scope's step (0 3 1 2) as an index in the tuning step list: one under 5 kHz is 5 kHz here (SCOPE-9).
pub fn step_ix(app: &App) -> usize {
    (app.set.scope_step as usize % STEPS.len()).max(STEP_MIN)
}

/// The step between bars (0 3 1 2), 10 Hz units.
pub fn step_of(app: &App) -> u16 {
    STEPS[step_ix(app)].0 as u16
}

/// Hold 1 on home, MENU 0 3 1 6 (SCOPE-1): the scope around the active slot's frequency.
pub fn open(app: &mut App) -> Screen {
    let f = app.slot(app.active).freq();
    app.radio.centre = f; // MODE-2: the reconciler starts the sweep here
    Screen::Scope(Scope { marker: (bars_n(app) / 2) as u8, listen: 0, at: 0, peak: 255, run: 0, seen: 0, heard: false, since: 0, lo: 0, hi: 0, floor: 0 })
}

/// A new centre or setting while the scope runs; [`App::reconcile_mode`] starts it otherwise (MODE-2).
fn sweep(app: &mut App, centre: Freq10) {
    app.radio.centre = centre;
    if app.radio.mode == Mode::Scope {
        send_sweep(app, centre);
    }
}

/// The scope's start or retune: its settings, then the sweep around `centre`.
pub(crate) fn send_sweep(app: &mut App, centre: Freq10) {
    let (step, bars, dwell) = (step_of(app), bars_n(app) as u8, app.set.scope_dwell.clamp(1, 100));
    app.out.push(RadioCmd::ScopeCfg { bars, dwell, strip: false });
    app.out.push(RadioCmd::Sweep { centre, step, on: true });
}

/// The frequency of bar i of n.
pub fn bar_freq(centre: Freq10, step: u16, n: usize, i: i32) -> Freq10 {
    (centre as i64 + (i - n as i32 / 2) as i64 * step as i64).max(0) as Freq10
}

/// The noise floor (the lowest level swept) and the strongest bar (SCOPE-4, SCOPE-8).
pub fn floor_peak(bars: &[u8]) -> (u8, Option<u8>) {
    let mut floor = 255;
    let mut pk: Option<u8> = None;
    for (i, &v) in bars.iter().enumerate() {
        if v == 0 {
            continue;
        }
        floor = floor.min(v);
        if pk.is_none_or(|p| bars[p as usize] < v) {
            pk = Some(i as u8);
        }
    }
    (if pk.is_some() { floor } else { 0 }, pk)
}

/// A bar's height on the scale lo to hi (SCOPE-8): lo and under a pixel, hi and over the full graph, in proportion
/// between; 0 for a blank point.
pub fn bar_h(v: u8, lo: u8, hi: u8) -> i32 {
    if v == 0 {
        0
    } else {
        (v.saturating_sub(lo) as i32 * H / (hi.saturating_sub(lo).max(1) as i32)).clamp(1, H)
    }
}

/// The trigger line's height above the base: 1-9 in tenths of the graph, 0 none.
pub fn line_h(line: u8) -> i32 {
    line.min(9) as i32 * H / 10
}

/// Where the bars stand (the graph's base row): higher with the waterfall on (SCOPE-6.1).
pub fn graph_base(wf: bool) -> i32 {
    if wf { BASE_WF } else { BASE }
}

/// A height counted on the full graph ([`bar_h`], [`line_h`]) as drawn on a graph `gh` px high: scaled, and
/// never below a pixel for something that shows at all.
pub fn drawn_h(h: i32, gh: i32) -> i32 {
    if h <= 0 { 0 } else { (h * gh / H).max(1) }
}

/// DISP-31: the rows the waterfall holds, as (first, end): earlier sweeps a fresh repaint can't give back.
pub fn history_rows(app: &App) -> Option<(u16, u16)> {
    (matches!(app.screen, Screen::Scope(_)) && app.set.scope_wf).then_some((WF_Y as u16, (WF_Y + WF_ROWS * WF_ROW) as u16))
}

fn listen(app: &mut App, f: Freq10) {
    app.out.push(RadioCmd::ScopeListen { freq: f, mode: app.set.scope_mode % 3 });
}

/// The active slot's VFO on f (OK, PTT while listening).
fn tune(app: &mut App, f: Freq10) {
    let a = app.active as usize;
    let from = core::mem::replace(&mut app.slots[a].vfo, f);
    app.slots[a].vfo_mode = true;
    app.hf_starts_low(a as u8, from); // TX-36
}

/// A typed centre (SCOPE-3): sweep around it, the marker in the middle.
pub fn recentre(app: &mut App, s: Scope, f: Freq10) -> Screen {
    if s.listen != 0 {
        listen(app, 0);
    }
    sweep(app, f);
    Screen::Scope(Scope { marker: (bars_n(app) / 2) as u8, peak: 255, ..s.sweeping() })
}

/// 1 and 3 (SCOPE-3): the next Bars or Step value (wrapping; Step from 5 kHz), saved as the setting is; listening
/// stops, the marker goes back to the centre, the sweep starts again around the same centre, and a popup names it.
fn next_setting(app: &mut App, s: Scope, bars: bool) {
    let mut v = Buf::<40>::new();
    if bars {
        app.set.scope_bars = (app.set.scope_bars + 1) % SCOPE_BAR_COUNTS.len() as u8;
        let _ = uwrite!(v, "{}", bars_n(app));
    } else {
        let i = step_ix(app) + 1;
        app.set.scope_step = if i < STEPS.len() { i } else { STEP_MIN } as u8;
        v.push(STEPS[step_ix(app)].1.as_bytes());
    }
    app.screen = recentre(app, s, app.radio.centre);
    app.show_toast(if bars { b"Bars" } else { b"Step" }, v.as_bytes(), false);
}

impl Scope {
    /// The frequency being listened to.
    fn freq(self, app: &App) -> Freq10 {
        bar_freq(app.radio.centre, step_of(app), bars_n(app), self.at as i32)
    }

    fn sweeping(self) -> Self {
        Scope { listen: 0, at: 0, run: 0, heard: false, ..self }
    }

    /// The scale the bars, the trigger line and the waterfall use, min and max levels (SCOPE-8): manual gain's, or
    /// autogain's from the sweep's floor (56 dB over it).
    pub fn scale(self, floor: u8) -> (u8, u8) {
        if self.lo != 0 { (self.lo, self.hi) } else { (floor, floor.saturating_add(AUTO_SPAN)) }
    }

    /// ▲▼ 2 5 (SCOPE-8): manual gain, from the scale showing (autogain's, or -120 dBm with no sweep in yet). `shift`
    /// moves both ends 5 dB (the span kept at a limit); `zoom` moves them 5 dB apart (+1) or together (-1), never
    /// under 10 dB apart (a zoom in past that does nothing) nor past the limits.
    pub fn gain(self, shift: i32, zoom: i32) -> Self {
        let (lo, hi) = if self.lo != 0 {
            (self.lo, self.hi)
        } else {
            let f = if self.floor == 0 { START_FLOOR } else { self.floor };
            (f, f.saturating_add(AUTO_SPAN))
        };
        let (mut lo, mut hi, st) = (lo as i32, hi as i32, GAIN_STEP as i32);
        let span = (hi - lo).clamp(MIN_SPAN as i32, (LV_MAX - LV_MIN) as i32);
        lo = (lo + shift * st).clamp(LV_MIN as i32, LV_MAX as i32 - span);
        hi = lo + span;
        if zoom > 0 {
            (lo, hi) = ((lo - st).max(LV_MIN as i32), (hi + st).min(LV_MAX as i32));
        } else if zoom < 0 && hi - lo - 2 * st >= MIN_SPAN as i32 {
            (lo, hi) = (lo + st, hi - st);
        }
        Scope { lo: lo as u8, hi: hi as u8, ..self }
    }
}

/// The scale readout's text (SCOPE-15): "-120/-64 dBm", or "auto" before autogain has a sweep.
pub fn scale_text(lo: u8, hi: u8, manual: bool) -> Buf<16> {
    let mut b = Buf::new();
    if !manual && lo == 0 {
        b.push(b"auto");
    } else {
        let _ = uwrite!(b, "{}/{} dBm", lo as i16 - 160, hi as i16 - 160);
    }
    b
}

impl View for Scope {
    /// SIDE1 or SIDE2 listens here (SCOPE-*), not the monitor key.
    fn own_side1(self) -> bool {
        true
    }

    /// KEY-19: ◀▶ move the marker; the knob moves the centre.
    fn own_arrows(self) -> bool {
        true
    }

    fn options(self, app: &mut App) -> bool {
        app.open_screen(super::opts::Of::Scope.screen());
        true
    }

    fn name(self) -> &'static str {
        "Scope"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("Scope.png")
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        let (n, step, centre) = (bars_n(app), step_of(app), app.radio.centre);
        let m = (self.marker as usize).min(n - 1);
        match (e.key, e.press) {
            (Key::Left | Key::Right, Short | Repeat) => {
                let d = if e.key == Key::Right { 1 } else { -1 };
                let m = (m as i32 + d).clamp(0, n as i32 - 1) as u8;
                app.screen = Screen::Scope(Scope { marker: m, ..self });
            }
            (Key::Menu, Short) => {
                // SCOPE-3: OK (Go) tunes the active slot's VFO to the marker.
                let f = bar_freq(centre, step, n, m as i32);
                tune(app, f);
                app.go_home();
                app.send_slot(app.active);
                let fq = w::freq3(f);
                app.show_toast(b"Tuned", fq.as_bytes(), false);
            }
            (Key::Hash, Short) => {
                // Centre on the strongest.
                if self.peak != 255 {
                    let c = bar_freq(centre, step, n, self.peak as i32);
                    app.radio.centre = c;
                    if self.listen != 0 {
                        listen(app, 0);
                    }
                    sweep(app, c);
                    app.screen = Screen::Scope(Scope { marker: (n / 2) as u8, peak: 255, ..self.sweeping() });
                }
            }
            (Key::Side(k @ (1 | 2)), Short) => {
                let which = k;
                if self.listen == which {
                    listen(app, 0);
                    app.screen = Screen::Scope(self.sweeping());
                } else {
                    let i = if which == 1 { Some(m as u8) } else { (self.peak != 255).then_some(self.peak) };
                    if let Some(i) = i {
                        listen(app, bar_freq(centre, step, n, i as i32));
                        app.screen = Screen::Scope(Scope { listen: which, at: i, run: 0, ..self });
                    }
                }
            }
            (Key::Star, Short) => {
                app.set.scope_mode = (app.set.scope_mode + 1) % 3;
                if self.listen != 0 {
                    listen(app, self.freq(app));
                }
                app.show_toast(b"Mode", MODES[app.set.scope_mode as usize].as_bytes(), false);
            }
            (Key::Digit(d), Long) => {
                // The trigger line: 1 low to 9 high, 0 clears it (SCOPE-3).
                app.set.scope_line = d;
                app.screen = Screen::Scope(Scope { run: 0, ..self });
            }
            // SCOPE-3: 1 Bars, 3 Step; ▲▼ move the scale (▲: the signals rise), 2 zooms in, 5 out, 9 autogain again;
            // the other digits open the centre's entry, empty.
            (Key::Digit(d @ (1 | 3)), Short) => next_setting(app, self, d == 1),
            (Key::Up | Key::Down, Short | Repeat) => app.screen = Screen::Scope(self.gain(if e.key == Key::Up { -1 } else { 1 }, 0)),
            (Key::Digit(d @ (2 | 5)), Short) => app.screen = Screen::Scope(self.gain(0, if d == 2 { -1 } else { 1 })),
            (Key::Digit(9), Short) => app.screen = Screen::Scope(Scope { lo: 0, hi: 0, ..self }),
            (Key::Digit(_), Short) => app.open_screen(Screen::Entry(Entry::new(EntryFor::ScopeCentre, None))),
            (Key::Exit, Short) if self.listen != 0 => {
                listen(app, 0);
                app.screen = Screen::Scope(self.sweeping());
            }
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let (n, step) = (bars_n(app), step_of(app));
        let c = bar_freq(app.radio.centre, step, n, n as i32 / 2 + d);
        app.radio.centre = c;
        if self.listen != 0 {
            listen(app, 0);
            app.screen = Screen::Scope(self.sweeping());
        }
        sweep(app, c);
    }

    /// SCOPE-12: PTT transmits only while listening, on the frequency being listened to.
    fn ptt(self, app: &mut App, down: bool) {
        if !down {
            return;
        }
        if self.listen != 0 {
            tune(app, self.freq(app));
            app.send_slot(app.active); // the transmit's way home stops the scope (MODE-1)
            super::nav::transmit(app);
        } else {
            app.toast_t(b"Listen first", txt!("SIDE1 at the marker"));
        }
    }

    /// The trigger (SCOPE-10): after 3 sweeps in a row with the strongest bar over the line, listen to it (until
    /// its squelch closes) or log it.
    fn tick(self, app: &mut App, live: &LiveAll) {
        let ModeLive::Scope { centre, bars, n, sweeps, open, .. } = live.mode else { return };
        let n = (n as usize).clamp(1, SCOPE_BARS);
        let (floor, pk) = floor_peak(&bars[..n]);
        let mut s = Scope { peak: pk.unwrap_or(255), floor, ..self };
        let (lo, hi) = s.scale(floor);
        if s.listen == 3 {
            if open {
                s.heard = true;
            } else if s.heard || ((app.now >> 4) as u16).wrapping_sub(s.since) as u32 * 16 > TRIGGER_WAIT_MS {
                listen(app, 0);
                s = s.sweeping();
            }
        } else if s.listen == 0 && sweeps != s.seen {
            s.seen = sweeps;
            let (trig, line) = (app.set.scope_trig, app.set.scope_line);
            let over = pk.filter(|&p| line != 0 && bar_h(bars[p as usize], lo, hi) >= line_h(line));
            s.run = if over.is_some() { s.run.saturating_add(1) } else { 0 };
            if let (Some(p), 3) = (over.filter(|_| trig != 0), s.run) {
                let f = bar_freq(centre, step_of(app), n, p as i32);
                if trig == 1 {
                    listen(app, f);
                    s = Scope { listen: 3, at: p, heard: false, since: (app.now >> 4) as u16, ..s };
                } else {
                    // Log: the event log's store isn't built yet; until then the toast is the record.
                    app.show_toast(b"Over the line", w::freq3(f).as_bytes(), false);
                }
            }
        }
        if s != self && matches!(app.screen, Screen::Scope(x) if x == self) {
            app.screen = Screen::Scope(s);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let step = step_of(app);
        let (centre, bars, n, sweeps, open) = match cx.live.mode {
            ModeLive::Scope { centre, bars, n, sweeps, open, .. } => (centre, bars, (n as usize).clamp(1, SCOPE_BARS), sweeps, open),
            _ => (app.radio.centre, [0; SCOPE_BARS], bars_n(app), 0, false),
        };
        let bw = (240 / n as i32).max(1);
        let (floor, pk) = floor_peak(&bars[..n]);
        let (lo, hi) = self.scale(floor);
        let line = app.set.scope_line;
        let wf = app.set.scope_wf;
        let base = graph_base(wf);
        let gh = base - TOP;
        // SCOPE-6.1: the waterfall turned on or off with the scope up: everything between the header and the box
        // moves, so that area is blanked once and drawn again. A first drawing has its background already.
        let shown = app.drawn.hash[R_LAYOUT];
        if app.dirty(R_LAYOUT, 1 + wf as u32) && shown != 0 {
            lcd.fill(0, 41, 240, BOX_Y - 41, BG);
        }
        // Header: the scale (SCOPE-15: grey autogain, amber manual gain), the band and centre; the MHz labels under
        // the graph (SCOPE-2).
        let manual = self.lo != 0;
        let sc = scale_text(lo, hi, manual);
        if app.dirty(9, Mix::new().h(&sc.as_bytes()).h(&manual).get()) {
            let st = if manual { const { &w::st(&UI_12, AMBER, BG, Align::Left) } } else { const { &w::st(&UI_12, SUB, BG, Align::Left) } };
            w::field(lcd, 8, 100, 21, 39, 34, sc.as_bytes(), st);
        }
        if app.dirty(1, Mix::new().h(&centre).h(&n).h(&step).h(&wf).get()) {
            let fq = w::freq3(centre);
            let fw = text4_width(fq.as_bytes(), &UI_12B);
            w::field(lcd, 108, 120 - fw, 21, 39, 34, band_name(centre).as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Right) });
            w::field(lcd, 232 - fw, fw, 21, 39, 34, fq.as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
            lcd.fill(0, 40, 240, 1, LINE);
            let lo = w::freq3(bar_freq(centre, step, n, 0));
            let hi = w::freq3(bar_freq(centre, step, n, n as i32 - 1));
            lcd.fill(0, base, 240, 1, LINE);
            // Inside the 8 px side margins (DISP-2).
            w::field(lcd, 8, 74, base + 2, base + 18, base + 14, lo.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            w::field(lcd, 82, 76, base + 2, base + 18, base + 14, fq.as_bytes(), const { &w::st(&UI_12, BLUE, BG, Align::Center) });
            w::field(lcd, 158, 74, base + 2, base + 18, base + 14, hi.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Right) });
        }
        // Bars, 40 px at a time (SCOPE-7): blank bars grey, the centre line blue, the marker amber, the bar being
        // listened to green, bars over the trigger red (SCOPE-8), the trigger line dashed red.
        let m = (self.marker as usize).min(n - 1);
        let heard = match self.listen {
            0 => None,
            _ => Some(self.at as i32),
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
        // (SCOPE-6); the next row's place shows dark. Off, its band is under the taller graph, which the layout
        // change above already blanked.
        if wf && app.dirty(10, Mix::new().h(&sweeps).get()) {
            let row = (sweeps as i32) % WF_ROWS;
            let y = WF_Y + row * WF_ROW;
            for (i, &v) in bars[..n].iter().enumerate() {
                lcd.fill(i as i32 * bw, y, bw, WF_ROW, heat(v, lo, hi));
            }
            let next = WF_Y + ((row + 1) % WF_ROWS) * WF_ROW;
            lcd.fill(0, next, 240, WF_ROW, BG);
        } else if !wf {
            app.forget(10, 1); // turned on again, it paints its row at once
        }
        // The marker box: the marker (or what is being listened to) and its level; the strongest under it.
        let (label, lab_c, f, lv) = match self.listen {
            0 => (&b"Marker"[..], AMBER, bar_freq(centre, step, n, m as i32), bars[m]),
            _ => (&b"Listen"[..], GREEN, self.freq(app), heard.filter(|&i| (0..n as i32).contains(&i)).map_or(0, |i| bars[i as usize])),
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
        if self.listen != 0 {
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
            ferrite_ui::canvas::banded(lcd, 6, y, 228, 44, BG, |lcd| {
                lcd.fill_r(6, y, 228, 44, 3, SURFACE);
                lcd.frame_r(6, y, 228, 44, 3, lab_c);
                lcd.text4_rows(15, y + 20, label, &UI_12, lab_c, SURFACE, y + 4, y + 24);
                w::freq(lcd, 66, BOX_LV, y + 21, f, &DIG_17, &DIG_17, TEXT, SUB, SURFACE);
                w::field(lcd, BOX_LV, 226 - BOX_LV, y + 4, y + 24, y + 20, st.as_bytes(), const { &w::st(&UI_12B, TEXT, SURFACE, Align::Right) });
                w::field(lcd, 15, 211, BOX_Y + 22, BOX_Y + 39, BOX_Y + 35, p.as_bytes(), const { &w::st(&UI_12, SUB, SURFACE, Align::Left) });
            });
        } else if line {
            w::field(lcd, 15, 211, BOX_Y + 22, BOX_Y + 39, BOX_Y + 35, p.as_bytes(), const { &w::st(&UI_12, SUB, SURFACE, Align::Left) });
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
            w::field(lcd, 8, 224, INFO_Y, INFO_Y + 17, INFO_Y + 13, t.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
        }
    }

    fn hints(self, _: &App) -> Hints {
        match self.listen {
            0 => hints!(LR "Marker", "SIDE1" "Listen", "OK" "Go"),
            1 => hints!("PTT" "Talk", "SIDE1" "Stop", "OK" "Go"),
            2 => hints!("PTT" "Talk", "SIDE2" "Stop", "OK" "Go"),
            _ => hints!("PTT" "Talk", "BACK" "Stop", "OK" "Go"),
        }
    }
}

/// "800k", "12.5k", "1.4M": 10 Hz units, short.
pub fn khz(f: u32, b: &mut Buf<40>) {
    if f >= 100_000 {
        let _ = uwrite!(b, "{}", f / 100_000);
        if f % 100_000 >= 10_000 {
            let _ = uwrite!(b, ".{}", f % 100_000 / 10_000);
        }
        b.push(b"M");
    } else {
        let _ = uwrite!(b, "{}", f / 100);
        let r = f % 100;
        if r != 0 {
            let _ = uwrite!(b, ".{}", if r.is_multiple_of(10) { r / 10 } else { r });
        }
        b.push(b"k");
    }
}

/// Waterfall colour for a level on the bars' scale lo to hi (SCOPE-6): dark blue (lo and under, a blank point)
/// through teal and green to amber (hi and over).
pub fn heat(v: u8, lo: u8, hi: u8) -> u16 {
    let k = if v == 0 { 0 } else { v.saturating_sub(lo) as i32 * 8 / hi.saturating_sub(lo).max(1) as i32 };
    match k {
        0 | 1 => rgb565(0x0F, 0x2A, 0x45),
        2 => rgb565(0x1A, 0x55, 0x80),
        3 | 4 => rgb565(0x2A, 0x9D, 0xA8),
        5 | 6 => rgb565(0x5C, 0xD0, 0x9A),
        _ => AMBER,
    }
}

/// The home strip's bars (single + scope): 4 px each across 224 px.
pub const STRIP_BARS: usize = 56;
const X0: i32 = 8;
const MID: i32 = STRIP_BARS as i32 / 2;

/// The small scope under the active slot (home, single + scope; HOME-3): bars, the centre in blue, the edges.
pub fn strip(app: &mut App, lcd: &mut impl Panel, region: usize, y: i32, h: i32, centre: Freq10, step: u16, bars: &[u8]) {
    // The bars change every point: each is drawn as background above and colour below, two fills that don't
    // overlap, never blanked first (blanking the strip flickered on the radio, Oct 12, 2026). The frame, axis and
    // labels only when the strip is first drawn or the centre moves.
    // SCOPE-14: input waiting: the strip waits for the next pass (still dirty), so the input is handled first.
    if lcd.input_pending() {
        return;
    }
    let Some(clear) = app.dirty_shape(region, Mix::new().h(&bars).h(&centre).get(), true) else { return };
    if clear {
        // Off-screen, sent once: blanked on the panel first, the axis flickered as the strip came back after
        // being off (DISP-25, MODE-5.2).
        ferrite_ui::canvas::banded(lcd, 0, y, 240, h + 18, BG, |b| {
            b.fill(X0, y + h, 224, 1, LINE);
            strip_body(b, y, h, centre, step, bars);
        });
    } else {
        strip_body(lcd, y, h, centre, step, bars);
    }
}

/// The strip's bars and labels (as [`strip`] draws them, on the panel or off-screen).
fn strip_body(lcd: &mut impl Panel, y: i32, h: i32, centre: Freq10, step: u16, bars: &[u8]) {
    for (i, &v) in bars.iter().enumerate() {
        let bx = X0 + i as i32 * 4;
        let bh = parts::level_h(v, h).max(2);
        let c = if i as i32 == MID { BLUE } else { DIM };
        lcd.fill(bx, y, 3, h - bh, BG);
        lcd.fill(bx, y + h - bh, 3, bh, c);
    }
    let half = step as u32 * MID as u32;
    let mut a = Buf::<40>::new();
    a.push(b"-");
    khz(half, &mut a);
    let mut b = Buf::<40>::new();
    b.push(b"+");
    khz(half, &mut b);
    w::field(lcd, 8, 60, y + h + 2, y + h + 18, y + h + 14, a.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
    w::field(lcd, 80, 80, y + h + 2, y + h + 18, y + h + 14, w::freq3(centre).as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
    w::field(lcd, 172, 60, y + h + 2, y + h + 18, y + h + 14, b.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Right) });
}

/// HOME-14: the strip while it can't run (FM broadcast has the receiver: BCR-29): its area blanked once, then only a
/// dim frame, with no grid, bars or labels, so it doesn't look like a scope that is just quiet. Shares the strip's
/// region, so either drawing replaces the other whole.
/// The strip drawn off: its frame, empty, with `note` centred in it when there is one (MODE-5.1: why it's off).
pub fn strip_off(app: &mut App, lcd: &mut impl Panel, region: usize, y: i32, h: i32, note: &[u8]) {
    if app.dirty_shape(region, Mix::new().h(&y).h(&h).h(&note).get(), false).is_none() {
        return;
    }
    // Off-screen, sent once: a blank before the frame and the note showed as flicker (DISP-25), seen once a scan
    // turned the strip off under live updates (MODE-5.2).
    ferrite_ui::canvas::banded(lcd, 0, y, 240, h + 18, BG, |b| {
        b.fill(X0, y, 224, 1, LINE);
        b.fill(X0, y + h, 224, 1, LINE);
        b.fill(X0, y + 1, 1, h - 1, LINE);
        b.fill(X0 + 223, y + 1, 1, h - 1, LINE);
        if !note.is_empty() {
            w::field(b, X0 + 1, 222, y + 1, y + h, y + h / 2 + 6, note, const { &w::st(&UI_12, SUB, BG, Align::Center) });
        }
    });
}

#[cfg(test)]
mod floor_tests {
    use super::*;

    /// SCOPE-8: autogain: bars stand on the noise floor (the lowest bar of the sweep, blank points left out), 2 px a
    /// dB over it, the floor bar still a pixel tall, a strong one capped at the graph's height; a weak signal over a
    /// quiet band stands out as much as a strong one over a noisy band.
    #[test]
    fn bars_on_the_floor() {
        let auto = Scope { marker: 0, listen: 0, at: 0, peak: 255, run: 0, seen: 0, heard: false, since: 0, lo: 0, hi: 0, floor: 0 };
        let quiet = [40u8, 41, 40, 0, 46, 40];
        let (floor, pk) = floor_peak(&quiet);
        assert_eq!((floor, pk), (40, Some(4)), "blank points don't set the floor");
        let (lo, hi) = auto.scale(floor);
        assert_eq!((lo, hi), (40, 96), "autogain: 56 dB over the floor");
        assert_eq!(bar_h(40, lo, hi), 1, "the floor bar is a pixel");
        assert_eq!(bar_h(46, lo, hi), 12, "2 px a dB");
        assert_eq!(bar_h(0, lo, hi), 0, "a blank point has no bar");
        let noisy = [90u8, 91, 90, 96, 90];
        let (nf, _) = floor_peak(&noisy);
        let (nlo, nhi) = auto.scale(nf);
        assert_eq!(bar_h(46, lo, hi), bar_h(96, nlo, nhi), "the same rise above the floor, the same height");
        assert_eq!(bar_h(255, 0, AUTO_SPAN), H, "capped at the graph");
    }

    /// SCOPE-8: manual gain: min is a pixel (and anything under it), max the full graph, halfway half of it.
    #[test]
    fn bars_on_a_manual_scale() {
        let (lo, hi) = (30, 70);
        assert_eq!(bar_h(50, lo, hi), H / 2, "halfway: half the graph");
        assert_eq!(bar_h(70, lo, hi), H, "max: full height");
        assert_eq!(bar_h(90, lo, hi), H, "over max: full height");
        assert_eq!(bar_h(30, lo, hi), 1, "min: a pixel");
        assert_eq!(bar_h(12, lo, hi), 1, "under min: a pixel");
        assert_eq!(bar_h(0, lo, hi), 0, "blank stays blank");
    }

    /// SCOPE-6: waterfall colours follow the scale: min and under (and a blank point) the darkest, max amber; the
    /// same level is a cooler colour on a wider scale.
    #[test]
    fn heat_follows_the_scale() {
        let dark = heat(0, 40, 96);
        assert_eq!(heat(40, 40, 96), dark, "min: the darkest");
        assert_eq!(heat(20, 40, 96), dark, "under min: the darkest");
        assert_eq!(heat(96, 40, 96), AMBER, "max: amber");
        assert_eq!(heat(120, 40, 96), AMBER, "over max: amber");
        let ramp = [rgb565(0x0F, 0x2A, 0x45), rgb565(0x1A, 0x55, 0x80), rgb565(0x2A, 0x9D, 0xA8), rgb565(0x5C, 0xD0, 0x9A), AMBER];
        let rank = |c: u16| ramp.iter().position(|&r| r == c).unwrap();
        assert!(rank(heat(70, 40, 120)) < rank(heat(70, 40, 80)), "wider: cooler");
    }
}
