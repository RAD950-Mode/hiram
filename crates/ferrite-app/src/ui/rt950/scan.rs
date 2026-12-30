//! The scan screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::scan::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::band_name;
use crate::App;
use ferrite_ui::panel::Panel;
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
    // The slot card: letter, SCAN and band, the state; the frequency it is on now; the channel's name.
    let (y, h) = (25, 92);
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
            lcd.fill(6, y, 228, h, BG);
            lcd.fill_r(6, y, 228, h, 3, SURFACE);
            lcd.frame_r(6, y, 228, h, 3, border);
            app.drawn.hash[2..5].fill(0);
        } else {
            lcd.frame_r(6, y, 228, h, 3, border); // the border's colour alone (DISP-25)
        }
    }
    let mut head = Buf::<32>::new();
    head.push(b"SCAN");
    head.push(" \u{b7} ".as_bytes());
    head.push(band_name(lv.freq).as_bytes());
    if app.dirty(2, Mix::new().h(&head).h(&state).get()) {
        w::badge(lcd, 14, y + 8, s, true, SURFACE);
        w::field(lcd, 34, 120, y + 7, y + 24, y + 20, head.as_bytes(), const { &w::st(&UI_12, SUB, SURFACE, Align::Left) });
        if state == "RX" {
            ferrite_ui::canvas::banded(lcd, 154, y + 6, 74, 18, SURFACE, move |lcd| {
                w::tag(lcd, 226, y + 7, b"RX", GREEN, SURFACE);
            });
        } else {
            w::field(lcd, 154, 72, y + 7, y + 24, y + 20, state.as_bytes(), &w::st(&UI_12, sc, SURFACE, Align::Right));
        }
    }
    if app.dirty(3, Mix::new().h(&lv.freq).get()) {
        w::freq(lcd, 15, 226, y + 64, lv.freq, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
    }
    // The channel it stopped on, or the S-meter text.
    let now = Now::of(app, s, &lv, " to ", cx.store);
    let st = if lv.squelch_open { w::s_text(lv.rssi) } else { Buf::new() };
    if app.dirty(4, Mix::new().h(&now.chan).h(&st).get()) {
        w::field(lcd, 15, 170, y + 70, y + 88, y + 84, w::fit_name(now.chan.as_bytes(), &UI_12, 170), const { &w::st(&UI_12, TEXT, SURFACE, Align::Left) });
        w::field(lcd, 185, 41, y + 70, y + 88, y + 84, st.as_bytes(), const { &w::st(&UI_12B, GREEN, SURFACE, Align::Right) });
    }
    // SCAN-7: target, resume, position, hits, skips.
    let mut hits = Buf::<28>::new();
    let _ = uwrite!(hits, "{}", lv.hits);
    let mut skips = Buf::<28>::new();
    let _ = uwrite!(skips, "{}", lv.skips);
    let rows: [(&[u8], &[u8]); 5] = [
        (TARGET, now.target.as_bytes()),
        (b"Resume", now.resume.as_bytes()),
        (if now.range { b"Range" } else { b"Position" }, now.pos.as_bytes()),
        (b"Hits", hits.as_bytes()),
        (b"Skips", skips.as_bytes()),
    ];
    for (i, (l, v)) in rows.iter().enumerate() {
        app.kv(lcd, 4 + i, 122 + 18 * i as i32, 18, &w::KV_STATUS, l, v, TEXT, false);
    }
    // The last hits: how long ago, what (a channel scan's by name), how long it lasted (SCAN-23.1), how strong.
    if app.dirty(10, 1) {
        w::field(lcd, 8, 224, 214, 230, 226, b"Last hits", const { &w::st(&UI_12B, SUB, BG, Align::Left) });
    }
    for i in 0..crate::screens::activity::HITS {
        let hit = app.radio.hits[i];
        let mut a = Buf::<16>::new();
        let mut what = Buf::<32>::new();
        let mut len = Buf::<16>::new();
        let mut sig = Buf::<4>::new();
        if hit.what != 0 {
            ago(hit.age_ms(app.now), &mut a);
            let name = hit_chan_name(hit, cx.store);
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
        if app.dirty(11 + i, Mix::new().h(&a).h(&what).h(&len).h(&sig).get()) {
            w::field(lcd, 8, 46, y, y + 18, y + 13, a.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
            w::field(lcd, 54, 104, y, y + 18, y + 13, w::fit_name(what.as_bytes(), &UI_12, 104), const { &w::st(&UI_12, TEXT, BG, Align::Left) });
            w::field(lcd, 158, 40, y, y + 18, y + 13, len.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Right) });
            w::field(lcd, 200, 32, y, y + 18, y + 13, sig.as_bytes(), const { &w::st(&UI_12B, GREEN, BG, Align::Right) });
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
    out.set(if implicit { b"" } else { b"Zone " });
    let taken = text4_width(out.as_bytes(), &UI_12) + text4_width(extra.as_bytes(), &UI_12);
    out.push(w::fit(name, &UI_12, w::kv_value_w(&w::KV_STATUS, TARGET) - taken));
    out.push(extra.as_bytes());
}

/// The Target row's value room: the status row's beside its label (the scan tests ask it).
#[cfg(test)]
#[inline(always)]
pub(crate) fn target_room() -> i32 {
    w::kv_value_w(&w::KV_STATUS, TARGET)
}

/// The Position row holds a range's ends to the kHz ([`super::range_text`]).
pub(crate) const RANGE_KHZ: bool = true;
/// The hit list's help box (top, height): one line above the hint bar.
pub(crate) const HIT_HELP: (i32, i32) = (w::HINT_Y - 38, 34);
