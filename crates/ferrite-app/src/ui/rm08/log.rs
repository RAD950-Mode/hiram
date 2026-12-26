//! The log screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::log::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::data::{Event, Src};
use crate::{App, Screen};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Log`]'s drawing.
pub(super) fn render(this: Log, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let data = cx.store.data();
    if !this.detail && this.filter != 0 {
        // DEC-22: opened on a filter (Pages) the cursor starts on the first event the filter keeps
        let k = keep(cx.store, this.src());
        let first = Cursor::first(data.events(), &k);
        if !k(this.cur.sel) && k(first.sel) {
            let s = Log { cur: first, ..this };
            app.screen = Screen::Log(s);
            return s.render(app, lcd, cx);
        }
    }
    // DISP-31: an event's detail and "No such event" draw different regions, so each is its own page (ferrite#516:
    // the log cleared from Console under an open event left its rows behind the empty note)
    let gone = this.detail && data.event(this.cur.sel).is_none();
    app.page(lcd, (this.detail, gone));
    if !app.gate((this, data.version(), cx.dev.clock_min)) {
        return;
    }
    if this.detail {
        match data.event(this.cur.sel) {
            Some(mut e) => {
                crate::pager::page_named(data, &mut e); // DEC-24.1
                detail(app, lcd, &e, this.cur.sel, cx)
            }
            None => app.empty(lcd, b"No such event", b"The log was cleared"),
        }
        return;
    }
    let n = data.events();
    let k = keep(cx.store, this.src());
    // INBOX-9: unread per source, in the header; INBOX-6.2: one pass over the records' heads
    let src = this.src();
    let (mut shown, mut unread) = (0usize, 0usize);
    for h in (0..n).filter_map(|i| data.event_head(i)).filter(|h| !h.part && src.is_none_or(|s| h.src == s)) {
        shown += 1;
        unread += h.unread as usize;
    }
    let mut l = Buf::<32>::new();
    let _ = uwrite!(l, "{} {}", shown, if shown == 1 { "event" } else { "events" });
    if unread > 0 {
        let _ = uwrite!(l, " \u{b7} {} new", unread);
    }
    let mut r = Buf::<24>::new();
    match this.src() {
        Some(s) => {
            r.push(b"< ");
            r.push(s.name().as_bytes());
            r.push(b" >");
        }
        None => r.set(b"newest first"),
    }
    app.list_head(lcd, l.as_bytes(), r.as_bytes());
    let rows = this.cur.rows(n, ROWS2, &k, |row, i| {
        if let Some(mut e) = data.event(i) {
            crate::pager::page_named(data, &mut e); // DEC-24.1
            let (mut t, mut sub, mut time, mut f) = (Buf::<24>::new(), Buf::<48>::new(), Buf::<12>::new(), Buf::<16>::new());
            title(&e, &mut t, true);
            summary(&e, &mut sub);
            clock_text(cx.dev.clock_min, e.ago_s, &mut time);
            mhz_text(e.freq, &mut f);
            let r = Row2 {
                tag: e.src.name().as_bytes(),
                title: t.as_bytes(),
                big: e.src == Src::Aprs,
                right: time.as_bytes(),
                sub: sub.as_bytes(),
                sub_right: f.as_bytes(),
                dot: e.unread,
                selected: i == this.cur.sel,
                sub_c: if matches!(e.src, Src::Same) || is_distress(&e) { AMBER } else { 0 },
                tag_w: if LARGE { 78 } else { 58 },
                ..Row2::default()
            };
            app.row2(lcd, row, &r);
        }
    });
    app.rows_end(lcd, rows, ROWS2, ROW2_H);
    app.list_cue(lcd, this.cur, n, ROWS2, ROW2_H, rows, &k);
    if rows == 0 {
        app.empty(lcd, b"Nothing logged", if this.filter == 0 { b"Decodes and alerts land here" } else { by_radio!(b"Left and right: other sources", rm08 = b"BAND: other sources") });
    } else {
        app.drawn.hash[R_NOTE] = 0;
    }
}

/// C2: the event's fields by type (chapter 27, "Event detail").
fn detail(app: &mut App, lcd: &mut impl Panel, e: &Event, i: u16, cx: &Cx<impl ChannelStore>) {
    let (mut t, mut time, mut age) = (Buf::<24>::new(), Buf::<12>::new(), Buf::<12>::new());
    title(e, &mut t, false);
    clock_text(cx.dev.clock_min, e.ago_s, &mut time);
    age_text(e.ago_s, &mut age);
    let top = Row2 { tag: e.src.name().as_bytes(), title: t.as_bytes(), big: e.src == Src::Aprs, right: time.as_bytes(), sub: e.src_text(), tag_w: if LARGE { 78 } else { 58 }, ..Row2::default() };
    if app.dirty(R_TOP, Mix::new().h(&top).get()) {
        row2(lcd, 22 + w::TOP_DY, &top, w::Cue::default());
    }
    let mut rows: [(&str, Buf<40>); 7] = Default::default();
    let mut n = 0;
    let mut add = |label: &'static str, v: &[u8]| {
        if n < rows.len() {
            rows[n] = (label, Buf::from(v));
            n += 1;
        }
    };
    let mut b = Buf::<40>::new();
    let mut body: &[u8] = b"";
    match e.src {
        Src::Aprs => {
            add("From", e.name.as_bytes());
            body = e.text.as_bytes();
        }
        Src::Pocsag => {
            if !e.name.is_empty() {
                add("Capcode", ferrite_ui::v!(b, "{}", e.id)); // DEC-24.1: the name is the title
            }
            let f = (b'A' + (e.y as u8 & 3)) as char;
            if e.part & crate::data::PART_LONG != 0 {
                // DEC-4.5: one row for both, so 240 characters fit under the rows
                add("Baud", ferrite_ui::v!(b, "{} \u{b7} function {} ({})", e.x, e.y, f));
            } else {
                add("Baud", ferrite_ui::v!(b, "{}", e.x));
                add("Function", ferrite_ui::v!(b, "{} ({})", e.y, f));
            }
            body = e.text.as_bytes();
        }
        Src::Same => {
            let s = same(e.text.as_bytes());
            // The title holds the event; repeat it in full only when the title had to cut it.
            if text4_width(s.event.as_bytes(), &BODY_B) > 124 {
                add("Event", s.event.as_bytes());
            }
            if s.areas > 1 {
                add("Areas", ferrite_ui::v!(b, "{} and {} more", Txt(s.first_area), s.areas - 1));
            } else {
                add("Areas", s.first_area); // one area: no "and 0 more"
            }
            add("For", s.purge.as_bytes());
            add("Issued", s.issued.as_bytes());
            add("From", ferrite_ui::v!(b, "{} {}", s.org, Txt(s.sender)));
            // The raw ZCZC header is not shown: every field of it is in the rows above.
        }
        Src::Dsc => {
            add("Category", ["Routine", "Safety", "Urgency", "Distress"][e.x as usize & 3].as_bytes());
            add("MMSI", ferrite_ui::v!(b, "{}", e.id));
            add("Call", e.text.as_bytes());
        }
        Src::Ais => {
            add("Vessel", e.name.as_bytes());
            add("MMSI", ferrite_ui::v!(b, "{}", e.id));
            add("Course", ferrite_ui::v!(b, "{}\u{b0} \u{b7} {}.{} kn", e.x, e.y / 10, e.y % 10));
        }
        Src::Dtmf => {
            add("Sequence", e.text.as_bytes());
            add("Slot", &[w::LETTERS[e.slot as usize % 3]]);
        }
        Src::Selcall => {
            add("Format", e.name.as_bytes());
            add("Unit", ferrite_ui::v!(b, "{}", e.id));
            add("Sent", e.text.as_bytes());
        }
        Src::Gps => {
            add("Waypoint", e.name.as_bytes());
            add("Arrival", e.text.as_bytes());
        }
        Src::Cw => {
            add("Heard", e.text.as_bytes()); // DEC-25.3: the callsign is the title
            add("Slot", &[w::LETTERS[e.slot as usize % 3]]);
        }
    }
    if let Some(p) = e.pos {
        let mut pb = Buf::<32>::new();
        pos_text(p, app.set.coord_fmt, &mut pb);
        add("Position", pb.as_bytes());
        if let Some(f) = cx.store.data().fix() {
            let (m, deg) = dist_bearing(f.pos, p);
            let mut d = Buf::<12>::new();
            dist_text(m, app.set.units, &mut d);
            add("Distance", ferrite_ui::v!(b, "{} {} {}\u{b0}", Txt(d.as_bytes()), compass_name(deg), deg));
        }
    }
    if e.freq != 0 {
        // a waypoint arrival has no frequency
        let mut f = Buf::<16>::new();
        mhz_text(e.freq, &mut f);
        add("Freq", f.as_bytes());
    }
    add("Heard", if e.ago_s == crate::data::AGO_UNKNOWN { &b"Before restart"[..] } else { ferrite_ui::v!(b, "{} ago", Txt(age.as_bytes())) }); // the clock time is in the header
    let long = e.src == Src::Pocsag && e.part & crate::data::PART_LONG != 0;
    if const { W > ferrite_ui::panel::H } && long {
        // DEC-4.5 on a landscape screen: the rows as one wrapped line, so 240 characters fit under them
        let y = long_rows(app, lcd, &rows[..n]);
        return long_page(app, lcd, cx.store.data(), i, e, y);
    }
    let mut y = DETAIL_Y;
    for (i, (label, v)) in rows.iter().enumerate().take(n) {
        let c = if i == 0 && is_distress(e) { RED } else { TEXT };
        if LARGE && y + w::kv_h(&w::KV_DETAIL, v.as_bytes(), 0) > w::HINT_Y {
            break; // (the RM-08's 16 px: the rows that fit above the hints)
        }
        y = app.kv(lcd, i, y, 0, &w::KV_DETAIL, label.as_bytes(), v.as_bytes(), c, false);
    }
    // DISP-31: the rows this event hasn't are gone under the note's band; forgotten, so an event with more rows draws
    // them again (a POCSAG page's Heard row, the same as before an APRS message with one row fewer, stayed unsent
    // and showed the message's text)
    app.forget(R_ROW + n, rows.len() - n);
    // The message itself, wrapped, under the rows.
    let y = y + 6;
    if long {
        return long_page(app, lcd, cx.store.data(), i, e, y); // DEC-4.5
    }
    note(app, lcd, body, y);
}

/// [`wrap`]'s line step and baseline (the RM-08's 16 px: 19 and 17).
pub(crate) const LS: (i32, i32) = if LARGE { (19, 17) } else { (17, 13) };

/// The detail's rows start under its two-line top row.
pub(super) const DETAIL_Y: i32 = if LARGE { 22 + w::TOP_DY + ROW2_H + 2 } else { 58 };

/// A long page's rows on a landscape screen: "Capcode 1234567 · Baud 1200 · function 3 (D) · ...", wrapped on two
/// lines under the title; where its text starts.
#[inline(always)] // only on a landscape screen: nothing of it in a portrait build
fn long_rows(app: &mut App, lcd: &mut impl Panel, rows: &[(&str, Buf<40>)]) -> i32 {
    let mut t = Buf::<160>::new();
    for (k, (label, v)) in rows.iter().enumerate() {
        if k > 0 {
            t.push(" \u{b7} ".as_bytes());
        }
        t.push(label.as_bytes());
        t.push(b" ");
        t.push(v.as_bytes());
    }
    const Y: i32 = DETAIL_Y;
    if app.dirty(R_ROW, Mix::new().h(&t).get()) {
        ferrite_ui::canvas::banded(lcd, 0, Y - 2, W, 2 * LS.0 + 3, BG, |lcd| {
            wrap(lcd, 8, Y, W - 16, Y + 2 * LS.0, t.as_bytes(), SUB);
        });
    }
    Y + 2 * LS.0 + 7 // (the note's band starts 6 rows over it, under this one)
}

/// DEC-4.5: a long page's whole text, from its first record (`i`, `e`) and its later parts, under the rows: the
/// 240-byte text is held only in this frame.
#[inline(never)]
fn long_page(app: &mut App, lcd: &mut impl Panel, d: &dyn crate::data::Data, i: u16, e: &Event, y: i32) {
    let mut t = Buf::<{ crate::data::PAGE_MAX }>::new();
    crate::pager::page_text(d, i, e, &mut t);
    note(app, lcd, t.as_bytes(), y);
}

/// The detail's message, wrapped from `y` down to the hint bar.
fn note(app: &mut App, lcd: &mut impl Panel, body: &[u8], y: i32) {
    if app.dirty(R_NOTE, Mix::new().h(&body).h(&y).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y - 6, W, w::HINT_Y - y + 6, BG, |lcd| {
            wrap(lcd, 8, y, W - 16, w::HINT_Y - 2, body, TEXT);
        });
    }
}
