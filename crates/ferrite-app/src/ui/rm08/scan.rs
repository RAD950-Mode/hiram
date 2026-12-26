//! The scan screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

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
    let (y, h) = (25, if LARGE { 90 } else { 92 }); // (the RM-08: 2 px shorter, its five rows over the taller hint bar)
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
        w::badge(lcd, 14, y + 8, s, true, SURFACE);
        w::field(lcd, 34, W - 120 - ST_EXTRA, y + 7, y + 24, y + 20, head.as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        // (one region for both: the tag is taller than the state's text)
        ferrite_ui::canvas::banded(lcd, W - 86 - ST_EXTRA, y + 6, 74 + ST_EXTRA, w::TAG_H + 2, SURFACE, |lcd| {
            if state == "RX" {
                w::tag(lcd, W - 14, y + 7, b"RX", GREEN, SURFACE);
                return;
            }
            w::field(lcd, W - 86 - ST_EXTRA, 72 + ST_EXTRA, y + 7, y + 24, y + 20, state.as_bytes(), &w::st(&BODY, sc, SURFACE, Align::Right));
        });
    }
    if app.dirty(3, Mix::new().h(&lv.freq).get()) {
        w::freq(lcd, 15, W - 14, y + 64, lv.freq, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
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
        w::field(lcd, 15, W - 70, y + 70, y + 88, y + 84, if LARGE { crate::screens::land::fit_whole(name.as_bytes(), &BODY, W - 70) } else { name.as_bytes() }, const { &w::st(&BODY, TEXT, SURFACE, Align::Left) });
        w::field(lcd, W - 55, 41, y + 70, y + 88, y + 84, st.as_bytes(), const { &w::st(&BODY_B, GREEN, SURFACE, Align::Right) });
    }
    // SCAN-7: target, resume, position, hits, skips.
    let mut target = Buf::<32>::new();
    let mut pos = Buf::<28>::new();
    let mut pos_l: &[u8] = b"Position";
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
        // (as "Range": beside "Position" the half row had no room for the unit)
        pos_l = b"Range";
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
        (pos_l, pos.as_bytes()),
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
            app.kv(lcd, 4 + i, 122 + 18 * i as i32, 18, &w::KV_STATUS, l, v, TEXT, false);
        }
    }
    // The last hits: how long ago, what (a channel scan's by name), how long it lasted (SCAN-23.1), how strong.
    if w::SHORT && app.dirty(10, 1) {
        w::field(lcd, HX, W - 8 - HX, HITS_Y.0, HITS_Y.1, HITS_Y.2, b"Last hits", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
    }
    if !w::SHORT && app.dirty(10, 1) {
        w::field(lcd, 8, W - 16, 214, 230, 226, b"Last hits", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
    }
    for i in 0..crate::screens::activity::HITS {
        let hit = app.radio.hits[i];
        let mut a = Buf::<16>::new();
        let mut what = Buf::<32>::new();
        let mut len = Buf::<16>::new();
        let mut sig = Buf::<4>::new();
        if hit.what != 0 {
            ago(hit.age_ms(app.now), &mut a);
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
        let y = 232 + 18 * i as i32;
        if w::SHORT && app.dirty(11 + i, Mix::new().h(&a).h(&what).h(&len).h(&sig).get()) {
            if HITS_Y.1 + 1 + HIT_H * (i as i32 + 1) <= w::HINT_Y {
                half_hit(lcd, HITS_Y.1 + 1 + HIT_H * i as i32, a.as_bytes(), what.as_bytes(), len.as_bytes(), sig.as_bytes());
            }
            continue;
        }
        if !w::SHORT && app.dirty(11 + i, Mix::new().h(&a).h(&what).h(&len).h(&sig).get()) {
            w::field(lcd, 8, 46, y, y + 18, y + 13, a.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            w::field(lcd, 54, W - 136, y, y + 18, y + 13, w::fit(what.as_bytes(), &BODY, W - 136), const { &w::st(&BODY, TEXT, BG, Align::Left) });
            w::field(lcd, W - 82, 40, y, y + 18, y + 13, len.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
            w::field(lcd, W - 40, 32, y, y + 18, y + 13, sig.as_bytes(), const { &w::st(&BODY_B, GREEN, BG, Align::Right) });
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
    out.push(w::fit_name(name, &BODY, target_room() - taken));
    out.push(extra.as_bytes());
}

/// The Target row's value room: the status row's beside its label; on the short screen the left half's ([`half_kv`]).
#[inline(always)]
pub(crate) fn target_room() -> i32 {
    if w::SHORT { HALF_VW } else { w::kv_value_w(&w::KV_STATUS, TARGET) }
}

/// The card's state field grows left for the RM-08's 16 px "scanning".
const ST_EXTRA: i32 = if LARGE { 18 } else { 0 };

/// The short screen's right half, for the last hits.
pub(crate) const HX: i32 = if LARGE { W / 2 + 46 } else { W / 2 + 16 };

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
    // the value has the room the label leaves
    let lw = HALF_LW.min(text4_width(l, &BODY) + 8);
    let vw = HX - 12 - lw;
    const H: i32 = HALF_H - 1;
    w::field(lcd, 8, lw, y, y + H, y + H - 5 - LARGE as i32, l, const { &w::st(&BODY, SUB, BG, Align::Left) });
    w::field(lcd, 8 + lw, vw, y, y + H, y + H - 5 - LARGE as i32, w::fit_name(v, &BODY, vw), const { &w::st(&BODY, TEXT, BG, Align::Right) });
    lcd.fill(0, y + H, HX - 4, 1, LINE);
}

/// A last hit in the short screen's right half, on two lines: what and how strong; how long ago and how long.
#[inline(always)]
fn half_hit(lcd: &mut impl Panel, y: i32, a: &[u8], what: &[u8], len: &[u8], sig: &[u8]) {
    const CW: i32 = W - 8 - HX;
    // (the RM-08's 16 px: the lines 19 apart)
    const L: (i32, i32, i32, i32) = if LARGE { (20, 16, 40, 36) } else { (15, 12, 28, 26) };
    const SW: i32 = if LARGE { 30 } else { 34 };
    // (a 1.25 GHz frequency whole, in the signal's place too)
    let sig = if what.first().is_some_and(|c| c.is_ascii_digit()) && what.contains(&b'.') && text4_width(what, &BODY) > CW - SW { b"" } else { sig };
    let wd = CW - if sig.is_empty() { 0 } else { SW }; // ("None yet" has the whole line)
    w::field(lcd, HX, wd, y, y + L.0, y + L.1, w::fit_name(what, &BODY, wd), const { &w::st(&BODY, TEXT, BG, Align::Left) });
    if !sig.is_empty() {
        w::field(lcd, W - 8 - SW, SW, y, y + L.0, y + L.1, sig, const { &w::st(&BODY_B, GREEN, BG, Align::Right) });
    }
    w::field(lcd, HX, CW / 2, y + L.0, y + L.2, y + L.3, a, const { &w::st(&BODY, SUB, BG, Align::Left) });
    w::field(lcd, HX + CW / 2, CW - CW / 2, y + L.0, y + L.2, y + L.3, len, const { &w::st(&BODY, SUB, BG, Align::Right) });
}

/// The value's width in a short-screen left-half row ([`half_kv`]).
const HALF_VW: i32 = HX - 12 - HALF_LW;

/// The hit list's help box (top, height): one line above the hint bar.
pub(crate) const HIT_HELP: (i32, i32) = (w::HINT_Y - 38, 34);
