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
use crate::settings::SCOPE_BAR_COUNTS;
use crate::slot::{MODES, STEPS};
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive, RadioCmd, SCOPE_BARS};
use ferrite_ui::assets::*;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const H: i32 = BASE - TOP;
/// Autogain's scale (SCOPE-8): 56 dB over the floor on every screen, 2 px a dB on the RT-950's graph (the RM-08's and
/// the short screen's graphs are lower: fewer pixels a dB, the same scale).
pub(crate) const AUTO_SPAN: u8 = 56;
/// Manual gain (SCOPE-8): levels are dBm + 160 (0 is a blank point); the scale stays within -150 to +40 dBm, at least
/// 10 dB wide, and moves 5 dB a press. With no sweep in yet it starts from -120 dBm.
const LV_MIN: u8 = 10;
const LV_MAX: u8 = 200;
const GAIN_STEP: u8 = 5;
const MIN_SPAN: u8 = 10;
const START_FLOOR: u8 = 40;
/// The scope's Step list leaves out steps under 5 kHz (SCOPE-9): this index in the tuning step list and up.
pub const STEP_MIN: usize = 6;
/// Bars redraw in six groups, 40 px each on the RT-950 (SCOPE-7).
const GROUPS: usize = 6;
/// The waterfall's band (rows of WF_ROW px from WF_Y, just above the marker box): 26 rows of 3 px on the RT-950
/// (y 144..222), 19 of 2 px on the short screen.
pub(crate) const WF_Y: i32 = BASE_WF + 22;
pub(crate) const WF_ROWS: i32 = (BOX_Y - 2 - WF_Y) / WF_ROW;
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
    /// What listening receives (SCOPE-3.1): a slot mode, one of [`LISTEN_MODES`]; from the active slot's at open.
    pub mode: u8,
}

/// SCOPE-3.1: the modes \* steps through while listening, as slot modes: FM, NFM, AM, NAM.
pub const LISTEN_MODES: [u8; 4] = [0, 1, 2, 7];

/// The scope's mode for a slot's: its own when the scope has it, else FM (WFM, HF mode's).
pub fn listen_mode(slot_mode: u8) -> u8 {
    if LISTEN_MODES.contains(&slot_mode) { slot_mode } else { 0 }
}

/// Bars in a sweep (0 3 1 1, SCOPE-9), or a remote head's (LINK-84.1).
pub fn bars_n(app: &App) -> usize {
    SCOPE_BAR_COUNTS[bars_ix(app)] as usize
}

fn bars_ix(app: &App) -> usize {
    app.link_scope_over(0, app.set.scope_bars) as usize % SCOPE_BAR_COUNTS.len()
}

/// The scope's step (0 3 1 2) as an index in the tuning step list: one under 5 kHz is 5 kHz here (SCOPE-9); or a remote
/// head's (LINK-84.1).
pub fn step_ix(app: &App) -> usize {
    (app.link_scope_over(1, app.set.scope_step) as usize % STEPS.len()).max(STEP_MIN)
}

/// The step between bars (0 3 1 2), 10 Hz units.
pub fn step_of(app: &App) -> u16 {
    STEPS[step_ix(app)].0 as u16
}

/// Hold 1 on home, MENU 0 3 1 6 (SCOPE-1): the scope around the active slot's frequency.
pub fn open(app: &mut App) -> Screen {
    let f = app.slot(app.active).freq();
    let mode = listen_mode(app.slot(app.active).cfg().mode);
    app.radio.centre = f; // MODE-2: the reconciler starts the sweep here
    Screen::Scope(Scope { marker: (bars_n(app) / 2) as u8, listen: 0, at: 0, peak: 255, run: 0, seen: 0, heard: false, since: 0, lo: 0, hi: 0, floor: 0, mode })
}

/// A new centre or setting while the scope runs; [`App::reconcile_mode`] starts it otherwise (MODE-2).
fn sweep(app: &mut App, centre: Freq10) {
    app.radio.centre = centre;
    if app.radio.mode == Mode::Scope {
        send_sweep(app, centre);
    }
}

/// The scope's start or retune: its settings, then the sweep around `centre`.
#[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
pub(crate) fn send_sweep(app: &mut App, centre: Freq10) {
    let (step, bars, dwell) = (step_of(app), bars_n(app) as u8, app.set.scope_dwell.clamp(1, 100));
    app.out.push(RadioCmd::ScopeCfg { bars, dwell, strip: false });
    app.out.push(RadioCmd::Sweep { centre, step, on: true });
}
#[cfg(all(target_os = "none", feature = "flavour-hiram"))]
pub(crate) fn send_sweep(_app: &mut App, _centre: Freq10) {}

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

fn listen(app: &mut App, f: Freq10, mode: u8) {
    app.out.push(RadioCmd::ScopeListen { freq: f, mode });
}

/// The active slot's VFO on f (OK, PTT while listening).
fn tune(app: &mut App, f: Freq10) {
    let a = app.active as usize;
    let from = core::mem::replace(&mut app.slots[a].vfo, f);
    app.slots[a].vfo_mode = true;
    app.hf_starts_low(a as u8, from); // TX-36
}

/// A typed centre (SCOPE-3): sweep around it, the marker in the middle.
#[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
pub fn recentre(app: &mut App, s: Scope, f: Freq10) -> Screen {
    if s.listen != 0 {
        listen(app, 0, s.mode);
    }
    sweep(app, f);
    Screen::Scope(Scope { marker: (bars_n(app) / 2) as u8, peak: 255, ..s.sweeping() })
}
#[cfg(all(target_os = "none", feature = "flavour-hiram"))]
pub fn recentre(_app: &mut App, _s: Scope, _f: Freq10) -> Screen {
    Screen::Home
}

/// 1 and 3 (SCOPE-3): the next Bars or Step value (wrapping; Step from 5 kHz), saved as the setting is; listening
/// stops, the marker goes back to the centre, the sweep starts again around the same centre, and a popup names it.
fn next_setting(app: &mut App, s: Scope, bars: bool) {
    let mut v = Buf::<40>::new();
    if bars {
        app.set.scope_bars = ((bars_ix(app) + 1) % SCOPE_BAR_COUNTS.len()) as u8;
        app.link_scope_set[0] = [255; 2]; // the radio's own from here on
        let _ = uwrite!(v, "{}", bars_n(app));
    } else {
        let i = step_ix(app) + 1;
        app.set.scope_step = if i < STEPS.len() { i } else { STEP_MIN } as u8;
        app.link_scope_set[1] = [255; 2];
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

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("scope");
pub(crate) use layout::{BASE, BASE_WF, BOX_Y, TOP, WF_ROW};
#[cfg(test)]
pub(crate) use layout::SCALE_UNIT;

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
                        listen(app, 0, self.mode);
                    }
                    sweep(app, c);
                    app.screen = Screen::Scope(Scope { marker: (n / 2) as u8, peak: 255, ..self.sweeping() });
                }
            }
            (Key::Side(k @ (1 | 2)), Short) => {
                let which = k;
                if self.listen == which {
                    listen(app, 0, self.mode);
                    app.screen = Screen::Scope(self.sweeping());
                } else {
                    let i = if which == 1 { Some(m as u8) } else { (self.peak != 255).then_some(self.peak) };
                    if let Some(i) = i {
                        listen(app, bar_freq(centre, step, n, i as i32), self.mode);
                        app.screen = Screen::Scope(Scope { listen: which, at: i, run: 0, ..self });
                    }
                }
            }
            (Key::Star, Short) => {
                let k = LISTEN_MODES.iter().position(|&m| m == self.mode).map_or(0, |k| k + 1);
                let mode = LISTEN_MODES[k % LISTEN_MODES.len()];
                if self.listen != 0 {
                    listen(app, self.freq(app), mode);
                }
                app.screen = Screen::Scope(Scope { mode, ..self });
                app.show_toast(b"Mode", MODES[mode as usize].as_bytes(), false);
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
                listen(app, 0, self.mode);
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
            listen(app, 0, self.mode);
            app.screen = Screen::Scope(self.sweeping());
        }
        sweep(app, c);
    }

    /// SCOPE-12: PTT transmits only while listening, on the frequency being listened to; LINK-84.4: on a scope a remote
    /// head opened, it leaves it and transmits as from home.
    fn ptt(self, app: &mut App, down: bool) {
        if !down {
            return;
        }
        if self.listen != 0 {
            tune(app, self.freq(app));
            app.send_slot(app.active); // the transmit's way home stops the scope (MODE-1)
            super::nav::transmit(app);
        } else if app.link_scope_opened() {
            super::nav::transmit(app);
        } else {
            app.toast_t(b"Listen first", txt!("SIDE1 at the marker", rm08 = "P1 at the marker"));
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
                listen(app, 0, self.mode);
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
                    listen(app, f, s.mode);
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
        layout::render(self, app, lcd, cx);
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

/// The home strip's bars (single + scope): 4 px each across the width inside the margins (56 across 224 px on the
/// RT-950).
pub const STRIP_BARS: usize = ((W - 16) / 4) as usize;
const X0: i32 = 8;
const MID: i32 = STRIP_BARS as i32 / 2;

/// The small scope under the active slot (home, single + scope; HOME-3): bars, the centre in blue, the edges.
pub fn strip(app: &mut App, lcd: &mut impl Panel, region: usize, y: i32, h: i32, centre: Freq10, step: u16, bars: &[u8]) {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = (centre, step, bars);
        strip_off(app, lcd, region, y, h, b"Scope off");
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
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
            ferrite_ui::canvas::banded(lcd, 0, y, W, h + 18, BG, move |b| {
                b.fill(X0, y + h, W - 16, 1, LINE);
                strip_body(b, y, h, centre, step, bars);
            });
        } else {
            strip_body(lcd, y, h, centre, step, bars);
        }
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
    w::field(lcd, 8, 60, y + h + 2, y + h + 18, y + h + 14, a.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
    w::field(lcd, W / 2 - 40, 80, y + h + 2, y + h + 18, y + h + 14, w::freq3(centre).as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
    w::field(lcd, W - 68, 60, y + h + 2, y + h + 18, y + h + 14, b.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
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
    ferrite_ui::canvas::banded(lcd, 0, y, W, h + 18, BG, move |b| {
        b.fill(X0, y, W - 16, 1, LINE);
        b.fill(X0, y + h, W - 16, 1, LINE);
        b.fill(X0, y + 1, 1, h - 1, LINE);
        b.fill(X0 + W - 17, y + 1, 1, h - 1, LINE);
        if !note.is_empty() {
            w::field(b, X0 + 1, W - 18, y + 1, y + h, y + h / 2 + 6, note, const { &w::st(&BODY, SUB, BG, Align::Center) });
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
        let auto = Scope { marker: 0, listen: 0, at: 0, peak: 255, run: 0, seen: 0, heard: false, since: 0, lo: 0, hi: 0, floor: 0, mode: 0 };
        let quiet = [40u8, 41, 40, 0, 46, 40];
        let (floor, pk) = floor_peak(&quiet);
        assert_eq!((floor, pk), (40, Some(4)), "blank points don't set the floor");
        let (lo, hi) = auto.scale(floor);
        assert_eq!((lo, hi), (40, 96), "autogain: 56 dB over the floor");
        assert_eq!(bar_h(40, lo, hi), 1, "the floor bar is a pixel");
        assert_eq!(bar_h(46, lo, hi), 6 * H / AUTO_SPAN as i32, "6 dB over: 12 px on the RT-950's graph (2 px a dB)");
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
