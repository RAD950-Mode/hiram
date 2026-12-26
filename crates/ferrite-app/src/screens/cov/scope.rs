//! The band scope (chapter 21): listening and its hints, the trigger (listen and log), the waterfall, the
//! trigger line, and the labels.

use super::*;
use crate::screens::scope::{self, Scope};
use ferrite_core::msg::{ModeLive, SCOPE_BARS};
use ferrite_ui::text::Buf;

fn open() -> T {
    let mut t = T::ready();
    t.open(Dest::BandScope);
    assert_eq!(t.name(), "Scope");
    t
}

fn sc(t: &T) -> Scope {
    match t.screen() {
        Screen::Scope(s) => s,
        s => panic!("not the scope: {}", s.name()),
    }
}

/// A sweep: noise at 40 with a peak of `peak` on bar `at`, sweep number `sweeps`.
fn sweep(t: &mut T, at: usize, peak: u8, sweeps: u8, open: bool) {
    let n = scope::bars_n(&t.app);
    let mut bars = [0u8; SCOPE_BARS];
    bars[..n].fill(40);
    bars[at] = peak;
    let c = t.app.radio.centre;
    t.live.mode = ModeLive::Scope { centre: c, bars, n: n as u8, sweeps, listen: 0, open };
    t.wait(100);
}

/// SCOPE-3, SCOPE-12: SIDE1 listens at the marker, SIDE2 at the strongest, each with its own hints; the box
/// says Listen and whether a signal is there; SIDE again, BACK, # or the knob go back to sweeping.
#[test]
fn listening() {
    let mut t = open();
    assert_eq!(t.screen().mockup(), Some("Scope.png"));
    sweep(&mut t, 5, 90, 1, false);
    t.tap(Key::Side(1));
    assert_eq!(sc(&t).listen, 1);
    t.reads("hints \"PTT\" \"Talk\" \"SIDE1\" \"Stop\" \"OK\" \"Go\"");
    t.shows("Listen");
    t.shows("Quiet  \u{b7} PTT talks here");
    sweep(&mut t, 5, 90, 2, true);
    t.shows("Signal \u{b7} PTT talks here");
    t.tap(Key::Hash); // centre on the strongest: listening stops
    assert_eq!(sc(&t).listen, 0);
    sweep(&mut t, 5, 90, 3, false);
    t.tap(Key::Side(2));
    assert_eq!(sc(&t).listen, 2);
    t.reads("hints \"PTT\" \"Talk\" \"SIDE2\" \"Stop\" \"OK\" \"Go\"");
    t.knob(1);
    assert_eq!(sc(&t).listen, 0, "the knob moves the centre and sweeps");
    t.tap(Key::Side(1));
    t.tap(Key::Exit);
    assert_eq!(sc(&t).listen, 0, "BACK stops listening first");
    assert_eq!(t.name(), "Scope");
}

/// SCOPE-3: a centre typed while listening stops the listening and sweeps there.
#[test]
fn recentre_while_listening() {
    let mut t = open();
    sweep(&mut t, 5, 90, 1, false);
    t.tap(Key::Side(1));
    t.cmds();
    let cur = sc(&t);
    let s = scope::recentre(&mut t.app, cur, ferrite_core::freq::mhz(146));
    assert!(matches!(s, Screen::Scope(x) if x.listen == 0));
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::ScopeListen { freq: 0, .. })), "listening off");
}

/// SCOPE-10: the trigger set to listen: three sweeps over the line listen to the peak (BACK stops, in the
/// hints); its squelch closing after it was heard sweeps again.
#[test]
fn trigger_listens() {
    let mut t = open();
    t.app.set.scope_trig = 1;
    t.hold(Key::Digit(2)); // the trigger line low
    for k in 1..=3 {
        sweep(&mut t, 7, 120, k, false);
    }
    assert_eq!(sc(&t).listen, 3, "{:?}", sc(&t));
    t.reads("hints \"PTT\" \"Talk\" \"BACK\" \"Stop\" \"OK\" \"Go\"");
    let xl = ferrite_ui::fonts::LARGE && ferrite_ui::panel::W < 320; // (Ferrite XL: on two lines, "ms" never alone on the second)
    t.shows(if xl { "10.0 ms \u{b7} Mon" } else { "60 bars \u{b7} 25k \u{b7} 10.0 ms \u{b7} Mon" }); // the trigger named in the info line, all of it shown
    t.hides("Monitor");
    assert!(t.px(50, 162, ferrite_ui::gfx::RED) > 0, "the trigger line and the bar over it red");
    sweep(&mut t, 7, 120, 4, true);
    assert!(sc(&t).heard);
    sweep(&mut t, 7, 120, 5, false);
    assert_eq!(sc(&t).listen, 0, "it went quiet: sweeping again");
}

/// SCOPE-10: the trigger set to log says so in a toast.
#[test]
fn trigger_logs() {
    let mut t = open();
    t.app.set.scope_trig = 2;
    t.hold(Key::Digit(2));
    for k in 1..=3 {
        sweep(&mut t, 7, 120, k, false);
    }
    assert!(t.toast().starts_with("Over the line / "), "{}", t.toast());
    assert_eq!(sc(&t).listen, 0);
}

/// SCOPE-6, SCOPE-6.2: on out of the box; each sweep paints one row (3 px on the RT-950) of the levels' colours (on
/// the bars' scale: autogain's over this noise, -120 to -64 dBm on the RT-950) in the band under the graph's labels
/// (y 144 to 222 on the RT-950), the row after it dark; after the band's rows (26) it starts at the top. (The short
/// screen's numbers from the same constants.)
#[test]
fn waterfall_rows() {
    use scope::{WF_ROW as RH, WF_ROWS as N, WF_Y};
    use ferrite_ui::panel::W;
    let mut t = open();
    assert!(t.app.set.scope_wf, "on by default (decision 533)");
    let band = |t: &T, c: u16| t.px(WF_Y, WF_Y + N * RH, c);
    sweep(&mut t, 3, 200, 1, false);
    let bw = (W / scope::bars_n(&t.app) as i32).max(1);
    assert_eq!(band(&t, scope::heat(200, 40, 40 + scope::AUTO_SPAN)), (bw * RH) as usize, "one row's peak: one bar wide, a row high");
    assert!(band(&t, scope::heat(40, 40, 40 + scope::AUTO_SPAN)) > 0, "the noise's colour");
    // Row k of the band holds sweep k (mod N); the one after the newest is background.
    let row_has = |t: &T, k: i32, c: u16| t.px(WF_Y + RH * k, WF_Y + RH * (k + 1), c);
    assert_eq!(row_has(&t, 1, scope::heat(200, 40, 40 + scope::AUTO_SPAN)), (bw * RH) as usize, "sweep 1 in row 1");
    for k in 2..=N as u8 + 1 {
        sweep(&mut t, k as usize, 200, k, false);
    }
    assert_eq!(row_has(&t, 1, scope::heat(200, 40, 40 + scope::AUTO_SPAN)), (bw * RH) as usize, "sweep N + 1 wrapped to row 1");
    assert_eq!(row_has(&t, 2, ferrite_ui::gfx::BG), (W * RH) as usize, "the next row's place dark");
    assert_eq!(row_has(&t, N - 1, scope::heat(200, 40, 40 + scope::AUTO_SPAN)), (bw * RH) as usize, "sweep N - 1 still in the last row");
    let colours: std::collections::BTreeSet<u16> = (0..=255u8).step_by(8).map(|v| scope::heat(v, 40, 40 + scope::AUTO_SPAN)).collect();
    assert!(colours.len() >= 5, "dark blue through teal and green to amber: {colours:?}");
}

/// SCOPE-6.1: the waterfall on draws the graph shorter (on the RT-950 72 px high, base at y 122, labels under it);
/// off, the graph is full height (112 px, base 162) with nothing under its labels. Turning it either way with the
/// scope up redraws the area once: no line, bar or row is left where the other layout had it.
#[test]
fn waterfall_layout() {
    use ferrite_ui::gfx::{BG, LINE};
    use ferrite_ui::panel::W;
    use scope::{BASE, BASE_WF, BOX_Y, TOP, WF_ROW, WF_ROWS, WF_Y};
    let mut t = open();
    let base_line = |t: &T, y: i32| t.px(y, y + 1, LINE) == W as usize;
    let tallest = |t: &T| (TOP..BASE + 8).find(|&y| t.px(y, y + 1, ferrite_ui::gfx::AMBER) > 0);
    let band = (WF_Y, WF_Y + WF_ROWS * WF_ROW);
    // the marker's bar at the centre, as strong as the graph goes
    let mid = scope::bars_n(&t.app) / 2;
    sweep(&mut t, mid, 255, 1, false);
    assert!(base_line(&t, BASE_WF) && !base_line(&t, BASE), "on: the base at {BASE_WF}");
    assert_eq!(tallest(&t), Some(TOP), "on: a full bar is the shorter graph's height");
    assert!(t.px(band.0, band.1, scope::heat(40, 40, 40 + scope::AUTO_SPAN)) > 0, "on: a row in the band");
    for (wf, sweeps) in [(false, 2u8), (true, 3)] {
        t.app.set.scope_wf = wf;
        sweep(&mut t, mid, 255, sweeps, false);
        let base = scope::graph_base(wf);
        let other = scope::graph_base(!wf);
        assert!(base_line(&t, base) && !base_line(&t, other), "{wf}: its base line, not the other's");
        assert_eq!(tallest(&t), Some(TOP), "{wf}: a full bar reaches the graph's top");
        if wf {
            assert!(t.px(band.0, band.1, scope::heat(255, 40, 40 + scope::AUTO_SPAN)) > 0, "on again: the row at once");
            assert_eq!(t.px(BASE, BASE + 1, LINE), 0, "no line left from the taller graph");
        } else {
            assert_eq!(t.px(BASE + 20, BOX_Y, BG), (W * (BOX_Y - BASE - 20)) as usize, "off: nothing under the labels");
        }
    }
}

/// SCOPE-6.1, SCOPE-10: heights count on the full graph whichever way it is drawn: the same bar is over the
/// same trigger line (red) in both layouts, only drawn shorter with the waterfall on.
#[test]
fn trigger_level_same_either_way() {
    let (full, short) = (scope::BASE - scope::TOP, scope::BASE_WF - scope::TOP);
    assert!(ferrite_ui::widgets::SHORT || (full, short) == (112, 72));
    assert_eq!(scope::drawn_h(full, full), full);
    assert_eq!(scope::drawn_h(full, short), short);
    assert_eq!(scope::drawn_h(1, short), 1, "a bar that shows keeps a pixel");
    assert_eq!(scope::drawn_h(0, short), 0);
    for wf in [false, true] {
        let mut t = open();
        t.app.set.scope_wf = wf;
        t.app.set.scope_line = 5;
        let h = scope::line_h(5);
        // autogain over the floor of 40 (2 px a dB on the RT-950): the lowest level on the line, and one a dB under it
        let on = (40u8..=255).find(|&v| scope::bar_h(v, 40, 40 + scope::AUTO_SPAN) >= h).unwrap();
        for (k, (peak, red)) in [(on - 1, false), (on, true)].into_iter().enumerate() {
            sweep(&mut t, 7, peak, k as u8 + 1, false);
            // the dashed line is one red row; a red bar is many
            let bar_red = (scope::TOP..scope::graph_base(wf)).filter(|&y| t.px(y, y + 1, ferrite_ui::gfx::RED) > 0).count();
            assert_eq!(bar_red > 1, red, "{wf}: peak {peak} against the line at {h}");
        }
    }
}

/// SCOPE-2: the step label, short: hundreds of kHz in M, fractions kept.
#[test]
fn step_labels() {
    let mut b = Buf::<40>::new();
    for (f, want) in [(140_000u32, "1.4M"), (100_000, "1M"), (1_250, "12.5k"), (80_000, "800k"), (125, "1.25k")] {
        b.clear();
        scope::khz(f, &mut b);
        assert_eq!(b.as_bytes(), want.as_bytes(), "{f}");
    }
}

/// The scope with the scale set by hand to lo..hi (levels, dBm + 160).
fn manual(t: &mut T, lo: u8, hi: u8) {
    let s = sc(t);
    t.app.screen = Screen::Scope(Scope { lo, hi, ..s });
}

fn scale(t: &T) -> String {
    let u = t.ui();
    let l = u.lines().find(|l| l.starts_with("scope centre=")).unwrap_or("");
    let a = l.find("scale=\"").map(|i| i + 7).unwrap_or(0);
    String::from(l[a..].split('"').next().unwrap_or(""))
}

/// SCOPE-3, SCOPE-8, SCOPE-15: from autogain over noise at -120 dBm (-120/-64), each press from the one before:
/// up lowers the scale 5 dB (the signals rise), down raises it, 2 zooms in, 5 zooms out; the first of them is manual
/// gain (amber); 9 is autogain again (grey).
#[test]
fn gain_keys() {
    let mut t = open();
    sweep(&mut t, 5, 40, 1, false);
    assert_eq!(scale(&t), "-120/-64 dBm");
    t.reads("manual=0");
    t.shows(drawn_scale("-120/-64 dBm"));
    let amber_head = |t: &T| t.px(21, 39, ferrite_ui::gfx::AMBER);
    assert_eq!(amber_head(&t), 0, "autogain: grey");
    for (k, want) in [(Key::Up, "-125/-69"), (Key::Down, "-120/-64"), (Key::Down, "-115/-59"), (Key::Digit(2), "-110/-64"), (Key::Digit(5), "-115/-59"), (Key::Digit(5), "-120/-54")] {
        t.tap(k);
        assert_eq!(scale(&t), std::format!("{want} dBm"), "{k:?}");
        t.reads("manual=1");
    }
    t.shows(drawn_scale("-120/-54 dBm"));
    assert!(amber_head(&t) > 0, "manual gain: amber");
    sweep(&mut t, 5, 70, 2, false);
    assert_eq!(scale(&t), "-120/-54 dBm", "a sweep doesn't move a manual scale");
    t.tap(Key::Digit(9));
    assert_eq!(scale(&t), "-120/-64 dBm", "9: autogain again");
    t.reads("manual=0");
    assert_eq!(amber_head(&t), 0, "autogain: grey again");
}

/// SCOPE-8: before a sweep autogain reads "auto"; manual gain then starts from -120 dBm. Holding up repeats.
#[test]
fn gain_before_a_sweep_and_held() {
    let mut t = open();
    assert_eq!(scale(&t), "auto");
    t.shows("auto");
    t.tap(Key::Up);
    assert_eq!(scale(&t), "-125/-69 dBm");
    t.press(Key::Up, 1500);
    let s = sc(&t);
    assert!(s.lo < 30, "held: it repeats ({})", s.lo as i16 - 160);
    assert_eq!(s.hi - s.lo, 56, "the span kept");
}

/// SCOPE-8: the scale stays within -150 to +40 dBm and at least 10 dB wide: a zoom in past 10 dB does nothing, a
/// move at a limit stops there with the span kept, a zoom out stops at the limits.
#[test]
fn gain_limits() {
    let mut t = open();
    sweep(&mut t, 5, 40, 1, false);
    for _ in 0..60 {
        t.tap(Key::Down);
    }
    assert_eq!(scale(&t), "-16/40 dBm", "down to the top limit, the span kept");
    for _ in 0..60 {
        t.tap(Key::Up);
    }
    assert_eq!(scale(&t), "-150/-94 dBm", "up to the bottom limit, the span kept");
    for _ in 0..10 {
        t.tap(Key::Digit(2));
    }
    assert_eq!(scale(&t), "-130/-114 dBm", "zoomed in to 16 dB: one more would be 6");
    t.tap(Key::Up);
    t.tap(Key::Up);
    assert_eq!(scale(&t), "-140/-124 dBm");
    t.tap(Key::Up);
    t.tap(Key::Up);
    t.tap(Key::Up);
    assert_eq!(scale(&t), "-150/-134 dBm", "the span kept at the limit");
    manual(&mut t, 10, 30);
    t.tap(Key::Digit(2));
    assert_eq!(scale(&t), "-145/-135 dBm", "zoomed in to 10 dB");
    t.tap(Key::Digit(2));
    assert_eq!(scale(&t), "-145/-135 dBm", "no closer than 10 dB");
    for _ in 0..40 {
        t.tap(Key::Digit(5));
    }
    assert_eq!(scale(&t), "-150/40 dBm", "zoomed out to both limits");
}

/// SCOPE-8: manual gain isn't saved: it survives the centre's entry and coming back, and the scope opens in
/// autogain again.
#[test]
fn gain_not_saved() {
    let mut t = open();
    sweep(&mut t, 5, 40, 1, false);
    t.tap(Key::Up);
    t.tap(Key::Digit(0));
    assert!(matches!(t.screen(), Screen::Entry(_)), "{}", t.name());
    t.tap(Key::Exit);
    assert_eq!(t.name(), "Scope");
    assert_eq!(scale(&t), "-125/-69 dBm", "back from the entry: still by hand");
    t.app.go_home();
    t.open(Dest::BandScope);
    assert_eq!(sc(&t).lo, 0, "opened again: autogain");
}

/// SCOPE-8: on a manual scale a bar at max is the full graph, halfway half of it, min a pixel.
#[test]
fn bars_on_a_manual_scale() {
    // the waterfall's on: the graph stands on BASE_WF (122 on the RT-950, from TOP 50: 72 px)
    use scope::{BASE_WF, TOP};
    let tallest = |t: &T| (TOP..BASE_WF).find(|&y| t.px(y, y + 1, ferrite_ui::gfx::AMBER) > 0);
    let mut t = open();
    let mid = scope::bars_n(&t.app) / 2;
    manual(&mut t, 40, 80);
    for (k, (v, top)) in [(80u8, TOP), (60, BASE_WF - (BASE_WF - TOP) / 2), (40, BASE_WF - 1), (20, BASE_WF - 1)].into_iter().enumerate() {
        sweep(&mut t, mid, v, k as u8 + 1, false);
        assert_eq!(tallest(&t), Some(top), "level {v} on 40..80 (the marker's bar)");
    }
}

/// SCOPE-6: each waterfall row is coloured on the scale in effect when its sweep came in: a peak 20 dB over the
/// noise is amber on a 20 dB scale, a cooler colour on autogain's 56 dB.
#[test]
fn waterfall_follows_the_scale() {
    let mut t = open();
    sweep(&mut t, 3, 60, 1, false);
    use ferrite_ui::panel::W;
    use scope::{WF_ROW, WF_Y};
    let row = |t: &T, k: i32, c: u16| t.px(WF_Y + WF_ROW * k, WF_Y + WF_ROW * (k + 1), c);
    assert_eq!(row(&t, 1, ferrite_ui::gfx::AMBER), 0, "autogain: not amber");
    manual(&mut t, 40, 60);
    sweep(&mut t, 3, 60, 2, false);
    let bw = (W / scope::bars_n(&t.app) as i32).max(1);
    assert_eq!(row(&t, 2, ferrite_ui::gfx::AMBER), (bw * WF_ROW) as usize, "on 40..60: amber");
    assert_eq!(row(&t, 1, ferrite_ui::gfx::AMBER), 0, "the earlier row as it was");
}

/// SCOPE-8, SCOPE-10: the trigger line is judged on the scale showing: the same peak is over it in autogain and
/// under it on a wide manual scale.
#[test]
fn trigger_on_the_scale() {
    for (wide, listens) in [(false, true), (true, false)] {
        let mut t = open();
        t.app.set.scope_trig = 1;
        t.app.set.scope_line = 5;
        if wide {
            manual(&mut t, 40, 200);
        }
        for k in 1..=3 {
            sweep(&mut t, 7, 80, k, false);
        }
        assert_eq!(sc(&t).listen == 3, listens, "wide {wide}");
    }
}

/// SCOPE-3, SCOPE-9: 1 steps Bars, 3 steps Step (each wrapping; Step from 5 kHz), saved as the settings are, each
/// with a popup: listening stops, the marker goes back to the centre and the sweep starts again around the same
/// centre.
#[test]
fn bars_and_step_keys() {
    let mut t = open();
    sweep(&mut t, 5, 90, 1, false);
    t.tap(Key::Right);
    t.tap(Key::Side(1));
    assert_eq!(sc(&t).listen, 1);
    let c = t.app.radio.centre;
    t.cmds();
    t.tap(Key::Digit(1));
    assert_eq!(scope::bars_n(&t.app), 120);
    assert_eq!(t.toast(), "Bars / 120");
    assert_eq!((sc(&t).listen, sc(&t).marker), (0, 60), "listening stopped, the marker in the centre");
    let cmds = t.cmds();
    assert!(cmds.iter().any(|x| matches!(x, RadioCmd::ScopeListen { freq: 0, .. })), "{cmds:?}");
    assert!(cmds.contains(&RadioCmd::Sweep { centre: c, step: 2500, on: true }), "{cmds:?}");
    for want in [240, 30, 60] {
        t.tap(Key::Digit(1));
        assert_eq!(scope::bars_n(&t.app), want);
    }
    t.tap(Key::Right);
    t.tap(Key::Digit(3));
    assert_eq!((t.toast().as_str(), scope::step_of(&t.app), sc(&t).marker), ("Step / 50 kHz", 5000, 30));
    t.tap(Key::Digit(3));
    assert_eq!(t.toast(), "Step / 100 kHz");
    t.tap(Key::Digit(3));
    assert_eq!((t.toast().as_str(), scope::step_of(&t.app)), ("Step / 5 kHz", 500), "wraps to 5 kHz, nothing under it");
    assert!(t.cmds().contains(&RadioCmd::Sweep { centre: c, step: 500, on: true }));
    assert_eq!(t.app.set.scope_step as usize, scope::STEP_MIN, "saved");
}

/// SCOPE-9: a saved step under 5 kHz is 5 kHz on the scope; the scope's Step list starts at 5 kHz.
#[test]
fn no_step_under_5k() {
    let mut t = open();
    t.app.set.scope_step = 5; // 2.5 kHz
    assert_eq!(scope::step_of(&t.app), 500);
    t.tap(Key::Digit(3));
    assert_eq!(t.toast(), "Step / 6.25 kHz");
    let v = crate::screens::groups::all_values();
    let (_, steps) = v.iter().find(|(p, _)| *p == [3, 1, 2]).unwrap();
    assert_eq!(steps.first().map(|s| s.as_str()), Some("5 kHz"), "{steps:?}");
    assert_eq!(steps.len(), 8, "{steps:?}");
}

/// SCOPE-3: 0, 4, 6, 7 and 8 open the centre's entry with nothing typed.
#[test]
fn digits_open_an_empty_entry() {
    for d in [0, 4, 6, 7, 8] {
        let mut t = open();
        t.tap(Key::Digit(d));
        match t.screen() {
            Screen::Entry(e) => assert_eq!((e.to, e.n), (crate::screens::entry::EntryFor::ScopeCentre, 0), "{d}"),
            s => panic!("{d}: {}", s.name()),
        }
    }
}

/// SCOPE-2: the marker box gives the level in dBm, "- dBm" with no reading; listening, the level of the bar heard.
#[test]
fn marker_level_in_dbm() {
    let mut t = open();
    t.shows("- dBm");
    let mid = scope::bars_n(&t.app) / 2;
    sweep(&mut t, mid, 90, 1, false);
    t.shows("-70 dBm");
    t.hides("S9");
    t.tap(Key::Side(2)); // the strongest: the marker's bar here
    sweep(&mut t, mid, 100, 2, true);
    t.shows("-60 dBm");
}

/// SCOPE-2, SCOPE-15: the widest readouts fit (the cut-off check): the scale, the band name beside the centre, and
/// the marker box's level beside a four-digit frequency.
#[test]
fn readouts_fit() {
    for c in [ferrite_core::freq::mhz(136) + 97_500, ferrite_core::freq::mhz(1299) + 97_500, ferrite_core::freq::mhz(156) + 80_000] {
        let mut t = open();
        t.app.radio.centre = c;
        let n = scope::bars_n(&t.app);
        let mut bars = [0u8; SCOPE_BARS];
        bars[..n].fill(1);
        bars[n / 2] = 255;
        t.live.mode = ModeLive::Scope { centre: c, bars, n: n as u8, sweeps: 1, listen: 0, open: false };
        manual(&mut t, 10, 20);
        t.wait(100);
        t.shows(drawn_scale("-150/-140 dBm"));
        t.shows("95 dBm");
        bars[n / 2] = 1;
        t.live.mode = ModeLive::Scope { centre: c, bars, n: n as u8, sweeps: 2, listen: 0, open: false };
        t.wait(100);
        t.shows("-159 dBm");
    }
}

/// The scale readout as the screen draws it: without " dBm" where the layout leaves the unit off (Ferrite XL's
/// 16 px, `SCALE_UNIT`).
fn drawn_scale(s: &str) -> &str {
    if scope::SCALE_UNIT { s } else { s.strip_suffix(" dBm").unwrap_or(s) }
}

/// SCOPE-3.1 (#680): listening starts in the active slot's mode, NAM included (airband played as FM before);
/// \* steps FM, NFM, AM, NAM from there and listens again in the new mode.
#[test]
fn listens_in_the_slots_mode() {
    let mut t = T::ready();
    let a = t.app.active as usize;
    t.app.slots[a].cfg_mut().mode = 7;
    t.open(Dest::BandScope);
    assert_eq!(sc(&t).mode, 7);
    sweep(&mut t, 5, 90, 1, false);
    t.cmds();
    t.tap(Key::Side(1));
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::ScopeListen { freq, mode: 7 } if *freq != 0)), "NAM");
    t.tap(Key::Star);
    assert_eq!(sc(&t).mode, 0, "NAM steps to FM");
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::ScopeListen { freq, mode: 0 } if *freq != 0)), "FM");
    for want in [1, 2, 7] {
        t.tap(Key::Star);
        assert_eq!(sc(&t).mode, want);
    }
    // a mode the scope doesn't have (WFM) opens in FM
    t.tap(Key::Exit);
    t.app.slots[a].cfg_mut().mode = 6;
    t.open(Dest::BandScope);
    assert_eq!(sc(&t).mode, 0);
}
