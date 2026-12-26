//! Home's other two layouts in Ferrite XL (`ui-rt950xl`; manual chapter 6, HOME-3; HomeB and HomeC mock-ups): the
//! RT-950's (`screens/layouts.rs`) in the 16 px text, the rows a little taller and the fields wider. The keys are
//! home's in every layout (HOME-3, NAV-6); only the drawing differs.

use crate::screens::layouts::STRIP_STEP;
use crate::screens::activity::ACT_BUCKETS;
use crate::screens::shared::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{band_name, card_tone, mode_chip, shift_text, Item, STEPS};
use crate::App;
use ferrite_core::msg::{LiveAll, ModeLive, SCOPE_BARS, SLOTS};
use ferrite_ui::assets::*;
use ferrite_ui::fonts::*;
use ferrite_ui::canvas;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Single + scope: the header's rows (top, bottom, baseline), as the editors' slot line; the settings' first row;
/// the S-meter's bars (its peak above, its scale under); the scope strip's top; the other slots' lines.
/// (its baseline the slot letter's and the RX tag's)
const HY: (i32, i32, i32) = (crate::screens::xl::HEAD.0, 43, crate::screens::xl::HEAD.0 + 15);
const SET_Y: i32 = 98;
const METER_Y: i32 = 182;
const STRIP_Y: i32 = 211;
const STRIP_H: i32 = 22;
const LINES_Y: i32 = 252;
/// The S reading's width at the right of the meter's scale ("+60").
const S_SW: i32 = 32;
/// Watch + activity: the three cards' top and height (4 px apart, 5 px clear of the bars, as the Watch cards).
const ACT_TOP: i32 = w::SBAR_H + 5;
const ACT_H: i32 = 85;
/// Where a card's value line has the tone.
const TONE_X: i32 = 59;

/// Single + scope (HomeB).
pub(crate) fn single(app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let live = cx.live;
    let a = app.active;
    let lv = live.slots[a as usize];
    let f = app.shown_freq(a, live);
    let fl = app.label(a, f); // VFO-18.2: the 8.33 kHz channel name
    let (state, sc) = app.state(a, live);
    // TSRCH-13: a tone hint takes the state's place, in a wider field; so does a long state (BCR-15).
    let mut ht = Buf::<24>::new();
    if wide_state(state, &lv, app.card_cfg(a, *app.slots[a as usize].cfg(), live, cx.store).rx_tone, &mut ht) {
    } else if state.len() > 8 {
        ht.set(state.as_bytes());
    }
    let mut h = Buf::<32>::new();
    app.head_text(a, live, cx.store, &mut h);
    if app.dirty(1, Mix::new().h(&a).h(&h).h(&state).h(&ht).h(&sc).get()) {
        w::badge(lcd, 8, HY.0, a, true, BG);
        let ww = (text4_width(ht.as_bytes(), &BODY) + 2).max(HEARD_W);
        // HOME-4.3: the header takes what the state leaves; the state its own width at the right
        let rw = if ht.is_empty() { crate::screens::home::head_right_w(true, state, &Buf::new()) } else { ww };
        let hx = 30 + (W - 8 - rw - 6 - 30); // where the state's room starts
        // the header and the state in one band, the tag's rows whole (DISP-31: a tag moved by SLOT left its top and
        // bottom rows where the header now starts)
        canvas::banded(lcd, 30, HY.0 - 1, W - 30, w::TAG_H + 1, BG, |lcd| {
            w::field(lcd, 30, hx - 30, HY.0, HY.1, HY.2, w::fit_name(crate::screens::xl::no_lead(h.as_bytes(), &BODY, hx - 34), &BODY, hx - 34), const { &w::st(&BODY, SUB, BG, Align::Left) });
            if !ht.is_empty() {
                w::field(lcd, W - 8 - ww, ww, HY.0, HY.1, HY.2, ht.as_bytes(), &w::st(&BODY, sc, BG, Align::Right));
            } else if state == "RX muted" {
                // HOME-15.3: the RX tag, "Muted" left of it
                let tw = w::tag(lcd, W - 8, HY.0 - 1, b"RX", GREEN, BG);
                w::field(lcd, hx, W - 8 - tw - 4 - hx, HY.0, HY.1, HY.2, b"Muted", &w::st(&BODY, sc, BG, Align::Right));
            } else if matches!(state, "RX" | "TX" | "MON" | "WFM") {
                w::tag(lcd, W - 8, HY.0 - 1, state.as_bytes(), sc, BG);
            } else if state != "idle" {
                w::field(lcd, hx, W - 8 - hx, HY.0, HY.1, HY.2, state.as_bytes(), &w::st(&BODY, sc, BG, Align::Right));
            }
        });
    }
    // Channel mode: the name large, the frequency small under it (HOME-4).
    let name = app.card_name(a, live, cx.store);
    // HOME-19: the channel's distance and direction right of the small frequency (only under a name)
    let pl = if name.is_empty() { Buf::new() } else { crate::screens::home::place(app, a, live, cx.store) };
    if let Some(clear) = app.dirty_shape(2, Mix::new().h(&fl).h(&name).h(&pl).get(), name.is_empty()) {
        redraw_box!(clear, lcd, (8, 44, W - 16, 52, BG), {
            if name.is_empty() {
                w::freq_centred(lcd, 8, W - 8, 90, fl, &DIG_46, &DIG_28, FREQ, SUB, BG); // HOME-3: centred
            } else {
                // 26 px when the whole name fits, else 22 px (HOME-4.3).
                let nb = name.as_bytes();
                let (font, base) = if text4_width(nb, &NAME_26) <= W - 16 { (&NAME_26, 72) } else { (&NAME_22, 70) };
                w::field(lcd, 8, W - 16, 45, 78, base, w::fit(nb, font, W - 16), &w::st(font, TEXT, BG, Align::Left));
                let pw = crate::screens::home::place_field(lcd, W - 8, 78, 96, 94, pl.as_bytes(), BG);
                w::freq(lcd, 8, W - 8 - pw, 94, fl, &DIG_17, &DIG_17, SUB, SUB, BG);
            }
        });
    }
    // The settings, label over value (HOME-4): mode, tone, power; step, offset, squelch.
    // as the radio has them: FM, no tone and the APRS power on the APRS slot, not what C held before (APRS-15.3)
    let cfg = app.card_cfg(a, app.tuned_cfg(a), live, cx.store); // SCAN-28: a channel scan's stop
    let mut v = [Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new()];
    mode_chip(&cfg, &mut v[0]);
    card_tone(&cfg, &mut v[1]);
    if v[1].is_empty() {
        v[1].set(b"None");
    }
    v[2].set(crate::screens::transmit::power_name(app, a).as_bytes());
    let st = STEPS[cfg.step as usize % STEPS.len()].1;
    match st.strip_suffix(" kHz") {
        Some(k) => {
            v[3].set(k.as_bytes());
            v[3].push(b"k");
        }
        None => v[3].set(st.as_bytes()),
    }
    shift_text(&cfg, false, &mut v[4]);
    if v[4].is_empty() {
        v[4].set(b"Simplex");
    }
    let mut sq = Buf::<16>::new();
    app.item_text(Item::Squelch, false, &mut sq);
    v[5] = sq;
    const LABELS: [&str; 6] = ["Mode", "Tone", "Power", "Step", "Offset", "SQL"];
    let bcast = crate::screens::home::card_kind(app, a) == 2;
    // BCR-26: the broadcast slot's report (signal in dBuV, SNR, stereo pilot, RDS) while it plays.
    let (ps, rt, rssi, snr, stereo) = match live.mode {
        ModeLive::Fm { ps, rt, rssi, snr, stereo, .. } if bcast && app.bcast_slot() == Some(a) && app.radio.fm_on => (ps, rt, rssi, snr, stereo),
        _ => ([b' '; 8], [0; 64], 0, 0, false),
    };
    if app.dirty(13, Mix::new().h(&bcast).get()) {
        // the broadcast's rows or the settings gone whole: neither covers all of the other
        lcd.fill(0, SET_Y, W, 80, BG);
        app.drawn.hash[3..9].fill(0);
    }
    if bcast {
        // The signal and SNR with the stereo pilot under the frequency, as the cards and the FM screen show them;
        // then the RDS text wrapped in the settings' place (three lines hold the 64 characters).
        let mut sig = Buf::<24>::new();
        if rssi > 0 {
            let _ = ufmt::uwrite!(sig, "{} dBuV \u{b7} SNR {} dB", rssi, snr);
        }
        if app.dirty(4, Mix::new().h(&sig).h(&stereo).h(&2u8).get()) {
            // the signal on its line, the stereo tag under it (beside it, "49 dBuV · SNR 24 dB" leaves it no room)
            canvas::banded(lcd, 8, SET_Y, W - 16, 42, BG, |lcd| {
                w::field(lcd, 8, W - 16, SET_Y, SET_Y + 20, SET_Y + 16, sig.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
                if stereo {
                    w::tag(lcd, 8 + text4_width(b"STEREO", &BODY_B) + 10, SET_Y + 21, b"STEREO", SUB, BG);
                }
            });
        }
        let text = crate::bcast::rds_text(&ps, &rt);
        if app.dirty(3, Mix::new().h(&text).h(&2u8).get()) {
            // two lines of it under the stereo tag: a radio text longer than they hold ends at its last whole word
            canvas::banded(lcd, 8, SET_Y + 42, W - 16, 38, BG, |lcd| {
                let t: &[u8] = if text.is_empty() { b"No RDS" } else { crate::screens::xl::wrap_start(text, &BODY, W - 16, 2) };
                w::wrap(lcd, 8, W - 16, SET_Y + 42, SET_Y + 80, SET_Y + 42 + BODY_ASC - 2, BODY_STEP, t, &BODY, if text.is_empty() { DIM } else { TEXT }, BG);
            });
        }
        for i in 5..9 {
            app.dirty(i, Mix::new().h(&2u8).get()); // drawn again when the slot leaves the band
        }
    }
    // the columns as wide as what they hold: the middle one the widest (Offset's "TX 145.920", 100 px), the left
    // one Step's "100 Hz", the right one "Power"
    const COLS: [(i32, i32); 3] = [(8, 60), (72, 102), (178, W - 4 - 178)];
    for (i, l) in LABELS.iter().enumerate() {
        let (x, cw) = COLS[i % 3];
        let y = SET_Y + (i as i32 / 3) * 40;
        if !bcast && app.dirty(3 + i, Mix::new().h(&v[i]).get()) {
            w::field(lcd, x, cw, y, y + 20, y + 16, l.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            // (23 cm's "TX 1303.725" is a digit wider than the column: without the space)
            let t = crate::screens::layouts::tight_tx(&v[i], &BODY_B, cw);
            w::field(lcd, x, cw, y + 20, y + 40, y + 36, t.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        }
    }
    // S-meter with its scale. A broadcast slot's is the SI4732's signal on the FM screen's scale (0-70 dBuV, as
    // the cards), green while it plays (BCR-26); the BK4829's RSSI means nothing there.
    let (lit, on) = if bcast {
        ((rssi as u32 * w::METER_SEGS as u32 / 70).min(w::METER_SEGS as u32) as u8, app.bcast_heard(live) && app.bcast_slot() == Some(a))
    } else {
        (w::meter_level(lv.rssi), lv.squelch_open)
    };
    let col = if on { GREEN } else { DIM };
    // One meter, the active slot's: what another slot's left there is drawn over whole (a slot change).
    for o in (0..SLOTS).filter(|&o| o != a as usize) {
        app.drawn.meter[o] = None;
    }
    // SQL-12.3: 0 7 3 1 dBm shows the level as a number over the meter and its scale.
    let dbm = app.set.smeter_dbm && !bcast;
    if dbm {
        app.drawn.meter[a as usize] = None; // the bars come back whole
        let t = w::dbm_text(lv.rssi);
        if app.dirty(9, Mix::new().h(&t).h(&on).h(&true).get()) {
            w::field(lcd, 8, W - 14, METER_Y - 4, METER_Y + 28, METER_Y + 20, t.as_bytes(), &w::st(&TITLE, if on { GREEN } else { TEXT }, BG, Align::Left));
        }
    }
    if !dbm {
        // the held peak above the bar (none on a broadcast's signal)
        let peak = if bcast { 0 } else { app.meter_peak(a, live, lit) };
        let old = app.drawn.meter[a as usize].filter(|&(_, o, _)| o == on).map(|(l, _, k)| (l, k));
        if app.drawn.meter[a as usize] != Some((lit, on, peak)) {
            if old.is_none() {
                canvas::banded(lcd, 8, METER_Y - 4, W - 14, 4, BG, |_| {}); // what the dBm number left above the bars
            }
            w::meter_peak(lcd, 8, METER_Y, old, (lit, peak), col, BG);
            app.drawn.meter[a as usize] = Some((lit, on, peak));
        }
        let s = if bcast { Buf::new() } else { w::s_text(lv.rssi) };
        if app.dirty(9, Mix::new().h(&s).h(&bcast).get()) {
            canvas::banded(lcd, 8, METER_Y + 8, W - 14, 18, BG, |lcd| {
                if bcast {
                    for (i, t) in ["0", "10", "20", "30", "40", "50", "60"].iter().enumerate() {
                        lcd.text4_rows(8 + i as i32 * 200 / 7, METER_Y + 22, t.as_bytes(), &BODY, SUB, BG, METER_Y + 8, METER_Y + 26); // dBuV
                    }
                } else {
                    for (i, t) in ["1", "3", "5", "7", "9", "+20", "+40"].iter().enumerate() {
                        let x = 8 + [0, 20, 40, 60, 80, 120, 160][i];
                        lcd.text4_rows(x, METER_Y + 22, t.as_bytes(), &BODY, SUB, BG, METER_Y + 8, METER_Y + 26);
                    }
                    w::field(lcd, W - 6 - S_SW, S_SW, METER_Y + 8, METER_Y + 26, METER_Y + 22, s.as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Right) });
                }
            });
        }
    }
    // The scope strip (SCOPE strip from the sweep the tick keeps running).
    let (centre, bars) = match live.mode {
        ModeLive::Scope { centre, bars, .. } => (centre, bars),
        _ => (f, [0; SCOPE_BARS]),
    };
    // HOME-13: the strip and the other slots' lines wait while the knob turns.
    if !app.held(10) {
        if bcast || app.strip_blocked() {
            // HOME-14: the broadcast slot is active (or needs the relay); MODE-5.1: the APRS slot is, and APRS listens
            // (DEC-20: Pager mode's C the same); MODE-5.2: the active slot scans
            let note: &[u8] = if bcast {
                b""
            } else if app.scan_mask & 1 << a != 0 {
                b"Scope off: scanning" // MODE-5.2: the scan has the receiver
            } else if app.aprs_slot(a) {
                b"Scope off for APRS" // ("Scope off: APRS listens" is 230 px in the strip's 222)
            } else if a == crate::aprs::APRS_SLOT && app.pager_on() {
                b"Scope off for Pager"
            } else {
                b""
            };
            crate::screens::scope::strip_off(app, lcd, 10, STRIP_Y, STRIP_H, note);
        } else if app.strip_paused {
            crate::screens::scope::strip_off(app, lcd, 10, STRIP_Y, STRIP_H, b"Scope paused"); // MODE-5.1: # paused it
        } else {
            crate::screens::scope::strip(app, lcd, 10, STRIP_Y, STRIP_H, centre, STRIP_STEP, &bars[..crate::screens::scope::STRIP_BARS]);
        }
    }
    // The other slots, a line each.
    for (i, o) in (0..SLOTS as u8).filter(|&o| o != a).enumerate() {
        let (st, c) = app.state(o, live);
        let sl = app.slot(o);
        let mut t = Buf::<40>::new();
        t.push(w::freq3(app.label(o, app.shown_freq(o, live))).as_bytes());
        t.push(" \u{b7} ".as_bytes());
        // APRS-15.3: the APRS slot is named for what holds it, never the channel C held before
        let holder = app.aprs_slot(o).then(|| app.aprs_holder()).flatten();
        match (holder, sl.ch.filter(|_| sl.on_channel())) {
            (Some(h), _) => t.push(h.name().as_bytes()),
            (None, Some(ch)) => t.push(ch.name()),
            (None, None) => t.push(band_name(sl.freq()).as_bytes()),
        }
        let y = LINES_Y + 22 * i as i32;
        let st = if st.len() > 9 { "relay" } else { st }; // "Watch off: relay" (BCR-15) in the line's room
        // MODE-5.1: while the strip sweeps, APRS waits: "paused" in amber (# pauses the strip to give it back)
        let (st, c) = if holder.is_some() && app.radio.mode == crate::screens::activity::Mode::Strip { ("paused", AMBER) } else { (st, c) };
        if !app.held(11 + i) && app.dirty(11 + i, Mix::new().h(&o).h(&t).h(&st).get()) {
            w::badge(lcd, 8, y + 2, o, false, BG);
            // a long channel name cut on purpose, to the room the state leaves
            w::field(lcd, 30, W - 122, y, y + 22, y + 17, w::fit_name(crate::screens::xl::no_lead(t.as_bytes(), &BODY, W - 122), &BODY, W - 122), const { &w::st(&BODY, TEXT, BG, Align::Left) });
            w::field(lcd, W - 92, 84, y, y + 22, y + 17, st.as_bytes(), &w::st(&BODY, c, BG, Align::Right)); // "scanning" whole
        }
    }
}

/// Watch + activity (HomeC): three equal cards, each with its last minute.
pub(crate) fn activity(app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let live: &LiveAll = cx.live;
    for s in 0..SLOTS as u8 {
        let p = s as usize;
        let (y, h) = (ACT_TOP + (ACT_H + 4) * s as i32, ACT_H);
        let lv = live.slots[p];
        let (state, sc) = app.state(s, live);
        let active = s == app.active;
        // HOME-13: while the knob turns only the active card follows, and its last minute waits too.
        if !active && app.held(R_FRAME + p) {
            continue;
        }
        // HOME-15.3, DEC-6.1.1 (ferrite#552): DTMF digits shown while receiving keep the green border here too
        let border = if active { BLUE } else if crate::screens::home::rx_border(state, lv.squelch_open) { GREEN } else { LINE };
        let geom = Mix::new().h(&s).h(&2u8).get() | 1;
        let drawn_before = app.drawn.hash[R_FRAME + p] != 0;
        if !app.dirty(R_FRAME + p, Mix::new().h(&s).h(&border).get()) {
            // unchanged
        } else if drawn_before && app.drawn.card[p] == geom {
            w::card_border(lcd, 6, y, W - 12, h, border, active, BG); // the border's colour alone (DISP-25)
        } else {
            app.drawn.card[p] = geom;
            lcd.fill(6, y, W - 12, h, BG);
            lcd.fill_r(6, y, W - 12, h, 3, SURFACE);
            w::card_border(lcd, 6, y, W - 12, h, border, active, BG);
            for r in [R_HEAD, R_FREQ, R_INFO, R_SUB] {
                app.drawn.hash[r + p] = 0;
            }
            app.drawn.hash[16 + p] = 0;
        }
        let mut head = Buf::<32>::new();
        app.head_text(s, live, cx.store, &mut head);
        let mut stt = Buf::<24>::new();
        stt.set(state.as_bytes());
        if state == "RX" {
            stt.push(b" ");
            // SQL-12.3: 0 7 3 1 dBm shows the level as a number here too, the S-reading's place.
            if app.set.smeter_dbm {
                stt.push(w::dbm_text(lv.rssi).as_bytes());
            } else {
                stt.push(w::s_text(lv.rssi).as_bytes());
            }
        } else {
            wide_state(state, &lv, app.card_cfg(s, *app.slots[s as usize].cfg(), live, cx.store).rx_tone, &mut stt); // TSRCH-13, DEC-6.1: in a wider field
        }
        // (as the large card: "Heard " goes where the tone would leave the header no room)
        if text4_width(stt.as_bytes(), &BODY) > 120 {
            if let Some(t) = stt.as_bytes().strip_prefix(b"Heard ") {
                stt = Buf::from(t);
            }
        }
        if app.dirty(R_HEAD + p, Mix::new().h(&head).h(&stt).h(&active).get()) {
            w::badge(lcd, 14, y + 4, s, active, BG);
            let f = if state == "RX" { &BODY_B } else { &BODY };
            // HOME-4.3: the state's own width (40 px to the heard state's, "RX -127 dBm" whole), so a zone name in the header has the rest
            let sw = if state == "heard" || state == "DTMF" || state == "CW" || state.len() > 8 { (text4_width(stt.as_bytes(), &BODY) + 2).max(HEARD_W) } else { (text4_width(stt.as_bytes(), f) + 6).max(40) }; // ("RX -93 dBm" whole)
            w::field(lcd, 36, W - 50 - sw, y + 3, y + 23, y + 19, w::fit_name(crate::screens::xl::no_lead(head.as_bytes(), &BODY, W - 56 - sw), &BODY, W - 56 - sw), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
            w::field(lcd, W - 14 - sw, sw, y + 3, y + 23, y + 19, stt.as_bytes(), &w::st(f, sc, SURFACE, Align::Right));
        }
        let f = app.shown_freq(s, live);
        let fl = app.label(s, f); // VFO-18.2
        // Channel mode: the name at the left, the frequency small at the right (HOME-4).
        let name = app.card_name(s, live, cx.store);
        let mut right = Buf::<16>::new();
        if lv.scanning {
            let _ = ufmt::uwrite!(right, "{} hits", lv.hits);
        } else if !name.is_empty() {
            right.set(w::freq3(fl).as_bytes());
        }
        let (x, c, fo) = if name.is_empty() { (150, TEXT, &BODY_B) } else { (146, SUB, &BODY) }; // (146: "1240.987")
        let info = app.dirty(R_INFO + p, Mix::new().h(&right).get());
        if app.dirty(R_FREQ + p, Mix::new().h(&fl).h(&name).get()) {
            // Off-screen, sent once with the text at its right, which shares the rows (DISP-25).
            canvas::banded(lcd, 15, y + 24, W - 29, 28, SURFACE, |b| {
                if name.is_empty() {
                    w::freq(b, 15, 135, y + 50, fl, &DIG_26, &DIG_17, TEXT, SUB, SURFACE);
                } else {
                    let nb = name.as_bytes();
                    // 22 px where the name fits, else the title's 20, else the 16 px bold ("Calling 2 m")
                    // (124: "1240.987" at the right starts where 130 ends)
                    let nw = if text4_width(w::freq3(fl).as_bytes(), &BODY) > 70 { 124 } else { 130 };
                    let font = if text4_width(nb, &NAME_22) <= nw { &NAME_22 } else if text4_width(nb, &TITLE) <= nw { &TITLE } else { &BODY_B };
                    w::field(b, 15, 130, y + 24, y + 52, y + 48, w::fit_name(nb, font, nw), &w::st(font, TEXT, SURFACE, Align::Left));
                }
                w::field(b, x, W - 14 - x, y + 28, y + 52, y + 48, right.as_bytes(), &w::st(fo, c, SURFACE, Align::Right));
            });
        } else if info {
            w::field(lcd, x, W - 14 - x, y + 28, y + 52, y + 48, right.as_bytes(), &w::st(fo, c, SURFACE, Align::Right));
        }
        let cfg = app.card_cfg(s, app.tuned_cfg(s), live, cx.store); // APRS-15.3: the APRS slot's, not what C held before; SCAN-28: a scan's stop
        // The value line in fixed columns (HOME-4): mode, tone, power pinned right; a scan's mode and last hit.
        let mut cols = [Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new()];
        if lv.scanning {
            cols[0].set(crate::slot::MODES[cfg.mode as usize % crate::slot::MODES.len()].as_bytes());
            if lv.hits > 0 && lv.last_hit != f {
                app.last_hit(s, live, cx.store, &mut cols[1]); // HOME-4.1: a channel scan's hit by name
            }
        } else if crate::screens::home::card_kind(app, s) == 2 {
            // BCR-26: WFM, as much of the RDS text as fits, the stereo pilot
            cols[0].set(b"WFM");
            if let ModeLive::Fm { ps, rt, stereo, .. } = live.mode {
                if app.bcast_slot() == Some(s) && app.radio.fm_on {
                    // (nine letters' room: the station's name, not the start of its text)
                    let name = crate::bcast::rds_text(&ps, &[0; 64]);
                    cols[1].set(w::fit_name(if name.is_empty() { crate::bcast::rds_text(&ps, &rt) } else { name }, &BODY, W - 132));
                    cols[2].set(if stereo { b"STEREO".as_slice() } else { b"" });
                }
            }
        } else {
            mode_chip(&cfg, &mut cols[0]);
            card_tone(&cfg, &mut cols[1]);
            cols[2].set(crate::screens::transmit::power_name(app, s).as_bytes());
        }
        // HOME-19: the channel's distance and direction between the tone and the power, where it fits
        let pl = activity_place(app, s, live, cx.store, &cols);
        if app.dirty(R_SUB + p, Mix::new().h(&cols).h(&pl).get()) {
            canvas::banded(lcd, 15, y + 52, W - 29, 20, SURFACE, |b| {
                w::field(b, 15, 40, y + 52, y + 72, y + 68, cols[0].as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
                // (a broadcast card's radio text here ends where the room does)
                let tw = W - 14 - TONE_X - text4_width(cols[2].as_bytes(), &BODY) - 8;
                w::field(b, TONE_X, tw, y + 52, y + 72, y + 68, w::fit_name(cols[1].as_bytes(), &BODY, tw), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
                let pw = text4_width(cols[2].as_bytes(), &BODY);
                w::field(b, W - 14 - pw, pw, y + 52, y + 72, y + 68, cols[2].as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
                // right-aligned 12 px short of the power, over the two fields' blank ends
                crate::screens::home::place_field(b, W - 26 - text4_width(cols[2].as_bytes(), &BODY), y + 52, y + 72, y + 68, pl.as_bytes(), SURFACE);
            });
        }
        // The last minute: a bar per 1.2 s bucket heard, newest at the right, on a dotted baseline.
        let act = app.radio.act[p];
        if !app.held(16 + p) && app.dirty(16 + p, Mix::new().h(&act).get()) {
            let (by, bh) = (y + 73, 10);
            canvas::banded(lcd, 14, by, W - 28, bh + 1, SURFACE, |b| {
                for i in 0..ACT_BUCKETS as i32 {
                    let x = 18 + (ACT_BUCKETS as i32 - 1 - i) * 6 + 10;
                    if act & 1 << i != 0 {
                        b.fill(x, by, 4, bh, w::slot_colour(s));
                    } else {
                        b.fill(x, by + bh - 1, 2, 1, DIM);
                    }
                }
            });
        }
    }
}


/// HOME-19: the place on the activity layout's value line, empty where it wouldn't fit between the tone and the power
/// (8 px clear after the tone, 12 before the power).
fn activity_place(app: &mut App, s: u8, live: &LiveAll, store: &impl ChannelStore, cols: &[Buf<16>; 3]) -> Buf<12> {
    let pl = crate::screens::home::place(app, s, live, store);
    let fits = !pl.is_empty() && text4_width(pl.as_bytes(), &BODY) + 8 <= W - 26 - text4_width(cols[2].as_bytes(), &BODY) - TONE_X - text4_width(cols[1].as_bytes(), &BODY);
    if fits { pl } else { Buf::new() }
}
