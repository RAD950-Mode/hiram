//! The scan screen's drawing in Ferrite XL (`ui-rt950xl`): the RM-08's, in its 16 px text (the screen's own size from
//! `ferrite_ui::panel`), adjusted where the portrait screen needs it.

use crate::screens::scan::*;
use ferrite_ui::fonts::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{band_name, chan_label, BANDS, band_near};
use crate::App;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The slot card (top, height): the header, the frequency, the channel on two lines.
const CARD: (i32, i32) = (w::SBAR_H + 2, 104);
/// The rows (target, resume, position, hits, skips): their top and height.
const ROWS_Y: i32 = CARD.0 + CARD.1 + 2;
const ROW_H: i32 = 20;
/// "Last hits" under the rows, the two newest under it.
const HITS_TOP: i32 = ROWS_Y + 5 * ROW_H + 2;

/// [`Scan`]'s drawing.
pub(super) fn render(this: Scan, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    app.page(lcd, this.list);
    if this.list {
        return hit_list(this, app, lcd, cx.store);
    }
    let s = this.slot;
    let lv = cx.live.slots[s as usize];
    let sl = *app.slot(s);
    // The slot card: letter, SCAN and band, the state; the frequency it is on now; the channel's name.
    let (y, h) = (CARD.0, CARD.1);
    let (state, sc) = if !lv.scanning {
        ("stopped", AMBER)
    } else if lv.squelch_open {
        ("RX", GREEN)
    } else {
        ("scanning", SUB)
    };
    let first = app.drawn.hash[1] == 0;
    if app.dirty(1, Mix::new().h(&(state == "RX")).get()) {
        let border = if state == "RX" { GREEN } else { BLUE };
        if first {
            lcd.fill(6, y, W - 12, h, BG);
            lcd.fill_r(6, y, W - 12, h, 3, SURFACE);
            lcd.frame_r(6, y, W - 12, h, 3, border);
            app.drawn.hash[2..5].fill(0);
        } else {
            lcd.frame_r(6, y, W - 12, h, 3, border); // the border's colour alone (DISP-25)
        }
    }
    let mut head = Buf::<32>::new();
    head.push(b"SCAN");
    head.push(" \u{b7} ".as_bytes());
    head.push(band_name(lv.freq).as_bytes());
    if app.dirty(2, Mix::new().h(&head).h(&state).get()) {
        w::badge(lcd, 14, y + 5, s, true, SURFACE);
        // the state at the right ("scanning", the RX tag); "SCAN · " goes where the band and it don't fit together
        let sw = if state == "RX" { 36 + TAG_EXTRA } else { text4_width(state.as_bytes(), &BODY) };
        let hw = W - 14 - 8 - sw - 34;
        let hb = head.as_bytes();
        let hb = if text4_width(hb, &BODY) > hw { hb.strip_prefix("SCAN \u{b7} ".as_bytes()).unwrap_or(hb) } else { hb };
        w::field(lcd, 34, hw, y + 2, y + 23, y + 19, w::fit(hb, &BODY, hw), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        ferrite_ui::canvas::banded(lcd, 34 + hw, y + 2, W - 12 - 34 - hw, w::TAG_H + 2, SURFACE, |lcd| {
            if state == "RX" {
                w::tag(lcd, W - 14, y + 3, b"RX", GREEN, SURFACE);
            } else {
                w::field(lcd, 34 + hw, W - 14 - 34 - hw, y + 2, y + 23, y + 19, state.as_bytes(), &w::st(&BODY, sc, SURFACE, Align::Right));
            }
        });
    }
    if app.dirty(3, Mix::new().h(&lv.freq).get()) {
        w::freq(lcd, 15, W - 14, y + 62, lv.freq, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
    }
    // The channel it stopped on, or the S-meter text.
    let mut name = Buf::<32>::new();
    if sl.on_channel() {
        if let Some(c) = channel_on(app, cx.store, sl.zone, lv.freq) {
            chan_label(c.num, &mut name);
            name.push(" \u{b7} ".as_bytes());
            name.push(c.name());
        }
    }
    let st = if lv.squelch_open { w::s_text(lv.rssi) } else { Buf::new() };
    if app.dirty(4, Mix::new().h(&name).h(&st).get()) {
        // the channel on two lines where it needs them ("CH 012 · Club" / "repeater"), the S text at the second's right
        ferrite_ui::canvas::banded(lcd, 12, y + 64, W - 24, 38, SURFACE, |lcd| {
            let sw = text4_width(st.as_bytes(), &BODY_B);
            let (l1, l2) = crate::screens::xl::two_lines(name.as_bytes(), &BODY, W - 29);
            lcd.text4_rows(15, y + 80, l1, &BODY, TEXT, SURFACE, y + 64, y + 84);
            let room = W - 29 - if sw > 0 { sw + 8 } else { 0 };
            lcd.text4_rows(15, y + 98, w::fit(l2, &BODY, room), &BODY, TEXT, SURFACE, y + 84, y + 102);
            lcd.text4_rows(W - 14 - sw, y + 98, st.as_bytes(), &BODY_B, GREEN, SURFACE, y + 84, y + 102);
        });
    }
    // SCAN-7: target, resume, position, hits, skips.
    let mut target = Buf::<32>::new();
    let mut pos = Buf::<28>::new();
    if sl.on_channel() {
        target_text(app.radio.zones, cx.store.zone_label(sl.zone, crate::screens::zones::NO_ZONE_NAME, b"?").as_bytes(), sl.zone == crate::chan::NO_ZONE, &mut target);
        let n = app.zlen(cx.store, sl.zone);
        let i = (0..n).position(|i| app.zat(cx.store, sl.zone, i).is_some_and(|c| c.rx == lv.freq));
        match i {
            Some(i) => {
                let _ = uwrite!(pos, "{} of {}", i + 1, n);
            }
            None => pos.set(b"-"),
        }
    } else {
        let b = &BANDS[band_near(lv.freq)];
        target.push(b"Band ");
        target.push(b.name.as_bytes());
        // ("137 to 156 MHz" is a character too long beside "Position" in the 16 px text)
        let _ = uwrite!(pos, "{}-{} MHz", b.lo / 100_000, b.hi / 100_000);
    }
    let mut hits = Buf::<28>::new();
    let _ = uwrite!(hits, "{}", lv.hits);
    let mut skips = Buf::<28>::new();
    let _ = uwrite!(skips, "{}", lv.skips);
    // SCAN-5: the zone's own rule over the radio's (0 1 2)
    let own = if sl.on_channel() && sl.zone != crate::chan::NO_ZONE { cx.store.data().zone_cfg(sl.zone).resume } else { 0 };
    let mut resume = Buf::<24>::new();
    crate::screens::groups::resume_text(&mut resume, ferrite_core::scan::Resume::code_over(own, app.set.scan_resume));
    let rows: [(&[u8], &[u8]); 5] = [
        (TARGET, target.as_bytes()),
        (b"Resume", resume.as_bytes()),
        (b"Position", pos.as_bytes()),
        (b"Hits", hits.as_bytes()),
        (b"Skips", skips.as_bytes()),
    ];
    for (i, (l, v)) in rows.iter().enumerate() {
        if w::SHORT {
            // on the short screen the left half, the last hits beside them (the RM-08's 16 px rows: 20 px)
            let y = HALF_Y + HALF_H * i as i32;
            if y + HALF_H > w::HINT_Y {
                continue;
            }
            if app.dirty(R_ROW + 4 + i, Mix::new().h(l).h(v).get()) {
                half_kv(lcd, y, l, v);
            }
        } else {
            app.kv(lcd, 4 + i, ROWS_Y + ROW_H * i as i32, ROW_H, &w::KV_STATUS, l, v, TEXT, false);
        }
    }
    // The last hits: how long ago, what (a channel scan's by name), how long it lasted (SCAN-23.1), how strong.
    if w::SHORT && app.dirty(10, 1) {
        w::field(lcd, HX, W - 8 - HX, HITS_Y.0, HITS_Y.1, HITS_Y.2, b"Last hits", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
    }
    if !w::SHORT && app.dirty(10, 1) {
        w::field(lcd, 8, W - 16, HITS_TOP, HITS_TOP + 20, HITS_TOP + 16, b"Last hits", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
    }
    for i in 0..crate::screens::activity::HITS {
        let hit = app.radio.hits[i];
        let mut a = Buf::<16>::new();
        let mut what = Buf::<32>::new();
        let mut len = Buf::<16>::new();
        let mut sig = Buf::<4>::new();
        if hit.what != 0 {
            ago(hit.age_ms(app.now), &mut a);
            if let Some(n) = a.as_bytes().strip_suffix(b" min") {
                a = Buf::from(n); // ("12 min" is wider than its column: "12min")
                a.push(b"min");
            }
            let name = hit_chan_name(app, s, hit.what, cx.store);
            if name.is_empty() {
                what.push(w::freq3(hit.what).as_bytes());
            } else {
                what.push(name.as_bytes());
            }
            span(hit.len_s(), &mut len);
            sig = w::s_text(hit.rssi());
        } else if i == 0 {
            what.set(b"None yet");
        }
        let y = HITS_TOP + 20 + 20 * i as i32;
        if w::SHORT && app.dirty(11 + i, Mix::new().h(&a).h(&what).h(&len).h(&sig).get()) {
            if HITS_Y.1 + 1 + HIT_H * (i as i32 + 1) <= w::HINT_Y {
                half_hit(lcd, HITS_Y.1 + 1 + HIT_H * i as i32, a.as_bytes(), what.as_bytes(), len.as_bytes(), sig.as_bytes());
            }
            continue;
        }
        // (the two newest above the hint bar: OK's list has them all)
        if !w::SHORT && y + 20 <= w::HINT_Y && app.dirty(11 + i, Mix::new().h(&a).h(&what).h(&len).h(&sig).get()) {
            w::field(lcd, 8, 50, y, y + 20, y + 16, w::fit(a.as_bytes(), &BODY, 50), const { &w::st(&BODY, SUB, BG, Align::Left) });
            w::field(lcd, 60, W - 158, y, y + 20, y + 16, w::fit_name(what.as_bytes(), &BODY, W - 158), const { &w::st(&BODY, TEXT, BG, Align::Left) });
            w::field(lcd, W - 98, 50, y, y + 20, y + 16, w::fit(len.as_bytes(), &BODY, 50), const { &w::st(&BODY, SUB, BG, Align::Right) });
            w::field(lcd, W - 44, 36, y, y + 20, y + 16, sig.as_bytes(), const { &w::st(&BODY_B, GREEN, BG, Align::Right) });
        }
    }
}

/// SCAN-7.1 (decision 513): a channel scan's Target value. "Zone NAME" (the implicit zone, CHAN-37, shows its
/// own name, "No zone", with no "Zone" before it), then the zones added with digit keys (SCAN-3, bits 0-9 of
/// `added`, the zones at indexes 0-9) after a single "+": up to four as the digits that add them (zone 10's is 0),
/// in zone order, more as a count. The added part is laid out
/// first and always kept; the zone's name is fitted into the room that leaves on the row.
pub(crate) fn target_text(added: u16, name: &[u8], implicit: bool, out: &mut Buf<32>) {
    let added = added & 0x3FF;
    let mut extra = Buf::<12>::new();
    if added.count_ones() > 4 {
        let _ = uwrite!(extra, " +{} zones", added.count_ones());
    } else if added != 0 {
        extra.push(b" +");
        let mut left = added;
        while left != 0 {
            let _ = uwrite!(extra, "{}", digit_of_zone(left.trailing_zeros() as u8)); // the key that adds it
            left &= left - 1; // the lowest digit done
        }
    }
    // the RM-08's left half (w::SHORT) leaves "Zone " out: the row's label says Target, and the name needs the room
    out.set(if implicit || w::SHORT { b"" } else { b"Zone " });
    let taken = text4_width(out.as_bytes(), &BODY) + text4_width(extra.as_bytes(), &BODY);
    out.push(w::fit(name, &BODY, target_room() - taken));
    out.push(extra.as_bytes());
}

/// The Target row's value room: the status row's beside its label; on the short screen the left half's ([`half_kv`]).
#[inline(always)]
pub(crate) fn target_room() -> i32 {
    if w::SHORT { HALF_VW } else { w::kv_value_w(&w::KV_STATUS, TARGET) }
}


/// The short screen's right half, for the last hits.
pub(crate) const HX: i32 = if LARGE { W / 2 + 40 } else { W / 2 + 16 };

/// The short screen's left half: its rows' top and height, the label's width (the RM-08's 16 px: 20 px rows, all
/// five above its 24 px hint bar).
const HALF_Y: i32 = if LARGE { 116 } else { 121 };

const HALF_H: i32 = if LARGE { 20 } else { 19 };

pub(crate) const HALF_LW: i32 = if LARGE { 88 } else { 56 };

/// The right half's "Last hits" line (top, bottom, baseline) and a hit's height (two lines).
const HITS_Y: (i32, i32, i32) = if LARGE { (116, 136, 132) } else { (119, 134, 131) };

const HIT_H: i32 = if LARGE { 40 } else { 28 };

/// A label + value row in the short screen's left half, [`HALF_H`] px, a line under it.
#[inline(always)]
fn half_kv(lcd: &mut impl Panel, y: i32, l: &[u8], v: &[u8]) {
    const VW: i32 = HALF_VW;
    const H: i32 = HALF_H - 1;
    w::field(lcd, 8, HALF_LW, y, y + H, y + H - 5 - LARGE as i32, l, const { &w::st(&BODY, SUB, BG, Align::Left) });
    w::field(lcd, 8 + HALF_LW, VW, y, y + H, y + H - 5 - LARGE as i32, w::fit(v, &BODY, VW), const { &w::st(&BODY, TEXT, BG, Align::Right) });
    lcd.fill(0, y + H, HX - 4, 1, LINE);
}

/// A last hit in the short screen's right half, on two lines: what and how strong; how long ago and how long.
#[inline(always)]
fn half_hit(lcd: &mut impl Panel, y: i32, a: &[u8], what: &[u8], len: &[u8], sig: &[u8]) {
    const CW: i32 = W - 8 - HX;
    // (the RM-08's 16 px: the lines 19 apart)
    const L: (i32, i32, i32, i32) = if LARGE { (20, 16, 40, 36) } else { (15, 12, 28, 26) };
    const SW: i32 = if LARGE { 30 } else { 34 };
    w::field(lcd, HX, CW - SW, y, y + L.0, y + L.1, w::fit(what, &BODY, CW - SW), const { &w::st(&BODY, TEXT, BG, Align::Left) });
    w::field(lcd, W - 8 - SW, SW, y, y + L.0, y + L.1, sig, const { &w::st(&BODY_B, GREEN, BG, Align::Right) });
    w::field(lcd, HX, CW / 2, y + L.0, y + L.2, y + L.3, a, const { &w::st(&BODY, SUB, BG, Align::Left) });
    w::field(lcd, HX + CW / 2, CW - CW / 2, y + L.0, y + L.2, y + L.3, len, const { &w::st(&BODY, SUB, BG, Align::Right) });
}

/// The value's width in a short-screen left-half row ([`half_kv`]).
const HALF_VW: i32 = HX - 12 - HALF_LW;

/// The hit list's help box (top, height): under its seven rows, down to the hint bar (two lines of the 16 px text).
pub(crate) const HIT_HELP: (i32, i32) = (
    crate::screens::lists::LIST_Y + crate::screens::lists::ROWS1 as i32 * crate::screens::geometry::lists::ROW1_H + 4,
    w::HINT_Y - 2 - (crate::screens::lists::LIST_Y + crate::screens::lists::ROWS1 as i32 * crate::screens::geometry::lists::ROW1_H + 4),
);
