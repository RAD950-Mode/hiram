//! [`Home`]'s drawing in Ferrite XL (`ui-rt950xl`): the RT-950 Pro's three stacked cards in the 16 px text roles,
//! for old eyes. The compact cards drop their value line and the big card its mode chip (no room in the bigger text).
//! The RM-08 builds these same cards under its landscape rows (`rm08.rs`), for their geometry.

use crate::screens::home::*;
use crate::data::Data;
use ferrite_ui::assets::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{self, card_tone, mode_chip, shift_chip, shift_text};
use crate::App;
use ferrite_core::msg::{LiveAll, SLOTS};
use ferrite_ui::canvas;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;
use ferrite_ui::panel::W;

// Home's other two layouts, XL's own (the RT-950's are `screens/layouts.rs`).
#[path = "home/layouts.rs"]
mod layouts;

/// Watch layout: the slots always stacked A, B, C; the active one is the large card, in its own place.
/// The three cards fill the content area with 5 px clear above the hint bar, as below the status bar (HOME-11):
/// Ferrite XL's taller bars (23 and 24 px) leave 263 px for them, 7 px less than the RT-950's cards (124, 67, 67 and two 6 px gaps).
/// Ferrite Large (`fonts::LARGE`): the compact cards drop their value line and the big card its mode chip (the
/// bigger text has no room for them).
const CARD_TOP: i32 = w::SBAR_H + 5;
const CARD_BIG: i32 = 123;
const CARD_SMALL: i32 = 64;
const CARD_GAP: i32 = 6;
/// Top of the big card's chip row, from the card's top.
pub(crate) const CHIP_Y: i32 = if LARGE { 70 } else { 82 };

/// Where the cards' text sits, from the card's top: the normal build's numbers, or Ferrite Large's.
struct Geo {
    /// The header's top and baseline: big card, compact card.
    head_big: (i32, i32),
    head_small: (i32, i32),
    /// The big card's frequency box (top, height), its baseline, a name's two baselines (26, 22 px) and field
    /// (top, bottom), and the small frequency under a name.
    fbox: (i32, i32),
    f_base: i32,
    name_base: (i32, i32),
    name_box: (i32, i32),
    f_small_base: i32,
    /// HOME-19's distance and direction beside the small frequency: box (top, bottom) and baseline.
    place: (i32, i32, i32),
    /// The big card's S-meter row: text box (top, bottom, baseline) and the bar's top.
    s_row: (i32, i32, i32),
    meter_y: i32,
    /// A compact card's second row: its box (top, height), the frequency's and name's baselines, the right-hand
    /// text's box (top, bottom, baseline) and where it starts beside a frequency and beside a name.
    row: (i32, i32),
    row_end: i32,
    row_f_base: i32,
    row_name_base: i32,
    right: (i32, i32, i32),
    right_x: (i32, i32),
    /// An off card's OFF and hint baselines: big, compact (0: no hint).
    off_big: (i32, i32),
    off_small: (i32, i32),
}

const G: Geo = if LARGE {
    Geo {
        // (the header's baseline is the slot letter's and the RX tag's)
        head_big: (5, 21),
        head_small: (3, 19),
        fbox: (26, 43),
        f_base: 64,
        name_base: (48, 49),
        name_box: (26, 54),
        f_small_base: 67,
        place: (54, 70, 67),
        s_row: (95, 117, 113),
        meter_y: 104,
        row: (26, 32),
        row_end: 58,
        row_f_base: 52,
        row_name_base: 50,
        right: (32, 54, 50),
        right_x: (150, W - 14),
        off_big: (66, 96),
        off_small: (43, 60),
    }
} else {
    Geo {
        head_big: (7, 20),
        head_small: (5, 18),
        fbox: (28, 49),
        f_base: 67,
        name_base: (54, 52),
        name_box: (29, 60),
        f_small_base: 75,
        place: (61, 77, 75),
        s_row: (103, 120, 117),
        meter_y: 109,
        row: (25, 24),
        row_end: 49,
        row_f_base: 45,
        row_name_base: 44,
        right: (29, 47, 45),
        right_x: (130, 170),
        off_big: (70, 96),
        off_small: (45, 60),
    }
};
/// The header row's height, and where its text starts right of the slot's letter ("VFO · Broadcast" beside the
/// WFM tag).
const HL: i32 = BODY_LINE;
const HX: i32 = 32;
/// The S reading's width at the right of the big card's meter ("+60").
const S_W: i32 = if LARGE { 32 } else { 21 };

/// Where slot `s` is drawn when `active` is the active one (y, height): its card. (The contract's tests' item.)
#[cfg(test)]
pub(crate) fn slot_rect(s: u8, active: u8) -> (i32, i32) {
    card(s, active)
}

/// Nothing in the hint bar's place: the hints are drawn there.
#[inline(always)]
pub(crate) fn hint_strip(_app: &mut App, _lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) -> bool {
    false
}

/// Card position (y, height) of slot `s` when `active` is the large one (HOME-11).
pub(crate) fn card(s: u8, active: u8) -> (i32, i32) {
    let h = |i: u8| if i == active { CARD_BIG } else { CARD_SMALL };
    let y = CARD_TOP + (0..s).map(|i| h(i) + CARD_GAP).sum::<i32>();
    (y, h(s))
}

/// A box over home went (the quick menu, HOME-17; a shortcut's popup, HOME-8): in the cards layout (HOME-3's
/// Watch) the gaps it covered go back to the background, and the cards it covered are marked new, so the render
/// that follows draws each whole, recorded once and replayed into its own bands (DISP-29), straight from the box
/// to home (DISP-25). Only what the box covered is drawn again (Nov 9, 2026: the quick menu's repaint ran the whole
/// of home once per band, about 12 passes; a popup's cleared the box and redrew every region). False in the other
/// layouts: the caller repaints its own way.
pub(crate) fn uncover(app: &mut App, lcd: &mut impl Panel, (x, y, bw, bh): (i32, i32, i32, i32)) -> bool {
    if app.home_layout() != 0 {
        return false;
    }
    let a = app.active;
    // night red's second line round the active card (DISP-18) is in the gaps: `render` draws it over what the box left
    let line = |app: &App, s: u8| (s == a && ferrite_ui::theme::get() == ferrite_ui::theme::NIGHT_RED && card_kind(app, s) != 3) as i32;
    let mut above = y; // the box's rows not yet covered by a card or a gap
    for s in 0..SLOTS as u8 {
        let (cy, ch) = card(s, a);
        // the gap above this card, inside the box: the background it was before the box
        let (g0, g1) = (above.max(y), (cy - line(app, s)).min(y + bh));
        if g1 > g0 {
            lcd.fill(x, g0, bw, g1 - g0, BG);
        }
        if cy < y + bh && cy + ch > y {
            // drawn whole by the render that follows: its geometry and every part of it unknown
            let p = s as usize;
            app.drawn.card[p] = 0;
            app.drawn.meter[p] = None;
            for r in [R_FRAME, R_HEAD, R_FREQ, R_INFO, R_SUB] {
                app.drawn.hash[r + p] = 0;
            }
        }
        above = above.max(cy + ch + line(app, s));
    }
    if above < y + bh {
        lcd.fill(x, above, bw, y + bh - above, BG); // below the last card
    }
    // (that second line's rows weren't blanked: its open corners are)
    let (cy, ch) = card(a, a);
    for row in [cy - 1, cy + ch] {
        if line(app, a) != 0 && row >= y && row < y + bh {
            lcd.fill(5, row, 3, 1, BG);
            lcd.fill(W - 8, row, 3, 1, BG);
        }
    }
    // the sides of the cards (x 0-5 and W - 6..W) inside the box: background too
    for (sx, sw) in [(0, 6), (W - 6, 6)] {
        let (l, r) = (x.max(sx), (x + bw).min(sx + sw));
        if r > l {
            lcd.fill(l, y, r - l, bh, BG);
        }
    }
    true
}

/// BCR-26.9 (ferrite#178): on a channel with a name (as 0 2 4 shows it), the name goes beside the frequency, at the
/// right (the SNR's place on the large card, the stereo tag's on the small one); the frequency stays large.
fn bcast_card(app: &mut App, lcd: &mut impl Panel, live: &LiveAll, s: u8, y: i32, big: bool, name: &Buf<16>) {
    let p = s as usize;
    let f = (app.tuned_freq(s) / 1000) as u16;
    let mine = app.bcast_slot() == Some(s);
    let (stereo, rssi, snr, shown, is_rt, note) = bcast_shown(app, live, s);
    let text = shown.as_bytes();
    let tc = if note { DIM } else { TEXT };
    let mut fb = Buf::<8>::new();
    crate::screens::fm::fm_mhz(f, &mut fb);
    let mut snr_t = Buf::<16>::new();
    if rssi > 0 {
        let _ = uwrite!(snr_t, "SNR {} dB", snr);
    }
    let heard = app.bcast_heard(live) && mine;
    let nb = name.as_bytes();
    if big {
        // The frequency row: MHz at 28 px, the stereo tag and SNR at the right; on a named channel the name in
        // the SNR's place (BCR-26.9).
        if app.dirty(R_FREQ + p, Mix::new().n(f as u32 | (stereo as u32) << 16).b(snr_t.as_bytes()).b(nb).get()) {
            // (from y + 27, under the header's rows: a new programme type cut the tag's top)
            canvas::banded(lcd, 14, y + 27, W - 28, 34, SURFACE, |lcd| {
                let x2 = 15 + lcd.text4_rows(15, y + 56, fb.as_bytes(), &DIG_28, TEXT, SURFACE, y + 27, y + 61);
                lcd.text4(x2 + 5, y + 56, b"MHz", &BODY_B, SUB, SURFACE);
                // (the 16 px tag is 20 px tall: at the row's top, and the SNR's line under it, so neither covers
                // the other; with no tag the SNR beside "MHz")
                if stereo {
                    w::tag(lcd, W - 14, y + 27, b"STEREO", SUB, SURFACE);
                }
                if nb.is_empty() {
                    let (top, base) = if stereo { (y + 27 + w::TAG_H, y + 61) } else { (y + 40, y + 56) };
                    w::field(lcd, W - 112, 98, top, y + 61, base, snr_t.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
                }
                // BCR-26.9: a named channel's name takes the RDS text's first line, under the frequency (beside it the
                // 16 px name has no room)
            });
        }
        // Three lines of RDS (two under a channel's name): the 16 px text holds 63 of its 64 characters, so a full
        // radio text ends at its last whole word that fits (the Status screen has all of it). A line to a 17 px
        // row, as the APRS card's: at w::wrap's step for the 16 px text, 19 px, the meter cut through the third.
        if app.dirty(R_INFO + p, Mix::new().b(text).b(nb).n(is_rt as u32 | (tc as u32) << 1).get()) {
            canvas::banded(lcd, 14, y + 62, W - 28, 51, SURFACE, |lcd| {
                let mut ty = y + 62;
                if !nb.is_empty() {
                    w::field(lcd, 15, W - 29, ty, ty + 17, ty + 14, w::fit_name(nb, &BODY_B, W - 29), const { &w::st(&BODY_B, TEXT, SURFACE, Align::Left) });
                    ty += 17;
                }
                let lines = (y + 113 - ty) / 17;
                if text.is_empty() {
                    w::field(lcd, 15, W - 29, ty, ty + 20, ty + 16, b"No RDS", const { &w::st(&BODY, DIM, SURFACE, Align::Left) });
                } else if is_rt || !nb.is_empty() {
                    let mut rest = text;
                    for i in 0..lines {
                        let l = crate::screens::xl::wrap_start(rest, &BODY, W - 29, 1);
                        let r0 = ty + 17 * i;
                        w::field(lcd, 15, W - 29, r0, r0 + 17, r0 + 13, l, &w::st(&BODY, tc, SURFACE, Align::Left));
                        rest = rest[l.len()..].trim_ascii_start();
                    }
                } else {
                    w::field(lcd, 15, W - 29, ty, ty + 24, ty + 20, text, const { &w::st(&TITLE, TEXT, SURFACE, Align::Left) });
                }
            });
        }
        // The signal: the FM screen's scale, green while it plays.
        let lit = (rssi as u32 * w::METER_SEGS as u32 / 70).min(w::METER_SEGS as u32) as u8;
        let old = app.drawn.meter[p].filter(|&(_, o, k)| o == heard && k == 0).map(|(l, _, _)| l);
        if app.drawn.meter[p] != Some((lit, heard, 0)) {
            w::meter(lcd, 10, y + 113, old, lit, if heard { GREEN } else { DIM }, SURFACE);
            app.drawn.meter[p] = Some((lit, heard, 0));
        }
    } else {
        app.drawn.meter[p] = None;
        if app.dirty(R_FREQ + p, Mix::new().n(f as u32 | (stereo as u32) << 16).b(nb).get()) {
            // the compact card's three 20 px rows: header, this, the text (the 17 px digits, as the APRS card's)
            canvas::banded(lcd, 14, y + 22, W - 28, 21, SURFACE, |lcd| {
                if nb.is_empty() {
                    let x2 = 15 + lcd.text4_rows(15, y + 38, fb.as_bytes(), &DIG_17, TEXT, SURFACE, y + 22, y + 42);
                    lcd.text4_rows(x2 + 5, y + 38, b"MHz", &BODY_B, SUB, SURFACE, y + 22, y + 42);
                    if stereo {
                        w::tag(lcd, W - 14, y + 22, b"STEREO", SUB, SURFACE);
                    }
                } else {
                    // BCR-26.9: the name, bold, the frequency at its right in the 16 px text
                    let mut fm = Buf::<16>::new();
                    fm.push(fb.as_bytes());
                    fm.push(b" MHz");
                    let fw = text4_width(fm.as_bytes(), &BODY);
                    w::field(lcd, W - 14 - fw, fw, y + 22, y + 42, y + 40, fm.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
                    let wd = W - 14 - fw - 8 - 15;
                    w::field(lcd, 15, wd, y + 22, y + 42, y + 40, w::fit_name(nb, &BODY_B, wd), const { &w::st(&BODY_B, TEXT, SURFACE, Align::Left) });
                }
            });
        }
        // One line: as much of the text as fits.
        if app.dirty(R_SUB + p, Mix::new().b(text).n(tc as u32).get()) {
            canvas::banded(lcd, 15, y + 42, W - 29, 20, SURFACE, |lcd| {
                w::field(lcd, 15, W - 29, y + 42, y + 62, y + 58, w::fit_name(text, &BODY, W - 29), &w::st(&BODY, tc, SURFACE, Align::Left));
            });
        }
    }
}

/// APRS-17 (decisions 181, 313): slot C while it is the APRS slot is the APRS card ([`crate::aprs_card`]), below the
/// header, which names the holder. The large card (M3): the frequency at the compact size with the counts at its
/// right, two station rows, our last beacon's fate, the beacon row with the power. The small card: the frequency with
/// the holder's fact at its right, the bottom line with the power or the beacons' countdown.
fn aprs_card(app: &mut App, lcd: &mut impl Panel, data: &dyn Data, s: u8, y: i32, big: bool) {
    use crate::aprs::Holder;
    let p = s as usize;
    let f = app.c_freq(); // DEC-20: the pager frequency in Pager mode
    let Some(k) = app.aprs_card_as(data, big) else { return };
    app.drawn.meter[p] = None;
    if big {
        // APRS-17.2: the frequency at the compact cards' size, "3 heard · 11 /hr" at its right (" /hr" goes only
        // when the two don't fit); KISS its port.
        let fb = slot::mhz3(f);
        let fw = text4_width(fb.as_bytes(), &DIG_26);
        let (n, h) = k.counts.unwrap_or_default();
        let mut hr = Buf::<16>::new();
        let mut cnt = Buf::<16>::new();
        // APRS-29.2: Tracker decodes nothing, so no counts
        let tracker = k.holder == Holder::Beacon;
        if matches!(k.holder, Holder::Kiss | Holder::Pager) {
            cnt = k.right; // DEC-20.1: the pages
            if 15 + fw + 8 + text4_width(cnt.as_bytes(), &BODY_B) > W - 14 {
                if let Some(s) = k.right.as_bytes().strip_suffix(b" yet") {
                    cnt.set(s); // "No pages": "yet" would touch the frequency
                }
            }
        } else if !tracker {
            let _ = uwrite!(cnt, "{} heard", n);
            let _ = uwrite!(hr, " \u{b7} {} /hr", h);
        }
        let cw = text4_width(cnt.as_bytes(), &BODY_B);
        let mut hw = text4_width(hr.as_bytes(), &BODY);
        if 15 + fw + 8 + cw + hw > W - 14 {
            (hr, hw) = (Buf::new(), 0);
        }
        if app.dirty(R_FREQ + p, Mix::new().h(&f).h(&cnt).h(&hr).get()) {
            canvas::banded(lcd, 14, y + 26, W - 28, 25, SURFACE, |lcd| {
                lcd.text4_rows(15, y + 47, fb.as_bytes(), &DIG_26, TEXT, SURFACE, y + 26, y + 51);
                w::field(lcd, W - 14 - hw - cw, cw, y + 34, y + 51, y + 47, cnt.as_bytes(), const { &w::st(&BODY_B, TEXT, SURFACE, Align::Left) });
                w::field(lcd, W - 14 - hw, hw, y + 34, y + 51, y + 47, hr.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
            });
        }
        // APRS-17.2.2 – 17.2.4: the newest station, then unread messages or the next station; KISS its frames.
        let msg = k.unread > 0 && !tracker;
        let mut mt = Buf::<32>::new();
        if msg {
            if k.holder == Holder::Pager {
                let _ = uwrite!(mt, "{} new page{}", k.unread, if k.unread == 1 { "" } else { "s" }); // DEC-22
            } else {
                let _ = uwrite!(mt, "{} new from {}", k.unread, crate::screens::lists::Txt(k.unread_from.as_bytes()));
            }
        }
        // DEC-20.1: the pager card is drawn as KISS's: its line, no stations or beacon fate
        let kiss = matches!(k.holder, Holder::Kiss | Holder::Pager);
        // KISS its frames; Tracker its interval and position source (APRS-29.2: no stations, it decodes nothing)
        let first = if kiss || tracker { k.line.as_bytes() } else { app.nothing_heard(data).as_bytes() };
        if app.dirty(R_INFO + p, Mix::new().all(&k.rows[..2]).h(&k.rows_n.min(2)).h(&mt).h(&first).get()) {
            canvas::banded(lcd, 14, y + 52, W - 28, 34, SURFACE, |lcd| {
                if (k.rows_n == 0 || kiss || tracker) && !msg && text4_width(first, &BODY) > W - 29 {
                    // a line longer than the card's width ("Nothing since power-on") takes the second row too
                    let t = crate::screens::xl::wrap_start(first, &BODY, W - 29, 2);
                    w::wrap(lcd, 15, W - 29, y + 52, y + 86, y + 65, 17, t, &BODY, SUB, SURFACE);
                } else if k.rows_n == 0 || kiss || tracker {
                    w::field(lcd, 15, W - 29, y + 52, y + 69, y + 65, w::fit_name(first, &BODY, W - 29), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
                } else {
                    station_row(lcd, y + 52, &k.rows[0], true);
                }
                if msg {
                    w::field(lcd, 15, 18, y + 69, y + 86, y + 82, b"", const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
                    w::envelope(lcd, 15, y + 73, VIOLET);
                    w::field(lcd, 33, 193, y + 69, y + 86, y + 82, w::fit_name(mt.as_bytes(), &BODY, 193), const { &w::st(&BODY, VIOLET, SURFACE, Align::Left) });
                } else if k.rows_n > 1 && !kiss && !tracker {
                    station_row(lcd, y + 69, &k.rows[1], false);
                }
            });
        }
        // APRS-17.2.3: our last beacon's fate; before any beacon this power-on a third station (beacons alone: the
        // interval and the position's source).
        let third = if msg { 1 } else { 2 };
        // DEC-20.1: the pager's third row counts its hidden pages
        let (ft, fc) = if !k.fate.is_empty() && (!kiss || k.holder == Holder::Pager) {
            // ("Last beacon digi'd by VE3RSB-1": its call, not its first words, where the row can't hold both)
            let t = k.fate.as_bytes();
            let t = if text4_width(t, &BODY) > W - 29 { t.strip_prefix(b"Last beacon ").unwrap_or(t) } else { t };
            (t, if k.fate_warn { AMBER } else { SUB })
        } else {
            (&b""[..], SUB)
        };
        let row3 = (!kiss && k.holder != Holder::Beacon && ft.is_empty() && k.rows_n > third).then(|| k.rows[third as usize]);
        // APRS-17.2.1, APRS-17.2.5: the beacon row, "no fix" in amber left of the power without a position.
        let bc = if k.bottom_warn { AMBER } else { SUB };
        if app.dirty(R_SUB + p, Mix::new().h(&ft).h(&fc).h(&row3).h(&k.bottom).h(&bc).h(&k.fix_note).h(&k.power).get()) {
            canvas::banded(lcd, 14, y + 86, W - 28, 34, SURFACE, |lcd| {
                match &row3 {
                    Some(r) => station_row(lcd, y + 86, r, false),
                    None => {
                        w::field(lcd, 15, W - 29, y + 86, y + 103, y + 99, w::fit(if text4_width(ft, &BODY) > W - 29 { ft.strip_prefix(b"Beacon ").unwrap_or(ft) } else { ft }, &BODY, W - 29), &w::st(&BODY, fc, SURFACE, Align::Left));
                    }
                }
                bottom_row(lcd, y + 103, k.bottom.as_bytes(), bc, k.fix_note, k.power);
            });
        }
    } else {
        let rc = if k.right_warn { AMBER } else if k.countdown { VIOLET } else { TEXT };
        let lc = if k.line_warn { AMBER } else { SUB };
        // APRS-17.2.1: with automatic beacons beside APRS mode or KISS, the small card's bottom right is the beacon's
        // countdown ("Beacon in 5m", or why it waits, in amber) in place of the power, which the large card keeps
        let next_here = k.holder != Holder::Beacon && !k.next.is_empty();
        let mut pwb = Buf::<16>::new();
        if next_here {
            if k.next_timed {
                pwb.push(if k.next.as_bytes() == b"soon" { b"Beacon ".as_slice() } else { b"Beacon in " });
            }
            pwb.push(k.soon.as_bytes());
        } else {
            pwb.push(k.power.as_bytes());
        }
        let pw = pwb.as_bytes();
        let pw_w = text4_width(pw, &BODY);
        let pc = if next_here { if k.next_warn { AMBER } else { VIOLET } } else { SUB };
        if let Some(clear) = app.dirty_shape(R_FREQ + p, Mix::new().h(&f).h(&k.right).h(&k.countdown).h(&rc).h(&1u8).get(), true) {
            redraw_box!(clear, lcd, (15, y + 23, W - 29, 20, SURFACE), {
                // the frequency at the 17 px digits, as the large card's three decimals: the holder's fact at its
                // right ("No pages yet", "Beacon in 12m") is the 16 px text's, on one line
                let fb = slot::mhz3(f);
                let fw = lcd.text4_rows(15, y + 40, fb.as_bytes(), &DIG_17, TEXT, SURFACE, y + 23, y + 43);
                let room = W - 14 - (15 + fw + 10);
                let rw = text4_width(k.right.as_bytes(), &BODY_B);
                // (from the frequency on: "1 page" takes the place of "No pages yet")
                let rf = if k.countdown { rw + 6 } else { room };
                w::field(lcd, W - 14 - rf, rf, y + 23, y + 43, y + 40, k.right.as_bytes(), &w::st(&BODY_B, rc, SURFACE, Align::Right));
                if k.countdown {
                    w::field(lcd, W - 14 - room, room - rw - 6, y + 23, y + 43, y + 40, w::fixed(b"Beacon in", &BODY, room - rw - 6), const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
                }
            });
        }
        if app.dirty(R_SUB + p, Mix::new().h(&k.line).h(&lc).h(&pw).h(&pc).get()) {
            // (the 16 px line in the card's last 19 rows, its descenders clear of the border)
            ferrite_ui::canvas::banded(lcd, 15, y + 43, W - 29, 19, SURFACE, |lcd| {
                let lw = W - 29 - pw_w - 8;
                // "Last " goes before the station's age would be clipped beside a countdown
                let mut l = k.line.as_bytes();
                if text4_width(l, &BODY) > lw {
                    l = if l.starts_with(b"Nothing") { b"Nothing yet" } else { l.strip_prefix(b"Last ").unwrap_or(l) };
                }
                // (then "10 min" is "10m", as the countdown's)
                let mut short = Buf::<32>::new();
                if let Some(t) = l.strip_suffix(b" min").filter(|_| text4_width(l, &BODY) > lw) {
                    short.set(t);
                    short.push(b"m");
                    l = short.as_bytes();
                }
                w::field(lcd, 15, lw, y + 43, y + 62, y + 58, w::fit_name(l, &BODY, lw), &w::st(&BODY, lc, SURFACE, Align::Left));
                w::field(lcd, W - 14 - pw_w, pw_w, y + 43, y + 62, y + 58, pw, &w::st(&BODY, pc, SURFACE, Align::Right));
            });
        }
    }
}

/// APRS-17.2.2: a station row of the large APRS card: the call (the newest bold), its age, and at the right the
/// distance and bearing or "via digi". The call is whole (in the RT-950's 80 px column the 16 px bold showed
/// "VE3OTW-10" as "VE3OTW-1", another station's call), its age follows it, and the right-hand text has the room
/// left: whole, else the distance without its bearing, else left out.
fn station_row(lcd: &mut impl Panel, y0: i32, r: &crate::aprs_card::Row, newest: bool) {
    let (f, c) = if newest { (&BODY_B, TEXT) } else { (&BODY, SUB) };
    let b = y0 + 13;
    let (x0, x1) = (15, W - 14);
    let ax = x0 + text4_width(r.call.as_bytes(), f) + 8;
    let room = x1 - ax - text4_width(r.age.as_bytes(), &BODY) - 8;
    let mut right = r.right.as_bytes();
    if text4_width(right, &BODY) > room {
        // "5.6 km NE" as "5.6 km"
        let short = &right[..right.iter().rposition(|&c| c == b' ').unwrap_or(0)];
        right = if short.contains(&b' ') && text4_width(short, &BODY) <= room { short } else { b"" };
    }
    let rx = x1 - text4_width(right, &BODY);
    w::field(lcd, x0, ax - x0, y0, y0 + 17, b, r.call.as_bytes(), &w::st(f, c, SURFACE, Align::Left));
    w::field(lcd, ax, rx - ax, y0, y0 + 17, b, w::fit(r.age.as_bytes(), &BODY, rx - ax), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
    w::field(lcd, rx, x1 - rx, y0, y0 + 17, b, right, const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
}

/// APRS-17.2.1, APRS-17.2.5: the large APRS card's beacon row: the beacon's state, "no fix" (amber) without a
/// position, the power at the right.
fn bottom_row(lcd: &mut impl Panel, y0: i32, t: &[u8], c: u16, fix_note: bool, power: &str) {
    let b = y0 + 13;
    let pw = power.as_bytes();
    let pw_w = text4_width(pw, &BODY);
    let nb: &[u8] = if fix_note { b"no fix" } else { b"" };
    let nw = text4_width(nb, &BODY);
    let lw = W - 29 - pw_w - nw - 16;
    w::field(lcd, 15, lw, y0, y0 + 17, b, w::fit_name(t, &BODY, lw), &w::st(&BODY, c, SURFACE, Align::Left));
    w::field(lcd, 15 + lw, W - 29 - lw - pw_w - 8, y0, y0 + 17, b, nb, const { &w::st(&BODY, AMBER, SURFACE, Align::Right) });
    w::field(lcd, W - 14 - pw_w, pw_w, y0, y0 + 17, b, pw, const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
}

/// [`Home`]'s drawing, on the panel or in a band.
pub(super) fn render(app: &mut App, lcd: &mut canvas::Band, cx: &Cx<impl ChannelStore>) {
    // HOME-3: the other two layouts draw differently; the keys are the same.
    match app.home_layout() {
        crate::lpm::HOME_LOW_POWER => return crate::screens::lowpower::render(app, lcd, cx), // PWR-24.7
        1 => return layouts::single(app, lcd, cx),
        2 => return layouts::activity(app, lcd, cx),
        _ => {}
    }
    // The large card moved (SLOT): the gaps between cards moved too, so clear them and draw every card again;
    // otherwise slivers of the old large card stay behind (HOME-11). Only the gaps: each card paints its own
    // rectangle (clearing the whole area first was one of five passes over it, slow on the radio's bus).
    // Each gap is drawn with the card under it, never all first: that cut the old large card in half with a dark
    // line (on the radio, Oct 12, 2026).
    let gaps = app.dirty(R_NOTE, Mix::new().h(&app.active).get());
    if gaps {
        app.drawn.hash[R_FRAME..=R_SUB + 2].fill(0);
        app.drawn.meter = [None; SLOTS];
    }
    // DISP-29: after SLOT the new large card is drawn first, where the eye goes, then the others top to bottom.
    let a = app.active.min(SLOTS as u8 - 1);
    let order: [u8; SLOTS] = if gaps { [a, (a == 0) as u8, 2 - (a == 2) as u8] } else { [0, 1, 2] };
    // The gap above a card (and its sides) with it: before a small card, after the large one, which goes first
    // (before it, the gap would cut the old large card with a dark line).
    let gap = |lcd: &mut canvas::Band, s: u8| {
        let (y, h) = card(s, a);
        let top = if s == 0 { w::SBAR_H } else { card(s - 1, a).0 + card(s - 1, a).1 };
        lcd.fill(0, top, W, y - top, BG);
        lcd.fill(0, y, 6, h, BG);
        lcd.fill(W - 6, y, 6, h, BG);
    };
    let mut whole = false; // a card was drawn whole
    for s in order {
        let t0 = ferrite_ui::prof::now();
        let p = s as usize;
        let (y, h) = card(s, app.active);
        if gaps && s != a {
            gap(lcd, s);
        }
        let geom = Mix::new().h(&s).h(&y).h(&h).h(&card_kind(app, s)).get() | 1;
        if app.drawn.hash[R_FRAME + p] != 0 && app.drawn.card[p] == geom {
            // HOME-13: while the knob turns only the active card follows; the others wait in place.
            if s == app.active || !app.held(R_FRAME + p) {
                draw_card(app, lcd, cx, s);
            }
        } else {
            // DISP-25: a card in a new place or size (SLOT moved the large card, a scan began) is drawn whole in
            // bands, frame and content, so the panel goes from the old picture to the new with no blank card
            // between. DISP-29: its drawing is recorded once and replayed into each band; only when the recording
            // doesn't fit does it run per band, each band from the same state, the card's geometry too (without it
            // every band after the first took the card as in place and drew only its border: a card changing kind
            // kept the old margins, Oct 23, 2026).
            let (hash0, meter0, card0) = (app.drawn.hash, app.drawn.meter, app.drawn.card);
            canvas::banded(lcd, 6, y, W - 12, h, BG, |b| {
                (app.drawn.hash, app.drawn.meter, app.drawn.card) = (hash0, meter0, card0);
                draw_card(app, b, cx, s);
            });
            whole = true;
        }
        if gaps && s == a {
            gap(lcd, s);
        }
        ferrite_ui::prof::add(ferrite_ui::prof::CARD + p, t0);
    }
    if gaps {
        let (y, h) = card(SLOTS as u8 - 1, a);
        lcd.fill(0, y + h, W, w::HINT_Y - y - h, BG);
    }
    // DISP-18: night red's active card has a heavier outline, its second line in the gaps: over them, once they are drawn
    if whole && ferrite_ui::theme::get() == ferrite_ui::theme::NIGHT_RED && card_kind(app, a) != 3 {
        app.drawn.hash[R_FRAME + a as usize] = 1; // (the card itself is drawn: its border alone)
        draw_card(app, lcd, cx, a);
    }
}

/// HOME-15.2: an off slot's card, powered down (mock-up O1): no surface, a dashed outline (dim; blue on the active
/// card, which keeps its size so SLOT still shows where it is), the letter dim, a dim header naming what the slot is
/// on with "Off" at its right, a big dim "OFF" in the middle and "\* turns it back on" under it.
fn off_card(app: &mut App, lcd: &mut canvas::Band, cx: &Cx<impl ChannelStore>, s: u8, y: i32, h: i32, big: bool) {
    let p = s as usize;
    let line = if big { BLUE } else { DIM };
    if app.dirty(R_FRAME + p, Mix::new().h(&s).h(&y).h(&h).h(&line).h(&3u8).get()) {
        app.drawn.card[p] = Mix::new().h(&s).h(&y).h(&h).h(&3u8).get() | 1;
        lcd.fill(6, y, W - 12, h, BG);
        // 4 px dashes, 3 px gaps, the corners left open
        for i in (3..W - 15).step_by(7) {
            let n = 4.min(W - 15 - i);
            lcd.fill(6 + i, y, n, 1, line);
            lcd.fill(6 + i, y + h - 1, n, 1, line);
        }
        for j in (3..h - 3).step_by(7) {
            let n = 4.min(h - 3 - j);
            lcd.fill(6, y + j, 1, n, line);
            lcd.fill(W - 7, y + j, 1, n, line);
        }
        let (font, base, hint) = if big { (&NAME_26, y + G.off_big.0, y + G.off_big.1) } else { (&NAME_22, y + G.off_small.0, y + G.off_small.1) };
        let top = base - font.ascent as i32;
        w::field(lcd, 14, W - 28, top, top + font.line_h as i32, base, b"OFF", &w::st(font, DIM, BG, Align::Center));
        // (on the compact card the hint's line just under OFF's)
        w::field(lcd, 14, W - 28, hint - BODY_ASC + 3, hint + BODY_LINE - BODY_ASC - 1, hint, b"* turns it back on", const { &w::st(&BODY, SUB, BG, Align::Center) });
        app.drawn.hash[R_HEAD + p] = 0;
        app.drawn.meter[p] = None;
    }
    // The header: "VFO · VHF · 146.520", or a channel's number and name (its frequency without one).
    let sl = &app.slots[p];
    let mut head = Buf::<32>::new();
    let name = app.chan_name(s, cx.live);
    if sl.on_channel() {
        slot::chan_num(sl.ch.map_or(0, |c| c.num), &mut head);
    } else {
        app.head_text(s, cx.live, cx.store, &mut head);
    }
    head.push(" \u{b7} ".as_bytes());
    if name.is_empty() {
        head.push(slot::mhz3(app.tuned_freq(s)).as_bytes());
    } else {
        head.push(name.as_bytes());
    }
    if app.dirty(R_HEAD + p, Mix::new().h(&s).h(&head).h(&big).get()) {
        let (hy, hb) = if big { (y + G.head_big.0, y + G.head_big.1) } else { (y + G.head_small.0, y + G.head_small.1) };
        // the letter, dim (as [`w::badge`] draws an outlined one)
        let (lx, lb) = if LARGE { (4, 15) } else { (3, 11) };
        lcd.fill(14, hy + 1, w::BADGE + 1, w::BADGE + 1, BG);
        lcd.frame_r(14, hy + 1, w::BADGE, w::BADGE, 1, DIM);
        lcd.text4_rows(14 + lx, hy + 1 + lb, &[b'A' + s], &BODY_B, DIM, BG, hy + 2, hy + w::BADGE);
        let ow = text4_width(b"Off", &BODY);
        let hw = W - 14 - ow - 8 - 34;
        lcd.fill(15 + w::BADGE, hy, 19 - w::BADGE, HL, BG);
        w::field(lcd, 34, hw, hy, hy + HL, hb, w::fit_name(crate::screens::xl::no_lead(head.as_bytes(), &BODY, hw), &BODY, hw), const { &w::st(&BODY, DIM, BG, Align::Left) });
        w::field(lcd, 34 + hw, ow + 8, hy, hy + HL, hb, b"Off", const { &w::st(&BODY, SUB, BG, Align::Right) });
    }
}

/// Card `s` of the cards layout: its frame when it changed, and every part of it that changed.
fn draw_card(app: &mut App, lcd: &mut canvas::Band, cx: &Cx<impl ChannelStore>, s: u8) {
    let live = cx.live;
    // Fixed order A, B, C: the card's region index is its slot.
    let p = s as usize;
    let (y, h) = card(s, app.active);
    let big = s == app.active;
    let lv = live.slots[s as usize];
    // APRS-17.6 (decision 313): the APRS card's state is every card's, Muted and RX muted included
    let (state, sc) = app.state(s, live);
    let kind = card_kind(app, s);
    if kind == 3 {
        return off_card(app, lcd, cx, s, y, h, big);
    }
    // HOME-15.3: muted while receiving is "Muted" with the RX tag beside it, and the border of any receive
    let rxm = state == "RX muted";
    // DEC-6.1.1 (Discord report, Dec 4, 2026): DTMF heard (DEC-6.1) or a tone hint (TSRCH-13) takes the state word
    // while the slot still receives; the green border stays with the open squelch
    let rx = rx_border(state, lv.squelch_open);
    let border = if state == "TX" { RED } else if big { BLUE } else if rx { GREEN } else { LINE };
    let aprs = app.aprs_slot(s);
    let geom = Mix::new().h(&s).h(&y).h(&h).h(&kind).get() | 1;
    let drawn_before = app.drawn.hash[R_FRAME + p] != 0;
    if !app.dirty(R_FRAME + p, Mix::new().h(&s).h(&y).h(&h).h(&border).h(&kind).get()) {
        // unchanged
    } else if drawn_before && app.drawn.card[p] == geom {
        // Only the border's colour changed (RX, idle): redraw the border alone. Redrawing the whole card blanked
        // its content, which flickered on the radio (DISP-25).
        w::card_border(lcd, 6, y, W - 12, h, border, big, BG);
    } else {
        app.drawn.card[p] = geom;
        // The background only where the rounded corners leave it showing (3 px squares), not the whole card.
        for (cx, cy) in [(6, y), (W - 9, y), (6, y + h - 3), (W - 9, y + h - 3)] {
            lcd.fill(cx, cy, 3, 3, BG);
        }
        lcd.fill_r(6, y, W - 12, h, 3, SURFACE);
        // (night red's second line is outside this region but for its corners: `render` draws it whole)
        let _outline = w::overlap_ok();
        w::card_border(lcd, 6, y, W - 12, h, border, big, BG);
        for r in [R_HEAD, R_FREQ, R_INFO, R_SUB] {
            app.drawn.hash[r + p] = 0;
        }
        app.drawn.hash[R_FREQ + p] = FRESH; // the frequency box is plain surface: no blank needed
        app.drawn.meter[p] = None;
    }
    // Header: letter, VFO/CH/SCAN and band, the state at the right (HOME-4, HOME-5).
    let mut head = Buf::<32>::new();
    app.head_text(s, live, cx.store, &mut head);
    let cfg = app.card_cfg(s, *app.slots[s as usize].cfg(), live, cx.store);
    // Channel mode puts the name first, the frequency small under it (HOME-4); a VFO, a scan or a channel
    // without a name shows the frequency large.
    let name = app.card_name(s, live, cx.store);
    // A split's TX frequency (its chip slot only says SPLIT): beside the small frequency under a channel's name, so
    // the header keeps the zone as the compact cards' do (ferrite#682); in the band's place in the header where the
    // frequency is large (a VFO, a channel without a name), which leaves no room beside it.
    let tx = if big { split_tx(&cfg, lv.scanning) } else { Buf::new() };
    if !tx.is_empty() && name.is_empty() {
        let n = head.as_bytes().iter().position(|&c| c == b' ').unwrap_or(head.len());
        let mut h = Buf::<32>::new();
        h.push(&head.as_bytes()[..n]);
        h.push(" \u{b7} ".as_bytes());
        h.push(tx.as_bytes());
        head = h;
    }
    // Header rows: y+7..y+24 on the big card, y+5..y+22 on the compact ones (their digits start at y+25).
    let (hy, hb) = if big { (y + G.head_big.0, y + G.head_big.1) } else { (y + G.head_small.0, y + G.head_small.1) };
    // Beside the state (left of an RX or MON tag): the clarifier (VFO-22), or on the APRS card while it takes turns
    // on chip 0 with A or B, who wins it (APRS-21, WATCH-17.3: "APRS first" grey, "A·B first" amber), only where it
    // fits beside the holder and the state (the state wins).
    let mut clr = Buf::<16>::new();
    let mut clr_c = AMBER;
    let c = app.slots[s as usize].clar;
    let tagged = matches!(state, "RX" | "TX" | "MON" | "WFM");
    if let Some((t, ab)) = app.aprs_priority().filter(|_| aprs) {
        clr.set(t.as_bytes());
        clr_c = if ab { AMBER } else { SUB };
        let hb_ = head.as_bytes();
        let n = hb_.windows(3).position(|w| w == " \u{b7}".as_bytes()).unwrap_or(hb_.len());
        if text4_width(&hb_[..n], &BODY_B) + 8 + head_right_w(big, state, &clr) > W - 48 {
            clr.clear();
        }
    } else if c != 0 && !lv.scanning && (big && tagged || state == "idle") {
        slot::clar_text(c, &mut clr);
    }
    // TSRCH-13: a tone hint takes the state's place, in a wider field; so does a long state ("Watch off: relay",
    // BCR-15).
    let mut ht = Buf::<24>::new();
    if wide_state(state, &lv, cfg.rx_tone, &mut ht) {
    } else if state.len() > 8 {
        ht.set(state.as_bytes());
    }
    // (TSRCH-13 in the 16 px header: "Heard " goes where the hint would leave the header under 80 px)
    if W - 14 - (text4_width(ht.as_bytes(), &BODY) + 2) - HX < 80 {
        if let Some(t) = ht.as_bytes().strip_prefix(b"Heard ") {
            ht = Buf::from(t);
        }
    }
    let wide = !ht.is_empty();
    let ww = if wide { (text4_width(ht.as_bytes(), &BODY) + 2).max(HEARD_W) } else { 0 };
    if app.dirty(R_HEAD + p, Mix::new().h(&s).h(&head).h(&state).h(&big).h(&clr).h(&clr_c).h(&ht).get()) {
        w::badge(lcd, 12, hy + 1, s, big, BG);
        lcd.fill(13 + w::BADGE, hy, 19 - w::BADGE, HL, SURFACE);
        // HOME-4.3: the header takes what the state beside it leaves (a 16-character zone name fits beside an idle
        // state or an RX tag), never less than 120 px; clipped at a character, never wrapped.
        // (the APRS card's holder is short, and its priority shows only where it fits beside it: no minimum)
        let hw = if wide { W - 14 - ww - HX } else { (W - 14 - 4 - head_right_w(big, state, &clr) - HX).max(if aprs { 0 } else if LARGE { 80 } else { 120 }) };
        let sx = HX + hw;
        let hb_ = head.as_bytes();
        // the holder is what comes before " · " ("APRS Mode", "APRS KISS")
        let split = hb_.windows(3).position(|w| w == " \u{b7}".as_bytes());
        if let Some(n) = split.filter(|_| aprs) {
            // APRS-17: the holder ("APRS Mode") bold in C's colour, " · VHF" as any header; with APRS-21's
            // "APRS first" or "A·B first" beside the state the band goes (decision 313).
            let (word, rest) = hb_.split_at(n);
            let ww0 = text4_width(word, &BODY_B).min(hw);
            let rest = if clr.is_empty() && text4_width(rest, &BODY) <= hw - ww0 { rest } else { b"" }; // (whole or not)
            lcd.fill(HX, hy, hw, HL, SURFACE);
            w::field(lcd, HX, ww0, hy, hy + HL, hb, w::fit(word, &BODY_B, ww0), const { &w::st(&BODY_B, VIOLET, SURFACE, Align::Left) });
            w::field(lcd, HX + ww0, hw - ww0, hy, hy + HL, hb, rest, const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        } else {
            // a VFO's header too long beside the state drops its "VFO · " (a broadcast slot's programme type:
            // "VFO · Rhythm & blues" is 200 px, as the RM-08's header shows the type alone)
            let hd = crate::screens::xl::no_lead(head.as_bytes(), &BODY, hw);
            w::field(lcd, HX, hw, hy, hy + HL, hb, w::fit_name(hd, &BODY, hw), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        }
        if wide {
            let top = if big { y + (G.head_big.0 - 1) } else { hy };
            ferrite_ui::canvas::banded(lcd, W - 14 - ww, top, ww + 2, HL + 1, SURFACE, |lcd| {
                w::field(lcd, W - 14 - ww, ww, hy, hy + HL, hb, ht.as_bytes(), &w::st(&BODY, sc, SURFACE, Align::Right));
            });
        } else if big {
            ferrite_ui::canvas::banded(lcd, sx, y + (G.head_big.0 - 1), W - 12 - sx, HL + 1, SURFACE, |lcd| {
                // the state at the right (a tag, or its word; idle shows nothing), the clarifier or APRS priority left of it
                let right = if rxm {
                    // HOME-15.3: the RX tag at the right, "Muted" left of it
                    w::tag(lcd, W - 14, y + G.head_big.0, b"RX", GREEN, SURFACE);
                    let mw = text4_width(MUTED, &BODY);
                    w::field(lcd, W - 46 - TAG_EXTRA - mw, mw, y + G.head_big.0, y + (G.head_big.0 + HL), y + G.head_big.1, MUTED, const { &w::st(&BODY, AMBER, SURFACE, Align::Right) });
                    W - 46 - TAG_EXTRA - mw - 8
                } else if tagged {
                    w::tag(lcd, W - 14, y + G.head_big.0, state.as_bytes(), sc, SURFACE);
                    W - 46 - TAG_EXTRA
                } else if state != "idle" {
                    w::field(lcd, sx, W - 14 - sx, y + G.head_big.0, y + (G.head_big.0 + HL), y + G.head_big.1, state.as_bytes(), &w::st(&BODY, sc, SURFACE, Align::Right));
                    W - 14 - text4_width(state.as_bytes(), &BODY) - 8
                } else {
                    W - 14
                };
                if !clr.is_empty() {
                    // (its amber says what it is where the word has no room, beside "Muted")
                    let clr = clr.as_bytes();
                    let clr = if text4_width(clr, &BODY) > right - sx { clr.strip_prefix(b"CLR ").unwrap_or(clr) } else { clr };
                    w::field(lcd, sx, right - sx, y + G.head_big.0, y + (G.head_big.0 + HL), y + G.head_big.1, clr, &w::st(&BODY, clr_c, SURFACE, Align::Right));
                }
            });
        } else {
            let (t, c, f) = compact_state(state, &clr, sc, clr_c);
            let tw = text4_width(t, f);
            w::field(lcd, W - 14 - tw, tw, hy, hy + HL, hb, t, &w::st(f, c, SURFACE, Align::Right));
            // HOME-15.3: "Muted" left of the bold RX
            let mut sx_ = W - 14 - tw;
            if rxm {
                let mw = text4_width(MUTED, &BODY) + 8;
                sx_ -= mw;
                w::field(lcd, sx_, mw, hy, hy + HL, hb, MUTED, const { &w::st(&BODY, AMBER, SURFACE, Align::Left) });
            }
            // APRS-21: the priority left of a state that isn't idle (an idle compact card shows it in idle's place)
            let note: &[u8] = if state != "idle" { clr.as_bytes() } else { b"" };
            let gx = (sx_ - 8).max(sx);
            w::field(lcd, sx, gx - sx, hy, hy + HL, hb, note, &w::st(&BODY, clr_c, SURFACE, Align::Right));
            lcd.fill(gx, hy, sx_ - gx, HL, SURFACE);
        }
    }
    if aprs {
        let t0 = ferrite_ui::prof::now();
        aprs_card(app, lcd, cx.store.data(), s, y, big);
        ferrite_ui::prof::add(ferrite_ui::prof::APRS, t0);
        return;
    }
    if kind == 2 {
        // BCR-26.9: a saved channel's name, as other cards
        bcast_card(app, lcd, live, s, y, big, &name);
        return;
    }
    let f = app.shown_freq(s, live);
    let fl = app.label(s, f); // VFO-18.2
    if big {
        // HOME-19: the channel's distance and direction right of the small frequency (only under a name)
        let pl = if name.is_empty() { Buf::new() } else { place(app, s, live, cx.store) };
        if let Some(clear) = app.dirty_shape(R_FREQ + p, Mix::new().h(&fl).h(&name).h(&pl).h(&tx).get(), name.is_empty()) {
            redraw_box!(clear, lcd, (15, y + G.fbox.0, W - 29, G.fbox.1, SURFACE), {
                if name.is_empty() {
                    w::freq(lcd, 15, W - 14, y + G.f_base, fl, &DIG_46, &DIG_28, FREQ, SUB, SURFACE);
                } else {
                    // 26 px when the whole name fits (13 characters), else 22 px (16 always fit).
                    let nb = name.as_bytes();
                    let (font, base) = if text4_width(nb, &NAME_26) <= W - 29 { (&NAME_26, y + G.name_base.0) } else { (&NAME_22, y + G.name_base.1) };
                    w::field(lcd, 15, W - 29, y + G.name_box.0, y + G.name_box.1, base, w::fit_name(nb, font, W - 29), &w::st(font, TEXT, SURFACE, Align::Left));
                    name_freq_line(lcd, W - 14, (y + G.place.0, y + G.place.1, y + G.place.2), y + G.f_small_base, fl, tx.as_bytes(), pl.as_bytes()); // "TX 144.510" beside a split's frequency
                }
            });
        }
        // Chips in fixed slots (HOME-4): mode, tone, shift (with R while reversed), power pinned right. An
        // absent value leaves its slot empty; nothing moves.
        let (mut m, mut t, mut o, mut pw) = (Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new());
        mode_chip(&cfg, &mut m);
        card_tone(&cfg, &mut t);
        shift_chip(&cfg, &mut o);
        pw.set(crate::screens::transmit::power_name(app, s).as_bytes()); // HOME-4.2: "No TX" where PTT can't transmit
        let pc = if crate::screens::transmit::tx_block(app, s).is_some() { AMBER } else { TEXT };
        if app.dirty(R_INFO + p, Mix::new().h(&m).h(&t).h(&o).h(&pw).h(&pc).get()) {
            let cy = y + CHIP_Y;
            if !ferrite_ui::fonts::LARGE {
                w::chip_slot(lcd, w::SLOT_MODE, cy, m.as_bytes(), TEXT, LINE, SURFACE); // Large: no room for the mode
            }
            w::chip_slot(lcd, w::SLOT_TONE, cy, t.as_bytes(), TEXT, LINE, SURFACE);
            w::chip_slot(lcd, w::SLOT_SHIFT, cy, o.as_bytes(), TEXT, LINE, SURFACE);
            w::chip_slot(lcd, w::SLOT_POWER, cy, pw.as_bytes(), pc, LINE, SURFACE);
        }
        // The bars at 10..208 and the S-unit label right-aligned in 208..229: 4 px inside the card on both sides, and
        // "+60" whole beside the last segment (ferrite#430, from AxisRay's report and fix).
        // SQL-12.3: 0 7 3 1 dBm shows the level as a number where the bars are.
        let dbm = app.set.smeter_dbm;
        let st = if dbm { w::dbm_text(lv.rssi) } else { Buf::<12>::from(w::s_text(lv.rssi).as_bytes()) };
        if app.dirty(R_SUB + p, Mix::new().h(&st).h(&dbm).h(&(dbm && lv.squelch_open)).get()) {
            if dbm {
                let c = if lv.squelch_open { GREEN } else { TEXT };
                w::field(lcd, 10, W - 21, y + G.s_row.0, y + G.s_row.1, y + G.s_row.2, st.as_bytes(), &w::st(&BODY_B, c, SURFACE, Align::Left));
                app.drawn.meter[p] = None; // the bars come back whole
            } else {
                if app.drawn.meter[p].is_none() {
                    w::field(lcd, 10, W - 21, y + G.s_row.0, y + G.s_row.1, y + G.s_row.2, b"", const { &w::st(&BODY_B, TEXT, SURFACE, Align::Left) });
                }
                w::field(lcd, W - 11 - S_W, S_W, y + G.s_row.0, y + G.s_row.1, y + G.s_row.2, st.as_bytes(), const { &w::st(&BODY_B, TEXT, SURFACE, Align::Right) });
            }
        }
        // S-meter: only the segments that changed (HOME-6, HOME-7), with the held peak above the bar.
        if !dbm {
            let lit = w::meter_level(lv.rssi);
            let peak = app.meter_peak(s, live, lit);
            let col = if lv.squelch_open { GREEN } else { DIM };
            let old = app.drawn.meter[p].filter(|&(_, o, _)| o == lv.squelch_open).map(|(l, _, k)| (l, k));
            if app.drawn.meter[p] != Some((lit, lv.squelch_open, peak)) {
                if LARGE {
                    // 7 px segments: room at the right for "+60" in the bigger text
                    w::meter_peak_sized(lcd, 10, y + G.meter_y, 7, old, (lit, peak), col, SURFACE);
                } else {
                    w::meter_peak(lcd, 10, y + G.meter_y, old, (lit, peak), col, SURFACE);
                }
                app.drawn.meter[p] = Some((lit, lv.squelch_open, peak));
            }
        }
    } else {
        // Left: the name (channel) or the frequency; right: the frequency small (channel) or the scan's hits.
        let mut right = Buf::<16>::new();
        if lv.scanning {
            let _ = uwrite!(right, "{} hits", lv.hits);
        } else if !name.is_empty() && !LARGE {
            right.set(w::freq3(fl).as_bytes());
        }
        // (beside a channel's name the hits take their own width at the right, the name what is left)
        let rw = text4_width(right.as_bytes(), &BODY);
        let (x, c) = if name.is_empty() { (G.right_x.0, TEXT) } else { (W - 14 - rw, SUB) };
        let info = app.dirty(R_INFO + p, Mix::new().h(&right).get());
        let freq = app.dirty_shape(R_FREQ + p, Mix::new().h(&fl).h(&name).h(&rw).get(), name.is_empty());
        if let Some(clear) = freq {
            // A new layout redraws the row in bands with the right-hand text, which shares it.
            redraw_box!(clear, lcd, (15, y + G.row.0, W - 29, G.row.1, SURFACE), {
                if name.is_empty() {
                    w::freq(lcd, 15, G.right_x.0, y + G.row_f_base, fl, &DIG_26, &DIG_17, TEXT, SUB, SURFACE);
                } else {
                    // The 22 px name when it fits beside the frequency, else 15 px bold.
                    let nb = name.as_bytes();
                    let nw = if rw > 0 { W - 14 - rw - 8 - 15 } else { G.right_x.1 - 20 }; // the row, less the hits
                    let font = if text4_width(nb, &NAME_22) <= nw { &NAME_22 } else { &TITLE };
                    w::field(lcd, 15, nw, y + G.row.0, y + G.row_end, y + G.row_name_base, w::fit_name(nb, font, nw), &w::st(font, TEXT, SURFACE, Align::Left));
                }
                if clear {
                    w::field(lcd, x, W - 14 - x, y + G.right.0, y + G.right.1, y + G.right.2, right.as_bytes(), &w::st(&BODY, c, SURFACE, Align::Right));
                }
            });
        }
        if info && freq != Some(true) {
            w::field(lcd, x, W - 14 - x, y + G.right.0, y + G.right.1, y + G.right.2, right.as_bytes(), &w::st(&BODY, c, SURFACE, Align::Right));
        }
        // The value line: the scan's mode and last hit, or mode, tone and shift in fixed columns (HOME-4), so a
        // value coming or going never moves the others.
        let mut cols = [Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new()];
        if lv.scanning {
            let c = &mut cols[0];
            c.set(slot::MODES[cfg.mode as usize % slot::MODES.len()].as_bytes());
            if lv.hits > 0 && lv.last_hit != f {
                app.last_hit(s, live, cx.store, &mut cols[1]); // HOME-4.1: a channel scan's hit by name
            }
        } else {
            mode_chip(&cfg, &mut cols[0]);
            card_tone(&cfg, &mut cols[1]);
            shift_text(&cfg, false, &mut cols[2]); // "TX 146.520" for a split
        }
        if !LARGE && app.dirty(R_SUB + p, Mix::new().h(&lv.scanning).h(&cols).get()) {
            // Off-screen, sent once (DISP-25).
            canvas::banded(lcd, 15, y + 51, W - 29, 15, SURFACE, |b| {
                let xs: [(i32, i32); 3] = if lv.scanning { [(15, 36), (51, W - 65), (W - 14, 0)] } else { [(15, 36), (51, 56), (107, W - 121)] };
                for (c, (x, wd)) in cols.iter().zip(xs) {
                    if wd > 0 && !c.is_empty() {
                        w::field(b, x, wd, y + 51, y + 65, y + 61, c.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
                    }
                }
            });
        }
    }
}

/// OK's hint on home: "Qck", as "Quick" didn't fit the 16 px hint bar beside the others (cut to "QUIC" on
/// black, Dec 16, 2026; the user's short form).
pub(crate) const OK_QUICK: &str = "Qck";
